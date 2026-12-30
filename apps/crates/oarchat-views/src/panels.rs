//! 1:1 Quiet Precision v5.0 Right Inspector Panels (`panel_thread.png`,
//! `panel_members.png`), Rail Workspace Views (`Mentions / Threads / Files /
//! Saved / Later`), Command Palette (`interaction_command_palette.png`),
//! and Modals / Sheets / Lightbox Overlays.
use crate::state::{
    ActiveOverlay, AttachmentItem, ChannelCategoryItem, ChannelItem, ChannelParticipantItem,
    ChatMessageItem, ClientStore, ComposerEditorAction, ComposerScope, FifoSet, MediaVariant,
    MemberItem, MembersFilter, MobileTab, RailView, RightPanel, SearchCategory, SettingsSection,
    WebhookItem, WorkspaceFileItem, reactive_avatar, reactive_user_avatar,
};
use crate::{
    account_dialogs as acct, attachments as att, composer as cmp_mod, emoji_picker as epk,
    icon_btn_press_wash, link_preview as lp, live_api, live_api_ext as ext, media,
    message_stream as ms, row_press_wash, with_icon_btn_feedback_store, with_row_press_feedback,
    with_sheet_row_feedback,
};
use nsh_base::text_view::{Block, CodeBlock, Document, text_view};
use nsh_core::element::{
    ClipboardWrite, Composition, ImageSrc, LinkedSignal, desktop::MenuItem, input, linked_signal,
};
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use oarchat_theme::{
    OpsToastTone, TideFontFamilies as F, TideMotion as TM, TideRadius as R, TideTypography as T,
};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuHeader, ContextMenuQuickBtn, ContextMenuRow,
    ContextMenuSpec, GALLERY_SLIDE_GAP, GallerySwipeRelease, GallerySwipeState,
    K_COMPACT_VERTICAL_FADE_PT, K_MOBILE_TOP_BAR_HEIGHT, OarChatButtonVariant as V,
    OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetQuickTile, SheetRow, SheetSurfaceTone,
    TextSignal, TideAdaptivePalette as P, TideIcon as Ic, ViewportProfile, WindowControlsSide,
    enter_command_palette, enter_dialog, enter_lightbox_content, enter_modal_sheet,
    enter_surface_fade, fade_backdrop, oarchat_badge, oarchat_bottom_sheet_overlay, oarchat_button,
    oarchat_confirm_dialog, oarchat_context_menu_card, oarchat_dialog, oarchat_dialog_dismissible,
    oarchat_filter_chip, oarchat_input, oarchat_sheet_inset_card, oarchat_switch,
    oarchat_switch_visual, oarchat_tooltip, skeleton_pulse, tide_icon as ico, ui_card, ui_col,
    ui_divider, ui_eyebrow, ui_heading, ui_pressable, ui_row, ui_txt, vertical_feed_fade,
};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use uuid::Uuid;
type K = &'static str;
type S = ClientStore;
type VP = ViewportProfile;
type Col = AdaptiveColor;
type SS = SharedString;
type Sig<T> = Signal<T>;
type LSig<T> = LinkedSignal<T>;
type Ch = ChannelItem;
type Mb = MemberItem;
type Msg = ChatMessageItem;
type IP = Signal<Option<InvitePicker>>;
type Pm = Memo<Arc<PaletteData>>;
type Vm = Memo<Arc<Vec<PaletteEntry>>>;
type AO = ActiveOverlay;
type SC = SearchCategory;
type RV = RailView;
type RP = RightPanel;
type MF = MembersFilter;
type MV = MediaVariant;
type Ot = OpsToastTone;
type Wcs = WindowControlsSide;
type PE = PaletteEntry;
type PK = PaletteEntryKind;
type PF = PaletteFeedItem;
type IPk = InvitePicker;
type TR = ThreadFeedRow;
type UId = Option<Uuid>;
type StP = Option<(String, String)>;
type AE = AnyElement;
type Len = Length;
type FW = FontWeight;
type WFile = WorkspaceFileItem;
type Psi = ParsedSearchInput;
const BTN: AccessibilityRole = AccessibilityRole::Button;
trait El: IntoElement {}
impl<T: IntoElement> El for T {}
trait Act: Fn() + 'static {}
impl<T: Fn() + 'static> Act for T {}
trait Pred: Fn() -> bool + 'static {}
impl<T: Fn() -> bool + 'static> Pred for T {}
trait StrR: AsRef<str> {}
impl<T: AsRef<str>> StrR for T {}
trait Rx<T>: IntoReactive<T> {}
impl<U, T: IntoReactive<U>> Rx<U> for T {}
trait VExt: Sized {
    fn c2(self, a: impl El, b: impl El) -> Self;
    fn c3(self, a: impl El, b: impl El, c: impl El) -> Self;
    fn c4(self, a: impl El, b: impl El, c: impl El, d: impl El) -> Self;
    fn center(self) -> Self;
    fn row_c(self) -> Self;
    fn row_btw(self) -> Self;
    fn pad_xy(self, x: f32, y: f32) -> Self;
    fn pad4(self, l: f32, r: f32, t: f32, b: f32) -> Self;
    fn wh(self, w: f32, h: f32) -> Self;
    fn bdr(self, col: impl Rx<Col>) -> Self;
    fn hov_sub(self) -> Self;
}
impl VExt for View {
    fn c2(self, a: impl El, b: impl El) -> Self {
        self.child(a).child(b)
    }
    fn c3(self, a: impl El, b: impl El, c: impl El) -> Self {
        self.child(a).child(b).child(c)
    }
    fn c4(self, a: impl El, b: impl El, c: impl El, d: impl El) -> Self {
        self.child(a).child(b).child(c).child(d)
    }
    fn center(self) -> Self {
        self.items_center().justify_center()
    }
    fn row_c(self) -> Self {
        self.flex_row().items_center()
    }
    fn row_btw(self) -> Self {
        self.flex_row().items_center().justify_between()
    }
    fn pad_xy(self, x: f32, y: f32) -> Self {
        self.px(px(x)).py(px(y))
    }
    fn pad4(self, l: f32, r: f32, t: f32, b: f32) -> Self {
        self.pl(px(l)).pr(px(r)).pt(px(t)).pb(px(b))
    }
    fn wh(self, w: f32, h: f32) -> Self {
        self.w(px(w)).h(px(h))
    }
    fn bdr(self, col: impl Rx<Col>) -> Self {
        self.border_1().border_color(col)
    }
    fn hov_sub(self) -> Self {
        self.hover(|st| st.bg(P::subtle()))
    }
}
fn s0(el: impl El) -> View {
    view().flex_shrink_0().child(el)
}
fn abs0() -> View {
    view().absolute().inset_0()
}
fn lsig<T: Clone + PartialEq + 'static>(m: Memo<T>) -> LSig<T> {
    linked_signal(move || m.get())
}
fn flex1() -> View {
    view().flex_1().min_w(px(0.0))
}
fn grow_col(g: f32) -> View {
    ui_col(g).flex_1().min_w(px(0.0))
}
fn grow_row(g: f32) -> View {
    ui_row(g).flex_1().min_w(px(0.0))
}
fn non_empty_or(x: &str, fb: &str) -> String {
    if x.trim().is_empty() {
        fb.to_string()
    } else {
        x.to_string()
    }
}
fn view_if(c: bool, f: impl FnOnce() -> View) -> View {
    if c { f() } else { view() }
}
fn half_pair(a: View, b: View) -> View {
    let u0 = ui_row(8.0).w_full().child(flex1().child(a));
    u0.child(flex1().child(b))
}
fn anchor_pop(s: S, r: &ElementRef, al: Align, dis: impl Act + Copy, card: View) -> Overlay {
    let u0 = overlay().anchor(r).placement(Placement::Bottom).align(al);
    let u0 = u0.offset(Points(4.0)).margin(Points(8.0));
    let u0 = u0.on_press_outside(move |_: &Point<Points>| dis());
    u0.on_cancel(move |_: &()| {
        s.mark_escape_consumed();
        dis();
    })
    .child(card)
}
pub(crate) fn open_safe_url(s: S, u: &str) {
    s.open_safe_external_url(u);
}
fn watch_resolved_url(s: S, fid: UId) -> Option<SS> {
    fid.and_then(|id| {
        s.resolved_file_urls
            .watch((id, MV::Original))
            .or_else(|| s.resolved_avatar_urls.watch(id))
            .or_else(|| s.resolved_file_urls.watch((id, MV::Thumbnail)))
    })
}
fn role_badge_lbl(s: S, r: &str) -> Option<K> {
    match r {
        "owner" => Some(s.t("roleOwner")),
        "admin" => Some(s.t("roleAdmin")),
        _ => None,
    }
}
fn is_me_member(s: S, m: &Mb) -> bool {
    let cid = s.current_user_id.get_untracked();
    cid == Some(m.id)
        || (cid.is_none() && s.current_user_name.with_untracked(|n| *n == m.display_name))
}
fn append_sender_badges(mut r: View, u: UId, t: &Option<String>, st: &StP) -> View {
    if let Some(tl) = t {
        r = r.child(ms::render_sender_title_badge(u, Some(tl.as_str())));
    }
    if let Some((em, tx)) = st {
        r = r.child(ms::render_sender_status_badge(u, em, tx));
    }
    r
}
fn mobile_inspector_back_btn(s: S) -> View {
    let cb = move || s.pop_mobile_screen(move || s.right_panel.set(RP::None));
    with_icon_btn_feedback_store(
        ui_pressable("right-panel-close", cb)
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD)),
        s,
    )
    .center()
    .child(ico(Ic::ArrowLeft, 20.0, P::ink2()))
}
fn inspector_hdr(s: S, left: View, right: View) -> View {
    if s.viewport_flags_memo.get_untracked().is_compact_shell {
        let l = grow_row(2.0)
            .overflow_hidden()
            .c2(mobile_inspector_back_btn(s), left);
        return ui_row(4.0)
            .test_id("right-inspector-header")
            .flex_shrink_0()
            .w_full()
            .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + s.viewport_chrome_memo.get().safe_top))
            .pt(move || px(s.viewport_chrome_memo.get().safe_top))
            .pl(move || px(4.0 + s.viewport_chrome_memo.get().safe_left))
            .pr(move || px(6.0 + s.viewport_chrome_memo.get().safe_right))
            .bg(P::surface())
            .overflow_hidden()
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .c2(l, right);
    }
    let u0 = ui_row(8.0)
        .test_id("right-inspector-header")
        .flex_shrink_0()
        .w_full()
        .h(px(52.0))
        .px(px(14.0));
    let u0 = u0.overflow_hidden().border_b_1().border_color(P::line());
    u0.justify_between().c2(left, right)
}
fn inspector_ft(s: S, body: View) -> View {
    let compact = s.viewport_flags_memo.get_untracked().is_compact_shell;
    let u0 = view()
        .test_id("right-inspector-footer")
        .flex_shrink_0()
        .w_full()
        .pt(px(12.0))
        .pl(move || {
            let sl = if compact {
                s.viewport_chrome_memo.get().safe_left
            } else {
                0.0
            };
            px(12.0 + sl)
        })
        .pr(move || {
            let sr = if compact {
                s.viewport_chrome_memo.get().safe_right
            } else {
                0.0
            };
            px(12.0 + sr)
        });
    let u0 = u0.pb(move || {
        if compact {
            let kb = keyboard_height().0.max(0.0);
            let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(if kb > 0.0 { kb + 8.0 } else { 12.0 + sb })
        } else {
            px(12.0)
        }
    });
    u0.border_t_1().border_color(P::line()).child(body)
}
const BLD: FontWeight = FontWeight::BOLD;
const SB: FontWeight = FontWeight::SEMIBOLD;
const MED: FontWeight = FontWeight::MEDIUM;
const NRM: FontWeight = FontWeight::NORMAL;
fn is_touch_or_compact(s: S) -> bool {
    s.viewport_flags_memo.get().is_touch_or_compact
}
fn tc_px(s: S, desk: f32, touch: f32) -> impl Fn() -> Points + Copy + 'static {
    move || px([desk, touch][is_touch_or_compact(s) as usize])
}
fn txt(c: impl Rx<SS>, sz: f32, col: Col) -> Text {
    text(c)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(col)
}
fn boxed(rad: f32, bg: Col, bc: Col) -> View {
    view().rounded(px(rad)).bg(bg).bdr(bc)
}
fn subtle_box(pad: f32, rad: f32) -> View {
    boxed(rad, P::subtle(), P::line()).p(px(pad))
}
fn icon_tile(sz: f32, rad: f32, ic: Ic, isz: f32, fg: Col, surf: bool) -> View {
    let u0 = boxed(rad, [P::subtle(), P::surface()][surf as usize], P::line()).flex_shrink_0();
    u0.wh(sz, sz).center().child(ico(ic, isz, fg))
}
fn ic_btn(
    tid: &str,
    sz: impl Rx<Len> + Copy,
    rad: f32,
    ic: Ic,
    isz: f32,
    fg: Col,
    cb: impl Act,
) -> View {
    let u0 = ui_pressable(tid, cb).flex_shrink_0().w(sz).h(sz);
    let u0 = u0
        .rounded(px(rad))
        .hov_sub()
        .active(|st| st.opacity(1.0).bg(icon_btn_press_wash()));
    u0.center().child(ico(ic, isz, fg))
}
fn mock_ch(id: Uuid, name: String, topic: String, kind: &str, can_manage: bool) -> Ch {
    ChannelItem {
        can_manage,
        ..ChannelItem::new_basic(id, name, topic, kind)
    }
}
fn accent_pill(b: View, act: impl Pred + Copy) -> View {
    let b = b
        .bg(move || [P::surface(), P::accent_soft()][act() as usize])
        .border_1()
        .border_color(move || [P::line(), P::accent_border()][act() as usize]);
    b.hover(move |st| {
        let st = st.bg(move || [P::subtle(), P::accent_soft()][act() as usize]);
        st.border_color(move || [P::line_strong(), P::accent_border()][act() as usize])
    })
}
#[derive(Clone, Copy)]
struct Cx {
    s: S,
    p: VP,
}
impl Cx {
    fn inp(self, id: &str, sig: impl TextSignal, hk: K) -> Input {
        oarchat_input(id, sig, self.s.t(hk), self.p, false)
    }
    fn btn(self, id: &str, lk: K, v: V, cb: impl Act) -> View {
        oarchat_button(id, self.s.t(lk), v, self.p, cb)
    }
    fn btn_s(self, id: &str, l: impl Rx<SS>, v: V, cb: impl Act) -> View {
        oarchat_button(id, l, v, self.p, cb)
    }
    fn cbtn(self, id: &str, lk: K, v: V) -> View {
        let s = self.s;
        self.btn(id, lk, v, move || s.close_overlay())
    }
    fn dlg(self, id: &str, tk: K, sk: K, b: impl El, f: impl El) -> View {
        let s = self.s;
        let (q1, q0) = (s.t(tk), (!sk.is_empty()).then(|| s.t(sk)));
        oarchat_dialog_dismissible(id, q1, q0, self.p, || true, move || s.close_overlay(), b, f)
    }
    #[allow(clippy::too_many_arguments)]
    fn dlg_guarded(
        self,
        id: &str,
        tk: K,
        sk: K,
        can_close: impl Fn() -> bool + 'static,
        on_close: impl Act,
        b: impl El,
        f: impl El,
    ) -> View {
        let (q1, q0) = (self.s.t(tk), (!sk.is_empty()).then(|| self.s.t(sk)));
        oarchat_dialog_dismissible(id, q1, q0, self.p, can_close, on_close, b, f)
    }
    fn dlg_locked(self, id: &str, tk: K, sk: K, b: impl El, f: impl El) -> View {
        let (q1, q0) = (self.s.t(tk), (!sk.is_empty()).then(|| self.s.t(sk)));
        oarchat_dialog(id, q1, q0, self.p, b, f)
    }
    fn pair(self, id1: &str, k1: K, id2: &str, k2: K, cb: impl Act) -> View {
        let u1 = self.btn(id2, k2, V::Primary, cb);
        let u0 = ui_row(8.0)
            .flex_wrap()
            .justify_end()
            .child(self.cbtn(id1, k1, V::Secondary));
        u0.child(u1)
    }
    fn pair_cb(self, a: (&str, K, V), c1: impl Act, b: (&str, K, V), c2: impl Act) -> View {
        let u2 = ui_row(8.0)
            .flex_wrap()
            .justify_end()
            .child(self.btn(a.0, a.1, a.2, c1));
        u2.child(self.btn(b.0, b.1, b.2, c2))
    }
    fn cfm(self, id: &str, ttl: impl StrR, msg: impl StrR, ok: K, cb: impl Act) -> View {
        let s = self.s;
        let on_ok = move || {
            s.overlay.set(None);
            cb();
        };
        let (q2, q3, q4) = (move || s.overlay.set(None), s.t("cancel"), ttl.as_ref());
        let (q6, q5) = (self.p, msg.as_ref());
        oarchat_confirm_dialog(id, q4, q5, q3, s.t(ok), true, q6, q2, on_ok)
    }
    fn cfm_k(self, [id, tk, mk, ok]: [K; 4], cb: impl Act) -> View {
        self.cfm(id, self.s.t(tk), self.s.t(mk), ok, cb)
    }
    fn cfm_nm(self, [id, tk, mk, ok]: [K; 4], nm: &str, cb: impl Act) -> View {
        let (q8, q7) = (self.s.t(tk), self.s.tr_args(mk, &[("name", nm)]));
        self.cfm(id, q8, q7, ok, cb)
    }
    fn cfm_back(self, [id, tk, ok]: [K; 3], msg: impl StrR, back: AO, cb: impl Act) -> View {
        let (b2, s) = (back.clone(), self.s);
        let on_c = move || s.overlay.set(Some(back.clone()));
        let on_ok = move || {
            s.overlay.set(Some(b2.clone()));
            cb();
        };
        let (qa, q9) = (msg.as_ref(), s.t("cancel"));
        oarchat_confirm_dialog(id, s.t(tk), qa, q9, s.t(ok), true, self.p, on_c, on_ok)
    }
    fn inp_dlg(self, k: [K; 8], sig: impl TextSignal, cb: impl Act) -> View {
        let (qc, qd, qe, qf) = (k[0], k[1], k[2], self.inp(k[3], sig, k[4]));
        let qb = self.pair(k[5], "cancel", k[6], k[7], cb);
        self.dlg(qc, qd, qe, qf, qb)
    }
}
fn copy_toast(s: S, payload: String, ok_msg: String) {
    s.copy_text_with_toast(payload, ok_msg);
}
fn copy_checked(s: S, payload: String, ok_msg: String) {
    s.copy_text_with_toast(payload, ok_msg);
}
fn right_panel_close_btn(s: S) -> View {
    let (q0, q1) = (move || s.right_panel.set(RP::None), tc_px(s, 26.0, 44.0));
    let q2 = "right-panel-close";
    ic_btn(q2, q1, R::SM, Ic::Close, 13.0, P::ink2(), q0)
}
fn adaptive_list_or_col<Item: Clone + 'static>(
    items: Arc<Vec<Item>>,
    (thresh, est_h, list_h, gap): (usize, f32, f32, f32),
    key_fn: impl Fn(&Item) -> String + 'static,
    render_fn: impl Fn(&Item) -> View + Clone + 'static,
) -> View {
    if items.len() <= thresh {
        return items
            .iter()
            .fold(ui_col(gap), |col, it| col.child(render_fn(it)));
    }
    let (cnt, k_it, r_it) = (items.len(), items.clone(), items);
    let lst = list(cnt, move |pos: Position| {
        let (rows, rf) = (r_it.clone(), render_fn.clone());
        dynamic(move || {
            rows.get(pos.index())
                .map_or_else(view, |it| view().w_full().pb(px(gap)).child(rf(it)))
        })
    });
    let lst = lst
        .estimated_item_size(px(est_h))
        .bounces(false)
        .oarchat_vertical_scroll(false);
    let lst = lst.key_at(move |i: usize| k_it.get(i).map(&key_fn).unwrap_or_else(|| i.to_string()));
    view().w_full().child(lst.w_full().h(px(list_h)))
}
fn fld_lbl(s: S, lk: K, opt_k: Option<K>, opt_inline: bool, counter: Option<AE>) -> View {
    let mut left = grow_row(6.0).child(ui_txt(s.t(lk), T::CAPTION, SB, P::ink2()).truncate());
    if opt_inline && let Some(k) = opt_k {
        left = left.child(txt(s.t(k), T::MICRO, P::ink4()));
    }
    let mut row = ui_row(8.0).w_full().justify_between().child(left);
    if !opt_inline && let Some(k) = opt_k {
        row = row.child(txt(s.t(k), T::MICRO, P::ink4()));
    }
    if let Some(c) = counter {
        row = row.child(s0(c));
    }
    row
}
#[allow(clippy::too_many_arguments)]
fn vis_choice_card(
    s: S,
    tid: K,
    ic: Ic,
    tk: K,
    dk: K,
    touch: bool,
    locked: bool,
    act: impl Pred + Copy,
    on_pick: impl Act,
) -> View {
    let dot = view().wh(6.0, 6.0).rounded(px(R::FULL));
    let dot = dot.bg(move || [P::transparent(), P::accent()][act() as usize]);
    let rad = view().flex_shrink_0().wh(14.0, 14.0).rounded(px(R::FULL));
    let rad = rad.border_1().center();
    let rad = rad.border_color(move || [P::line_strong(), P::accent()][act() as usize]);
    let rad = rad.child(dot);
    let u0 = ui_txt(s.t(tk), T::SUBHEAD, SB, P::ink()).truncate();
    let ttl = grow_row(6.0).c2(s0(ico(ic, 14.0, P::ink2())), u0);
    let top = ui_row(6.0).w_full().justify_between().c2(ttl, rad);
    let u1 = txt(s.t(dk), T::MICRO, P::ink3());
    let c = ui_col(4.0).test_id(tid).role(BTN).transition().w_full();
    let c = c.min_h(px([58.0, 64.0][touch as usize])).p(px(11.0));
    let c = c.rounded(px(R::MD)).border_1();
    let c = c.bg(move || [P::surface(), P::accent_soft()][act() as usize]);
    let c = c.border_color(move || [P::line(), P::accent_border()][act() as usize]);
    let c = c.c2(top, u1);
    if locked {
        return c.opacity(0.72);
    }
    let u2 = c.cursor_pointer().active(|st| st.opacity(0.86));
    let u2 = u2.on_press(move |_: &()| on_pick());
    u2.hover(move |st| {
        let st = st.bg(move || [P::subtle(), P::accent_soft()][act() as usize]);
        st.border_color(move || [P::line_strong(), P::accent_border()][act() as usize])
    })
}
fn vis_choice_group(stacked: bool, pub_c: View, prv_c: View) -> View {
    if stacked {
        ui_col(8.0).w_full().c2(pub_c, prv_c)
    } else {
        let u0 = ui_row(10.0).w_full().child(flex1().child(pub_c));
        u0.child(flex1().child(prv_c))
    }
}
#[allow(clippy::too_many_arguments)]
fn channel_category_picker(
    s: S,
    p: VP,
    touch: bool,
    pfx: K,
    opt_inline: bool,
    open_sig: Sig<bool>,
    name_sig: Sig<String>,
    res_sel: impl Fn(&[(ChannelCategoryItem, Vec<Ch>)]) -> UId + 'static,
    on_pick: impl Fn(Uuid) + Clone + 'static,
    on_new: impl Fn(String) -> bool + Clone + 'static,
) -> View {
    let q0 = Some("channelSettingsCategoryPersonalHint");
    let chip_h = [30.0, 44.0][touch as usize];
    let hdr = fld_lbl(s, "channelSettingsCategoryLabel", q0, opt_inline, None);
    let chips_el = dynamic(move || {
        let secs = s.resolved_regular_channel_sections();
        let sel = res_sel(&secs);
        let mut chips = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        for (cat, _) in secs {
            let (cb, cid, act) = (on_pick.clone(), cat.id, sel == Some(cat.id));
            let (lbl, a) = (cat.display_name(s), act as usize);
            let ch = ui_pressable(&format!("{pfx}-cat-chip-{cid}"), move || cb(cid))
                .key(format!("{pfx}-cat-chip-{cid}"));
            let ch = ch.min_h(px(chip_h)).px(px(10.0)).rounded(px(R::FULL));
            let ch = ch.bg([P::surface(), P::accent_soft()][a]);
            let ch = ch.bdr([P::line(), P::accent_border()][a]);
            let ch = ch.hover(move |st| {
                if act {
                    st.bg(P::accent_soft())
                } else {
                    st.bg(P::subtle()).border_color(P::line_strong())
                }
            });
            let ch = ch.row_c().gap(px(5.0));
            let t = ui_txt(lbl, T::CAPTION, [MED, SB][a], [P::ink2(), P::accent()][a]);
            let t = t.max_w(px(160.0)).truncate();
            let u2 = ico(Ic::Folder, 12.5, [P::ink3(), P::accent()][a]);
            let u1 = ch.c2(u2, t);
            chips = chips.child(u1);
        }
        let open = open_sig.get();
        let nb = ui_pressable(&format!("{pfx}-inline-new-cat"), move || {
            let nx = !open_sig.get();
            open_sig.set(nx);
            if !nx {
                name_sig.set(String::new());
            }
        })
        .key(format!("{pfx}-inline-new-cat"));
        let z1 = ico(Ic::Plus, 12.5, P::ink2());
        let nb = nb.min_h(px(chip_h)).px(px(10.0)).rounded(px(R::FULL));
        let nb = nb.bg([P::surface(), P::subtle()][open as usize]);
        let nb = nb.bdr(P::line_strong()).hov_sub().row_c().gap(px(4.0));
        let z2 = ui_txt(s.t("newCategory"), T::CAPTION, MED, P::ink2());
        let z0 = nb.c2(z1, z2);
        chips.child(z0)
    });
    let q5 = move || open_sig.get();
    let q4 = move || {
        let (in_id, on_sub) = (format!("{pfx}-inline-cat-input"), on_new.clone());
        let sub_id = format!("{pfx}-inline-cat-submit");
        let inp = oarchat_input(&in_id, name_sig, s.t("channelCategoryCreateHint"), p, false);
        let btn = oarchat_button(&sub_id, s.t("create"), V::Secondary, p, move || {
            if on_sub(name_sig.get()) {
                name_sig.set(String::new());
                open_sig.set(false);
            }
        });
        let u3 = subtle_box(10.0, R::MD);
        let u3 = u3.test_id(&format!("{pfx}-inline-cat-panel")).w_full();
        let u3 = u3.row_c().gap(px(8.0)).child(flex1().child(inp));
        u3.child(s0(btn))
    };
    let panel_el = when(q5, q4);
    let u4 = ui_col(6.0).test_id(&format!("{pfx}-category-picker"));
    u4.w_full().c3(hdr, chips_el, panel_el)
}
fn ws_file_card(s: S, f: WFile, touch: bool, compact_panel: bool) -> View {
    let (dl_sz, fid, sz_b, name) = (
        [30.0, 44.0][touch as usize],
        f.id,
        f.size_bytes,
        f.name.clone(),
    );
    let badge = att::file_badge_style(&name, &f.mime);
    let sz_fmt = att::format_file_size(sz_b);
    let (meta_s, meta_sz) = if compact_panel {
        (format!("{} \u{00B7} {sz_fmt}", badge.short_label), 11.0)
    } else {
        let ch_lbl = crate::files_view::format_file_channel_label(s, &f);
        let q0 = if ch_lbl.is_empty() {
            format!(
                "{} \u{00B7} {} \u{00B7} {sz_fmt}",
                f.uploader, badge.short_label
            )
        } else {
            format!(
                "{} \u{00B7} {ch_lbl} \u{00B7} {} \u{00B7} {sz_fmt}",
                f.uploader, badge.short_label
            )
        };
        (q0, T::CAPTION)
    };
    let f_op = f;
    let z0 = crate::files_view::render_file_thumbnail_square(s, &f_op, &badge, 36.0);
    let open_cb = move || crate::files_view::open_file_preview(s, &f_op);
    let q1 = [T::BODY_DESKTOP, T::SUBHEAD][compact_panel as usize];
    let fn_el = att::extension_preserving_filename(&name, q1);
    let u0 = txt(meta_s, meta_sz, P::ink3()).truncate().tabular_nums();
    let info = grow_col(2.0).c2(fn_el, u0);
    let ob = ui_pressable("", open_cb).flex_1().min_w(px(0.0)).row_c();
    let ob = ob.gap(px([10.0, 9.0][compact_panel as usize])).child(z0);
    let ob = ob.child(info);
    let dl_id = format!(
        "{}-file-download-{fid}",
        ["rail", "panel"][compact_panel as usize]
    );
    let db = view().test_id(&dl_id).role(BTN).cursor_pointer();
    let db = db.flex_shrink_0().wh(dl_sz, dl_sz).rounded(px(R::SM));
    let db = db.hover(|st| st.bg(P::paper2()));
    let db = db.active(|st| st.opacity(0.75)).center();
    let db = db.on_press(move |_: &()| {
        s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
        ext::open_file_download(s, fid);
    });
    let c = boxed(R::MD, P::surface(), P::line()).w_full();
    let q2 = [15.0, 14.5][compact_panel as usize];
    let z1 = ico(Ic::Download, q2, P::ink3());
    let (db, cp) = (db.child(z1), compact_panel as usize);
    let pr = [[10.0, 4.0][touch as usize], [6.0, 4.0][touch as usize]][cp];
    let c = c.pl(px([12.0, 10.0][cp])).pr(px(pr));
    let c = c.py(px([10.0, 8.0][cp])).row_btw().gap(px(8.0));
    let c = c.hover(|st| st.bg(P::subtle()).border_color(P::line_strong()));
    let mut c = c.c2(ob, db);
    if compact_panel {
        c = c.overflow_hidden();
    }
    c
}
fn memo_vlist<T: Clone + PartialEq + 'static>(
    m: Memo<Arc<Vec<T>>>,
    id_fn: fn(&T) -> Uuid,
    row_fn: impl Fn(T) -> View + Copy + 'static,
    wrap_fn: impl Fn(Position, AnyElement) -> View + 'static,
) -> List {
    list(
        move || m.with(|v| v.len()),
        move |pos| {
            let rm = computed(move || m.with(|v| v.get(pos.index()).cloned()));
            let q1 = dynamic(move || rm.get().map_or_else(view, row_fn));
            wrap_fn(pos, q1)
        },
    )
    .key_at(move |i| m.with(|v| v.get(i).map_or_else(Uuid::nil, id_fn)))
    .bounces(false)
    .oarchat_vertical_scroll(false)
}
/// Full-island view rendered when the user selects Mentions / Threads / Files /
/// Saved / Later from the 56pt Left Rail or Sidebar triage rows.
pub fn rail_workspace_view(s: ClientStore) -> View {
    let rv_kind = computed(move || match s.rail_view.get() {
        RV::Mentions => 1u8,
        RV::Later => 2u8,
        RV::Threads => 3u8,
        RV::Files => 4u8,
        RV::Saved => 5u8,
        RV::Notebook => 6u8,
        RV::Support => 7u8,
        RV::Analytics => 8u8,
        RV::Apps => 9u8,
        RV::Home => 0u8,
    });
    view()
        .flex_1()
        .size_full()
        .flex_col()
        .child(dynamic(move || match rv_kind.get() {
            1 => crate::mentions_view::desktop_mentions_view(s).key("rail-view-mentions"),
            2 => crate::later_view::later_pane_view(s).key("rail-view-later"),
            3 => crate::threads_view::desktop_threads_view(s).key("rail-view-threads"),
            4 => crate::files_view::files_pane_view(s).key("rail-view-files"),
            5 => crate::saved_view::saved_pane_view(s).key("rail-view-saved"),
            6 => crate::notebook_view::notebook_pane_view(s).key("rail-view-notebook"),
            7 => crate::support_view::support_pane_view(s).key("rail-view-support"),
            8 => crate::analytics_view::analytics_pane_view(s).key("rail-view-analytics"),
            9 => crate::apps_view::apps_pane_view(s).key("rail-view-apps"),
            _ => view().key("rail-view-none"),
        }))
}
fn empty_rail_state(ic: Ic, ttl: K, sub: K) -> View {
    let z1 = ui_txt(ttl, T::SUBHEAD, MED, P::ink2());
    let v = ui_col(8.0).w_full().py(px(140.0)).items_center();
    let u0 = v.c2(ico(ic, 32.0, P::ink4()), z1);
    u0.child(txt(sub, T::CAPTION, P::ink3()))
}
/// Docked 320pt Right Inspector Island (`panel_thread.png`, `panel_members.png`,
/// Pinned, Files, Channel Settings).
pub fn right_inspector_panel(s: ClientStore) -> View {
    let prev_rp: Stored<RP> = stored(s.right_panel.get_untracked());
    let inner = dynamic(move || {
        let cur = s.right_panel.get();
        let switched = prev_rp.with(|p| {
            let changed = *p != cur && *p != RP::None && cur != RP::None;
            *p = cur;
            changed
        });
        let panel = match cur {
            RP::None => view().key("rp-none"),
            RP::Thread => thread_panel(s).key("rp-thread"),
            RP::Members => members_panel(s).key("rp-members"),
            RP::Files => files_panel(s).key("rp-files"),
            RP::Pinned => crate::pinned_view::pinned_pane_view(s).key("rp-pinned"),
            RP::ChannelSettings => channel_settings_panel(s).key("rp-ch-settings"),
            RP::ChannelNotebook => {
                crate::notebook_view::channel_notebook_panel(s).key("rp-ch-notebook")
            }
        };
        if switched {
            enter_surface_fade(panel, s.viewport.get_untracked().reduce_motion)
        } else {
            panel
        }
    });
    let z1 = view().flex_1().w_full().min_h(px(0.0)).child(inner);
    view().size_full().flex_col().child(z1)
}
#[derive(Clone, PartialEq, Eq)]
enum ThreadFeedRow {
    Root(ChatMessageItem),
    Divider(usize),
    LoadingSkeleton,
    Reply(ChatMessageItem),
}
fn thread_header_meta_label(s: S) -> String {
    let (q1, rid) = ("nshThreadHeaderMeta", s.active_thread_root_id.get());
    let (r_ch, cnt) = s.messages.with(|ms| {
        let rc = rid.and_then(|id| ms.iter().find(|m| m.id == id).map(|m| m.channel_id));
        let q0 = rid.map_or(0, |id| {
            ms.iter().filter(|m| m.parent_id == Some(id)).count()
        });
        (rc, q0)
    });
    let cid = r_ch.or_else(|| {
        rid.and_then(|id| {
            s.threads_list
                .with(|tl| tl.iter().find(|m| m.id == id).map(|m| m.channel_id))
        })
    });
    let ch_nm = cid
        .and_then(|id| {
            s.channels
                .with(|chs| chs.iter().find(|c| c.id == id).map(|c| c.name.clone()))
        })
        .or_else(|| {
            s.active_channel_meta_memo
                .get()
                .filter(|m| !m.id.is_nil())
                .map(|m| m.name)
        })
        .unwrap_or_else(|| s.tr("authAmbientChannelName"));
    s.tr_args(q1, &[("channel", &ch_nm), ("count", &cnt.to_string())])
}
#[derive(Clone, PartialEq)]
struct ThreadCardSnap {
    stable_key: Uuid,
    channel_id: Uuid,
    sender_id: Option<Uuid>,
    sender_name: String,
    sender_avatar_url: Option<String>,
    sender_title: Option<String>,
    is_webhook: bool,
    reply_to: Option<crate::state::MessageQuoteItem>,
    body: String,
    edited: bool,
    edited_at: Option<chrono::DateTime<chrono::Utc>>,
    editing_now: bool,
    pending_outbox: bool,
    attachments: Vec<AttachmentItem>,
    created_at_minute: i64,
    time_str: String,
    locale: oarchat_i18n::Locale,
}
#[derive(Clone)]
struct ThreadCardSnapRef(Arc<ThreadCardSnap>);
impl PartialEq for ThreadCardSnapRef {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}
#[derive(Clone, PartialEq)]
enum ThreadRowSnap {
    Root(ThreadCardSnapRef),
    Divider(usize),
    LoadingSkeleton,
    Reply(ThreadCardSnapRef),
}
impl ThreadCardSnap {
    #[inline]
    fn matches_msg(&self, m: &Msg, editing_now: bool, locale: oarchat_i18n::Locale) -> bool {
        self.stable_key == m.stable_key()
            && self.channel_id == m.channel_id
            && self.sender_id == m.sender_id
            && self.is_webhook == m.is_webhook
            && self.created_at_minute == m.created_at.timestamp().div_euclid(60)
            && self.sender_name == m.sender_name
            && self.sender_avatar_url == m.sender_avatar_url
            && self.sender_title == m.sender_title
            && self.body == m.body
            && self.edited == m.edited
            && self.edited_at == m.edited_at
            && self.editing_now == editing_now
            && self.pending_outbox == m.pending_outbox
            && self.reply_to == m.reply_to
            && self.attachments == m.attachments
            && self.locale == locale
    }
    fn from_msg(m: &Msg, editing_now: bool, locale: oarchat_i18n::Locale) -> ThreadCardSnapRef {
        ThreadCardSnapRef(Arc::new(Self {
            stable_key: m.stable_key(),
            channel_id: m.channel_id,
            sender_id: m.sender_id,
            sender_name: m.sender_name.clone(),
            sender_avatar_url: m.sender_avatar_url.clone(),
            sender_title: m.sender_title.clone(),
            is_webhook: m.is_webhook,
            reply_to: m.reply_to.clone(),
            body: m.body.clone(),
            edited: m.edited,
            edited_at: m.edited_at,
            editing_now,
            pending_outbox: m.pending_outbox,
            attachments: m.attachments.clone(),
            created_at_minute: m.created_at.timestamp().div_euclid(60),
            time_str: oarchat_i18n::formatters::format_chat_time(m.created_at),
            locale,
        }))
    }
}
fn render_thread_msg_card(
    s: S,
    m: ThreadCardSnapRef,
    cmid: Memo<Option<Uuid>>,
    is_root: bool,
    hover_gate: ms::StreamHoverGate,
) -> View {
    let m = m.0.as_ref();
    let vp = s.viewport.get_untracked();
    let q0 = [T::BODY_DESKTOP, T::BODY_MOBILE][vp.is_touch as usize];
    let b_sz = T::scaled(q0, vp.text_scale);
    let b_lh = T::scaled_line_height([21.0, 23.0][vp.is_touch as usize], vp.text_scale);
    let touch = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
    let stable_key = m.stable_key;
    let initial_mid = cmid.get_untracked().unwrap_or(stable_key);
    let (sid, sname, webhook) = (m.sender_id, m.sender_name.clone(), m.is_webhook);
    let (sn_av, sn_hdr) = (sname.clone(), sname.clone());
    let av_sz = [28.0, 30.0][is_root as usize];
    let av_el: AnyElement = if webhook {
        let icon_emoji = s.message_icon_emojis.with_untracked(|map| {
            map.get(&initial_mid)
                .or_else(|| map.get(&stable_key))
                .cloned()
        });
        let bot_av_fid = crate::state::parse_avatar_file_id(m.sender_avatar_url.as_deref());
        crate::developer_view::render_bot_avatar_tile(
            s,
            bot_av_fid,
            icon_emoji,
            av_sz,
            R::SM,
            true,
            false,
            true,
        )
        .into_element()
    } else {
        let fallback_av = m.sender_avatar_url.clone();
        let av_st = computed(move || {
            let uid = s
                .member_index_memo
                .with(|idx| idx.resolve(sid, &sn_av).map(|mm| mm.id));
            let raw = s.resolve_user_avatar_ref(sid, &sn_av, fallback_av.as_deref());
            (uid, raw)
        });
        let cn1 = sname.clone();
        dynamic(move || {
            let (m_uid, raw_av) = av_st.get();
            let inner = reactive_avatar(s, &cn1, raw_av.as_deref(), av_sz, false, m_uid);
            if m_uid.is_some() {
                let cn = cn1.clone();
                view()
                    .flex_shrink_0()
                    .role(BTN)
                    .cursor_pointer()
                    .hover(|st| st.opacity(0.84))
                    .on_press(move |_: &()| s.open_member_profile(sid, &cn))
                    .child(inner)
            } else {
                s0(inner)
            }
        })
        .into_element()
    };
    let time_s = m.time_str.clone();
    let fallback_title = m.sender_title.clone();
    let hdr_st = computed(move || {
        if webhook {
            return (None, None, None);
        }
        let (unset, is_me) = (
            s.t("settingsAccountTitleUnset"),
            sid.is_some() && sid == s.current_user_id.get(),
        );
        let mm = s.member_index_memo.with(|idx| {
            idx.resolve(sid, &sn_hdr).map(|mm| {
                let t = mm.title.trim();
                (
                    mm.id,
                    (!t.is_empty() && t != unset).then(|| t.to_string()),
                    mm.active_status(),
                )
            })
        });
        let m_uid = mm.as_ref().map(|(id, _, _)| *id);
        let r_ttl = mm
            .as_ref()
            .and_then(|(_, t, _)| t.clone())
            .or_else(|| {
                is_me
                    .then(|| {
                        s.current_user_title.with(|mt| {
                            let t = mt.trim();
                            (!t.is_empty() && t != unset).then(|| t.to_string())
                        })
                    })
                    .flatten()
            })
            .or_else(|| {
                fallback_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|t| !t.is_empty() && *t != unset)
                    .map(str::to_string)
            });
        let r_st = mm.and_then(|(_, _, st)| st).or_else(|| {
            is_me
                .then(|| s.active_user_status().map(|(e, t, _)| (e, t)))
                .flatten()
        });
        (m_uid, r_ttl, r_st)
    });
    let is_pending = m.pending_outbox;
    let cn2 = sname;
    let hrow = dynamic(move || {
        let (m_uid, r_ttl, r_st) = hdr_st.get();
        let cur_mid = cmid.get().unwrap_or(stable_key);
        let editing_now = s.thread_editing_message_id.get() == Some(cur_mid)
            || (s.inline_edit_in_thread.get()
                && s.inline_editing_message_id.get() == Some(cur_mid));
        let mut nm_b = ui_txt(cn2.clone(), T::SUBHEAD, SB, P::ink());
        if !webhook && m_uid.is_some() {
            let cn = cn2.clone();
            nm_b = nm_b.role(BTN).cursor_pointer().hover(|st| st.opacity(0.75));
            nm_b = nm_b.on_press(move |_: &()| s.open_member_profile(sid, &cn));
        }
        let (buid, mut row) = (m_uid.or(sid), ui_row(5.0).w_full().flex_wrap().child(nm_b));
        if webhook {
            let bt = boxed(4.0, P::accent_soft(), P::accent_border()).pad_xy(4.5, 1.0);
            let u3 = bt.child(
                ui_txt(s.t("nshBotBadge"), 10.5, BLD, P::accent())
                    .font_family(F::MONO)
                    .line_height(px(14.0))
                    .letter_spacing(px(0.4)),
            );
            row = row.child(u3);
        }
        let is_internal_only = s
            .internal_only_msg_ids
            .with(|set| set.contains(&cur_mid) || set.contains(&stable_key));
        if is_internal_only {
            let pill = view()
                .test_id("thread-internal-only-badge")
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .px(px(5.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .child(ico(Ic::Lock, 10.0, P::amber_text()))
                .child(
                    ui_txt(s.t("internalNoteBadge"), 10.5, SB, P::amber_text())
                        .line_height(px(14.0)),
                );
            row = row.child(pill);
        }
        let mut row = append_sender_badges(row, buid, &r_ttl, &r_st)
            .child(txt(time_s.clone(), T::MICRO, P::ink3()).tabular_nums());
        if editing_now {
            row = row.child(ms::render_editing_status_badge(s));
        }
        row
    });
    let mdk = ClientStore::markdown_content_key(&m.body);
    let cached_entry_init = s.parsed_markdown_cache.get_untracked(&mdk);
    let cached_urls = cached_entry_init
        .as_ref()
        .map(|e| (*e.preview_urls).clone());
    let has_no_atts = m.attachments.is_empty();
    let has_body = !m.body.trim().is_empty();
    let can_toggle_tasks = match (s.current_user_id.get_untracked(), sid) {
        (Some(me), Some(u)) => me == u,
        (None, None) => m.sender_name == s.current_user_name.get_untracked(),
        _ => false,
    };
    let allow_inline_select = !touch;
    let show_edited = m.edited && !m.editing_now;
    let edited_at = m.edited_at;
    let vp_text_scale = vp.text_scale;
    let inline_edited_fn: Option<Rc<dyn Fn() -> View>> = show_edited.then(|| {
        Rc::new(move || {
            ms::render_edited_indicator(s, initial_mid, edited_at, vp_text_scale, touch, true)
        }) as Rc<dyn Fn() -> View>
    });
    let under_edited = if !show_edited {
        ms::UnderEditedMode::None
    } else if !has_body {
        ms::UnderEditedMode::Always
    } else if let Some(ref entry) = cached_entry_init {
        if ms::entry_supports_inline_edited(entry, &m.body, has_no_atts) {
            ms::UnderEditedMode::None
        } else {
            ms::UnderEditedMode::Always
        }
    } else {
        let body_ue = m.body.clone();
        let ue_memo = computed(move || {
            s.parsed_markdown_cache
                .watch(mdk)
                .is_some_and(|e| !ms::entry_supports_inline_edited(&e, &body_ue, has_no_atts))
        });
        ms::UnderEditedMode::Reactive(ue_memo)
    };
    let mut col = grow_col(3.0).child(hrow);
    if let Some(ref q) = m.reply_to {
        col = col.child(ms::render_quoted_message_preview(s, m.channel_id, q, true));
    }
    let inline_editing_this = computed(move || {
        let cur_mid = cmid.get().unwrap_or(stable_key);
        s.inline_edit_in_thread.get() && s.inline_editing_message_id.get() == Some(cur_mid)
    });
    let m_body_for_render = m.body.clone();
    let cached_urls_for_body = cached_urls.clone();
    col = col
        .child(when(
            move || !inline_editing_this.get(),
            move || {
                let body_inner = if !has_body {
                    None
                } else if let Some(ref urls) = cached_urls_for_body {
                    Some(
                        if has_no_atts
                            && lp::is_standalone_single_url_message(&m_body_for_render, urls)
                        {
                            lp::render_compact_message_link_pill(s, urls[0].clone(), touch)
                        } else {
                            ms::render_parsed_message_body_with_suffix(
                                s,
                                stable_key,
                                m_body_for_render.clone(),
                                b_sz,
                                b_lh,
                                vp_text_scale,
                                can_toggle_tasks,
                                allow_inline_select,
                                Some(hover_gate),
                                has_no_atts,
                                inline_edited_fn.clone(),
                            )
                        },
                    )
                } else {
                    let body_c = m_body_for_render.clone();
                    let body_u = m_body_for_render.clone();
                    let sfx_fn = inline_edited_fn.clone();
                    let standalone_url = computed(move || {
                        if !has_no_atts {
                            return None;
                        }
                        let entry = s.parsed_markdown_cache.watch(mdk)?;
                        lp::is_standalone_single_url_message(&body_u, &entry.preview_urls)
                            .then(|| entry.preview_urls[0].clone())
                    });
                    ms::schedule_markdown_parse(s, vec![(mdk, body_c.clone())]);
                    Some(view().w_full().child(dynamic(move || {
                        if let Some(url) = standalone_url.get() {
                            lp::render_compact_message_link_pill(s, url, touch)
                        } else {
                            ms::render_parsed_message_body_with_suffix(
                                s,
                                stable_key,
                                body_c.clone(),
                                b_sz,
                                b_lh,
                                vp_text_scale,
                                can_toggle_tasks,
                                allow_inline_select,
                                Some(hover_gate),
                                has_no_atts,
                                sfx_fn.clone(),
                            )
                        }
                    })))
                };
                let Some(body_inner) = body_inner else {
                    return view().into_element();
                };
                if allow_inline_select {
                    body_inner.w_full().selectable(true).into_element()
                } else {
                    body_inner.select_none().into_element()
                }
            },
        ))
        .child(when(
            move || inline_editing_this.get(),
            move || {
                let mid = cmid.get_untracked().unwrap_or(stable_key);
                view()
                    .w_full()
                    .pt(px(2.0))
                    .child(ms::render_inline_edit_card(s, mid))
            },
        ));
    col = col.child(crate::stream_cards::render_email_card_el(
        s,
        stable_key,
        m.channel_id,
        touch,
    ));
    col = col.child(ms::render_meeting_card_el(s, stable_key, &m.body, touch));
    col = col.child(crate::stream_cards::render_structured_card_el(
        s, stable_key, touch,
    ));
    col = col.child(crate::notebook_view::render_notebook_card_el(
        s, stable_key, touch,
    ));
    col = col.child(crate::analytics_view::render_analytics_card_el(
        s, stable_key, touch,
    ));
    col = col.child(crate::monitor_view::render_monitor_card_el(
        s, stable_key, touch,
    ));
    col = col.child(crate::pilot_view::render_pilot_card_el(
        s, stable_key, touch,
    ));
    if !m.attachments.is_empty() {
        col = col.child(att::render_message_attachments_in_panel(
            s,
            &m.attachments,
            touch,
            Some(crate::state::PreviewOrigin {
                channel_id: m.channel_id,
                message_id: stable_key,
                parent_id: (!is_root)
                    .then(|| s.active_thread_root_id.get_untracked())
                    .flatten(),
            }),
        ));
    }
    if let Some(urls) = cached_urls {
        if !urls.is_empty() {
            let solo_url = has_no_atts && lp::is_standalone_single_url_message(&m.body, &urls);
            col = col.child(lp::render_message_link_previews_for_urls_ext(
                s, stable_key, urls, touch, solo_url,
            ));
        }
    } else if ms::body_may_contain_url(&m.body) {
        let body_lp = m.body.clone();
        let lp_memo = computed(move || {
            let entry = s.parsed_markdown_cache.watch(mdk)?;
            if entry.preview_urls.is_empty() {
                return None;
            }
            let urls = (*entry.preview_urls).clone();
            let solo_url = has_no_atts && lp::is_standalone_single_url_message(&body_lp, &urls);
            Some((urls, solo_url))
        });
        col = col.child(when(
            move || lp_memo.with(Option::is_some),
            move || {
                dynamic(move || {
                    let Some((urls, solo_url)) = lp_memo.get() else {
                        return view();
                    };
                    lp::render_message_link_previews_for_urls_ext(
                        s, stable_key, urls, touch, solo_url,
                    )
                })
            },
        ));
    }
    match under_edited {
        ms::UnderEditedMode::None => {}
        ms::UnderEditedMode::Always => {
            col = col.child(
                ui_row(6.0)
                    .w_full()
                    .pt(px(2.0))
                    .child(ms::render_edited_indicator(
                        s,
                        initial_mid,
                        edited_at,
                        vp_text_scale,
                        touch,
                        false,
                    )),
            );
        }
        ms::UnderEditedMode::Reactive(ue_memo) => {
            col = col.child(when(
                move || ue_memo.get(),
                move || {
                    ui_row(6.0)
                        .w_full()
                        .pt(px(2.0))
                        .child(ms::render_edited_indicator(
                            s,
                            initial_mid,
                            edited_at,
                            vp_text_scale,
                            touch,
                            false,
                        ))
                },
            ));
        }
    }
    let card_anchor = element_ref();
    let hov = signal(false);
    let ctx_open = computed(move || {
        let cur_mid = cmid.get().unwrap_or(stable_key);
        s.context_menu_in_thread.get() && s.context_menu_message_id.get() == Some(cur_mid)
    });
    let can_mod_card = !is_pending
        && match (s.current_user_id.get_untracked(), sid) {
            (Some(me), Some(u)) => me == u,
            (None, None) => m.sender_name == s.current_user_name.get_untracked(),
            _ => false,
        };
    let card_hover_bar = when(
        move || !touch && !inline_editing_this.get() && (hov.get() || ctx_open.get()),
        move || {
            let mut b = ui_row(2.0)
                .h(px(26.0))
                .px(px(4.0))
                .rounded(px(8.0))
                .bg(P::active_pill())
                .border_1()
                .border_color(P::line_strong())
                .shadow_sm();
            if can_mod_card {
                b = b.child(
                    ui_pressable("thread-hover-edit", move || {
                        let cur_mid = cmid.get_untracked().unwrap_or(stable_key);
                        s.start_edit_message(cur_mid, true);
                    })
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(R::XS))
                    .hover(|st| st.bg(P::subtle()))
                    .center()
                    .tooltip(oarchat_tooltip(move || {
                        SharedString::from(s.tr("nshCtxEdit"))
                    }))
                    .child(ico(Ic::Edit, 12.5, P::ink2())),
                );
            }
            b = b.child(
                ui_pressable("thread-hover-more", move || {
                    let cur_mid = cmid.get_untracked().unwrap_or(stable_key);
                    let next = if s.context_menu_in_thread.get_untracked()
                        && s.context_menu_message_id.get_untracked() == Some(cur_mid)
                    {
                        s.hover_menu_open.set(false);
                        None
                    } else {
                        s.dismiss_anchored_reaction_picker();
                        s.dismiss_link_context_menu();
                        s.image_context_menu_key.set(None);
                        s.context_menu_in_thread.set(true);
                        s.hover_menu_open.set(true);
                        Some(cur_mid)
                    };
                    s.context_menu_message_id.set(next);
                })
                .w(px(22.0))
                .h(px(22.0))
                .rounded(px(R::XS))
                .hover(|st| st.bg(P::subtle()))
                .center()
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(s.tr("mediaMoreActions"))
                }))
                .child(ico(Ic::MoreHoriz, 13.0, P::ink2())),
            );
            b.absolute().top(px(4.0)).right(px(6.0))
        },
    );
    let card_ctx_ov = when(
        move || !touch && ctx_open.get(),
        move || {
            let cur_mid = cmid.get_untracked().unwrap_or(stable_key);
            let Some(msg) = s
                .messages
                .with_untracked(|all| {
                    all.iter()
                        .find(|x| x.id == cur_mid || x.stable_key() == cur_mid)
                        .cloned()
                })
                .or_else(|| {
                    s.threads_list.with_untracked(|tl| {
                        tl.iter()
                            .find(|x| x.id == cur_mid || x.stable_key() == cur_mid)
                            .cloned()
                    })
                })
            else {
                return view().into_element();
            };
            ms::message_context_menu_overlay_ext(s, &card_anchor, msg, true).into_element()
        },
    );
    let card_rx_emoji_open = computed(move || {
        let cur_mid = cmid.get().unwrap_or(stable_key);
        !touch
            && s.emoji_target_message_id.get() == Some(cur_mid)
            && s.reaction_picker_anchor.get()
                == crate::state::ReactionPickerAnchor::ThreadContextMenu
    });
    let card_rx_emoji_ov = when(
        move || card_rx_emoji_open.get(),
        move || {
            overlay()
                .anchor(&card_anchor)
                .placement(Placement::Bottom)
                .align(Align::End)
                .offset(Points(4.0))
                .margin(Points(12.0))
                .on_press_outside(move |_: &Point<Points>| {
                    crate::emoji_picker::dismiss_reaction_picker(s);
                })
                .on_cancel(move |_: &()| {
                    s.mark_escape_consumed();
                    crate::emoji_picker::dismiss_reaction_picker(s);
                })
                .child(crate::emoji_picker::desktop_emoji_popover_surface(s, vp))
        },
    );
    let mut c = view()
        .element_ref(&card_anchor)
        .test_id(&format!("thread-msg-row-{initial_mid}"))
        .relative()
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .rounded(px(R::MD))
        .child(av_el)
        .child(col)
        .child(card_hover_bar)
        .child(card_ctx_ov)
        .child(card_rx_emoji_ov)
        .bg(move || {
            let cur_mid = cmid.get().unwrap_or(stable_key);
            if s.highlighted_message_id.get() == Some(cur_mid) {
                P::amber_soft()
            } else if s.thread_editing_message_id.get() == Some(cur_mid) {
                P::accent_soft()
            } else if is_root
                || inline_editing_this.get()
                || (!touch && (hov.get() || ctx_open.get()))
            {
                P::subtle()
            } else {
                P::transparent()
            }
        });
    if !touch {
        c = c
            .on_mouse_enter(move |_: &MouseEvent| hov.set(true))
            .on_mouse_leave(move |_: &MouseEvent| hov.set(false))
            .on_context_menu(move |_: &ContextMenuEvent| {
                let cur_mid = cmid.get_untracked().unwrap_or(stable_key);
                s.dismiss_anchored_reaction_picker();
                s.dismiss_link_context_menu();
                s.image_context_menu_key.set(None);
                s.context_menu_in_thread.set(true);
                s.hover_menu_open.set(true);
                s.context_menu_message_id.set(Some(cur_mid));
            });
    }
    if touch {
        c = c.on_long_press(move |_: &()| {
            let cur_mid = cmid.get_untracked().unwrap_or(stable_key);
            dismiss_keyboard();
            s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
            s.overlay.set(Some(AO::MessageActionSheet(cur_mid)));
        });
    }
    if is_root {
        c = c.p(px(12.0)).bdr(P::line());
    } else {
        c = c.px(px(6.0)).py(px(5.0));
    }
    #[allow(unused_mut)]
    let mut u4 = view()
        .w_full()
        .px(px(14.0))
        .pt(px([0.0, 14.0][is_root as usize]))
        .pb(px(12.0));
    #[cfg(target_arch = "wasm32")]
    {
        u4 = u4.pointer_events(move || {
            if hover_gate.suppress_pointer_active() {
                PointerEvents::None
            } else {
                PointerEvents::Auto
            }
        });
    }
    u4.child(c)
}
fn apply_thread_format(s: S, mode: oarchat_markdown::MarkdownMode) {
    let cur = s.thread_reply_draft.get_untracked();
    let end = cur.encode_utf16().count();
    let r = oarchat_markdown::apply_markdown(&cur, end, end, mode);
    s.thread_reply_draft.set(r.message);
}

fn apply_thread_block(s: S, kind: cmp_mod::ComposerBlockKind) {
    let cur = s.thread_reply_draft.get_untracked();
    let end = cur.encode_utf16().count();
    let next = cmp_mod::apply_block_format(&cur, (end, end), kind);
    s.thread_reply_draft.set(next);
}

fn thread_fmt_icon(m: oarchat_markdown::MarkdownMode) -> Ic {
    use oarchat_markdown::MarkdownMode as M;
    match m {
        M::Bold => Ic::Bold,
        M::Italic => Ic::Italic,
        M::Strike => Ic::Strikethrough,
        M::Heading => Ic::Heading,
        M::Link => Ic::Link,
        M::Code => Ic::Code,
        M::Quote => Ic::Quote,
        M::Ul => Ic::ListBulleted,
        M::Ol => Ic::ListNumbered,
    }
}

fn thread_reply_composer(s: S) -> View {
    let profile = s.viewport.get_untracked();
    let touch = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
    let (dr, box_ref) = (s.thread_reply_draft, element_ref());
    ms::bind_debounced_draft_prewarm(s, dr);
    let comp = s.thread_composing;
    if comp.get_untracked() {
        comp.set(false);
    }
    let ed_handle = crate::composer_editor::CompactEditorHandle::new();
    let thread_editing_memo = computed(move || s.thread_editing_message_id.get().is_some());
    let is_thread_editing = move || thread_editing_memo.get();
    effect(move || {
        if s.thread_editing_message_id.get().is_some() {
            let src = s.markdown_source_mode.get_untracked();
            let h = ed_handle;
            drop(nsh_core::prelude::spawn(async move {
                nsh_core::prelude::next_frame().await;
                h.focus(src);
            }));
        }
    });
    let has_c_memo = computed(move || {
        let text_ready = dr.with(|d| !d.trim().is_empty()) || comp.get();
        if s.thread_editing_message_id.get().is_some() {
            text_ready
        } else {
            text_ready
                || s.thread_pending_attachments.with(|a| !a.is_empty())
                || crate::media_staging::has_stashed_media_for_scope(s, ComposerScope::Thread)
        }
    });
    let up_memo = computed(move || {
        s.thread_editing_message_id.get().is_none() && s.has_active_uploads(ComposerScope::Thread)
    });
    let has_c = move || has_c_memo.get();
    let is_up = move || up_memo.get();

    let send_btn = att::render_composer_send_button_ext(
        "thread-reply-send",
        s,
        has_c,
        is_up,
        is_thread_editing,
        touch,
        move || {
            let root_id = s.active_thread_root_id.get_untracked();
            ed_handle.commit_ime_and_run(
                s.markdown_source_mode.get_untracked(),
                comp,
                move || s.active_thread_root_id.get_untracked() == root_id,
                move || {
                    let _ = s.send_thread_reply();
                },
            );
        },
    );

    let fld =
        view()
            .flex_1()
            .min_w(px(0.0))
            .child(crate::composer_editor::compact_markdown_editor(
                s,
                "thread-reply-input",
                ed_handle,
                dr,
                comp,
                s.tr("nshThreadReplyPlaceholder"),
                touch,
                [28.0, 34.0][touch as usize],
                140.0,
                Some(ComposerScope::Thread),
                std::rc::Rc::new(move || {
                    comp.set(false);
                    let _ = s.send_thread_reply();
                }),
                Some(std::rc::Rc::new(move || {
                    if s.thread_editing_message_id.get_untracked().is_some() {
                        s.cancel_thread_editing();
                    }
                })),
            ));

    let thread_edit_banner = dynamic(move || {
        let Some(edit_id) = s.thread_editing_message_id.get() else {
            return view();
        };
        let orig_raw = s.thread_editing_original_body.with(|o| {
            if !o.trim().is_empty() {
                o.clone()
            } else {
                s.find_message_body_untracked(edit_id).unwrap_or_default()
            }
        });
        let preview = crate::mentions_view::strip_markdown_fast(&orig_raw);
        let has_preview = !preview.trim().is_empty();
        let csz = [24.0, 44.0][touch as usize];
        let close_b = ui_pressable("thread-edit-cancel", move || s.cancel_thread_editing())
            .flex_shrink_0()
            .w(px(csz))
            .h(px(csz))
            .rounded(px(R::XS))
            .hover(|st| st.bg(P::well()))
            .center()
            .child(ico(Ic::Close, [13.0, 16.0][touch as usize], P::ink3()));
        let title_row = ui_row(5.0)
            .w_full()
            .overflow_hidden()
            .child(
                view()
                    .flex_shrink_0()
                    .child(ico(Ic::Edit, 12.0, P::accent())),
            )
            .child(
                ui_txt(s.t("nshComposerEditing"), 12.0, SB, P::accent())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .line_height(px(16.0)),
            );
        let mut col = view()
            .flex_1()
            .min_w(px(0.0))
            .flex_col()
            .gap(px(1.0))
            .overflow_hidden()
            .child(title_row);
        if has_preview {
            col = col.child(
                text(preview)
                    .truncate()
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(P::ink2()),
            );
        }
        let accent_bar = view()
            .w(px(2.5))
            .h(px(if has_preview { 26.0 } else { 16.0 }))
            .mr(px(8.0))
            .flex_shrink_0()
            .rounded(px(R::FULL))
            .bg(P::accent());
        let banner = ui_row(4.0)
            .test_id("thread-composer-edit-banner")
            .w_full()
            .pl(px(10.0))
            .pr(px([8.0, 4.0][touch as usize]))
            .py(px([7.0, 6.0][touch as usize]))
            .bg(if touch { P::subtle() } else { P::accent_soft() })
            .items_center()
            .child(accent_bar)
            .child(col)
            .child(close_b);
        if touch {
            banner
                .mb(px(6.0))
                .rounded(px(R::MD))
                .bdr(P::accent_border())
        } else {
            banner.border_b_1().border_color(P::line())
        }
    });

    let tray =
        att::render_composer_attachment_tray(s, ComposerScope::Thread, true, touch, !touch, true);

    if touch {
        let fmt_strip = when(
            move || s.thread_formatting_bar_open.get(),
            move || {
                let mut row = ui_row(0.0);
                for mode in oarchat_markdown::ALL_FORMATTING_MODES {
                    if mode == oarchat_markdown::MarkdownMode::Link {
                        continue;
                    }
                    let tile = view()
                        .w(px(38.0))
                        .h(px(36.0))
                        .rounded(px(10.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .center()
                        .child(ico(thread_fmt_icon(mode), 16.0, P::ink2()));
                    let b = ui_pressable(&format!("thread-fmt-{}", mode.id()), move || {
                        apply_thread_format(s, mode);
                    })
                    .flex_shrink_0()
                    .w(px(44.0))
                    .h(px(44.0))
                    .center()
                    .tooltip(oarchat_tooltip(move || {
                        SharedString::from(s.tr(mode.i18n_label_key()))
                    }))
                    .child(tile);
                    row = row.child(b);
                }
                let sc = scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .w_full()
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(row);
                view()
                    .test_id("mobile-thread-format-strip")
                    .w_full()
                    .px(px(7.0))
                    .pb(px(2.0))
                    .border_t_1()
                    .border_color(P::line())
                    .child(sc)
            },
        );

        let mk_mbtn = move |id: &str, ic: Ic, isz: f32, tip: &'static str, cb: Box<dyn Fn()>| {
            let tile = view()
                .w(px(38.0))
                .h(px(36.0))
                .rounded(px(10.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
                .center()
                .child(ico(ic, isz, P::ink2()));
            ui_pressable(id, cb)
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .center()
                .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip))))
                .child(tile)
        };
        let mk_mchip = |id: &str,
                        lbl: &'static str,
                        act: Box<dyn Fn() -> bool>,
                        tip: &'static str,
                        cb: Box<dyn Fn()>| {
            let a1 = std::rc::Rc::new(act);
            let (a2, a3) = (a1.clone(), a1.clone());
            let tile = view()
                .min_w(px(38.0))
                .h(px(36.0))
                .px(px(10.0))
                .rounded(px(10.0))
                .bg(move || [P::surface(), P::accent_soft()][a1() as usize])
                .border_1()
                .border_color(move || [P::line(), P::accent_border()][a2() as usize])
                .center()
                .child(
                    text(lbl)
                        .text_size(px(13.0))
                        .font_weight(SB)
                        .text_color(move || [P::ink2(), P::accent()][a3() as usize]),
                );
            ui_pressable(id, cb)
                .flex_shrink_0()
                .min_w(px(44.0))
                .h(px(44.0))
                .px(px(3.0))
                .py(px(4.0))
                .center()
                .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip))))
                .child(tile)
        };

        let strip = ui_row(0.0)
            .child(when(
                move || !is_thread_editing(),
                move || {
                    mk_mbtn(
                        "thread-attach-btn",
                        Ic::Plus,
                        18.0,
                        "addAttachment",
                        Box::new(move || s.overlay.set(Some(AO::MobileThreadPlusTray))),
                    )
                },
            ))
            .child(mk_mchip(
                "thread-format-btn",
                "Aa",
                Box::new(move || s.thread_formatting_bar_open.get()),
                "showFormatting",
                Box::new(move || {
                    s.thread_formatting_bar_open
                        .set(!s.thread_formatting_bar_open.get())
                }),
            ))
            .child(mk_mchip(
                "thread-mention-btn",
                "@",
                Box::new(move || {
                    s.overlay.get() == Some(AO::MentionPicker) && s.mention_picker_for_thread.get()
                }),
                "mentionMember",
                Box::new(move || {
                    if s.overlay.get_untracked() == Some(AO::MentionPicker) {
                        s.dismiss_mention_picker();
                    } else {
                        crate::mention_picker::open_mobile_mention_sheet(s, true, String::new());
                    }
                }),
            ))
            .child(mk_mbtn(
                "thread-emoji-btn",
                Ic::Smile,
                18.0,
                "emoji",
                Box::new(move || {
                    s.emoji_target_message_id.set(None);
                    s.reaction_picker_anchor
                        .set(crate::state::ReactionPickerAnchor::None);
                    s.emoji_picker_for_thread.set(true);
                    s.emoji_search_query.set(String::new());
                    s.emoji_category.set(0);
                    s.overlay.set(Some(AO::EmojiPicker));
                }),
            ))
            .child(when(
                move || !is_thread_editing(),
                move || {
                    mk_mbtn(
                        "thread-image-btn",
                        Ic::Image,
                        17.0,
                        "photosAndVideos",
                        Box::new(move || {
                            cmp_mod::trigger_composer_pick_media_for_scope(s, ComposerScope::Thread)
                        }),
                    )
                },
            ));
        let bar = ui_row(0.0)
            .w_full()
            .pl(px(7.0))
            .pr(px(4.0))
            .pb(px(4.0))
            .justify_between()
            .child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .flex_1()
                    .min_w(px(0.0))
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(strip),
            )
            .child(send_btn);
        let card = view()
            .test_id("mobile-thread-composer-card")
            .w_full()
            .rounded(px(R::LG))
            .bg(P::subtle())
            .bdr(P::line_strong())
            .transition()
            .focus_within(|st| st.border_color(P::accent_border()))
            .overflow_hidden()
            .flex_col()
            .on_file_drop(move |ev: &FileDropEvent| {
                cmp_mod::handle_file_drop_for_scope(s, ComposerScope::Thread, ev);
            })
            .child(
                view()
                    .w_full()
                    .px(px(14.0))
                    .pt(px(9.0))
                    .pb(px(5.0))
                    .child(fld),
            )
            .child(fmt_strip)
            .child(bar);
        let wrap = ui_col(2.0)
            .w_full()
            .child(thread_edit_banner)
            .child(tray)
            .child(card);
        return inspector_ft(s, wrap);
    }

    let d_fmt = when(
        move || s.thread_formatting_bar_open.get(),
        move || {
            let mut row = ui_row(2.0).w_full().flex_wrap();
            for mode in oarchat_markdown::ALL_FORMATTING_MODES {
                if mode == oarchat_markdown::MarkdownMode::Link {
                    continue;
                }
                let b = ui_pressable(&format!("thread-fmt-{}", mode.id()), move || {
                    apply_thread_format(s, mode);
                })
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(6.0))
                .hover(|st| st.bg(P::well()))
                .center()
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(s.tr(mode.i18n_label_key()))
                }))
                .child(ico(thread_fmt_icon(mode), 13.0, P::ink3()));
                row = row.child(b);
            }
            view()
                .test_id("thread-format-bar")
                .w_full()
                .px(px(8.0))
                .py(px(4.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .child(row)
        },
    );

    let thread_mention_sel = linked_signal(move || {
        let _ = s.mention_picker_query.get();
        0usize
    });
    let thread_mention_pop = when(
        move || s.thread_mention_manual_open.get(),
        move || {
            let pick_cb = std::rc::Rc::new(move |ch: &cmp_mod::MentionChoice| {
                crate::mention_picker::apply_mention_choices_to_target(
                    s,
                    std::slice::from_ref(ch),
                    true,
                );
                batch(|| {
                    s.thread_mention_manual_open.set(false);
                    s.mention_picker_query.set(String::new());
                    s.mention_picker_online_only.set(false);
                });
            });
            let dismiss_cb = std::rc::Rc::new(move || {
                batch(|| {
                    s.thread_mention_manual_open.set(false);
                    s.mention_picker_query.set(String::new());
                    s.mention_picker_online_only.set(false);
                });
            });
            overlay()
                .anchor(&box_ref)
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(Points(8.0))
                .margin(Points(8.0))
                .on_press_outside(move |_: &Point<Points>| {
                    batch(|| {
                        s.thread_mention_manual_open.set(false);
                        s.mention_picker_query.set(String::new());
                        s.mention_picker_online_only.set(false);
                    });
                })
                .on_cancel(move |_: &()| {
                    s.mark_escape_consumed();
                    batch(|| {
                        s.thread_mention_manual_open.set(false);
                        s.mention_picker_query.set(String::new());
                        s.mention_picker_online_only.set(false);
                    });
                })
                .child(crate::mention_picker::desktop_mention_popover_surface(
                    s,
                    profile,
                    crate::mention_picker::DesktopMentionIds::COMPACT,
                    true,
                    s.mention_picker_query,
                    s.mention_picker_online_only,
                    thread_mention_sel,
                    pick_cb,
                    dismiss_cb,
                ))
        },
    );

    let emoji_pop = when(
        move || s.thread_emoji_open.get(),
        move || {
            overlay()
                .anchor(&box_ref)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(Points(8.0))
                .margin(Points(8.0))
                .on_press_outside(move |_: &Point<Points>| {
                    s.thread_emoji_open.set(false);
                    s.emoji_picker_for_thread.set(false);
                })
                .on_cancel(move |_: &()| {
                    s.mark_escape_consumed();
                    s.thread_emoji_open.set(false);
                    s.emoji_picker_for_thread.set(false);
                })
                .child(epk::desktop_emoji_popover_surface(s, profile))
        },
    );

    let mk_dbtn = move |id: &str,
                        ic: Ic,
                        tip: &'static str,
                        act: Box<dyn Fn() -> bool>,
                        cb: Box<dyn Fn()>| {
        let a1 = std::rc::Rc::new(act);
        let a2 = a1.clone();
        ui_pressable(id, cb)
            .flex_shrink_0()
            .w(px(26.0))
            .h(px(26.0))
            .rounded(px(6.0))
            .bg(move || [P::transparent(), P::accent_soft()][a1() as usize])
            .hover(|st| st.bg(P::subtle()))
            .center()
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip))))
            .child(ico(ic, 14.5, move || {
                [P::ink3(), P::accent()][a2() as usize]
            }))
    };

    let aa_btn = ui_pressable("thread-format-btn", move || {
        s.thread_formatting_bar_open
            .set(!s.thread_formatting_bar_open.get());
    })
    .flex_shrink_0()
    .w(px(26.0))
    .h(px(26.0))
    .rounded(px(6.0))
    .bg(move || [P::transparent(), P::accent_soft()][s.thread_formatting_bar_open.get() as usize])
    .hover(|st| st.bg(P::subtle()))
    .center()
    .tooltip(oarchat_tooltip(move || {
        SharedString::from(s.tr(if s.thread_formatting_bar_open.get() {
            "hideFormatting"
        } else {
            "showFormatting"
        }))
    }))
    .child(
        text("Aa")
            .text_size(px(12.0))
            .font_weight(SB)
            .text_color(move || {
                [P::ink3(), P::accent()][s.thread_formatting_bar_open.get() as usize]
            }),
    );

    let actions = ui_row(2.0)
        .flex_shrink_0()
        .child(when(
            move || s.thread_editing_message_id.get().is_none(),
            move || {
                mk_dbtn(
                    "thread-attach-btn",
                    Ic::Plus,
                    "addAttachment",
                    Box::new(|| false),
                    Box::new(move || {
                        cmp_mod::trigger_composer_pick_files_for_scope(s, ComposerScope::Thread)
                    }),
                )
            },
        ))
        .child(mk_dbtn(
            "thread-mention-btn",
            Ic::At,
            "mentionMember",
            Box::new(move || s.thread_mention_manual_open.get()),
            Box::new(move || {
                s.thread_emoji_open.set(false);
                let next = !s.thread_mention_manual_open.get_untracked();
                batch(|| {
                    s.mention_picker_query.set(String::new());
                    s.mention_picker_online_only.set(false);
                    s.thread_mention_manual_open.set(next);
                });
            }),
        ))
        .child(mk_dbtn(
            "thread-emoji-btn",
            Ic::Smile,
            "emoji",
            Box::new(move || s.thread_emoji_open.get()),
            Box::new(move || {
                s.thread_mention_manual_open.set(false);
                let next = !s.thread_emoji_open.get();
                if next {
                    s.emoji_target_message_id.set(None);
                    s.reaction_picker_anchor
                        .set(crate::state::ReactionPickerAnchor::None);
                    s.emoji_picker_for_thread.set(true);
                    s.emoji_search_query.set(String::new());
                    s.emoji_category.set(0);
                } else {
                    s.emoji_picker_for_thread.set(false);
                }
                s.thread_emoji_open.set(next);
            }),
        ))
        .child(aa_btn)
        .child(view().pl(px(2.0)).child(send_btn));

    let input_row = ui_row(6.0)
        .w_full()
        .pl(px(10.0))
        .pr(px(6.0))
        .py(px(5.0))
        .items_center()
        .child(fld)
        .child(actions);

    let thread_drag = signal(false);
    let card = view()
        .test_id("desktop-thread-composer-card")
        .element_ref(&box_ref)
        .w_full()
        .rounded(px(14.0))
        .bg(move || [P::surface(), P::accent_soft()][thread_drag.get() as usize])
        .border_1()
        .border_color(move || [P::line_strong(), P::accent()][thread_drag.get() as usize])
        .shadow_sm()
        .transition()
        .focus_within(|st| st.border_color(P::accent_border()))
        .overflow_hidden()
        .flex_col()
        .on_file_drag_enter(move |_: &FileDragEvent| {
            if s.thread_editing_message_id.get_untracked().is_none() {
                thread_drag.set(true);
            }
        })
        .on_file_drag_leave(move |_: &()| thread_drag.set(false))
        .on_file_drop(move |ev: &FileDropEvent| {
            thread_drag.set(false);
            if s.thread_editing_message_id.get_untracked().is_none() {
                cmp_mod::handle_file_drop_for_scope(s, ComposerScope::Thread, ev);
            }
        })
        .child(thread_edit_banner)
        .child(d_fmt)
        .child(tray)
        .child(input_row);

    inspector_ft(
        s,
        view()
            .w_full()
            .child(thread_mention_pop)
            .child(emoji_pop)
            .child(card),
    )
}
pub(crate) fn embedded_thread_detail_panel(s: ClientStore) -> View {
    thread_panel_inner(s, true)
}
fn thread_panel(s: S) -> View {
    thread_panel_inner(s, false)
}
fn thread_follow_toggle(s: S, compact: bool, embedded: bool) -> View {
    let tf = s.thread_following;
    let touch = compact && !embedded;
    let pill_h = if touch {
        30.0
    } else if embedded {
        28.0
    } else {
        26.0
    };
    let pill_px = if touch { 11.0 } else { 10.0 };
    let ic_sz = if touch { 14.0 } else { 13.0 };
    let font_sz = if touch { 12.5 } else { 11.5 };
    let line_h = if touch { 15.0 } else { 14.0 };
    let dur = move || TM::duration(TM::SURFACE_MS, s.reduce_motion_memo.get());

    let on_tap = move || {
        if touch {
            s.trigger_haptic(nsh_core::Haptic::Selection);
        }
        let nx = !tf.get();
        if let Some(rid) = s.active_thread_root_id.get() {
            ext::set_thread_follow(s, rid, nx);
        } else {
            tf.set(nx);
        }
    };

    let ic = view().flex_shrink_0().child(dynamic(move || {
        if tf.get() {
            ico(Ic::BellRing, ic_sz, P::accent())
        } else {
            ico(Ic::Bell, ic_sz, P::ink3())
        }
    }));
    let lbl = view().flex_shrink_0().child(dynamic(move || {
        let on = tf.get();
        ui_txt(
            s.t(["nshThreadFollow", "nshThreadFollowing"][on as usize]),
            font_sz,
            [MED, SB][on as usize],
            [P::ink2(), P::accent()][on as usize],
        )
        .line_height(px(line_h))
    }));

    let pill = ui_row(5.0)
        .test_id("thread-follow-pill")
        .flex_shrink_0()
        .h(px(pill_h))
        .px(px(pill_px))
        .rounded(px(R::FULL))
        .border_1()
        .bg(move || [P::subtle(), P::accent_soft()][tf.get() as usize])
        .border_color(move || [P::line(), P::accent_border()][tf.get() as usize])
        .transition()
        .duration(dur)
        .ease_bezier(
            TM::EASE_OUT_CUBIC[0],
            TM::EASE_OUT_CUBIC[1],
            TM::EASE_OUT_CUBIC[2],
            TM::EASE_OUT_CUBIC[3],
        )
        .items_center()
        .justify_center()
        .c2(ic, lbl);

    if touch {
        ui_pressable("thread-follow-toggle", on_tap)
            .flex_shrink_0()
            .min_w(px(44.0))
            .min_h(px(44.0))
            .rounded(px(R::FULL))
            .active(|st| st.opacity(0.84).scale(0.97))
            .items_center()
            .justify_center()
            .child(pill)
    } else {
        ui_pressable("thread-follow-toggle", on_tap)
            .flex_shrink_0()
            .h(px(pill_h))
            .rounded(px(R::FULL))
            .hover(move |st| st.opacity(move || if tf.get() { 0.90_f32 } else { 1.0_f32 }))
            .active(|st| st.opacity(0.84).scale(0.97))
            .tooltip(oarchat_tooltip(move || {
                SS::from(s.tr(if tf.get() {
                    "nshThreadFollowing"
                } else {
                    "nshThreadFollow"
                }))
            }))
            .child(pill.hover(move |st| {
                st.bg(move || [P::well(), P::accent_soft()][tf.get() as usize])
                    .border_color(move || [P::line_strong(), P::accent_border()][tf.get() as usize])
            }))
    }
}
fn thread_panel_inner(s: S, embedded: bool) -> View {
    let compact = s.viewport_flags_memo.get_untracked().is_compact_shell;
    let fb = thread_follow_toggle(s, compact, embedded);
    let u0 = ui_txt(
        move || s.tr("railThreads"),
        if compact && !embedded {
            T::TITLE
        } else {
            T::BODY_DESKTOP
        },
        BLD,
        P::ink(),
    )
    .line_height(px(if compact && !embedded { 19.0 } else { 18.0 }))
    .truncate();
    let u1 = txt(move || thread_header_meta_label(s), T::MICRO, P::ink3())
        .line_height(px(13.0))
        .truncate();
    let titles = grow_col(1.5).overflow_hidden().c2(u0, u1);
    let hdr = if embedded {
        let jump_b = ui_pressable("threads-detail-view-channel", move || {
            if let Some(rid) = s.active_thread_root_id.get_untracked() {
                let cid = s
                    .messages
                    .with_untracked(|ms| ms.iter().find(|m| m.id == rid).map(|m| m.channel_id))
                    .or_else(|| {
                        s.threads_list.with_untracked(|tl| {
                            tl.iter().find(|m| m.id == rid).map(|m| m.channel_id)
                        })
                    })
                    .unwrap_or_else(|| s.active_channel_id.get_untracked());
                s.jump_to_message(cid, rid);
            }
        })
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(ico(Ic::ArrowUpRight, 13.0, P::ink2()))
        .child(ui_txt(
            move || s.tr("threadsViewInChannel"),
            12.0,
            MED,
            P::ink2(),
        ));
        let actions = ui_row(6.0).flex_shrink_0().c2(jump_b, fb);
        ui_row(8.0)
            .test_id("threads-detail-header")
            .w_full()
            .h(px(52.0))
            .px(px(20.0))
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .overflow_hidden()
            .window_drag(true)
            .c2(titles, actions)
    } else if compact {
        inspector_hdr(s, titles, ui_row(4.0).flex_shrink_0().pr(px(8.0)).child(fb))
    } else {
        let q2 = ui_row(6.0).flex_shrink_0().child(fb);
        let q2 = q2.child(right_panel_close_btn(s));
        inspector_hdr(s, titles, q2)
    };
    let rows_m = computed(move || {
        let Some(rid) = s.active_thread_root_id.get() else {
            return Arc::new(Vec::new());
        };
        let (mut root, reps) = s.messages.with(|ms| {
            let (mut r, mut rs) = (None, Vec::new());
            for m in ms {
                if m.id == rid {
                    r = Some(m.clone());
                } else if m.parent_id == Some(rid) {
                    rs.push(m.clone());
                }
            }
            (r, rs)
        });
        if root.is_none() {
            root = s
                .threads_list
                .with(|tl| tl.iter().find(|m| m.id == rid).cloned());
        }
        let mut out = Vec::with_capacity(reps.len() + 2);
        if let Some(r) = root {
            out.push(TR::Root(r));
        }
        if reps.is_empty() && s.thread_replies_loading_root.get() == Some(rid) {
            out.push(TR::LoadingSkeleton);
        } else {
            out.push(TR::Divider(reps.len()));
            out.extend(reps.into_iter().map(TR::Reply));
        }
        Arc::new(out)
    });
    let sched: Stored<FifoSet<(u64, u64)>> = stored(FifoSet::new(1024));
    let mtrig: Stored<FifoSet<Uuid>> = stored(FifoSet::new(1024));
    let proot: Stored<Option<Uuid>> = stored(None);
    let plp: Stored<bool> = stored(false);
    effect(move || {
        let cr = s.active_thread_root_id.get();
        let prev_on = s.link_previews_enabled.get();
        if proot.with(|p| {
            let c = *p != cr;
            *p = cr;
            c
        }) {
            sched.with(|x| x.clear());
            mtrig.with(|x| x.clear());
        }
        if plp.with(|p| {
            let flipped_on = !*p && prev_on;
            *p = prev_on;
            flipped_on
        }) {
            mtrig.with(|x| x.clear());
        }
        let (live, rows) = (s.is_live_connected(), rows_m.get());
        let mut unparsed = Vec::new();
        let mut cached_urls = Vec::new();
        for row in rows.iter() {
            let (TR::Root(m) | TR::Reply(m)) = row else {
                continue;
            };
            let key = ClientStore::markdown_content_key(&m.body);
            let cached = s.parsed_markdown_cache.get_untracked(&key);
            if cached.is_none() && !sched.with(|x| x.contains(&key)) {
                sched.with(|x| {
                    x.insert(key);
                });
                unparsed.push((key, m.body.clone()));
            }
            if live && mtrig.with(|x| x.insert(m.stable_key())) {
                if prev_on && let Some(ref entry) = cached {
                    cached_urls.extend(entry.preview_urls.iter().cloned());
                }
                for a in &m.attachments {
                    if att::is_raster_image_attachment(&a.name, &a.mime) {
                        live_api::resolve_file_media_url(s, a.id, "thumbnail", &a.mime);
                    } else if att::is_video_attachment(&a.name, &a.mime) {
                        live_api::resolve_file_media_url(
                            s,
                            a.id,
                            "thumbnail",
                            att::effective_video_mime(&a.name, &a.mime),
                        );
                    }
                    if let Some(ref th) = a.thumbhash
                        && !th.is_empty()
                    {
                        live_api::decode_thumbhash_async(s, a.id, th.clone());
                    }
                }
            }
        }
        if !unparsed.is_empty() {
            ms::schedule_markdown_parse_and_unfurl(s, unparsed, live && prev_on);
        }
        for u in cached_urls {
            ext::unfurl_link(s, u);
        }
    });
    let thread_owner = nsh_core::prelude::Owner::current();
    let thread_list_ref = element_ref();
    let thread_list_mounted = signal(false);
    let thread_jump_settle_gen: Stored<u64> = stored(0);
    let mount_rid = s
        .active_thread_root_id
        .get_untracked()
        .unwrap_or_else(Uuid::nil);
    let mount_jump_id = s.thread_scroll_to_message_request.get_untracked();
    let fresh_thread_mount_jump: Stored<bool> = stored(mount_jump_id.is_some());
    thread_owner.run(|| {
        drop(nsh_core::prelude::spawn(async move {
            nsh_core::prelude::next_frame().await;
            let _ = thread_list_mounted.try_set(true);
        }));
    });
    let mount_jump_idx = mount_jump_id.and_then(|tid| {
        rows_m.with_untracked(|rows| {
            rows.iter().position(|r| match r {
                TR::Root(m) | TR::Reply(m) => m.id == tid,
                _ => false,
            })
        })
    });
    let thread_follow: Stored<ms::ChatBottomFollowState> = stored(ms::ChatBottomFollowState::new(
        mount_rid,
        mount_jump_id.is_some(),
    ));
    let positioned_thread: Stored<Option<(Uuid, u64)>> = stored(None);
    effect(move || {
        let Some(rid) = s.active_thread_root_id.get() else {
            positioned_thread.replace(None);
            thread_follow.with(|st| st.reset_for_scope(Uuid::nil(), false));
            return;
        };
        let open_seq = s.thread_open_seq.get();
        let rows = rows_m.get();
        let tail = rows.last().map(|r| {
            let k = match r {
                TR::Root(m) | TR::Reply(m) => m.stable_key(),
                TR::Divider(_) | TR::LoadingSkeleton => Uuid::nil(),
            };
            (rows.len(), k)
        });
        if thread_follow.with(|st| st.on_items_changed(rid, tail)) {
            thread_list_ref.scroll_to_end(false);
        }
        if rows.is_empty() || rows.iter().any(|row| matches!(row, TR::LoadingSkeleton)) {
            return;
        }
        if positioned_thread.get() != Some((rid, open_seq)) {
            positioned_thread.replace(Some((rid, open_seq)));
            let has_jump = s.thread_scroll_to_message_request.get_untracked().is_some();
            thread_follow.with(|st| st.reset_for_scope(rid, has_jump));
            if !has_jump {
                thread_list_ref.scroll_to_end(false);
            }
        }
    });
    effect(move || {
        let _mounted = thread_list_mounted.get();
        let Some(tid) = s.thread_scroll_to_message_request.get() else {
            return;
        };
        let Some(rid) = s.active_thread_root_id.get() else {
            return;
        };
        let rows = rows_m.get();
        let loading = s.thread_replies_loading_root.get() == Some(rid)
            || s.thread_replies_fetching_root.get() == Some(rid)
            || rows.iter().any(|r| matches!(r, TR::LoadingSkeleton));
        // Wait until the thread virtual list has mounted its native `ElementRef` node; calling
        // `thread_list_ref.scroll_to_index` before commit is a silent no-op (`node() == None`)!
        if thread_list_ref.node().is_none() {
            return;
        }
        if let Some(idx) = rows.iter().position(|r| match r {
            TR::Root(m) | TR::Reply(m) => m.id == tid,
            _ => false,
        }) {
            let was_fresh_mount = fresh_thread_mount_jump.with(|f| {
                let prev = *f;
                *f = false;
                prev
            });
            thread_follow.with(ms::ChatBottomFollowState::mark_non_bottom);
            let anim = !was_fresh_mount && !s.viewport.get_untracked().reduce_motion;
            thread_list_ref.scroll_to_index(idx as u32, Percentage(0.5), px(0.0), anim);
            s.trigger_message_highlight(tid);
            s.thread_scroll_to_message_request.set(None);
            let g = thread_jump_settle_gen.with(|c| {
                *c = c.wrapping_add(1);
                *c
            });
            let lr = thread_list_ref;
            thread_owner.run(|| {
                drop(nsh_core::prelude::spawn(async move {
                    nsh_core::prelude::next_frame().await;
                    if thread_jump_settle_gen.try_with(|c| *c == g) != Some(true) {
                        return;
                    }
                    if s.active_thread_root_id.get_untracked() != Some(rid)
                        || s.thread_scroll_to_message_request.get_untracked().is_some()
                        || thread_follow
                            .try_with(|st| st.is_user_dragging())
                            .unwrap_or(true)
                    {
                        return;
                    }
                    if let Some(cur_idx) = rows_m.with_untracked(|r| {
                        r.iter().position(|row| match row {
                            TR::Root(m) | TR::Reply(m) => m.id == tid,
                            _ => false,
                        })
                    }) {
                        thread_follow.with(ms::ChatBottomFollowState::mark_non_bottom);
                        lr.scroll_to_index(cur_idx as u32, Percentage(0.5), px(0.0), false);
                    }
                }));
            });
        } else if !loading {
            s.thread_scroll_to_message_request.set(None);
        }
    });
    let last_thread_scroll_seq: Stored<u64> = stored(s.thread_scroll_to_bottom_seq.get_untracked());
    effect(move || {
        let seq = s.thread_scroll_to_bottom_seq.get();
        let changed = last_thread_scroll_seq.with(|prev| {
            if *prev == seq {
                false
            } else {
                *prev = seq;
                true
            }
        });
        if changed && seq > 0 {
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            let tail = rows_m.with_untracked(|rows| {
                rows.last().map(|r| {
                    let k = match r {
                        TR::Root(m) | TR::Reply(m) => m.stable_key(),
                        TR::Divider(_) | TR::LoadingSkeleton => Uuid::nil(),
                    };
                    (rows.len(), k)
                })
            });
            let prefer_anim = s.thread_scroll_to_bottom_animate.get_untracked();
            let reduce_motion = s.viewport.get_untracked().reduce_motion;
            let (anim, stick_gen) = thread_follow
                .with(|st| st.begin_scroll_to_bottom(rid, prefer_anim, reduce_motion, tail));
            thread_list_ref.scroll_to_end(anim);
            ms::schedule_stick_expiry(thread_owner, thread_follow, stick_gen, anim);
        }
    });
    let prev_thread_kb_h: Stored<f32> = stored(keyboard_height().0.max(0.0));
    effect(move || {
        let kb = keyboard_height().0.max(0.0);
        let grew = prev_thread_kb_h.with(|prev| {
            let g = kb > *prev + 0.5;
            *prev = kb;
            g
        });
        if grew {
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            if let Some(edit_mid) = s.thread_editing_message_id.get_untracked()
                && let Some(idx) = rows_m.with_untracked(|rows| {
                    rows.iter().position(|r| match r {
                        TR::Root(m) | TR::Reply(m) => m.id == edit_mid,
                        _ => false,
                    })
                })
            {
                thread_follow.with(ms::ChatBottomFollowState::mark_non_bottom);
                thread_list_ref.scroll_to_index(idx as u32, Percentage(0.7), px(0.0), false);
            } else {
                let pill_shown = s.thread_show_scroll_to_bottom.get_untracked()
                    || s.thread_unread_below_count.get_untracked() > 0;
                if !rid.is_nil()
                    && thread_follow.with(|st| st.should_follow_keyboard_open(rid, pill_shown))
                {
                    thread_list_ref.scroll_to_end(false);
                }
            }
        }
    });
    effect(move || {
        let inline_mid = s
            .inline_edit_in_thread
            .get()
            .then(|| s.inline_editing_message_id.get())
            .flatten();
        let comp_mid = s.thread_editing_message_id.get();
        let Some(mid) = inline_mid.or(comp_mid) else {
            return;
        };
        let Some((idx, is_last)) = rows_m.with_untracked(|rows| {
            let i = rows.iter().position(|r| match r {
                TR::Root(m) | TR::Reply(m) => m.id == mid,
                _ => false,
            })?;
            Some((i, i + 1 == rows.len()))
        }) else {
            return;
        };
        let anim = !s.viewport.get_untracked().reduce_motion;
        if !is_last {
            thread_follow.with(ms::ChatBottomFollowState::mark_non_bottom);
        }
        thread_list_ref.scroll_to_index(idx as u32, Percentage(0.72), px(0.0), anim);
    });
    let hover_gate = ms::StreamHoverGate::new(thread_owner);
    let feed = list(
        move || rows_m.with(|r| r.len()),
        move |pos| {
            let cmid = computed(move || {
                rows_m.with(|r| match r.get(pos.index()) {
                    Some(TR::Root(m) | TR::Reply(m)) => Some(m.id),
                    _ => None,
                })
            });
            let cached_snap: Stored<Option<ThreadRowSnap>> = stored(None);
            let rm = computed(move || {
                let loc = s.locale.get();
                rows_m.with(|r| match r.get(pos.index()) {
                    Some(TR::Root(m)) => {
                        let editing_now = m.edited
                            && (s.thread_editing_message_id.get() == Some(m.id)
                                || (s.inline_edit_in_thread.get()
                                    && s.inline_editing_message_id.get() == Some(m.id)));
                        cached_snap.with(|slot| {
                            if let Some(ThreadRowSnap::Root(prev)) = slot
                                && prev.0.matches_msg(m, editing_now, loc)
                            {
                                return Some(ThreadRowSnap::Root(prev.clone()));
                            }
                            let next =
                                ThreadRowSnap::Root(ThreadCardSnap::from_msg(m, editing_now, loc));
                            *slot = Some(next.clone());
                            Some(next)
                        })
                    }
                    Some(TR::Divider(cnt)) => {
                        let next = ThreadRowSnap::Divider(*cnt);
                        cached_snap.replace(Some(next.clone()));
                        Some(next)
                    }
                    Some(TR::LoadingSkeleton) => {
                        let next = ThreadRowSnap::LoadingSkeleton;
                        cached_snap.replace(Some(next.clone()));
                        Some(next)
                    }
                    Some(TR::Reply(m)) => {
                        let editing_now = m.edited
                            && (s.thread_editing_message_id.get() == Some(m.id)
                                || (s.inline_edit_in_thread.get()
                                    && s.inline_editing_message_id.get() == Some(m.id)));
                        cached_snap.with(|slot| {
                            if let Some(ThreadRowSnap::Reply(prev)) = slot
                                && prev.0.matches_msg(m, editing_now, loc)
                            {
                                return Some(ThreadRowSnap::Reply(prev.clone()));
                            }
                            let next =
                                ThreadRowSnap::Reply(ThreadCardSnap::from_msg(m, editing_now, loc));
                            *slot = Some(next.clone());
                            Some(next)
                        })
                    }
                    None => {
                        cached_snap.replace(None);
                        None
                    }
                })
            });
            let z3 = dynamic(move || match rm.get() {
                Some(ThreadRowSnap::Root(r)) => {
                    render_thread_msg_card(s, r, cmid, true, hover_gate)
                }
                Some(ThreadRowSnap::Divider(cnt)) => {
                    let d = ui_row(8.0).w_full().px(px(14.0)).pb(px(12.0));
                    let z0 = ui_txt(
                        s.tr_plural("replyCount", cnt as i64, &[]),
                        T::MICRO,
                        MED,
                        P::ink3(),
                    );
                    let z1 = view().flex_1().h(px(1.0)).bg(P::line());
                    d.c2(z0, z1)
                }
                Some(ThreadRowSnap::LoadingSkeleton) => {
                    let rm_flag = s.viewport.get_untracked().reduce_motion;
                    let sk_row = |nw: f32, l1: f32, l2: Option<f32>| {
                        let mut lines = ui_col(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                ui_row(6.0)
                                    .child(view().wh(nw, 10.5).rounded(px(4.0)).bg(P::well()))
                                    .child(view().wh(34.0, 9.0).rounded(px(4.0)).bg(P::subtle())),
                            )
                            .child(
                                view()
                                    .w(relative(l1))
                                    .h(px(10.5))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            );
                        if let Some(w2) = l2 {
                            lines = lines.child(
                                view()
                                    .w(relative(w2))
                                    .h(px(10.5))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            );
                        }
                        view()
                            .w_full()
                            .flex_row()
                            .items_start()
                            .gap(px(9.0))
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .wh(26.0, 26.0)
                                    .rounded(px(R::SM))
                                    .bg(P::well()),
                            )
                            .child(lines)
                    };
                    let col = ui_col(14.0)
                        .test_id("thread-replies-loading-skeleton")
                        .w_full()
                        .px(px(14.0))
                        .py(px(8.0))
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .child(view().wh(58.0, 10.0).rounded(px(4.0)).bg(P::well()))
                                .child(view().flex_1().h(px(1.0)).bg(P::line())),
                        )
                        .child(sk_row(72.0, 0.82, Some(0.46)))
                        .child(sk_row(64.0, 0.64, None))
                        .child(sk_row(84.0, 0.74, Some(0.55)));
                    skeleton_pulse(col, rm_flag)
                }
                Some(ThreadRowSnap::Reply(rep)) => {
                    render_thread_msg_card(s, rep, cmid, false, hover_gate)
                }
                None => view(),
            });
            view().w_full().child(z3)
        },
    );
    let mut feed = feed
        .test_id("thread-message-list")
        .element_ref(&thread_list_ref)
        .on_layout(move |bounds: &Bounds<Points>| {
            if !thread_list_mounted.get_untracked() {
                thread_list_mounted.set(true);
            }
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            if !rid.is_nil()
                && thread_follow.with(|st| st.on_viewport_resize(rid, bounds.size.height.0))
            {
                thread_list_ref.scroll_to_end(false);
            }
        })
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll_reactive(move || s.viewport_flags_memo.get().is_compact_shell)
        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
        .estimated_item_size(px(72.0))
        .follow_end(px(64.0))
        .follow_end_animated(move || !s.reduce_motion_memo.get())
        .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
        .on_wheel(move |ev: &WheelEvent| {
            if ev.delta.xy().1 < -0.01 {
                thread_follow.with(ms::ChatBottomFollowState::on_user_wheel_up);
            }
        })
        .on_scroll_drag_start(move |_: &Point<Points>| {
            thread_follow.with(ms::ChatBottomFollowState::on_drag_start);
        })
        .on_scroll_drag_end(move |_: &Point<Points>| {
            thread_follow.with(ms::ChatBottomFollowState::on_drag_end);
        })
        .on_scroll_end(move |_: &Point<Points>| {
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            if thread_follow.with(|st| st.on_scroll_end(rid)) {
                thread_list_ref.scroll_to_end(false);
            }
        })
        .on_content_size_change(move |sz: &Size<Points>| {
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            if thread_follow.with(|st| st.on_content_size_change(rid, sz.height.0)) {
                thread_list_ref.scroll_to_end(false);
            }
        })
        .on_scroll(move |ev: &ScrollEvent| {
            hover_gate.on_scroll_offset(ev.offset.y.0);
            let rid = s
                .active_thread_root_id
                .get_untracked()
                .unwrap_or_else(Uuid::nil);
            let (dist, suppress_up_ui) = thread_follow.with(|st| st.on_scroll(rid, ev));
            let up = dist > 180.0;
            let mut returned_to_bottom = false;
            if !suppress_up_ui {
                let prev_up = s.thread_show_scroll_to_bottom.get_untracked();
                if prev_up != up {
                    s.thread_show_scroll_to_bottom.set(up);
                    if prev_up && !up {
                        returned_to_bottom = true;
                    }
                }
            } else if dist <= 120.0 && s.thread_show_scroll_to_bottom.get_untracked() {
                s.thread_show_scroll_to_bottom.set(false);
                returned_to_bottom = true;
            }
            if dist <= 48.0 {
                if s.thread_unread_below_count.get_untracked() > 0 {
                    s.thread_unread_below_count.set(0);
                    returned_to_bottom = true;
                }
                if !rid.is_nil() && s.needs_thread_read_sync(rid) {
                    returned_to_bottom = true;
                }
            }
            if returned_to_bottom && !rid.is_nil() && s.needs_thread_read_sync(rid) {
                crate::live_api_ext::mark_thread_read(s, rid);
            }
        });
    feed = if let Some(idx) = mount_jump_idx {
        feed.initial_scroll_index(idx)
    } else if mount_jump_id.is_some() {
        feed
    } else {
        feed.initial_scroll_at_end()
    };
    let feed = feed.key_at(move |i| {
        rows_m.with(|r| match r.get(i) {
            Some(TR::Root(m)) => format!("root:{}", m.stable_key()),
            Some(TR::Divider(_)) => "divider".to_string(),
            Some(TR::LoadingSkeleton) => "replies-skeleton".to_string(),
            Some(TR::Reply(m)) => format!("rep:{}", m.stable_key()),
            None => i.to_string(),
        })
    });
    let thread_btm_pill = when(
        move || s.thread_unread_below_count.get() > 0 || s.thread_show_scroll_to_bottom.get(),
        move || {
            let on_jump_btm = move || {
                batch(|| {
                    s.thread_unread_below_count.set(0);
                    s.thread_show_scroll_to_bottom.set(false);
                    s.thread_scroll_to_message_request.set(None);
                    s.thread_scroll_to_bottom_animate.set(true);
                    s.thread_scroll_to_bottom_seq.set(
                        s.thread_scroll_to_bottom_seq
                            .get_untracked()
                            .wrapping_add(1),
                    );
                });
                if let Some(rid) = s.active_thread_root_id.get_untracked() {
                    crate::live_api_ext::mark_thread_read(s, rid);
                }
            };
            ms::render_scroll_to_bottom_fab(
                s,
                "thread-scroll-to-bottom-pill",
                ms::ScrollToBottomScope::Thread,
                s.thread_unread_below_count,
                on_jump_btm,
            )
        },
    );
    let feed_wrap = view()
        .relative()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .overflow_hidden()
        .flex_col()
        .child(feed)
        .child(thread_btm_pill);
    let u2 = view()
        .test_id(if embedded {
            "threads-master-detail-panel"
        } else {
            "right-inspector-panel"
        })
        .size_full();
    u2.flex_col()
        .c2(hdr, feed_wrap)
        .child(thread_reply_composer(s))
}
fn members_filter_pill(s: S, tgt: MF, lbl: impl Fn() -> String + 'static) -> View {
    let mf = s.members_filter;
    let touch = s.viewport_flags_memo.get_untracked().is_touch;
    let pill = accent_pill(
        view()
            .h(px(if touch { 30.0 } else { 26.0 }))
            .px(px(if touch { 12.0 } else { 10.0 }))
            .rounded(px(R::FULL))
            .center(),
        move || mf.get() == tgt,
    )
    .child(
        text(lbl)
            .text_size(px(if touch { 12.0 } else { T::MICRO }))
            .font_weight(MED)
            .text_color(move || [P::ink2(), P::accent()][(mf.get() == tgt) as usize]),
    );
    if touch {
        ui_pressable("", move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            mf.set(tgt);
        })
        .min_w(px(44.0))
        .min_h(px(44.0))
        .rounded(px(R::FULL))
        .active(|st| st.opacity(0.84).scale(0.97))
        .center()
        .child(pill)
    } else {
        ui_pressable("", move || mf.set(tgt))
            .h(px(26.0))
            .rounded(px(R::FULL))
            .active(|st| st.opacity(0.84).scale(0.97))
            .center()
            .child(pill)
    }
}
fn render_members_panel_row(s: S, m: Mb) -> View {
    let (is_me, mid, role_l) = (is_me_member(s, &m), m.id, role_badge_lbl(s, &m.role));
    let ttl_t = (!m.title.trim().is_empty()).then(|| m.title.trim().to_string());
    let act_st = m.active_status();
    let on_t = text(move || s.t(["offline", "online"][s.watch_user_online(mid) as usize]));
    let on_t = on_t.text_size(px(T::MICRO));
    let on_t = on_t.text_color(move || [P::ink3(), P::green()][s.watch_user_online(mid) as usize]);
    let q0 = ui_row(5.0).flex_wrap().child(on_t);
    let sub = append_sender_badges(q0, Some(mid), &ttl_t, &act_st);
    let q1 = m.avatar_url.as_deref();
    let av = reactive_user_avatar(s, Some(mid), &m.display_name, q1, 32.0, false, Some(mid));
    let nm_l = ui_row(5.0).child(ui_txt(m.display_name, T::SUBHEAD, SB, P::ink()).truncate());
    let z0 = view_if(is_me, || oarchat_badge(s.t("settingsMembersYou"), false));
    let nm_l = nm_l.child(z0);
    let r_chip = role_l.map_or_else(view, |rl| {
        let z2 = ui_txt(rl, T::MICRO, SB, P::amber_text());
        let u0 = view().flex_shrink_0().pad_xy(7.0, 2.0).rounded(px(R::XS));
        u0.bg(P::amber_soft()).child(z2)
    });
    let u1 = grow_col(2.0).c2(nm_l, sub);
    let left = grow_row(10.0).c2(av, u1);
    let u4 = ui_pressable(&format!("members-panel-row-{mid}"), move || {
        s.trigger_haptic(nsh_core::Haptic::Selection);
        s.overlay.set(Some(AO::MemberProfile(mid)));
    });
    let u4 = u4.w_full().py(px(8.0)).px(px(6.0)).rounded(px(R::SM));
    let u4 = u4.hov_sub().row_btw().gap(px(8.0)).child(left);
    u4.child(r_chip)
}
/// Members panel matching `panel_members.png` 1:1.
fn members_panel(s: S) -> View {
    let counts = computed(move || {
        s.members.with(|ms| {
            s.online_user_ids.with(|on| {
                let (mut o, mut a) = (0usize, 0usize);
                for m in ms {
                    o += on.contains(&m.id) as usize;
                    a += (m.role == "owner" || m.role == "admin") as usize;
                }
                (ms.len(), o, a)
            })
        })
    });
    let compact = s.viewport_flags_memo.get_untracked().is_compact_shell;
    let q3 = "members-panel-invite";
    let cnt_b = view().flex_shrink_0().pad_xy(6.5, 1.5).rounded(px(R::FULL));
    let cnt_b = cnt_b.bg(P::subtle());
    let cnt_b =
        cnt_b.child(txt(move || counts.get().0.to_string(), T::MICRO, P::ink3()).tabular_nums());
    let (q1, q2) = (
        move || s.tr("auditTagMembers"),
        move || s.open_invite_workspace(),
    );
    let z2 = ui_txt(
        q1,
        if compact { T::TITLE } else { T::BODY_DESKTOP },
        BLD,
        P::ink(),
    )
    .line_height(px(if compact { 20.0 } else { 18.0 }))
    .truncate();
    let h_left = if compact {
        grow_row(7.0).overflow_hidden().c2(z2, cnt_b)
    } else {
        let z1 = ico(Ic::Users, 15.0, P::ink2());
        grow_row(8.0).overflow_hidden().child(s0(z1)).c2(z2, cnt_b)
    };
    let inv_b = ic_btn(
        q3,
        tc_px(s, 26.0, 44.0),
        if compact { R::MD } else { R::SM },
        Ic::UserPlus,
        if compact { 19.0 } else { 14.0 },
        P::ink2(),
        q2,
    );
    let q5 = if compact {
        ui_row(2.0).flex_shrink_0().child(inv_b)
    } else {
        ui_row(4.0)
            .flex_shrink_0()
            .child(inv_b)
            .child(right_panel_close_btn(s))
    };
    let hdr = inspector_hdr(s, h_left, q5);
    let inp = input().test_id("members-search-input").flex_1().h_full();
    let inp = inp.bg(P::transparent());
    let inp = inp.value(move || s.members_query.get());
    let inp = inp.placeholder(s.tr("nshMembersSearchPlaceholder"));
    let inp = inp.text_size(px(T::SUBHEAD)).text_color(P::ink());
    let inp = inp.on_change(move |v: &str| s.members_query.set(v.to_string()));
    let sbox = boxed(R::SM, P::subtle(), P::line()).w_full();
    let sbox = sbox.h(tc_px(s, 34.0, 44.0)).px(px(10.0)).transition();
    let sbox = sbox.focus_within(|st| st.border_color(P::accent())).row_c();
    let (sbox, z3) = (sbox.gap(px(8.0)), ico(Ic::Search, 14.0, P::ink3()));
    let sbox = sbox.c2(z3, inp);
    let p1 = members_filter_pill(s, MF::All, move || {
        let q8 = "nshFilterAllCount";
        s.tr_args(q8, &[("count", &counts.get().0.to_string())])
    });
    let p2 = members_filter_pill(s, MF::Online, move || {
        let qb = "nshFilterOnlineCount";
        s.tr_args(qb, &[("count", &counts.get().1.to_string())])
    });
    let p3 = members_filter_pill(s, MF::Admins, move || {
        let qe = "nshFilterAdminsCount";
        s.tr_args(qe, &[("count", &counts.get().2.to_string())])
    });
    let u0 = view().flex_row().gap(px(6.0)).c3(p1, p2, p3);
    let ctrls = ui_col(10.0)
        .py(px(12.0))
        .pl(move || {
            let sl = if compact {
                s.viewport_chrome_memo.get().safe_left
            } else {
                0.0
            };
            px(12.0 + sl)
        })
        .pr(move || {
            let sr = if compact {
                s.viewport_chrome_memo.get().safe_right
            } else {
                0.0
            };
            px(12.0 + sr)
        })
        .c2(sbox, u0);
    let f_memo = computed(move || {
        let q = s.members_query.with(|x| x.to_lowercase());
        let f = s.members_filter.get();
        let mq = |m: &MemberItem| {
            q.is_empty()
                || [m.display_name.as_str(), m.title.as_str(), m.email.as_str()]
                    .iter()
                    .any(|x| x.to_lowercase().contains(&q))
        };
        let out: Vec<MemberItem> = s.members.with(|ms| {
            if f == MF::Online {
                s.online_user_ids.with(|on| {
                    ms.iter()
                        .filter(|m| on.contains(&m.id) && mq(m))
                        .cloned()
                        .collect()
                })
            } else {
                ms.iter()
                    .filter(|m| (f == MF::All || m.role == "owner" || m.role == "admin") && mq(m))
                    .cloned()
                    .collect()
            }
        });
        Arc::new(out)
    });
    let qg = f_memo;
    let qh = memo_vlist(
        qg,
        |m| m.id,
        move |m| render_members_panel_row(s, m),
        |_, el| view().w_full().px(px(12.0)).pb(px(4.0)).child(el),
    );
    let lv = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .pl(move || {
            if compact {
                px(s.viewport_chrome_memo.get().safe_left)
            } else {
                px(0.0)
            }
        })
        .pr(move || {
            if compact {
                px(s.viewport_chrome_memo.get().safe_right)
            } else {
                px(0.0)
            }
        })
        .child(
            qh.size_full()
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag),
        );
    let fb = ui_pressable("sidebar-invite-btn", move || s.open_invite_workspace());
    let fb = fb.w_full().h(tc_px(s, 36.0, 44.0)).rounded(px(R::SM));
    let fb = fb.bg(P::surface()).bdr(P::line_strong()).hov_sub();
    let fb = fb
        .active(|st| st.opacity(1.0).bg(row_press_wash()))
        .row_c()
        .justify_center();
    let (fb, z4) = (fb.gap(px(6.0)), ico(Ic::UserPlus, 14.0, P::ink()));
    let z5 = ui_txt(s.t("inviteMembers"), T::SUBHEAD, MED, P::ink());
    let fb = fb.c2(z4, z5);
    let ft = inspector_ft(s, fb);
    let u1 = view().test_id("right-inspector-panel").size_full();
    u1.flex_col().c4(hdr, ctrls, lv, ft)
}
fn inspector_list_panel<T: Clone + PartialEq + 'static>(
    s: S,
    ic: Ic,
    (tk, etk, esk): (K, K, K),
    pb: f32,
    m: Memo<Arc<Vec<T>>>,
    id_fn: fn(&T) -> Uuid,
    row_fn: impl Fn(T) -> View + Copy + 'static,
) -> View {
    let emp = computed(move || m.with(|v| v.is_empty()));
    let body = view().flex_1().min_h(px(0.0)).w_full();
    let body = body.child(dynamic(move || {
        if emp.get() {
            return scroll()
                .key("insp-empty")
                .size_full()
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(empty_rail_state(ic, s.t(etk), s.t(esk)))
                .into_element();
        }
        memo_vlist(m, id_fn, row_fn, move |pos, el| {
            view()
                .w_full()
                .px(px(14.0))
                .pt(move || px([0.0, 14.0][(pos.index() == 0) as usize]))
                .pb(px(pb))
                .child(el)
        })
        .key("insp-list")
        .size_full()
        .into_element()
    }));
    simple_panel_shell_raw(s, ic, s.t(tk), body)
}
fn files_panel(s: S) -> View {
    let q1 = Ic::Folder;
    let fm = computed(move || {
        let cid = s.active_channel_id.get();
        Arc::new(
            s.workspace_files
                .get()
                .into_iter()
                .filter(|f| cid.is_nil() || f.channel_id == Some(cid))
                .collect::<Vec<_>>(),
        )
    });
    let q0 = ("filesTitle", "nshFilesEmptyTitle", "nshFilesEmptySub");
    inspector_list_panel(
        s,
        q1,
        q0,
        8.0,
        fm,
        |x| x.id,
        move |f| ws_file_card(s, f, is_touch_or_compact(s), true),
    )
}
fn normalize_notify_level(raw: &str) -> &'static str {
    match raw {
        "all" => "all",
        "mentions" => "mentions",
        "none" | "mute" | "muted" => "none",
        _ => "inherit",
    }
}
fn dm_notify_desc_key(raw: &str) -> K {
    match normalize_notify_level(raw) {
        "all" => "dmNotifyDescAll",
        "mentions" => "dmNotifyDescMentions",
        "none" => "dmNotifyDescNone",
        _ => "dmNotifyDescInherit",
    }
}
fn participant_active_status(p: &ChannelParticipantItem) -> StP {
    if p.status_expires_at
        .is_some_and(|exp| exp <= chrono::Utc::now())
    {
        return None;
    }
    let em = p.status_emoji.as_deref().unwrap_or("").trim();
    let tx = p.status_text.as_deref().unwrap_or("").trim();
    (!em.is_empty() || !tx.is_empty()).then(|| (em.to_string(), tx.to_string()))
}
fn dm_section_hdr(ttl: impl Rx<SS>, trailing: Option<View>) -> View {
    let l = ui_txt(ttl, T::CAPTION, SB, P::ink2()).truncate();
    let mut r = ui_row(8.0).w_full().justify_between().child(l);
    if let Some(tr) = trailing {
        r = r.child(s0(tr));
    }
    r
}
fn dm_hero_1v1_card(s: S, p: VP, cid: Uuid, touch: bool, narrow: bool, card_bg: Col) -> View {
    let peer_memo = computed(move || {
        let me_uid = s.effective_current_user_id();
        let me_name = s.current_user_name.get();
        let ch = s
            .channels
            .with(|cs| cs.iter().find(|c| c.id == cid).cloned());
        let fallback_name = ch
            .as_ref()
            .map_or_else(|| s.tr("directMessages"), |c| c.name.clone());
        let part = ch.as_ref().and_then(|c| {
            c.participants
                .iter()
                .find(|pt| me_uid.map_or_else(|| pt.display_name != me_name, |me| pt.id != me))
                .or_else(|| c.participants.first())
                .cloned()
        });
        let member = s.member_index_memo.with(|ix| {
            part.as_ref()
                .and_then(|pt| ix.by_id(pt.id).cloned())
                .or_else(|| ix.by_name(&fallback_name).cloned())
        });
        let uid = member
            .as_ref()
            .map(|m| m.id)
            .or_else(|| part.as_ref().map(|pt| pt.id));
        let name = member
            .as_ref()
            .map(|m| m.display_name.clone())
            .or_else(|| part.as_ref().map(|pt| pt.display_name.clone()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or(fallback_name);
        let avatar = member
            .as_ref()
            .and_then(|m| m.avatar_url.clone())
            .or_else(|| part.as_ref().and_then(|pt| pt.avatar_url.clone()));
        let title = member
            .as_ref()
            .map(|m| m.title.trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| {
                part.as_ref()
                    .and_then(|pt| pt.title.as_deref())
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(ToOwned::to_owned)
            });
        let role = member.as_ref().map(|m| m.role.clone()).unwrap_or_default();
        let status = member
            .as_ref()
            .and_then(|m| m.active_status())
            .or_else(|| part.as_ref().and_then(participant_active_status));
        (uid, name, avatar, title, role, status)
    });

    view().w_full().child(dynamic(move || {
        let (uid, name, avatar, title, role, status) = peer_memo.get();
        let role_l = role_badge_lbl(s, &role);
        let av = reactive_user_avatar(s, uid, &name, avatar.as_deref(), 52.0, false, uid);
        let mut nm_row = ui_row(6.0).w_full().overflow_hidden().child(
            ui_txt(name.clone(), T::TITLE, BLD, P::ink())
                .line_height(px(22.0))
                .truncate(),
        );
        if let Some(rl) = role_l {
            let chip = view()
                .flex_shrink_0()
                .pad_xy(6.0, 2.0)
                .rounded(px(R::XS))
                .bg(P::amber_soft())
                .child(ui_txt(rl, T::MICRO, SB, P::amber_text()));
            nm_row = nm_row.child(chip);
        }
        let is_on = move || uid.is_some_and(|u| s.watch_user_online(u));
        let dot = view()
            .flex_shrink_0()
            .wh(7.0, 7.0)
            .rounded(px(R::FULL))
            .bg(move || [P::ink4(), P::green_dot()][is_on() as usize]);
        let on_lbl = text(move || s.t(["offline", "online"][is_on() as usize]))
            .text_size(px(T::CAPTION))
            .font_weight(MED)
            .text_color(move || [P::ink3(), P::green()][is_on() as usize]);
        let pres_row = ui_row(5.0).flex_wrap().c2(dot, on_lbl);
        let meta_row = append_sender_badges(pres_row, uid, &title, &status);
        let top = ui_row(12.0)
            .w_full()
            .items_center()
            .c2(s0(av), grow_col(4.0).overflow_hidden().c2(nm_row, meta_row));

        let nm_prof = name.clone();
        let b_prof = oarchat_button(
            "dm-settings-view-profile",
            s.t("dmViewProfile"),
            V::Secondary,
            p,
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                if let Some(u) = uid {
                    s.overlay.set(Some(AO::MemberProfile(u)));
                } else {
                    s.open_member_profile(None, &nm_prof);
                }
            },
        )
        .w_full();
        let nm_copy = name.clone();
        let b_copy = oarchat_button(
            "dm-settings-copy-handle",
            s.t("dmCopyHandle"),
            V::Secondary,
            p,
            move || {
                let handle = format!("@{nm_copy}");
                let toast = s.tr_args("dmCopiedHandleToast", &[("name", &nm_copy)]);
                copy_toast(s, handle, toast);
            },
        )
        .w_full();
        let actions = if narrow {
            ui_col(8.0).w_full().c2(b_prof, b_copy)
        } else {
            half_pair(b_prof, b_copy)
        };
        let pad = if touch { 16.0 } else { 14.0 };
        boxed(R::LG, card_bg, P::line())
            .test_id("dm-settings-hero")
            .w_full()
            .p(px(pad))
            .flex_col()
            .gap(px(12.0))
            .c2(top, actions)
    }))
}
fn dm_hero_group_card(s: S, p: VP, cid: Uuid, narrow: bool, card_bg: Col) -> View {
    let ch_m = computed(move || {
        s.channels
            .with(|cs| cs.iter().find(|c| c.id == cid).cloned())
    });
    let live_nm = computed(move || {
        ch_m.with(|c| {
            c.as_ref()
                .map_or_else(|| s.tr("directMessages"), |x| x.name.clone())
        })
    });
    let ed_nm = lsig(live_nm);
    let parts_m = computed(move || {
        ch_m.with(|c| {
            c.as_ref()
                .map(|x| x.participants.clone())
                .unwrap_or_default()
        })
    });

    let av_cluster = view().flex_shrink_0().child(dynamic(move || {
        let parts = parts_m.get();
        if parts.len() >= 2 {
            let p0 = &parts[0];
            let p1 = &parts[1];
            let a0 = view()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .child(reactive_avatar(
                    s,
                    &p0.display_name,
                    p0.avatar_url.as_deref(),
                    32.0,
                    false,
                    None,
                ));
            let a1 = view()
                .absolute()
                .bottom(px(0.0))
                .right(px(0.0))
                .rounded(px(R::SM + 2.0))
                .border_2()
                .border_color(card_bg)
                .bg(card_bg)
                .child(reactive_avatar(
                    s,
                    &p1.display_name,
                    p1.avatar_url.as_deref(),
                    32.0,
                    false,
                    None,
                ));
            view()
                .key("dm-group-av-pair")
                .relative()
                .flex_shrink_0()
                .wh(52.0, 46.0)
                .c2(a0, a1)
        } else {
            icon_tile(44.0, R::MD, Ic::Users, 20.0, P::ink2(), false).key("dm-group-av-fallback")
        }
    }));

    let ttl_el = ui_heading(
        move || SharedString::from(live_nm.get()),
        T::TITLE,
        P::ink(),
    )
    .font_weight(BLD)
    .line_height(px(22.0))
    .truncate();
    let sum_el = txt(
        move || {
            parts_m.with(|parts| {
                let total_str = parts.len().to_string();
                let on = parts.iter().filter(|pt| s.watch_user_online(pt.id)).count();
                SharedString::from(s.tr_args(
                    "dmGroupOnlineSummary",
                    &[("total", &total_str), ("online", &on.to_string())],
                ))
            })
        },
        T::CAPTION,
        P::ink3(),
    )
    .tabular_nums()
    .truncate();
    let top = ui_row(12.0).w_full().items_center().c2(
        s0(av_cluster),
        grow_col(3.0).overflow_hidden().c2(ttl_el, sum_el),
    );

    let lbl_row = ui_row(8.0).w_full().justify_between().c2(
        ui_txt(s.t("dmGroupNameLabel"), T::MICRO, SB, P::ink3()),
        ch_counter(ed_nm, CH_MAX_NAME),
    );
    let inp = oarchat_input(
        "dm-settings-group-name-input",
        ed_nm,
        s.t("dmGroupNamePlaceholder"),
        p,
        false,
    );
    let is_dirty_valid = computed(move || {
        let draft = ed_nm.get();
        let trimmed = draft.trim();
        let live = live_nm.get();
        !trimmed.is_empty() && trimmed.chars().count() <= CH_MAX_NAME && trimmed != live.trim()
    });
    let save_bar = when(
        move || is_dirty_valid.get(),
        move || {
            let b_reset = oarchat_button(
                "dm-settings-group-name-cancel",
                s.t("cancel"),
                V::Ghost,
                p,
                move || ed_nm.set(live_nm.get_untracked()),
            );
            let make_save = move |full_w: bool| {
                let wrap = view().child(dynamic(move || {
                    let save_var = if s.overlay.get().is_some()
                        || s.inline_editing_message_id.get().is_some()
                    {
                        V::Secondary
                    } else {
                        V::Primary
                    };
                    let btn = oarchat_button(
                        "dm-settings-group-name-save",
                        s.t("saveChanges"),
                        save_var,
                        p,
                        move || {
                            let next = ed_nm.get_untracked().trim().to_string();
                            if !next.is_empty() && next.chars().count() <= CH_MAX_NAME {
                                ext::update_live_channel(s, cid, Some(next), None, None);
                            }
                        },
                    );
                    if full_w { btn.w_full() } else { btn }
                }));
                if full_w { wrap.w_full() } else { wrap }
            };
            if narrow {
                ui_col(8.0)
                    .w_full()
                    .pt(px(2.0))
                    .c2(make_save(true), b_reset.w_full())
            } else {
                ui_row(8.0)
                    .w_full()
                    .justify_end()
                    .pt(px(2.0))
                    .c2(b_reset, make_save(false))
            }
        },
    );
    let editor = ui_col(6.0).w_full().c3(lbl_row, inp, save_bar);

    boxed(R::LG, card_bg, P::line())
        .test_id("dm-settings-hero")
        .w_full()
        .p(px(14.0))
        .flex_col()
        .gap(px(12.0))
        .c2(top, editor)
}
fn collect_dm_shared_files(s: S, cid: Uuid) -> Vec<WFile> {
    let mut out: Vec<WFile> = s.workspace_files.with(|fs| {
        fs.iter()
            .filter(|f| f.channel_id == Some(cid))
            .cloned()
            .collect()
    });
    let mut seen: std::collections::HashSet<Uuid> = out.iter().map(|f| f.id).collect();
    s.messages.with(|ms| {
        for m in ms.iter().rev() {
            if m.channel_id != cid || m.attachments.is_empty() {
                continue;
            }
            for a in &m.attachments {
                if seen.insert(a.id) {
                    out.push(WorkspaceFileItem {
                        id: a.id,
                        name: a.name.clone(),
                        mime: a.mime.clone(),
                        size_bytes: a.size_bytes,
                        created_at: m.created_at,
                        uploader_id: m.sender_id,
                        uploader: m.sender_name.clone(),
                        uploader_avatar_url: m.sender_avatar_url.clone(),
                        channel_id: Some(cid),
                        channel_kind: Some("dm".into()),
                        channel_name: String::new(),
                        message_id: Some(m.id),
                        parent_id: m.parent_id,
                    });
                }
            }
        }
    });
    out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    out
}
fn dm_quick_strip(s: S, cid: Uuid, touch: bool, narrow: bool) -> View {
    let counts = computed(move || {
        let pins = s.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .map_or(0usize, |c| c.pinned_count as usize)
        });
        let files = collect_dm_shared_files(s, cid).len();
        let mut thread_ids = std::collections::HashSet::new();
        s.threads_list.with(|ts| {
            for t in ts {
                if t.channel_id == cid && t.parent_id.is_none() && t.reply_count > 0 {
                    thread_ids.insert(t.id);
                }
            }
        });
        s.messages.with(|ms| {
            for m in ms {
                if m.channel_id == cid && m.parent_id.is_none() && m.reply_count > 0 {
                    thread_ids.insert(m.id);
                }
            }
        });
        (pins, files, thread_ids.len())
    });

    let tile = move |tid: K, ic: Ic, lk: K, bdg: Box<dyn Fn() -> usize>, cb: Box<dyn Fn()>| {
        let b = ui_pressable(tid, cb)
            .w_full()
            .min_h(px(if touch { 58.0 } else { 54.0 }))
            .pad_xy(6.0, 8.0)
            .rounded(px(R::MD))
            .bg(P::surface())
            .bdr(P::line())
            .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
            .active(|st| st.opacity(0.84).scale(0.98))
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(5.0));
        let top_ic = view()
            .relative()
            .row_c()
            .justify_center()
            .gap(px(4.0))
            .child(ico(ic, if touch { 17.0 } else { 16.0 }, P::ink2()))
            .child(dynamic(move || {
                let n = bdg();
                if n == 0 {
                    return view();
                }
                let lbl = if n > 99 { "99+".into() } else { n.to_string() };
                view()
                    .flex_shrink_0()
                    .h(px(16.0))
                    .px(px(5.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .center()
                    .child(ui_txt(lbl, 11.0, SB, P::ink3()).tabular_nums())
            }));
        let lbl = ui_txt(
            s.t(lk),
            if touch { T::CAPTION } else { T::MICRO },
            MED,
            P::ink2(),
        )
        .line_height(px(if touch {
            T::CAPTION_LINE_HEIGHT_PX
        } else {
            T::MICRO_LINE_HEIGHT_PX
        }))
        .max_w(relative(1.0))
        .truncate();
        b.c2(top_ic, lbl)
    };

    let t_search = tile(
        "dm-settings-quick-search",
        Ic::Search,
        "dmQuickSearch",
        Box::new(|| 0),
        Box::new(move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.open_command_palette_in_channel(cid);
        }),
    );
    let t_pinned = tile(
        "dm-settings-quick-pinned",
        Ic::Pin,
        "dmQuickPinned",
        Box::new(move || counts.get().0),
        Box::new(move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.open_pinned_panel();
        }),
    );
    let t_files = tile(
        "dm-settings-quick-files",
        Ic::Folder,
        "dmQuickFiles",
        Box::new(move || counts.get().1),
        Box::new(move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.open_workspace_files(Some(cid));
        }),
    );
    let t_threads = tile(
        "dm-settings-quick-threads",
        Ic::Threads,
        "dmQuickThreads",
        Box::new(move || counts.get().2),
        Box::new(move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            batch(|| {
                s.right_panel.set(RP::None);
                s.threads_channel_filter.set(Some(cid));
                if s.viewport_flags_memo.get_untracked().is_compact_shell {
                    s.mobile_chat_open.set(false);
                    s.mobile_tab.set(MobileTab::Threads);
                } else {
                    s.rail_view.set(RV::Threads);
                }
            });
            if s.is_live_connected_untracked() {
                live_api::fetch_threads(s);
            }
        }),
    );

    if narrow {
        ui_col(8.0)
            .test_id("dm-settings-quick-strip")
            .w_full()
            .c2(half_pair(t_search, t_pinned), half_pair(t_files, t_threads))
    } else {
        ui_row(6.0).test_id("dm-settings-quick-strip").w_full().c4(
            flex1().child(t_search),
            flex1().child(t_pinned),
            flex1().child(t_files),
            flex1().child(t_threads),
        )
    }
}
fn dm_notify_section(s: S, cid: Uuid, touch: bool) -> View {
    let live_ntf = computed(move || {
        s.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .map_or("inherit", |c| normalize_notify_level(&c.notify_level))
        })
    });
    let opts: [(&'static str, Ic, K); 4] = [
        ("inherit", Ic::Bell, "settingsNotificationsLevelDefault"),
        ("all", Ic::Bell, "settingsNotificationsLevelAll"),
        ("mentions", Ic::At, "settingsNotificationsLevelMentions"),
        ("none", Ic::BellOff, "settingsNotificationsLevelNone"),
    ];

    let body = if touch {
        let mut card = boxed(R::MD, P::surface(), P::line())
            .w_full()
            .overflow_hidden()
            .flex_col();
        for (idx, (lvl, ic, lk)) in opts.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(view().w_full().px(px(14.0)).child(ui_divider()));
            }
            let is_mute = lvl == "none";
            let sel = computed(move || live_ntf.get() == lvl);
            let row = ui_pressable(&format!("dm-settings-notify-{lvl}"), move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.set_channel_notify_level(cid, lvl);
            });
            let row = with_row_press_feedback(row.w_full().min_h(px(48.0)).pad_xy(14.0, 10.0), s)
                .row_btw()
                .gap(px(10.0));
            let ic_el = ico(ic, 16.0, move || {
                if !sel.get() {
                    P::ink3()
                } else if is_mute {
                    P::amber_text()
                } else {
                    P::accent()
                }
            });
            let lbl_el = text(s.t(lk))
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(MED)
                .text_color(move || {
                    if !sel.get() {
                        P::ink()
                    } else if is_mute {
                        P::amber_text()
                    } else {
                        P::accent()
                    }
                })
                .truncate();
            let left = grow_row(10.0).overflow_hidden().c2(s0(ic_el), lbl_el);
            let chk = when(
                move || sel.get(),
                move || {
                    s0(ico(
                        Ic::Check,
                        16.0,
                        if is_mute {
                            P::amber_text()
                        } else {
                            P::accent()
                        },
                    ))
                },
            );
            card = card.child(row.c2(left, chk));
        }
        card
    } else {
        let chip = move |lvl: &'static str, ic: Ic, lk: K| {
            let is_mute = lvl == "none";
            let sel = computed(move || live_ntf.get() == lvl);
            let b = ui_pressable(&format!("dm-settings-notify-{lvl}"), move || {
                s.set_channel_notify_level(cid, lvl);
            })
            .w_full()
            .min_h(px(36.0))
            .pad_xy(10.0, 6.0)
            .rounded(px(R::MD))
            .border_1()
            .bg(move || {
                if !sel.get() {
                    P::surface()
                } else if is_mute {
                    P::amber_soft()
                } else {
                    P::accent_soft()
                }
            })
            .border_color(move || {
                if !sel.get() {
                    P::line()
                } else if is_mute {
                    P::amber_border()
                } else {
                    P::accent_border()
                }
            })
            .hover(move |st| {
                st.bg(move || {
                    if !sel.get() {
                        P::subtle()
                    } else if is_mute {
                        P::amber_soft()
                    } else {
                        P::accent_soft()
                    }
                })
            })
            .active(|st| st.opacity(0.84))
            .row_c()
            .gap(px(6.0));
            let ic_el = ico(ic, 13.5, move || {
                if !sel.get() {
                    P::ink3()
                } else if is_mute {
                    P::amber_text()
                } else {
                    P::accent()
                }
            });
            let lbl = text(s.t(lk))
                .text_size(px(T::CAPTION))
                .font_weight(MED)
                .text_color(move || {
                    if !sel.get() {
                        P::ink2()
                    } else if is_mute {
                        P::amber_text()
                    } else {
                        P::accent()
                    }
                })
                .truncate();
            b.c2(s0(ic_el), lbl)
        };
        let c0 = chip(opts[0].0, opts[0].1, opts[0].2);
        let c1 = chip(opts[1].0, opts[1].1, opts[1].2);
        let c2 = chip(opts[2].0, opts[2].1, opts[2].2);
        let c3 = chip(opts[3].0, opts[3].1, opts[3].2);
        ui_col(6.0)
            .w_full()
            .c2(half_pair(c0, c1), half_pair(c2, c3))
    };

    let desc = txt(
        move || SharedString::from(s.tr(dm_notify_desc_key(live_ntf.get()))),
        T::MICRO,
        P::ink3(),
    )
    .test_id("dm-settings-notify-desc")
    .line_height(px(16.0));

    ui_col(8.0)
        .test_id("dm-settings-notify-section")
        .w_full()
        .c3(
            dm_section_hdr(s.t("channelSettingsNotificationsSection"), None),
            body,
            desc,
        )
}
fn dm_participants_section(s: S, cid: Uuid, touch: bool) -> View {
    let parts_memo = computed(move || {
        s.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .map(|c| c.participants.clone())
                .unwrap_or_default()
        })
    });
    view().w_full().child(dynamic(move || {
        let parts = parts_memo.get();
        if parts.is_empty() {
            return view().key("dm-parts-empty");
        }
        let me_uid = s.effective_current_user_id();
        let hdr_lbl = s.tr_args(
            "dmParticipantsSection",
            &[("count", &parts.len().to_string())],
        );
        let mut card = boxed(R::MD, P::surface(), P::line())
            .w_full()
            .overflow_hidden()
            .flex_col();
        for (idx, pt) in parts.into_iter().enumerate() {
            let pid = pt.id;
            if idx > 0 {
                card = card.child(
                    view()
                        .key(format!("dm-part-div-{pid}"))
                        .w_full()
                        .px(px(14.0))
                        .child(ui_divider()),
                );
            }
            let mem = s.member_index_memo.with(|ix| ix.by_id(pid).cloned());
            let name = mem
                .as_ref()
                .map(|m| m.display_name.clone())
                .unwrap_or_else(|| pt.display_name.clone());
            let av_url = mem
                .as_ref()
                .and_then(|m| m.avatar_url.clone())
                .or_else(|| pt.avatar_url.clone());
            let role_l = mem.as_ref().and_then(|m| role_badge_lbl(s, &m.role));
            let ttl_t = mem
                .as_ref()
                .map(|m| m.title.trim().to_string())
                .filter(|t| !t.is_empty())
                .or_else(|| {
                    pt.title
                        .as_deref()
                        .map(str::trim)
                        .filter(|t| !t.is_empty())
                        .map(ToOwned::to_owned)
                });
            let is_me = me_uid == Some(pid);
            let av = reactive_user_avatar(
                s,
                Some(pid),
                &name,
                av_url.as_deref(),
                32.0,
                false,
                Some(pid),
            );
            let mut nm_row = ui_row(5.0)
                .overflow_hidden()
                .child(ui_txt(name, T::SUBHEAD, SB, P::ink()).truncate());
            if is_me {
                nm_row = nm_row.child(oarchat_badge(s.t("settingsMembersYou"), false));
            }
            if let Some(rl) = role_l {
                nm_row = nm_row.child(
                    view()
                        .flex_shrink_0()
                        .pad_xy(6.0, 1.5)
                        .rounded(px(R::XS))
                        .bg(P::amber_soft())
                        .child(ui_txt(rl, T::MICRO, SB, P::amber_text())),
                );
            }
            let on_t = text(move || s.t(["offline", "online"][s.watch_user_online(pid) as usize]))
                .text_size(px(T::MICRO))
                .text_color(move || [P::ink3(), P::green()][s.watch_user_online(pid) as usize]);
            let mut sub = ui_row(5.0).overflow_hidden().child(on_t);
            if let Some(tl) = ttl_t {
                sub = sub.child(ms::render_sender_title_badge(Some(pid), Some(tl.as_str())));
            }
            let left = grow_row(10.0)
                .overflow_hidden()
                .c2(s0(av), grow_col(2.0).overflow_hidden().c2(nm_row, sub));
            let row = ui_pressable(&format!("dm-settings-participant-{pid}"), move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(Some(AO::MemberProfile(pid)));
            })
            .key(format!("dm-part-{pid}"));
            let row = with_row_press_feedback(
                row.w_full()
                    .min_h(px(if touch { 52.0 } else { 46.0 }))
                    .pad_xy(12.0, 8.0),
                s,
            )
            .row_btw()
            .gap(px(8.0))
            .c2(left, s0(ico(Ic::ChevronRight, 15.0, P::ink4())));
            card = card.child(row);
        }
        ui_col(8.0)
            .key("dm-parts-body")
            .test_id("dm-settings-participants")
            .w_full()
            .c2(dm_section_hdr(hdr_lbl, None), card)
    }))
}
fn dm_shared_media_section(s: S, cid: Uuid, touch: bool, narrow: bool) -> View {
    let files_memo = computed(move || Arc::new(collect_dm_shared_files(s, cid)));
    view().w_full().child(dynamic(move || {
        let files = files_memo.get();
        if files.is_empty() {
            return view();
        }
        let total = files.len();
        let all_lbl = s.tr_args("dmViewAllFiles", &[("count", &total.to_string())]);
        let all_btn = ui_pressable("dm-settings-view-all-files", move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.open_workspace_files(Some(cid));
        })
        .min_h(px(if touch { 36.0 } else { 24.0 }))
        .px(px(6.0))
        .rounded(px(R::SM))
        .hov_sub()
        .center()
        .child(ui_txt(all_lbl, T::CAPTION, MED, P::accent()));

        let make_tile = |idx: usize, f: WFile| {
            let badge = att::file_badge_style(&f.name, &f.mime);
            let sz_fmt = att::format_file_size(f.size_bytes);
            let emblem = crate::files_view::render_file_thumbnail_square(s, &f, &badge, 34.0);
            let fn_el = ui_txt(f.name.clone(), T::CAPTION, SB, P::ink()).truncate();
            let meta_el = txt(
                format!("{} \u{00B7} {sz_fmt}", badge.short_label),
                11.0,
                P::ink3(),
            )
            .tabular_nums()
            .truncate();
            let info = grow_col(1.5).overflow_hidden().c2(fn_el, meta_el);
            let f_open = f;
            ui_pressable(&format!("dm-settings-media-tile-{idx}"), move || {
                crate::files_view::open_file_preview(s, &f_open);
            })
            .w_full()
            .min_h(px(if touch { 52.0 } else { 48.0 }))
            .pad_xy(10.0, 8.0)
            .rounded(px(R::MD))
            .bg(P::surface())
            .bdr(P::line())
            .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
            .active(|st| st.opacity(0.84))
            .row_c()
            .gap(px(8.0))
            .overflow_hidden()
            .c2(emblem, info)
        };

        let preview: Vec<View> = files
            .iter()
            .take(4)
            .cloned()
            .enumerate()
            .map(|(i, f)| make_tile(i, f))
            .collect();
        let grid = if narrow {
            preview
                .into_iter()
                .fold(ui_col(6.0).w_full(), |col, t| col.child(t))
        } else {
            let mut rows = ui_col(6.0).w_full();
            let mut iter = preview.into_iter();
            while let Some(a) = iter.next() {
                if let Some(b) = iter.next() {
                    rows = rows.child(half_pair(a, b));
                } else {
                    rows = rows.child(a);
                }
            }
            rows
        };

        ui_col(8.0).test_id("dm-settings-shared-media").w_full().c2(
            dm_section_hdr(s.t("dmSharedMediaSection"), Some(all_btn)),
            grid,
        )
    }))
}
fn dm_tools_section(s: S, cid: Uuid, is_group: bool, touch: bool) -> View {
    let dm_order_memo = computed(move || {
        let (cat_id, dms) = s.resolved_dm_section();
        let is_first = dms.first().is_some_and(|c| c.id == cid);
        (cat_id, is_first)
    });
    let ch_state_memo = computed(move || {
        s.channels.with(|cs| {
            cs.iter().find(|c| c.id == cid).map_or_else(
                || (false, String::new()),
                |c| (c.unread_count > 0 || c.mention_count > 0, c.name.clone()),
            )
        })
    });
    let cdiv = || view().w_full().px(px(14.0)).child(ui_divider());

    let pin_top_row = dynamic(move || {
        let (dm_cat_id, is_first) = dm_order_memo.get();
        let ic = if is_first { Ic::Check } else { Ic::ArrowUp };
        let fg = if is_first { P::green() } else { P::ink2() };
        let sub = s.t(if is_first {
            "dmPinTopAlreadySub"
        } else {
            "dmPinTopSub"
        });
        let z0 = ui_txt(
            s.t("dmPinTopTitle"),
            [13.0, 14.0][touch as usize],
            SB,
            P::ink(),
        )
        .truncate();
        let z1 = txt(sub, T::MICRO, if is_first { P::green() } else { P::ink3() }).truncate();
        let info = grow_col(2.0).overflow_hidden().c2(z0, z1);
        let tile = icon_tile(34.0, R::SM, ic, 15.0, fg, false);
        let left = grow_row(12.0).overflow_hidden().c2(tile, info);
        let r = ui_pressable("dm-settings-pin-top", move || {
            if !is_first {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                ext::move_channel_to_category_at(s, cid, dm_cat_id, Some(0));
                s.toast_ok("dmPinTopToast");
            }
        })
        .w_full()
        .min_h(px([52.0, 56.0][touch as usize]))
        .pad_xy(14.0, 10.0)
        .hov_sub()
        .row_btw()
        .gap(px(10.0))
        .child(left);
        if is_first {
            r
        } else {
            r.child(s0(ico(Ic::ChevronRight, 16.0, P::ink4())))
        }
    });

    let mark_read_row = dynamic(move || {
        let (has_unread, _) = ch_state_memo.get();
        let sub = s.tr(if has_unread {
            "dmMarkReadUnreadSub"
        } else {
            "dmMarkReadDoneSub"
        });
        tool_row(
            "dm-settings-mark-read",
            touch,
            Ic::CheckCircle,
            s.tr("dmMarkReadTitle"),
            sub,
            false,
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                ext::mark_channel_read_live(s, cid);
                s.toast_ok("dmMarkReadToast");
            },
        )
    });

    let export_row = tool_row(
        "dm-settings-export",
        touch,
        Ic::Download,
        s.tr("dmExportMenu"),
        s.tr("dmExportSub"),
        true,
        move || {
            let name = s.channels.with_untracked(|cs| {
                cs.iter()
                    .find(|c| c.id == cid)
                    .map(|c| c.name.clone())
                    .unwrap_or_default()
            });
            s.overlay.set(Some(AO::ExportChannel {
                channel_id: cid,
                name,
            }));
        },
    );

    let mut card = boxed(R::MD, P::surface(), P::line())
        .w_full()
        .overflow_hidden()
        .flex_col()
        .c2(pin_top_row, cdiv())
        .c2(mark_read_row, cdiv())
        .child(export_row);

    if is_group {
        let copy_row = dynamic(move || {
            let (_, live_name) = ch_state_memo.get();
            let payload = live_name.clone();
            tool_row(
                "dm-settings-copy-group-name",
                touch,
                Ic::Copy,
                s.tr("dmCopyGroupNameTitle"),
                live_name,
                false,
                move || {
                    copy_toast(s, payload.clone(), s.tr("dmCopiedGroupNameToast"));
                },
            )
        });
        card = card.c2(cdiv(), copy_row);
    }

    let hide_row = tool_row(
        "dm-settings-hide",
        touch,
        Ic::EyeOff,
        s.tr("dmHideTitle"),
        s.tr("dmHideSub"),
        false,
        move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            ext::hide_direct_channel_live(s, cid);
        },
    );
    card = card.c2(cdiv(), hide_row);

    ui_col(8.0)
        .test_id("dm-settings-tools")
        .w_full()
        .c2(dm_section_hdr(s.t("dmToolsSection"), None), card)
}
fn dm_danger_section(s: S, cid: Uuid, is_group: bool, touch: bool) -> View {
    let latest_name = move || {
        s.channels.with_untracked(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .map_or_else(|| s.tr("directMessages"), |c| c.name.clone())
        })
    };
    let cdiv = || view().w_full().px(px(14.0)).child(ui_divider());
    let row_min_h = if touch { 56.0 } else { 52.0 };
    let clear_row = ch_danger_touch_row(
        "dm-settings-clear-history",
        Ic::Trash,
        s.tr("dmClearHistoryTitle"),
        s.tr("dmClearHistorySub"),
        move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.overlay.set(Some(AO::ConfirmClearDmHistory {
                channel_id: cid,
                name: latest_name(),
            }));
        },
    )
    .min_h(px(row_min_h));

    let mut card = boxed(R::MD, P::surface(), P::red_soft())
        .w_full()
        .overflow_hidden()
        .flex_col()
        .child(clear_row);

    if is_group {
        let leave_row = ch_danger_touch_row(
            "dm-settings-leave-group",
            Ic::LogOut,
            s.tr("dmLeaveGroupTitle"),
            s.tr("dmLeaveGroupSub"),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(Some(AO::ConfirmLeaveGroupDm {
                    channel_id: cid,
                    name: latest_name(),
                }));
            },
        )
        .min_h(px(row_min_h));
        card = card.c2(cdiv(), leave_row);
    }

    ui_col(8.0)
        .test_id("dm-settings-danger-section")
        .w_full()
        .c2(
            ui_txt(s.t("dmManageSection"), T::CAPTION, SB, P::red()),
            card,
        )
}
fn dm_policy_note(s: S, is_group: bool) -> View {
    let key = if is_group {
        "dmPolicyGroupNotice"
    } else {
        "dmPolicy1v1Notice"
    };
    boxed(R::MD, P::subtle(), P::line())
        .test_id("dm-settings-policy-note")
        .w_full()
        .pad_xy(12.0, 10.0)
        .flex_row()
        .items_start()
        .gap(px(8.0))
        .c2(
            s0(view().pt(px(1.5)).child(ico(Ic::Lock, 13.5, P::ink3()))),
            txt(s.t(key), T::MICRO, P::ink3())
                .line_height(px(17.0))
                .flex_1()
                .min_w(px(0.0)),
        )
}
fn channel_settings_panel(s: S) -> View {
    let shell_key = computed(move || {
        let cid = s.active_channel_id.get();
        let (is_dm, is_group) = s.channels.with(|cs| {
            cs.iter()
                .find(|c| c.id == cid)
                .map_or((false, false), |c| (c.kind == "dm", c.is_group_direct()))
        });
        let flags = s.viewport_flags_memo.get();
        let narrow = s.viewport.get().width < 360.0;
        let loc = s.locale.get();
        (
            cid,
            is_dm,
            is_group,
            flags.is_compact_shell,
            flags.is_touch_or_compact,
            narrow,
            loc,
        )
    });

    let hdr_left = dynamic(move || {
        let (_, is_dm, is_group, compact, _, _, _) = shell_key.get();
        let (ic, tk) = if is_group {
            (Ic::Users, "groupDmSettingsTitle")
        } else if is_dm {
            (Ic::User, "dmDetailsTitle")
        } else {
            (Ic::Sliders, "channelSettingsTitle")
        };
        let u0 = ui_txt(
            s.t(tk),
            if compact { T::TITLE } else { T::BODY_DESKTOP },
            BLD,
            P::ink(),
        )
        .line_height(px(if compact { 20.0 } else { 18.0 }))
        .truncate();
        if compact {
            grow_row(7.0).overflow_hidden().child(u0)
        } else {
            grow_row(8.0)
                .overflow_hidden()
                .c2(s0(ico(ic, 15.0, P::ink2())), u0)
        }
    });
    let compact_init = s.viewport_flags_memo.get_untracked().is_compact_shell;
    let hdr_right = if compact_init {
        view()
    } else {
        right_panel_close_btn(s)
    };
    let hdr = inspector_hdr(
        s,
        grow_row(0.0).overflow_hidden().child(hdr_left),
        hdr_right,
    );

    let body = dynamic(move || {
        let (cid, is_dm, is_group, compact, touch, narrow, _) = shell_key.get();
        let p = s.viewport.get_untracked();
        if !is_dm {
            let nm = s.channels.with_untracked(|cs| {
                cs.iter()
                    .find(|c| c.id == cid)
                    .map_or_else(|| s.tr("authAmbientChannelName"), |c| c.name.clone())
            });
            let ttl = format!("#{nm}");
            let u0 = ui_txt(ttl, T::TITLE, SB, P::ink());
            let card = subtle_box(12.0, R::MD)
                .flex_col()
                .gap(px(6.0))
                .c2(u0, txt(s.t("channelSettingsTitle"), T::CAPTION, P::ink3()));
            let mut col = ui_col(14.0).p(px(14.0)).child(card);
            if !cid.is_nil() {
                let q2 = s.t("channelSettingsMenu");
                let q1 = move || {
                    s.right_panel.set(RP::None);
                    s.open_channel_settings(cid);
                };
                col = col.child(oarchat_button(
                    "ch-settings-open-modal",
                    q2,
                    V::Secondary,
                    p,
                    q1,
                ));
            }
            return col;
        }
        let hero_bg = if compact { P::surface() } else { P::subtle() };
        let hero = if is_group {
            dm_hero_group_card(s, p, cid, narrow, hero_bg)
        } else {
            dm_hero_1v1_card(s, p, cid, touch, narrow, hero_bg)
        };
        let mut col = ui_col(16.0)
            .test_id("dm-settings-panel-body")
            .w_full()
            .pt(px(14.0))
            .px(px(14.0))
            .pb(move || {
                let kb = keyboard_height().0.max(0.0);
                let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
                px(kb + sb + 24.0)
            })
            .c3(
                hero,
                dm_quick_strip(s, cid, touch, narrow),
                dm_notify_section(s, cid, touch),
            );
        if is_group {
            col = col.child(dm_participants_section(s, cid, touch));
        }
        col.c4(
            dm_shared_media_section(s, cid, touch, narrow),
            dm_tools_section(s, cid, is_group, touch),
            dm_danger_section(s, cid, is_group, touch),
            dm_policy_note(s, is_group),
        )
    });

    let sc = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(if compact_init {
            P::canvas()
        } else {
            P::surface()
        })
        .pl(move || {
            if s.viewport_flags_memo.get().is_compact_shell {
                px(s.viewport_chrome_memo.get().safe_left)
            } else {
                px(0.0)
            }
        })
        .pr(move || {
            if s.viewport_flags_memo.get().is_compact_shell {
                px(s.viewport_chrome_memo.get().safe_right)
            } else {
                px(0.0)
            }
        })
        .child(
            scroll()
                .size_full()
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(view().w_full().child(body)),
        );

    view()
        .test_id("right-inspector-panel")
        .size_full()
        .flex_col()
        .c2(hdr, sc)
}
fn simple_panel_shell_raw(s: S, ic: Ic, ttl: K, body: View) -> View {
    let compact = s.viewport_flags_memo.get_untracked().is_compact_shell;
    let u0 = ui_txt(
        ttl,
        if compact { T::TITLE } else { T::BODY_DESKTOP },
        BLD,
        P::ink(),
    )
    .line_height(px(if compact { 20.0 } else { 18.0 }))
    .truncate();
    let (left, right) = if compact {
        (grow_row(7.0).overflow_hidden().child(u0), view())
    } else {
        (
            grow_row(8.0)
                .overflow_hidden()
                .c2(s0(ico(ic, 15.0, P::ink2())), u0),
            right_panel_close_btn(s),
        )
    };
    let hdr = inspector_hdr(s, left, right);
    let body_wrap = if compact {
        view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .pl(move || px(s.viewport_chrome_memo.get().safe_left))
            .pr(move || px(s.viewport_chrome_memo.get().safe_right))
            .child(body)
    } else {
        body
    };
    let u1 = view().test_id("right-inspector-panel").size_full();
    u1.flex_col().c2(hdr, body_wrap)
}
const CH_MAX_NAME: usize = 80;
const CH_MAX_TOPIC: usize = 200;
#[derive(Clone, Copy)]
struct ChCtx {
    cx: Cx,
    cid: Uuid,
    touch: bool,
    stacked: bool,
    is_def: bool,
    can_mng: bool,
    live_ntf: Memo<String>,
    ed_nm: LinkedSignal<String>,
    ed_tp: LinkedSignal<String>,
    ed_prv: LinkedSignal<bool>,
    sel_cat: LinkedSignal<Option<Uuid>>,
    cat_open: Signal<bool>,
    cat_nm: Signal<String>,
}
fn ch_counter(sig: LSig<String>, max_l: usize) -> AE {
    let u0 = text(move || format!("{} / {max_l}", sig.get().chars().count()));
    let u0 = u0.tabular_nums().text_size(px(11.0));
    let u2 = u0;
    let u2 =
        u2.text_color(move || [P::ink3(), P::red()][(sig.get().chars().count() > max_l) as usize]);
    u2.into_element()
}
fn ch_readonly_tab(c: ChCtx, orig_nm: &str, orig_tp: &str, ro_prv: bool, cat_picker: View) -> View {
    let (q1, s, cx) = ("channel-settings-readonly-copy", c.cx.s, c.cx);
    let hdl = if ro_prv {
        orig_nm.to_string()
    } else {
        format!("#{orig_nm}")
    };
    let (tp, hdl_cb) = (orig_tp.trim().to_string(), hdl.clone());
    let (has_tp, tp_cb) = (!tp.is_empty(), tp.clone());
    let tp_disp = if has_tp {
        tp
    } else {
        s.tr("channelSettingsTopicEmpty")
    };
    let srow = |lk: K, val: Text, btn: Option<View>| {
        let u0 = ui_txt(s.t(lk), T::MICRO, MED, P::ink3());
        let col = grow_col(4.0).c2(u0, val);
        let r = view().w_full().pad_xy(14.0, 12.0).flex_row().items_start();
        let r = r.justify_between().gap(px(10.0)).child(col);
        if let Some(b) = btn { r.child(s0(b)) } else { r }
    };
    let q0 = move || {
        copy_toast(s, hdl_cb.clone(), s.tr("channelSettingsCopyNameSuccess"));
    };
    let nm_b = cx.btn(q1, "copyChannelName", V::Ghost, q0);
    let tp_b = has_tp.then(|| {
        let q3 = "channel-settings-readonly-copy-topic";
        let q2 = move || {
            copy_toast(s, tp_cb.clone(), s.tr("copiedTopicToast"));
        };
        cx.btn(q3, "copyChannelTopic", V::Ghost, q2)
    });
    let q4 = ui_txt(hdl, 14.0, SB, P::ink()).truncate();
    let nm_row = srow("channelName", q4, Some(nm_b));
    let q5 = txt(tp_disp, 13.0, [P::ink3(), P::ink()][has_tp as usize]);
    let (tp_row, p_i) = (srow("channelSettingsTopicLabel", q5, tp_b), ro_prv as usize);
    let q6 = s.t(["channelSettingsPublicBadge", "channelSettingsPrivateBadge"][p_i]);
    let u1 = ui_txt(q6, 13.0, SB, P::ink());
    let q7 = s.t(["channelSettingsPublicDesc", "channelSettingsPrivateDesc"][p_i]);
    let u2 = txt(q7, T::MICRO, P::ink3());
    let (vis_col, q8) = (grow_col(2.0).c2(u1, u2), [Ic::Hash, Ic::Lock][p_i]);
    let u3 = icon_tile(32.0, R::SM, q8, 14.0, P::ink2(), false);
    let vis_row = view().w_full().pad_xy(14.0, 12.0).flex_row().items_start();
    let vis_row = vis_row.gap(px(10.0)).c2(u3, vis_col);
    let summary = boxed(R::MD, P::surface(), P::line()).w_full();
    let summary = summary.overflow_hidden().flex_col().child(nm_row);
    let summary = summary.c2(ui_divider(), tp_row).c2(ui_divider(), vis_row);
    let u4 = s0(ico(Ic::Lock, 14.0, P::ink3()));
    let u5 = txt(s.t("channelSettingsReadOnlyNotice"), T::MICRO, P::ink2());
    let u5 = u5.flex_1().min_w(px(0.0));
    let notice = boxed(R::MD, P::subtle(), P::line()).test_id("channel-settings-readonly-notice");
    let notice = notice.w_full().pad_xy(12.0, 10.0).row_c().gap(px(8.0));
    let notice = notice.c2(u4, u5);
    ui_col(14.0).w_full().c2(summary, cat_picker).child(notice)
}
fn ch_general_tab(c: ChCtx, orig_nm: &str, orig_tp: &str, orig_kind: &str) -> View {
    let (qa, q3) = (Some("channelSettingsTopicOptional"), "channel-settings");
    let (qi, qc) = ("channelSettingsPrivateDesc", "channelSettingsPublicDesc");
    let (q4, sel_cat, q7, q6, s, cid) = (c.cat_open, c.sel_cat, c.cat_nm, c.touch, c.cx.s, c.cid);
    let (cx, qb) = (c.cx, "channel-settings-kind-public");
    let (qh, q5) = ("channel-settings-kind-private", cx.p);
    let q2 = move |_: &[(ChannelCategoryItem, Vec<ChannelItem>)]| sel_cat.get();
    let q0 = move |cat_id: Uuid| {
        sel_cat.set(Some(cat_id));
        if !c.can_mng {
            ext::assign_channel_to_category(s, cat_id, cid);
        }
    };
    let q1 = move |nm: String| {
        let qp = Some(ext::CategorySelectTarget::Linked(sel_cat));
        ext::create_channel_category_with_select_and_assign(s, nm, qp, (!c.can_mng).then_some(cid))
    };
    let cat_picker = channel_category_picker(s, q5, q6, q3, true, q4, q7, q2, q0, q1);
    if !c.can_mng {
        return ch_readonly_tab(c, orig_nm, orig_tp, orig_kind == "private", cat_picker);
    }
    let nm_sec = if c.is_def {
        let lk = boxed(R::MD, P::subtle(), P::line()).w_full();
        let z0 = fld_lbl(s, "channelName", None, true, None);
        let z4 = ico(Ic::Lock, 14.0, P::ink3());
        let z5 = txt(orig_nm.to_string(), T::SUBHEAD, P::ink2()).truncate();
        let lk = lk.min_h(px([38.0, 44.0][c.touch as usize])).px(px(12.0));
        let lk = lk.row_c().gap(px(8.0)).c2(z4, z5);
        let z1 = txt(s.t("channelSettingsGeneralNameLocked"), T::MICRO, P::ink3());
        ui_col(6.0).w_full().c3(z0, lk, z1)
    } else {
        let q8 = Some(ch_counter(c.ed_nm, CH_MAX_NAME));
        let hdr = fld_lbl(s, "channelName", None, true, q8);
        let z2 = cx.inp("channel-settings-name-field", c.ed_nm, "channelNameHint");
        ui_col(6.0).w_full().c2(hdr, z2)
    };
    let (q9, ep, qg) = (Some(ch_counter(c.ed_tp, CH_MAX_TOPIC)), c.ed_prv, c.is_def);
    let qf = c.touch;
    let tp_hdr = fld_lbl(s, "channelSettingsTopicLabel", qa, true, q9);
    let z3 = cx.inp("channel-settings-topic-field", c.ed_tp, "channelTopicHint");
    let (tp_sec, qe) = (ui_col(6.0).w_full().c2(tp_hdr, z3), move || !ep.get());
    let qd = move || ep.set(false);
    let pub_c = vis_choice_card(s, qb, Ic::Hash, "public", qc, qf, qg, qe, qd);
    let (ql, qm, qk, qj) = (c.touch, c.is_def, move || ep.get(), move || ep.set(true));
    let prv_c = vis_choice_card(s, qh, Ic::Lock, "private", qi, ql, qm, qk, qj);
    let z4 = fld_lbl(s, "visibility", None, true, None);
    let z5 = vis_choice_group(c.stacked, pub_c, prv_c);
    let mut vis_sec = ui_col(6.0).w_full().c2(z4, z5);
    if c.is_def {
        let qq = s.t("channelSettingsGeneralVisibilityLocked");
        let u1 = txt(qq, T::MICRO, P::ink3());
        vis_sec = vis_sec.child(u1);
    } else {
        let ok = orig_kind.to_string();
        let qo = move || ["public", "private"][ep.get() as usize] != ok;
        let qn = move || {
            let msg = move || {
                s.tr([
                    "channelSettingsSwitchToPublicNotice",
                    "channelSettingsSwitchToPrivateNotice",
                ][ep.get() as usize])
            };
            let u4 = boxed(R::MD, P::subtle(), P::line()).w_full();
            let z8 = ico(Ic::Shield, 14.0, P::accent());
            let z7 = s0(z8);
            let z9 = txt(msg, T::MICRO, P::ink2()).flex_1().min_w(px(0.0));
            let u4 = u4.pad_xy(12.0, 9.0).row_c().gap(px(8.0)).child(z7);
            u4.child(z9)
        };
        let u3 = when(qo, qn);
        vis_sec = vis_sec.child(u3);
    }
    let u5 = ui_col(14.0).w_full().c2(nm_sec, tp_sec);
    u5.c2(cat_picker, vis_sec)
}
fn tool_row(
    tid: K,
    touch: bool,
    ic: Ic,
    ttl: String,
    sub: String,
    chev: bool,
    cb: impl Act,
) -> View {
    let t = touch as usize;
    let z0 = ui_txt(ttl, [13.0, 14.0][t], SB, P::ink()).truncate();
    let z1 = txt(sub, T::MICRO, P::ink3()).truncate();
    let info = grow_col(2.0).overflow_hidden().c2(z0, z1);
    let z2 = icon_tile(34.0, R::SM, ic, 15.0, P::ink2(), false);
    let left = grow_row(12.0).overflow_hidden().c2(z2, info);
    let r = ui_pressable(tid, cb).w_full().min_h(px([52.0, 56.0][t]));
    let mut r = r.pad_xy(14.0, 10.0).hov_sub();
    r = r.row_btw().gap(px(10.0)).child(left);
    if chev {
        let u2 = ico(Ic::ChevronRight, 16.0, P::ink4());
        let u1 = view().flex_shrink_0().child(u2);
        r = r.child(u1);
    }
    r
}
fn ch_danger_touch_row(tid: K, ic: Ic, ttl: String, desc: String, cb: impl Act) -> View {
    let r = ui_pressable(tid, cb).w_full().min_h(px(56.0));
    let ib = view().flex_shrink_0().wh(34.0, 34.0).rounded(px(R::SM));
    let ib = ib.bg(P::red_soft()).center().child(ico(ic, 16.0, P::red()));
    let z0 = ui_txt(ttl, 14.0, SB, P::red()).truncate();
    let info = grow_col(2.0).child(z0);
    let info = info.child(txt(desc, T::MICRO, P::ink3()));
    let r = r.pad_xy(14.0, 11.0).hover(|st| st.bg(P::red_soft()));
    let z2 = grow_row(12.0).c2(ib, info);
    let z4 = ico(Ic::ChevronRight, 16.0, P::red());
    let z3 = s0(z4);
    r.row_btw().gap(px(12.0)).c2(z2, z3)
}
fn ch_manage_tab(c: ChCtx, orig_nm: &str, orig_kind: &str) -> View {
    let (q8, ntf_m, touch, cid) = ("channel-settings-tool-webhooks", c.live_ntf, c.touch, c.cid);
    let (s, cx, qb) = (c.cx.s, c.cx, "channel-settings-tool-copy");
    let q4 = "channel-settings-tool-members";
    let nchip = move |lvl: &'static str, ic: Ic, lk: &'static str| {
        let sel = computed(move || ntf_m.with(|cur| cur == lvl));
        let b = ui_pressable(&format!("channel-settings-notify-{lvl}"), move || {
            s.set_channel_notify_level(cid, lvl)
        });
        let b = b.min_h(px([32.0, 44.0][touch as usize])).px(px(11.0));
        let b = b.rounded(px(R::FULL));
        let b = accent_pill(b, move || sel.get());
        let lbl = text(s.t(lk)).text_size(px(T::CAPTION)).font_weight(MED);
        let lbl = lbl.text_color(move || [P::ink2(), P::accent()][sel.get() as usize]);
        let u0 = b.row_c().gap(px(5.0)).child(ico(ic, 13.0, P::ink2()));
        u0.child(lbl)
    };
    let cdiv = || view().w_full().px(px(14.0)).child(ui_divider());
    let hdl = if orig_kind == "private" {
        orig_nm.to_string()
    } else {
        format!("#{orig_nm}")
    };
    let (q5, hdl_cb) = (s.tr("membersTooltip"), hdl.clone());
    let q3 = s.tr("channelSettingsMembersRowDesc");
    let q2 = move || {
        s.overlay.set(None);
        s.select_channel(cid);
        if s.viewport_flags_memo.get_untracked().is_compact_shell {
            s.mobile_chat_open.set(true);
        }
        s.right_panel.set(RP::Members);
    };
    let q9 = s.tr("webhooksMenu");
    let z2 = tool_row(q4, touch, Ic::Users, q5, q3, true, q2);
    let q7 = s.tr("channelSettingsWebhooksRowDesc");
    let q6 = move || {
        s.select_channel(cid);
        ext::fetch_channel_webhooks(s, cid);
        s.overlay.set(Some(AO::ChannelWebhooks));
    };
    let z3 = tool_row(q8, touch, Ic::Link, q9, q7, true, q6);
    let z_sched = tool_row(
        "channel-settings-schedules-row",
        touch,
        Ic::Clock,
        s.tr("schedulesTitle"),
        s.tr("schedulesSubtitle"),
        true,
        move || {
            s.select_channel(cid);
            crate::integrations_api::load_scheduled_messages(s);
            s.overlay.set(Some(AO::ScheduledMessages));
        },
    );
    let qc = s.tr("copyChannelName");
    let qa = move || {
        copy_toast(s, hdl_cb.clone(), s.tr("channelSettingsCopyNameSuccess"));
    };
    let tools = boxed(R::MD, P::surface(), P::line()).w_full();
    let fb1 = orig_nm.to_string();
    let z4 = tool_row(qb, touch, Ic::Copy, qc, hdl, false, qa);
    let tools = tools.overflow_hidden().flex_col().c2(z2, cdiv());
    let (tools, fb2) = (tools.c3(z3, cdiv(), z_sched).c2(cdiv(), z4), fb1.clone());
    let latest = move |fb: &str| {
        s.channels
            .get_untracked()
            .into_iter()
            .find(|x| x.id == cid)
            .map_or_else(|| fb.to_string(), |x| x.name)
    };
    let do_leave = move || {
        s.overlay.set(Some(AO::ConfirmLeaveChannel {
            channel_id: cid,
            name: latest(&fb1),
        }))
    };
    let do_del = move || {
        s.overlay.set(Some(AO::ConfirmDeleteChannel {
            channel_id: cid,
            name: latest(&fb2),
        }))
    };
    let danger = if c.is_def {
        let z7 = ico(Ic::Lock, 15.0, P::ink3());
        let z6 = s0(z7);
        let z8 = txt(
            s.t("channelSettingsDeleteGeneralHint"),
            T::CAPTION,
            P::ink2(),
        );
        let u1 = boxed(R::MD, P::subtle(), P::line()).w_full();
        let z8 = z8.flex_1().min_w(px(0.0));
        let u1 = u1.pad_xy(14.0, 12.0).row_c().gap(px(8.0)).child(z6);
        u1.child(z8)
    } else if touch {
        let (qi, qj) = ("channel-settings-leave-btn", s.tr("leaveChannel"));
        let qh = s.tr("channelSettingsLeaveDescription");
        let z0 = ch_danger_touch_row(qi, Ic::LogOut, qj, qh, do_leave);
        let card = boxed(R::MD, P::surface(), P::red_soft()).w_full();
        let mut card = card.overflow_hidden().flex_col().child(z0);
        if c.can_mng {
            let ql = s.tr("channelSettingsDeleteTitle");
            let qk = s.tr("channelSettingsDeleteDescription");
            let u3 = ch_danger_touch_row("channel-settings-delete-btn", Ic::Trash, ql, qk, do_del);
            card = card.c2(cdiv(), u3);
        }
        card
    } else {
        let drow = |ttl: String, dsc: String, btn: View| {
            let z2 = s0(btn);
            let cp = grow_col(2.0).child(ui_txt(ttl, 13.0, SB, P::ink()));
            let cp = cp.child(txt(dsc, T::MICRO, P::ink3()));
            let u4 = ui_row(12.0).w_full().pad_xy(14.0, 12.0).justify_between();
            u4.c2(cp, z2)
        };
        let (qp, qo) = ("channel-settings-leave-btn", s.tr("leaveChannel"));
        let qn = s.tr("channelSettingsLeaveDescription");
        let qm = cx.btn(qp, "leaveChannel", V::DangerSoft, do_leave);
        let z3 = drow(qo, qn, qm);
        let card = boxed(R::MD, P::surface(), P::red_soft()).w_full();
        let mut card = card.overflow_hidden().flex_col().child(z3);
        if c.can_mng {
            let qs = s.tr("channelSettingsDeleteTitle");
            let qt = "channel-settings-delete-btn";
            let qr = s.tr("channelSettingsDeleteDescription");
            let qq = cx.btn(qt, "channelSettingsDeleteTitle", V::Danger, do_del);
            let u6 = drow(qs, qr, qq);
            card = card.c2(cdiv(), u6);
        }
        card
    };
    let qu = ("inherit", Ic::Bell, "settingsNotificationsLevelDefault");
    let qx = ("all", Ic::Bell, "settingsNotificationsLevelAll");
    let qv = ("mentions", Ic::At, "settingsNotificationsLevelMentions");
    let qw = ("none", Ic::BellOff, "settingsNotificationsLevelNone");
    let qy = [qu, qx, qv, qw].into_iter();
    let qf = view().w_full().flex_row().flex_wrap().gap(px(6.0));
    let nchips = qy.fold(qf, |w, (lvl, ic, lk)| w.child(nchip(lvl, ic, lk)));
    let qz = ("channelSettingsNotificationsSection", P::ink2(), nchips);
    let q10 = ("channelSettingsToolsSection", P::ink2(), tools);
    let q11 = [qz, q10, ("channelSettingsDangerZone", P::red(), danger)];
    let q11 = q11.into_iter();
    q11.fold(ui_col(18.0).w_full(), |w, (k, col, body)| {
        w.child(
            ui_col(8.0)
                .w_full()
                .child(ui_txt(s.t(k), T::CAPTION, SB, col))
                .child(body),
        )
    })
}
fn channel_settings_dialog_view(s: S, cid: Uuid, p: VP) -> View {
    let q8 = "channel-settings-close";
    let init = s.channels.get_untracked().into_iter().find(|c| c.id == cid);
    let orig_nm = init
        .as_ref()
        .map_or_else(|| s.tr("authAmbientChannelName"), |c| c.name.clone());
    let orig_tp = init.as_ref().map(|c| c.topic.clone()).unwrap_or_default();
    let orig_kd = init
        .as_ref()
        .map_or_else(|| "public".to_string(), |c| c.kind.clone());
    let is_def = init.as_ref().is_some_and(|c| c.is_default);
    let can_mng = init.as_ref().is_some_and(|c| c.can_manage)
        || matches!(my_workspace_role(s).as_str(), "owner" | "admin");
    let q0 = move || {
        s.channels
            .with(|cs| cs.iter().find(|c| c.id == cid).cloned())
    };
    let ch_m = computed(q0);
    let live_nm = computed(move || {
        ch_m.with(|c| {
            c.as_ref()
                .map_or_else(|| s.tr("authAmbientChannelName"), |x| x.name.clone())
        })
    });
    let live_tp =
        computed(move || ch_m.with(|c| c.as_ref().map(|x| x.topic.clone()).unwrap_or_default()));
    let live_prv = computed(move || ch_m.with(|c| c.as_ref().is_some_and(|x| x.kind == "private")));
    let live_cat = computed(move || {
        s.channel_categories.with(|cs| {
            cs.iter()
                .find(|c| c.channel_ids.contains(&cid))
                .map(|c| c.id)
        })
    });
    let live_ntf = computed(move || {
        ch_m.with(|c| {
            c.as_ref()
                .map_or_else(|| "inherit".to_string(), |x| x.notify_level.clone())
        })
    });
    let tab = signal(0u8);
    let (ed_nm, ed_tp, ed_prv, sel_cat) =
        (lsig(live_nm), lsig(live_tp), lsig(live_prv), lsig(live_cat));
    let (touch, cx) = (p.is_touch || p.is_compact_overlay(), Cx { s, p });
    let c = ChCtx {
        cx,
        cid,
        touch,
        stacked: p.width < 440.0,
        is_def,
        can_mng,
        live_ntf,
        ed_nm,
        ed_tp,
        ed_prv,
        sel_cat,
        cat_open: signal(false),
        cat_nm: signal(String::new()),
    };
    let is_dirty = move || {
        (!is_def && ed_nm.get().trim() != live_nm.get())
            || ed_tp.get().trim() != live_tp.get()
            || (!is_def && ed_prv.get() != live_prv.get())
            || (sel_cat.get().is_some() && sel_cat.get() != live_cat.get())
    };
    let nm_hdr = orig_nm.clone();
    let z0 = dynamic(move || ico([Ic::Hash, Ic::Lock][ed_prv.get() as usize], 16.0, P::ink()));
    let ic_box = boxed(10.0, P::subtle(), P::line()).flex_shrink_0();
    let ic_box = ic_box.wh(36.0, 36.0).center().child(z0);
    let q4 = move || {
        let ln = ch_m.get().map_or_else(|| nm_hdr.clone(), |x| x.name);
        if ed_prv.get() { ln } else { format!("#{ln}") }
    };
    let q5 = ui_txt(q4, T::scaled(T::TITLE, p.text_scale), SB, P::ink());
    let ttl_tx = q5.truncate();
    let q6 = move || {
        let vis = s.tr(
            ["channelSettingsPublicBadge", "channelSettingsPrivateBadge"][ed_prv.get() as usize],
        );
        if is_def {
            format!("{vis} \u{00B7} {}", s.tr("channelSettingsDefaultBadge"))
        } else {
            vis
        }
    };
    let sub_tx = txt(q6, T::CAPTION, P::ink3()).truncate();
    let (csz, q7) = ([28.0, 44.0][touch as usize], move || s.overlay.set(None));
    let q9 = px(csz);
    let cls_b = ic_btn(q8, q9, R::SM, Ic::Close, 15.0, P::ink2(), q7);
    let z1 = grow_col(2.0).overflow_hidden().c2(ttl_tx, sub_tx);
    let h_left = grow_row(12.0).overflow_hidden().c2(ic_box, z1);
    let hdr = ui_row(12.0)
        .flex_shrink_0()
        .w_full()
        .px(px(20.0))
        .pt(px(18.0))
        .pb(px(14.0));
    let hdr = hdr.justify_between().c2(h_left, cls_b);
    let seg_b = move |tid: &'static str, idx: u8, lk: &'static str| {
        let bg = move || [P::transparent(), P::surface()][(tab.get() == idx) as usize];
        let bc = move || [P::transparent(), P::line()][(tab.get() == idx) as usize];
        let b = view().test_id(tid).role(AccessibilityRole::Tab);
        let b = b.cursor_pointer().transition().flex_1().min_w(px(0.0));
        let b = b.min_h(px([32.0, 44.0][touch as usize])).px(px(12.0));
        let b = b.rounded(px(R::SM)).bg(bg).bdr(bc);
        let t = text(s.t(lk)).truncate().text_size(px(T::CAPTION));
        let t = t.font_weight(SB);
        let t = t.text_color(move || [P::ink2(), P::ink()][(tab.get() == idx) as usize]);
        let u0 = b.hover(move |st| st.bg(bg)).center();
        u0.on_press(move |_: &()| tab.set(idx)).child(t)
    };
    let qa = "channel-settings-tab-general";
    let z4 = seg_b(qa, 0, "channelSettingsTabGeneral");
    let z5 = seg_b("channel-settings-tab-manage", 1, "channelSettingsTabManage");
    let seg_bar = subtle_box(3.0, R::MD).w_full().row_c().gap(px(4.0));
    let seg_bar = seg_bar.c2(z4, z5);
    let seg = view()
        .flex_shrink_0()
        .w_full()
        .px(px(20.0))
        .pb(px(14.0))
        .child(seg_bar);
    let z7 = dynamic(move || {
        if tab.get() == 0 {
            ch_general_tab(c, &orig_nm, &orig_tp, &orig_kd)
        } else {
            ch_manage_tab(c, &orig_nm, &orig_kd)
        }
    });
    let z6 = view().w_full().px(px(20.0)).pb(px(16.0)).child(z7);
    let vf_now = s.viewport_flags_memo.get_untracked();
    let compact = vf_now.is_compact_overlay;
    let win_h = untracked(window).height.0;
    let short_landscape = vf_now.is_touch_or_compact && win_h > 0.0 && win_h <= 500.0;
    let save_ch = move || {
        let (cn, ct) = (live_nm.get_untracked(), live_tp.get_untracked());
        let (cp, cc) = (live_prv.get_untracked(), live_cat.get_untracked());
        let nn = if is_def {
            cn.clone()
        } else {
            ed_nm.get().trim().to_string()
        };
        let nt = ed_tp.get().trim().to_string();
        if !is_def && (nn.is_empty() || nn.chars().count() > CH_MAX_NAME) {
            s.show_toast(s.tr("errNameLength"), Ot::Warning);
            return;
        }
        if nt.chars().count() > CH_MAX_TOPIC {
            s.show_toast(s.tr("errChannelTopicTooLong"), Ot::Warning);
            return;
        }
        let (na, np) = ((!is_def && nn != cn).then_some(nn), ed_prv.get());
        let ta = (nt != ct).then_some(nt);
        let ka = (!is_def && np != cp).then(|| ["public", "private"][np as usize].to_string());
        let m_chg = na.is_some() || ta.is_some() || ka.is_some();
        if m_chg {
            ext::update_live_channel(s, cid, na, ta, ka);
        }
        if let Some(nc) = sel_cat.get()
            && Some(nc) != cc
        {
            ext::assign_channel_to_category(s, nc, cid);
            if !m_chg {
                s.show_toast(s.tr("channelSettingsSavedToast"), Ot::Success);
            }
        }
        s.overlay.set(None);
    };
    let u1 = dynamic(move || {
        if tab.get() == 0 && can_mng {
            let (qd, qe) = ("channelSettingsSaveAction", "channel-settings-cancel");
            let qf = cx.pair(qe, "cancel", "channel-settings-save", qd, save_ch);
            qf.w_full().justify_end()
        } else {
            let qg =
                move || ["", s.t("channelSettingsUnsavedHint")][(can_mng && is_dirty()) as usize];
            let hint = txt(qg, T::CAPTION, P::ink3())
                .flex_1()
                .min_w(px(0.0))
                .truncate();
            let u3 = s0(cx.cbtn("channel-settings-close-footer", "close", V::Secondary));
            let u2 = ui_row(12.0).w_full().justify_between().child(hint);
            u2.child(u3)
        }
    });
    let ft = view()
        .flex_shrink_0()
        .w_full()
        .pad_xy(20.0, 14.0)
        .border_t_1();
    let ft = ft.border_color(P::line()).child(u1);
    let mw = if compact {
        (p.width - 24.0).clamp(296.0, 420.0)
    } else {
        500.0
    };
    let bd = abs0().center();
    let scrim = fade_backdrop(
        abs0().bg(P::backdrop()).pointer_events(PointerEvents::None),
        p.reduce_motion,
    );
    let card = boxed(R::LG, P::surface(), P::line_strong()).test_id("dialog-channel-settings");
    let card = card
        .relative()
        .w_full()
        .max_w(px(mw))
        .max_h(relative(if short_landscape { 1.0 } else { 0.92 }))
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {});
    let card = if short_landscape {
        card.child(
            scroll()
                .test_id("channel-settings-card-scroll")
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(view().w_full().flex_col().c2(hdr, seg).c2(z6, ft)),
        )
    } else {
        let body = scroll()
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .max_h(px([460.0, 380.0][compact as usize]))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(z6);
        card.c2(hdr, seg).c2(body, ft)
    };
    let card = enter_dialog(card, p.reduce_motion);
    let u4 = bd
        .pl(move || px(12.0 + s.viewport_chrome_memo.get().safe_left))
        .pr(move || px(12.0 + s.viewport_chrome_memo.get().safe_right))
        .pt(move || px(s.viewport_chrome_memo.get().dialog_top_inset(16.0)));
    let u4 = u4
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            if kb > 0.0 {
                px(12.0 + kb)
            } else if compact {
                let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
                px(16.0 + sb)
            } else {
                px(16.0)
            }
        })
        .on_press(move |_: &()| s.overlay.set(None));
    u4.c2(scrim, card)
}
#[derive(Debug, Clone, PartialEq)]
struct ParsedSearchInput {
    text: String,
    channel_id: Option<Uuid>,
    sender_id: Option<Uuid>,
    ambiguous_channels: Vec<Ch>,
    ambiguous_in_token: Option<String>,
    ambiguous_in_target: Option<String>,
}
impl ParsedSearchInput {
    fn has_active_message_filter(&self) -> bool {
        self.channel_id.is_some() || self.sender_id.is_some()
    }
    fn can_search_messages(&self) -> bool {
        self.ambiguous_channels.is_empty()
            && (!self.text.is_empty() || self.has_active_message_filter())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PaletteEntryKind {
    Settings,
    ChannelScope,
    Message,
    Channel,
    Member,
}
#[derive(Debug, Clone, PartialEq)]
enum PaletteEntry {
    Settings,
    CheckForUpdates,
    OpenAboutUpdates,
    ChannelScope {
        channel: Ch,
        token_to_strip: String,
    },
    Message {
        msg: Box<ChatMessageItem>,
        channel_name: String,
        is_direct: bool,
        preview_text: String,
    },
    Channel(Ch),
    Member(Mb),
}
impl PaletteEntry {
    fn kind(&self) -> PaletteEntryKind {
        match self {
            Self::Settings | Self::CheckForUpdates | Self::OpenAboutUpdates => PK::Settings,
            Self::ChannelScope { .. } => PK::ChannelScope,
            Self::Message { .. } => PK::Message,
            Self::Channel(_) => PK::Channel,
            Self::Member(_) => PK::Member,
        }
    }
}
#[derive(Debug, Clone, PartialEq)]
struct PaletteData {
    parsed: ParsedSearchInput,
    all_entries: Vec<PE>,
    total_count: usize,
    message_count: usize,
    channel_count: usize,
    member_count: usize,
}
impl PaletteData {
    fn new(parsed: Psi, all_entries: Vec<PE>, c: (usize, usize, usize, usize)) -> Self {
        Self {
            parsed,
            all_entries,
            total_count: c.0,
            message_count: c.1,
            channel_count: c.2,
            member_count: c.3,
        }
    }
}
fn parse_live_query(s: S, raw: &str, untracked: bool) -> Psi {
    if untracked {
        let fc = s.command_channel_filter.get_untracked();
        let fs = s.command_sender_filter.get_untracked();
        s.channels.with_untracked(|cs| {
            s.members
                .with_untracked(|ms| parse_search_input(raw, fc, fs, cs, ms))
        })
    } else {
        let fc = s.command_channel_filter.get();
        let fs = s.command_sender_filter.get();
        s.channels
            .with(|cs| s.members.with(|ms| parse_search_input(raw, fc, fs, cs, ms)))
    }
}
fn parse_search_input(raw: &str, f_ch: UId, f_s: UId, chs: &[Ch], ms: &[Mb]) -> Psi {
    let (mut cid, mut sid, mut amb, mut amb_tok, mut amb_tgt, mut words) =
        (f_ch, f_s, Vec::new(), None, None, Vec::new());
    for tok in raw.split_whitespace() {
        let low = tok.to_lowercase();
        if low.starts_with("in:") {
            let r = tok[3..].trim();
            let (hash, nm) = (r.starts_with('#'), r.strip_prefix('#').unwrap_or(r));
            if !nm.is_empty() {
                let tl = nm.to_lowercase();
                let hits: Vec<_> = chs
                    .iter()
                    .filter(|c| !(hash && c.kind == "dm") && c.name.to_lowercase() == tl)
                    .cloned()
                    .collect();
                if hits.len() == 1 {
                    cid = Some(hits[0].id);
                    amb.clear();
                    amb_tok = None;
                    amb_tgt = None;
                    continue;
                }
                if hits.len() > 1 {
                    let mut hits = hits;
                    hits.sort_by_key(ChannelItem::is_direct);
                    amb = hits;
                    amb_tok = Some(tok.to_string());
                    amb_tgt = Some(nm.to_string());
                    continue;
                }
            }
        } else if low.starts_with("from:") {
            let r = tok[5..].trim();
            let nm = r.strip_prefix('@').unwrap_or(r);
            if !nm.is_empty() {
                let tl = nm.to_lowercase();
                if let Some(m) = ms.iter().find(|m| m.display_name.to_lowercase() == tl) {
                    sid = Some(m.id);
                    continue;
                }
            }
        }
        words.push(tok);
    }
    ParsedSearchInput {
        text: words.join(" "),
        channel_id: cid,
        sender_id: sid,
        ambiguous_channels: amb,
        ambiguous_in_token: amb_tok,
        ambiguous_in_target: amb_tgt,
    }
}
fn strip_query_token(raw: &str, strip: &str) -> String {
    let mut rm = false;
    raw.split_whitespace()
        .filter(|&t| {
            if !rm && t == strip {
                rm = true;
                false
            } else {
                true
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}
fn plain_message_preview(s: S, msg: &Msg) -> String {
    let tr = msg.body.trim();
    if !tr.is_empty() {
        let (mut out, b) = (String::with_capacity(tr.len().min(256)), tr.as_bytes());
        let (mut i, mut sp) = (0usize, false);
        while i < b.len() {
            if b[i..].starts_with(b"```") {
                sp |= !out.is_empty();
                i += 3;
                continue;
            }
            if b[i] == b'`' {
                i += 1;
                continue;
            }
            if [b"**", b"__", b"~~"].iter().any(|p| b[i..].starts_with(*p)) {
                i += 2;
                continue;
            }
            let ch = tr[i..].chars().next().unwrap();
            i += ch.len_utf8();
            if ch.is_whitespace() {
                sp |= !out.is_empty();
            } else {
                if sp {
                    out.push(' ');
                    sp = false;
                }
                out.push(ch);
            }
        }
        if !out.is_empty() {
            return out;
        }
    }
    if !msg.attachments.is_empty() {
        s.tr_plural("attachmentCount", msg.attachments.len() as i64, &[])
    } else {
        String::new()
    }
}
fn build_palette_data_unfiltered(s: S) -> PaletteData {
    let parsed = parse_live_query(s, &s.command_query.get(), false);
    if !parsed.ambiguous_channels.is_empty()
        && let Some(tok) = parsed.ambiguous_in_token.clone()
    {
        let sc = parsed
            .ambiguous_channels
            .iter()
            .cloned()
            .map(|channel| PE::ChannelScope {
                channel,
                token_to_strip: tok.clone(),
            })
            .collect();
        return PaletteData::new(parsed, sc, (0, 0, 0, 0));
    }
    let ql = parsed.text.to_lowercase();
    if ql.is_empty() && !parsed.has_active_message_filter() {
        return PaletteData::new(parsed, Vec::new(), (0, 0, 0, 0));
    }
    let mut all = Vec::new();
    let set_l = s.t("settingsTitle").to_lowercase();
    if !ql.is_empty()
        && (set_l.contains(&ql)
            || (ql.chars().count() >= 2
                && ("settings".starts_with(&ql) || "preferences".starts_with(&ql))))
    {
        all.push(PE::Settings);
    }
    if !ql.is_empty()
        && crate::desktop_updater::is_desktop_updater_active()
        && !s.viewport_flags_memo.get_untracked().is_compact_shell
    {
        let upd_t1 = s.t("updaterCmdCheckTitle").to_lowercase();
        let upd_t2 = s.t("updaterSettingsSectionTitle").to_lowercase();
        let upd_t3 = s.t("updaterMenuCheck").to_lowercase();
        let matched = upd_t1.contains(&ql)
            || upd_t2.contains(&ql)
            || upd_t3.contains(&ql)
            || (ql.chars().count() >= 2
                && ("update".starts_with(&ql)
                    || "updates".starts_with(&ql)
                    || "upgrade".starts_with(&ql)
                    || "version".starts_with(&ql)));
        if matched {
            all.push(PE::CheckForUpdates);
            all.push(PE::OpenAboutUpdates);
        }
    }
    let raw_msgs = if s.is_live_connected() {
        s.search_results.get()
    } else {
        let snm = parsed.sender_id.and_then(|id| {
            s.member_index_memo
                .with(|idx| idx.by_id(id).map(|m| m.display_name.clone()))
        });
        let mut loc: Vec<_> = s.messages.with(|ms| {
            ms.iter()
                .filter(|m| {
                    if parsed.channel_id.is_some_and(|cid| m.channel_id != cid) {
                        return false;
                    }
                    if let Some(sid) = parsed.sender_id
                        && m.sender_id != Some(sid)
                        && !(m.sender_id.is_none()
                            && snm.as_deref() == Some(m.sender_name.as_str()))
                    {
                        return false;
                    }
                    ql.is_empty()
                        || m.body.to_lowercase().contains(&ql)
                        || m.sender_name.to_lowercase().contains(&ql)
                })
                .cloned()
                .collect()
        });
        loc.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(b.seq.cmp(&a.seq)));
        loc.truncate(25);
        loc
    };
    let cmap: HashMap<Uuid, (String, bool)> = s.channels.with(|cs| {
        cs.iter()
            .map(|c| {
                let nm = non_empty_or(&c.name, s.t("channelFallback"));
                (c.id, (nm, c.kind == "dm"))
            })
            .collect()
    });
    for m in raw_msgs {
        let (channel_name, is_direct) = cmap
            .get(&m.channel_id)
            .cloned()
            .unwrap_or_else(|| (s.tr("channelFallback"), false));
        let preview_text = plain_message_preview(s, &m);
        all.push(PE::Message {
            msg: Box::new(m),
            channel_name,
            is_direct,
            preview_text,
        });
    }
    if !ql.is_empty() {
        let (reg_chs, dm_chs) = s.ordered_channels_and_dms();
        for c in reg_chs
            .into_iter()
            .chain(dm_chs)
            .filter(|c| ClientStore::channel_matches_query(c, &ql))
            .take(6)
        {
            all.push(PE::Channel(c));
        }
        s.members.with(|ms| {
            for m in ms
                .iter()
                .filter(|m| {
                    m.display_name.to_lowercase().contains(&ql)
                        || oarchat_i18n::pinyin::match_pinyin(&m.display_name, &ql).is_some()
                })
                .take(6)
            {
                all.push(PE::Member(m.clone()));
            }
        });
    }
    let (mut mc, mut cc, mut mbc) = (0, 0, 0);
    for e in &all {
        match e.kind() {
            PK::Message => mc += 1,
            PK::Channel => cc += 1,
            PK::Member => mbc += 1,
            _ => {}
        }
    }
    let tc = all.len();
    PaletteData::new(parsed, all, (tc, mc, cc, mbc))
}
fn filter_palette_entries(d: &PaletteData, cat: SC) -> Vec<PE> {
    if !d.parsed.ambiguous_channels.is_empty() && d.parsed.ambiguous_in_token.is_some() {
        return d.all_entries.clone();
    }
    let tgt = match cat {
        SC::All => return d.all_entries.clone(),
        SC::Messages => PK::Message,
        SC::Channels => PK::Channel,
        SC::Members => PK::Member,
    };
    d.all_entries
        .iter()
        .filter(|e| e.kind() == tgt)
        .cloned()
        .collect()
}
fn trigger_palette_search(s: S, imm: bool) {
    let p = parse_live_query(s, &s.command_query.get_untracked(), true);
    if !p.can_search_messages() {
        s.search_seq
            .set(s.search_seq.get_untracked().wrapping_add(1));
        s.command_search_loading.set(false);
        s.search_results.set(Vec::new());
        return;
    }
    live_api::run_live_search(s, p.text, p.channel_id, p.sender_id, imm);
}
fn apply_palette_filter(s: S, fmenu: Option<Sig<u8>>, force_msg: bool) {
    if let Some(fm) = fmenu {
        fm.set(0);
    }
    if force_msg && matches!(s.command_category.get(), SC::Channels | SC::Members) {
        s.command_category.set(SC::Messages);
    }
    s.command_selected_index.set(0);
    trigger_palette_search(s, true);
}
fn activate_palette_entry(s: S, entry: PE) {
    let leave_settings = || {
        batch(|| {
            s.close_command_palette();
            s.close_settings();
        });
    };
    match entry {
        PE::ChannelScope {
            channel,
            token_to_strip,
        } => {
            s.command_query
                .set(strip_query_token(&s.command_query.get(), &token_to_strip));
            s.command_channel_filter.set(Some(channel.id));
            apply_palette_filter(s, None, true);
        }
        PE::Settings => {
            batch(|| {
                s.close_command_palette();
                s.open_settings_index();
            });
        }
        PE::CheckForUpdates => {
            s.close_command_palette();
            crate::desktop_updater::handle_desktop_updater_menu_select(s);
        }
        PE::OpenAboutUpdates => {
            batch(|| {
                s.close_command_palette();
                s.open_settings_section_direct(crate::state::SettingsSection::About);
            });
        }
        PE::Message { msg, .. } => {
            batch(|| {
                leave_settings();
                s.jump_to_message(msg.channel_id, msg.id);
                s.mobile_chat_open.set(true);
            });
        }
        PE::Channel(ch) => {
            batch(|| {
                leave_settings();
                s.select_channel(ch.id);
                s.mobile_chat_open.set(true);
            });
        }
        PE::Member(m) => {
            leave_settings();
            if s.current_user_id.get() == Some(m.id) {
                s.right_panel.set(RP::Members);
            } else {
                ext::start_direct_message(s, m.id, m.display_name);
            }
        }
    }
}
fn focused_preview_snippet(content: &str, query: &str) -> String {
    let qc: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if qc.is_empty() || content.is_empty() {
        return content.to_string();
    }
    let mut low = Vec::with_capacity(content.len());
    let mut bs = Vec::with_capacity(content.len());
    for (idx, ch) in content.char_indices() {
        for l in ch.to_lowercase() {
            low.push(l);
            bs.push(idx);
        }
    }
    let ql = qc.len();
    if ql > low.len() {
        return content.to_string();
    }
    let Some(match_pos) = (0..=low.len() - ql).find(|&i| low[i..i + ql] == qc[..]) else {
        return content.to_string();
    };
    let match_byte = bs[match_pos];
    let prefix_chars = content[..match_byte].chars().count();
    if prefix_chars <= 36 {
        return content.to_string();
    }
    let start_char = prefix_chars.saturating_sub(18);
    let mut start_byte = content.char_indices().nth(start_char).map_or(0, |(b, _)| b);
    // Avoid splitting an ASCII word at the leading ellipsis when a space is nearby.
    if let Some(rel_sp) = content[start_byte..match_byte]
        .char_indices()
        .take(8)
        .find(|&(_, c)| c.is_whitespace())
        .map(|(b, c)| b + c.len_utf8())
    {
        start_byte += rel_sp;
    }
    format!("\u{2026}{}", content[start_byte..].trim_start())
}
fn highlighted_text(content: &str, query: &str, sz: f32, fw: FW, col: Col, single: bool) -> Text {
    let root = ui_txt("", sz, fw, col);
    let mut root = if single {
        root.truncate()
    } else {
        root.line_height(px((sz * 1.45).round()))
    };
    let qc: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if qc.is_empty() || content.is_empty() {
        return root.child(text(content.to_string()));
    }
    let mut low = Vec::with_capacity(content.len());
    let mut bs = Vec::with_capacity(content.len());
    let mut be = Vec::with_capacity(content.len());
    for (idx, ch) in content.char_indices() {
        for l in ch.to_lowercase() {
            low.push(l);
            bs.push(idx);
            be.push(idx + ch.len_utf8());
        }
    }
    let (ql, mut spans, mut i) = (qc.len(), Vec::<(usize, usize)>::new(), 0usize);
    while i + ql <= low.len() {
        if low[i..i + ql] == qc[..] {
            let (s0, e0) = (bs[i], be[i + ql - 1]);
            if spans.last().is_none_or(|&(_, pe)| s0 >= pe) {
                spans.push((s0, e0));
            }
            i += ql;
        } else {
            i += 1;
        }
    }
    if spans.is_empty() {
        return root.child(text(content.to_string()));
    }
    let mut cur = 0;
    for (st, en) in spans {
        if st > cur {
            root = root.child(text(content[cur..st].to_string()));
        }
        if en > st {
            let u1 = text(content[st..en].to_string()).bg(P::amber_soft());
            let u1 = u1.font_weight(SB);
            root = root.child(u1);
        }
        cur = en;
    }
    if cur < content.len() {
        root = root.child(text(content[cur..].to_string()));
    }
    root
}
fn ch_kind_icon(k: &str) -> Ic {
    match k {
        "dm" | "direct" => Ic::Chat,
        "private" => Ic::Lock,
        _ => Ic::Hash,
    }
}
fn picker_menu_section_header(id: &str, title: String, top_divider: bool) -> View {
    view()
        .test_id(id)
        .w_full()
        .px(px(10.0))
        .pt(px(if top_divider { 14.0 } else { 6.0 }))
        .pb(px(3.0))
        .child(ui_eyebrow(title, P::ink3()))
}
fn palette_menu_row(tid: &str, rh: f32, ic: Ic, lbl: String, sel: bool, cb: impl Act) -> View {
    let z0 = ui_txt(lbl, 13.0, [NRM, SB][sel as usize], P::ink()).truncate();
    let left = grow_row(8.0).c2(ico(ic, 14.0, [P::ink2(), P::accent()][sel as usize]), z0);
    let chk = view_if(sel, || view().child(ico(Ic::Check, 14.0, P::accent())));
    let r = ui_pressable(tid, cb).w_full().min_h(px(rh)).px(px(10.0));
    let r = r
        .rounded(px(8.0))
        .bg([P::transparent(), P::accent_soft()][sel as usize]);
    let u0 = with_sheet_row_feedback(r, false, sel, false).row_c();
    u0.justify_between().gap(px(8.0)).c2(left, chk)
}
fn palette_filter_dropdown(
    (s, touch, menu_sig, fsig): (S, bool, Sig<u8>, Sig<UId>),
    (code, trig_id, clr_id, menu_id, align): (u8, K, K, K, Align),
    res_pill: impl Fn(UId) -> (Ic, String) + 'static,
    rows_fn: impl Fn(f32, UId) -> View + 'static,
) -> View {
    let (t, tref) = (touch as usize, element_ref());
    let label_el = dynamic(move || {
        let sel = fsig.get();
        let a = sel.is_some() as usize;
        let (ic, lbl) = res_pill(sel);
        let (q2, q3, q1) = ([12.0, 13.0][t], [MED, SB][a], [P::ink2(), P::accent()][a]);
        let tx = ui_txt(lbl, q2, q3, q1).truncate();
        let z0 = ico(ic, 13.5, [P::ink3(), P::accent()][a]);
        let z1 = view().max_w(px(110.0)).overflow_hidden().child(tx);
        ui_row(5.0).c2(z0, z1)
    });
    let trail_el = dynamic(move || {
        if fsig.get().is_some() {
            let z7 = ico(Ic::Close, 13.0, P::accent());
            let b = view().test_id(clr_id).role(BTN).cursor_pointer();
            let b = b.p(px([1.0, 4.0][t])).rounded(px(R::FULL));
            let u0 = b.center();
            let u0 = u0.on_press(move |_: &()| {
                menu_sig.set(0);
                fsig.set(None);
                s.command_selected_index.set(0);
                trigger_palette_search(s, true);
            });
            u0.child(z7)
        } else {
            let z2 = ico(Ic::ChevronDown, 13.5, P::ink3());
            view().center().child(z2)
        }
    });
    let z8 = ui_row(5.0).pr(px(4.0)).child(label_el);
    let pill = ui_row(0.0).min_h(px(30.0)).pl(px([10.0, 12.0][t]));
    let pill = accent_pill(
        pill.pr(px([8.0, 10.0][t])).py(px(5.0)).rounded(px(R::FULL)),
        move || fsig.get().is_some(),
    );
    let pill = pill.c2(z8, trail_el);
    let wrap = if touch {
        let u1 = view().min_w(px(44.0)).min_h(px(44.0)).items_center();
        u1.justify_center().child(pill)
    } else {
        pill
    };
    let wrap = wrap
        .element_ref(&tref)
        .test_id(trig_id)
        .role(BTN)
        .cursor_pointer()
        .transition()
        .on_press(move |_: &()| menu_sig.set(if menu_sig.get() == code { 0 } else { code }));
    let q6 = move || menu_sig.get() == code;
    let q5 = move || {
        let z5 = rows_fn([34.0, 44.0][t], fsig.get());
        let mw = (s.viewport.get_untracked().width - 24.0).clamp(180.0, 240.0);
        let z4 = scroll()
            .w_full()
            .max_h(px(280.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .child(z5);
        let card = boxed(12.0, P::menu_surface(), P::menu_border());
        let card = card.test_id(menu_id).w(px(mw)).shadow_md().p(px(5.0));
        let card = card.overflow_hidden().child(z4);
        anchor_pop(s, &tref, align, move || menu_sig.set(0), card)
    };
    let pop = when(q6, q5);
    view().c2(wrap, pop)
}
#[derive(Clone)]
enum PaletteFeedItem {
    Header(String),
    Row(usize, Box<PE>),
}
#[allow(clippy::too_many_arguments)]
fn pal_feed_item(
    s: S,
    mob: bool,
    hints: bool,
    total: usize,
    qtxt: &str,
    now: chrono::DateTime<chrono::Utc>,
    loc: oarchat_i18n::Locale,
    item: &PF,
) -> View {
    let (idx, entry) = match item {
        PF::Header(h) => {
            let u1 = ui_txt(h.clone(), 11.0, SB, P::ink3());
            return view().px(px(13.0)).pt(px(8.0)).pb(px(4.0)).child(u1);
        }
        PF::Row(idx, e) => (*idx, e.as_ref()),
    };
    let (e_press, is_sc, is_msg) = (
        entry.clone(),
        matches!(entry, PE::ChannelScope { .. }),
        matches!(entry, PE::Message { .. }),
    );
    let q0 = move || hints && s.command_selected_index.get().min(total.saturating_sub(1)) == idx;
    let sel_m = computed(q0);
    let make_sel_badge = move |for_msg: bool| {
        when(
            move || sel_m.get(),
            move || {
                let z7 = ico(Ic::CornerDownLeft, 11.0, P::ink3());
                let k = ["paletteLocateAction", "paletteFilterAction"][is_sc as usize];
                let z8 = ui_txt(s.t(k), 11.0, MED, P::ink3());
                let u2 = boxed(5.0, P::surface(), P::line_strong()).flex_shrink_0();
                let u2 = if for_msg {
                    u2
                } else {
                    u2.ml(px(8.0)).mt(px(2.0))
                };
                u2.pad_xy(6.0, 2.5)
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .c2(z7, z8)
            },
        )
    };
    let tid = match entry {
        PE::Settings => "cmd-settings".to_string(),
        PE::CheckForUpdates => "cmd-check-updates".to_string(),
        PE::OpenAboutUpdates => "cmd-open-about-updates".to_string(),
        PE::Channel(c) => format!("cmd-ch-{}", c.name),
        PE::ChannelScope { channel, .. } => format!("cmd-scope-{}", channel.name),
        PE::Member(m) => format!("cmd-member-{}", m.display_name),
        PE::Message { msg, .. } => format!("cmd-msg-{}", msg.id),
    };
    let ic_box = match entry {
        PE::Settings => icon_tile(28.0, 7.0, Ic::Settings, 15.0, P::ink2(), false),
        PE::CheckForUpdates => icon_tile(28.0, 7.0, Ic::ArrowUp, 15.0, P::accent(), true),
        PE::OpenAboutUpdates => icon_tile(28.0, 7.0, Ic::Info, 15.0, P::ink2(), false),
        PE::Message { msg, .. } => {
            let lbl = [msg.sender_name.as_str(), "O"][msg.sender_name.is_empty() as usize];
            view().child(reactive_user_avatar(
                s,
                msg.sender_id,
                lbl,
                msg.sender_avatar_url.as_deref(),
                28.0,
                false,
                None,
            ))
        }
        PE::Channel(c) | PE::ChannelScope { channel: c, .. } => {
            if c.is_group_direct() {
                icon_tile(28.0, 7.0, Ic::Users, 15.0, P::ink2(), false)
            } else if c.is_direct() {
                let (pid, av) = s.dm_peer_avatar_info(c);
                let nm = non_empty_or(&c.name, s.t("directMessages"));
                view().flex_shrink_0().child(reactive_avatar(
                    s,
                    &nm,
                    av.as_deref(),
                    28.0,
                    true,
                    pid,
                ))
            } else {
                icon_tile(28.0, 7.0, ch_kind_icon(&c.kind), 15.0, P::ink2(), false)
            }
        }
        PE::Member(m) => {
            let lbl = [m.display_name.as_str(), "O"][m.display_name.is_empty() as usize];
            let z0 = reactive_user_avatar(
                s,
                Some(m.id),
                lbl,
                m.avatar_url.as_deref(),
                28.0,
                false,
                Some(m.id),
            );
            view().child(z0)
        }
    };
    let mid = match entry {
        PE::Settings => grow_row(8.0)
            .min_h(px(28.0))
            .child(highlighted_text(
                s.t("settingsOpenAction"),
                qtxt,
                13.0,
                SB,
                P::ink(),
                true,
            ))
            .child(txt(s.t("settingsTitle"), 11.0, P::ink3())),
        PE::CheckForUpdates => {
            let status_sub = match s.desktop_update_state.get_untracked() {
                crate::state::DesktopUpdateState::ReadyToRestart(info) => {
                    s.tr_args("updaterCmdReadyBadge", &[("version", &info.version)])
                }
                crate::state::DesktopUpdateState::Available(info) => {
                    s.tr_args("updaterCmdAvailableBadge", &[("version", &info.version)])
                }
                _ => format!("v{}", s.desktop_app_version.get_untracked()),
            };
            grow_row(8.0)
                .min_h(px(28.0))
                .child(highlighted_text(
                    s.t("updaterCmdCheckTitle"),
                    qtxt,
                    13.0,
                    SB,
                    P::ink(),
                    true,
                ))
                .child(txt(status_sub, 11.0, P::ink3()).tabular_nums())
        }
        PE::OpenAboutUpdates => grow_row(8.0)
            .min_h(px(28.0))
            .child(highlighted_text(
                s.t("updaterCmdOpenAboutTitle"),
                qtxt,
                13.0,
                SB,
                P::ink(),
                true,
            ))
            .child(txt(s.t("updaterCmdActionBadge"), 11.0, P::ink3())),
        PE::Message {
            msg,
            channel_name,
            is_direct,
            preview_text,
        } => {
            let q1 = ["paletteInChannel", "paletteInDirect"][*is_direct as usize];
            let il = s.tr_args(q1, &[("name", channel_name.as_str())]);
            let sender_cap = if mob { 104.0 } else { 180.0 };
            let sender_v = view()
                .flex_shrink_0()
                .max_w(px(sender_cap))
                .overflow_hidden()
                .child(ui_txt(msg.sender_name.clone(), 12.0, SB, P::ink()).truncate());
            let chan_v = view()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(txt(il, 11.0, P::ink3()).truncate());
            let mut meta_left = ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .c2(sender_v, chan_v);
            if msg.parent_id.is_some() {
                meta_left = meta_left.child(
                    view()
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(P::accent_soft())
                        .child(ui_txt(
                            s.t("mentionsThreadReplyTag"),
                            11.0,
                            MED,
                            P::accent(),
                        )),
                );
            }
            let time_lbl =
                oarchat_i18n::formatters::format_search_timestamp(loc, msg.created_at, now, mob);
            let time_tid = format!("cmd-msg-time-{}", msg.id);
            let time_txt = txt(time_lbl, 11.0, P::ink3())
                .test_id(&time_tid)
                .tabular_nums()
                .flex_shrink_0();
            let time_v = if hints {
                let full_dt = oarchat_i18n::formatters::format_local_datetime(loc, msg.created_at);
                view()
                    .flex_shrink_0()
                    .tooltip(oarchat_tooltip(SS::from(full_dt)))
                    .child(time_txt)
            } else {
                view().flex_shrink_0().child(time_txt)
            };
            let meta_right = if msg.edited {
                let ts = s.viewport.get_untracked().text_scale;
                ui_row(6.0)
                    .flex_shrink_0()
                    .child(ms::render_compact_edited_tag(
                        s,
                        &format!("cmd-msg-edited-{}", msg.id),
                        msg.edited_at,
                        ts,
                        mob,
                    ))
                    .child(time_v)
            } else {
                time_v
            };
            let top = ui_row(8.0)
                .w_full()
                .justify_between()
                .c2(meta_left, meta_right);
            let snippet = focused_preview_snippet(preview_text, qtxt);
            let z3 = highlighted_text(&snippet, qtxt, 13.0, NRM, P::ink2(), false);
            let prv = view()
                .flex_1()
                .min_w(px(0.0))
                .max_h(px(40.0))
                .overflow_hidden()
                .child(z3);
            let bottom = ui_row(8.0)
                .w_full()
                .items_center()
                .c2(prv, make_sel_badge(true));
            grow_col(3.0).c2(top, bottom)
        }
        PE::Channel(c) | PE::ChannelScope { channel: c, .. } => {
            let sub = non_empty_or(&c.topic, s.t("channelFallback"));
            let z4 = highlighted_text(&c.name, qtxt, 13.0, SB, P::ink(), true);
            let z5 = txt(sub, 11.0, P::ink3()).truncate();
            grow_col(2.0).c2(z4, z5)
        }
        PE::Member(m) => {
            let nm = non_empty_or(&m.display_name, s.t("member"));
            let rl = role_badge_lbl(s, &m.role)
                .unwrap_or_else(|| [m.role.as_str(), s.t("member")][(m.role == "member") as usize]);
            let u3 = highlighted_text(&nm, qtxt, 13.0, SB, P::ink(), true);
            let u4 = txt(rl.to_string(), 11.0, P::ink3());
            grow_row(7.0).min_h(px(28.0)).c2(u3, u4)
        }
    };
    let card = ui_pressable(&tid, move || {
        s.command_selected_index.set(idx);
        activate_palette_entry(s, e_press.clone());
    });
    let card = card.w_full().min_h(px([44.0, 48.0][mob as usize]));
    let card = card.pad_xy(10.0, [10.0, 8.5][hints as usize]);
    let card = card.rounded(px(10.0)).border_1().hov_sub();
    let card = card.active(|st| st.opacity(0.86)).flex_row().items_start();
    let card = card.gap(px(10.0));
    let card = card.bg(move || [P::transparent(), P::subtle()][sel_m.get() as usize]);
    let card =
        card.border_color(move || [P::transparent(), P::line_strong()][sel_m.get() as usize]);
    let z9 = if is_msg {
        card.c2(ic_box, mid)
    } else {
        card.c3(ic_box, mid, make_sel_badge(false))
    };
    view().w_full().pad_xy(8.0, 1.0).child(z9)
}
fn pal_results_inner(s: S, mob: bool, hints: bool, data: &PaletteData, entries: &[PE]) -> View {
    let (m, p) = (mob as usize, &data.parsed);
    let center = |el: View| {
        let v = view().w_full().px(px(24.0)).center().child(el);
        if mob { v.flex_1() } else { v.py(px(46.0)) }
    };
    let disamb = !p.ambiguous_channels.is_empty() && p.ambiguous_in_token.is_some();
    if !(!p.text.is_empty() || p.has_active_message_filter()) && !disamb {
        let u0 = txt(s.t("emptySearchTitle"), [13.0, 14.0][m], P::ink3());
        let u1 = txt(s.t("emptySearchSubtitle"), [11.0, 12.0][m], P::ink4());
        let e = view().test_id("palette-empty-state").flex_col().center();
        let e = e.child(ico(Ic::Search, 28.0, P::ink4()));
        let e = e.c2(view().h(px(10.0)), u0).c2(view().h(px(4.0)), u1);
        return center(e).key("palette-empty");
    }
    if entries.is_empty() && s.command_search_loading.get() {
        let rm = s.viewport.get_untracked().reduce_motion;
        let specs: [(f32, f32, f32); 4] = [
            (0.46, 0.78, 48.0),
            (0.38, 0.64, 56.0),
            (0.54, 0.84, 42.0),
            (0.42, 0.70, 52.0),
        ];
        let mut sk = ui_col(8.0)
            .test_id("palette-loading-skeleton")
            .w_full()
            .p(px(14.0));
        for (tw, sw, badge_w) in specs {
            let lns = ui_col(6.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .child(
                            view()
                                .w(relative(tw))
                                .h(px(10.5))
                                .rounded(px(4.0))
                                .bg(P::well()),
                        )
                        .child(view().wh(badge_w, 10.0).rounded(px(4.0)).bg(P::subtle())),
                )
                .child(
                    view()
                        .w(relative(sw))
                        .h(px(8.5))
                        .rounded(px(4.0))
                        .bg(P::well()),
                );
            let row = ui_row(10.0)
                .w_full()
                .h(px(48.0))
                .px(px(10.0))
                .rounded(px(10.0))
                .bg(P::subtle())
                .c2(
                    view()
                        .flex_shrink_0()
                        .wh(28.0, 28.0)
                        .rounded(px(7.0))
                        .bg(P::well()),
                    lns,
                );
            sk = sk.child(row);
        }
        let sk = skeleton_pulse(sk, rm);
        return if mob {
            view().key("palette-loading").flex_1().w_full().child(sk)
        } else {
            sk.key("palette-loading")
        };
    }
    if entries.is_empty() {
        return center(view().child(
            txt(s.t("noSearchResults"), [12.0, 13.0][m], P::ink3()).test_id("palette-no-results"),
        ))
        .key("palette-no-results");
    }
    let total = entries.len();
    let (mut feed, mut last_sec) = (Vec::with_capacity(total + 5), None);
    for (idx, e) in entries.iter().enumerate() {
        let k = e.kind();
        let is_dm_entry = matches!(e, PE::Channel(c) if c.is_direct());
        let sec = (k, is_dm_entry);
        if last_sec != Some(sec) {
            let t = match (k, is_dm_entry) {
                (PK::ChannelScope, _) => s.tr_args(
                    "paletteAmbiguousChannels",
                    &[("target", p.ambiguous_in_target.as_deref().unwrap_or(""))],
                ),
                (PK::Settings, _) => s.tr("settingsTitle"),
                (PK::Message, _) => s.tr("sectionMessages"),
                (PK::Channel, false) => s.tr("sectionChannels"),
                (PK::Channel, true) => s.tr("directMessages"),
                (PK::Member, _) => s.tr("sectionMembers"),
            };
            feed.push(PF::Header(t));
            last_sec = Some(sec);
        }
        feed.push(PF::Row(idx, Box::new(e.clone())));
    }
    let (now, loc) = (chrono::Utc::now(), s.locale.get());
    let (qt, mob_box) = (p.text.clone(), || view().flex_1().min_h(px(0.0)).w_full());
    if feed.len() > 16 {
        let arc = Arc::new(feed);
        let (cnt, ik, ir) = (arc.len(), arc.clone(), arc);
        let virt = list(cnt, move |pos: Position| {
            let (rows, q) = (ir.clone(), qt.clone());
            dynamic(move || {
                rows.get(pos.index()).map_or_else(view, |it| {
                    pal_feed_item(s, mob, hints, total, &q, now, loc, it)
                })
            })
        });
        let virt = virt
            .estimated_item_size(px(56.0))
            .bounces(false)
            .oarchat_vertical_scroll(mob);
        let virt = virt.key_at(move |i: usize| match ik.get(i) {
            Some(PF::Header(h)) => format!("hdr:{h}"),
            Some(PF::Row(ix, e)) => match e.as_ref() {
                PE::Settings => format!("set:{ix}"),
                PE::CheckForUpdates => format!("upd-chk:{ix}"),
                PE::OpenAboutUpdates => format!("upd-abt:{ix}"),
                PE::Channel(c) => format!("ch:{}", c.id),
                PE::ChannelScope { channel, .. } => format!("scp:{}", channel.id),
                PE::Member(m) => format!("mem:{}", m.id),
                PE::Message { msg, .. } => format!("msg:{}", msg.id),
            },
            None => i.to_string(),
        });
        if mob {
            mob_box().child(
                virt.size_full()
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag),
            )
        } else {
            let u6 = view().w_full().py(px(6.0)).flex_shrink(1.0).min_h(px(0.0));
            u6.child(virt.w_full().h(move || {
                let wh = window().height.0;
                let avail = if wh > 0.0 { wh - 196.0 } else { 390.0 };
                px(avail.clamp(160.0, 390.0))
            }))
        }
    } else {
        let feed_key = |it: &PF| -> String {
            match it {
                PF::Header(h) => format!("hdr:{h}"),
                PF::Row(ix, e) => match e.as_ref() {
                    PE::Settings => format!("set:{ix}"),
                    PE::CheckForUpdates => format!("upd-chk:{ix}"),
                    PE::OpenAboutUpdates => format!("upd-abt:{ix}"),
                    PE::Channel(c) => format!("ch:{}", c.id),
                    PE::ChannelScope { channel, .. } => format!("scp:{}", channel.id),
                    PE::Member(m) => format!("mem:{}", m.id),
                    PE::Message { msg, .. } => format!("msg:{}", msg.id),
                },
            }
        };
        let col = feed
            .iter()
            .fold(view().w_full().flex_col().py(px(6.0)), |c, it| {
                c.child(pal_feed_item(s, mob, hints, total, &qt, now, loc, it).key(feed_key(it)))
            });
        if mob {
            mob_box().key("palette-col-wrap").child(
                scroll()
                    .key("palette-mobile-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .child(col),
            )
        } else {
            let u8 = scroll()
                .key("palette-desktop-scroll")
                .w_full()
                .max_h(move || {
                    let wh = window().height.0;
                    let avail = if wh > 0.0 { wh - 196.0 } else { 390.0 };
                    px(avail.clamp(160.0, 390.0))
                })
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(col);
            view()
                .key("palette-col-wrap")
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(u8)
        }
    }
}
fn palette_results_body(s: S, mob: bool, hints: bool, data_m: Pm, vis_m: Vm) -> View {
    let u1 = dynamic(move || pal_results_inner(s, mob, hints, &data_m.get(), &vis_m.get()));
    view().w_full().child(u1)
}
fn palette_desktop_footer(s: S) -> View {
    let kc = |cap: Option<&'static str>, ic: Option<Ic>, lk: &'static str| {
        let g = ic.map_or_else(
            || view().child(ui_txt(cap.unwrap_or(""), 11.0, SB, P::ink2()).font_family(F::MONO)),
            |i| view().child(ico(i, 11.0, P::ink2())),
        );
        let b = boxed(4.0, P::surface(), P::line_strong())
            .flex_shrink_0()
            .h(px(18.0));
        let b = b.px(px(5.0)).center().child(g);
        ui_row(5.0)
            .flex_shrink_0()
            .c2(b, txt(s.t(lk), 11.0, P::ink3()))
    };
    let z0 = kc(Some("\u{2191}\u{2193}"), None, "paletteFooterNavigate");
    let z1 = kc(None, Some(Ic::CornerDownLeft), "paletteFooterJump");
    let z2 = kc(Some("Tab"), None, "paletteFooterSwitchTab");
    let left = ui_row(12.0).flex_shrink_0().c3(z0, z1, z2);
    let left_scroll = scroll()
        .horizontal()
        .bounces(false)
        .oarchat_horizontal_scroll()
        .flex_1()
        .min_w(px(0.0))
        .child(left);
    let show_kinds = computed(move || {
        let w = s.viewport.get().width;
        w <= 0.0 || w >= 600.0
    });
    let z4 = when(
        move || show_kinds.get(),
        move || {
            txt(s.t("paletteKinds"), 11.0, P::ink4())
                .flex_shrink_0()
                .ml(px(10.0))
        },
    );
    ui_row(0.0)
        .test_id("palette-desktop-footer")
        .flex_shrink_0()
        .w_full()
        .h(px(36.0))
        .px(px(14.0))
        .bg(P::subtle())
        .border_t_1()
        .border_color(P::line())
        .justify_between()
        .overflow_hidden()
        .child(left_scroll)
        .child(z4)
}
/// 1:1 Flutter `CommandPalette` (Desktop centered `640pt` card + Mobile full-screen
/// search page matching `command_palette.dart` and `interaction_command_palette.png`).
pub fn command_palette_overlay(s: ClientStore) -> View {
    let mob_m = computed(move || s.viewport_flags_memo.get().is_compact_shell);
    let data_m = computed(move || Arc::new(build_palette_data_unfiltered(s)));
    let vis_m = computed(move || {
        let c = s.command_category.get();
        data_m.with(|d| Arc::new(filter_palette_entries(d, c)))
    });
    abs0().child(dynamic(move || {
        render_command_palette_inner(s, mob_m.get(), data_m, vis_m)
    }))
}
fn render_command_palette_inner(s: S, mob: bool, data_m: Pm, vis_m: Vm) -> View {
    let (q9, iref, fmenu) = (
        "palette-filter-channel-menu",
        element_ref(),
        s.command_palette_filter_menu_open,
    );
    let (hints, qe) = (!mob, "palette-filter-sender-clear");
    let (qf, q8) = ("palette-filter-sender-menu", "palette-filter-channel-clear");
    let (touch, t, comp) = (mob, mob as usize, signal(false));
    if hints {
        let r = iref;
        effect(move || r.focus());
    }
    let cat_chip = move |cat: SC, tid: &'static str, lk: &'static str| {
        let cc = s.command_category;
        let inner = dynamic(move || {
            let act = cc.get() == cat;
            let a = act as usize;
            let (show, cnt) = data_m.with(|d| {
                let sh = (!d.parsed.text.is_empty() || d.parsed.has_active_message_filter())
                    && d.parsed.ambiguous_channels.is_empty();
                let c = match cat {
                    SC::All => d.total_count,
                    SC::Messages => d.message_count,
                    SC::Channels => d.channel_count,
                    SC::Members => d.member_count,
                };
                (sh, c)
            });
            let mut r = ui_row(5.0).child(ui_txt(
                s.t(lk),
                [12.0, 13.0][t],
                [MED, SB][a],
                [P::ink2(), P::accent()][a],
            ));
            if show && cnt > 0 {
                let (q1, q2) = ([P::ink3(), P::accent()][a], cnt.to_string());
                let q3 = [11.0, 12.0][t];
                let u1 = ui_txt(q2, q3, SB, q1);
                r = r.child(u1);
            }
            r
        });
        let pill = ui_row(5.0).min_h(px(30.0)).px(px([11.0, 13.0][t]));
        let pill = accent_pill(pill.py(px(5.0)).rounded(px(R::FULL)), move || {
            cc.get() == cat
        });
        let pill = pill.active(|st| st.opacity(0.84)).justify_center();
        let pill = pill.child(inner);
        let hit = if touch {
            let u2 = view().min_w(px(44.0)).min_h(px(44.0)).items_center();
            u2.justify_center().child(pill)
        } else {
            pill
        };
        hit.test_id(tid)
            .role(BTN)
            .cursor_pointer()
            .transition()
            .on_press(move |_: &()| {
                fmenu.set(0);
                cc.set(cat);
                s.command_selected_index.set(0);
            })
    };
    let q7 = (s, touch, fmenu, s.command_channel_filter);
    let q6 = (1, "palette-filter-channel", q8, q9, Align::Start);
    let q5 = move |sel: Option<Uuid>| {
        let ch = sel.and_then(|id| {
            s.channels.with(|cs| {
                cs.iter().find(|c| c.id == id).map(|c| {
                    (
                        c.kind.clone(),
                        c.is_direct(),
                        c.is_group_direct(),
                        c.name.clone(),
                    )
                })
            })
        });
        let ic = ch.as_ref().map_or(
            Ic::Hash,
            |(k, _, is_gdm, _)| {
                if *is_gdm { Ic::Users } else { ch_kind_icon(k) }
            },
        );
        let lbl = match ch {
            Some((_, _, _, n)) if !n.trim().is_empty() => n,
            Some((_, is_dm, _, _)) => s.tr(if is_dm {
                "directMessages"
            } else {
                "channelFallback"
            }),
            None if sel.is_some() => s.tr("channelFallback"),
            None => s.tr("searchFilterAllChannels"),
        };
        (ic, lbl)
    };
    let q4 = move |rh: f32, sel: Option<Uuid>| {
        let (qh, qm) = (s.tr("searchFilterAllChannels"), "palette-filter-ch-all");
        let ((reg_chs, dm_chs), qn) = (s.ordered_channels_and_dms(), sel.is_none());
        let qg = move || {
            s.command_channel_filter.set(None);
            apply_palette_filter(s, Some(fmenu), false);
        };
        let all_r = palette_menu_row(qm, rh, Ic::Sliders, qh, qn, qg);
        let mut col = ui_col(2.0).w_full().child(all_r);
        let push_ch_row = |col: View, ch: Ch| {
            let (cid, nm) = (ch.id, ch.name.clone());
            let disp = non_empty_or(
                &nm,
                s.t(if ch.is_direct() {
                    "directMessages"
                } else {
                    "channelFallback"
                }),
            );
            let ic = if ch.is_group_direct() {
                Ic::Users
            } else {
                ch_kind_icon(&ch.kind)
            };
            let qp = format!("palette-filter-ch-{nm}");
            let qr = sel == Some(cid);
            let qo = move || {
                let raw = s.command_query.get_untracked();
                if let Some(tok) = parse_live_query(s, &raw, true).ambiguous_in_token {
                    s.command_query.set(strip_query_token(&raw, &tok));
                }
                s.command_channel_filter.set(Some(cid));
                apply_palette_filter(s, Some(fmenu), true);
            };
            col.child(palette_menu_row(&qp, rh, ic, disp, qr, qo))
        };
        let has_reg = !reg_chs.is_empty();
        if has_reg {
            col = col.child(picker_menu_section_header(
                "palette-filter-sec-channels",
                s.tr("sectionChannels"),
                true,
            ));
            for ch in reg_chs {
                col = push_ch_row(col, ch);
            }
        }
        if !dm_chs.is_empty() {
            col = col.child(picker_menu_section_header(
                "palette-filter-sec-dms",
                s.tr("directMessages"),
                true,
            ));
            for ch in dm_chs {
                col = push_ch_row(col, ch);
            }
        }
        col
    };
    let qd = (s, touch, fmenu, s.command_sender_filter);
    let ch_chip = palette_filter_dropdown(q7, q6, q5, q4);
    let qc = (2, "palette-filter-sender", qe, qf, Align::End);
    let qb = move |sel: Option<Uuid>| {
        let nm = sel.and_then(|id| {
            s.member_index_memo
                .with(|ix| ix.by_id(id).map(|m| m.display_name.clone()))
        });
        let lbl = match nm {
            Some(n) if !n.trim().is_empty() => n,
            Some(_) => s.tr("member"),
            None if sel.is_some() => s.tr("member"),
            None => s.tr("searchFilterAllSenders"),
        };
        (Ic::User, lbl)
    };
    let qa = move |rh: f32, sel: Option<Uuid>| {
        let (qt, qu) = (s.tr("searchFilterAllSenders"), "palette-filter-sender-all");
        let qv = sel.is_none();
        let qs = move || {
            s.command_sender_filter.set(None);
            apply_palette_filter(s, Some(fmenu), false);
        };
        let all_r = palette_menu_row(qu, rh, Ic::Sliders, qt, qv, qs);
        let mut col = ui_col(2.0).w_full().child(all_r);
        for m in s.members.get() {
            let (uid, nm) = (m.id, non_empty_or(&m.display_name, s.t("member")));
            let (qx, qy) = (format!("palette-filter-sender-{nm}"), sel == Some(uid));
            let qw = move || {
                s.command_sender_filter.set(Some(uid));
                apply_palette_filter(s, Some(fmenu), true);
            };
            let u6 = palette_menu_row(&qx, rh, Ic::User, nm, qy, qw);
            col = col.child(u6);
        }
        col
    };
    let snd_chip = palette_filter_dropdown(qd, qc, qb, qa);
    let on_chg = move |v: &str| {
        s.command_query.set(v.to_string());
        s.command_selected_index.set(0);
        let pn = parse_live_query(s, v, true);
        if pn.text.is_empty()
            && pn.has_active_message_filter()
            && matches!(
                s.command_category.get_untracked(),
                SC::Channels | SC::Members
            )
        {
            s.command_category.set(SC::Messages);
        }
        trigger_palette_search(s, false);
    };
    let rk = iref;
    let on_key = move |ev: &KeyEvent| {
        if comp.get() {
            return;
        }
        if ev.key == "Escape" && s.is_escape_consumed_untracked() {
            return;
        }
        if fmenu.get() != 0 {
            if ev.key == "Escape" {
                fmenu.set(0);
                s.mark_escape_consumed();
            }
            return;
        }
        match ev.key.as_str() {
            "ArrowDown" => {
                let len = vis_m.with_untracked(|e| e.len());
                if len > 0 {
                    s.command_selected_index
                        .set((s.command_selected_index.get_untracked() + 1).min(len - 1));
                }
            }
            "ArrowUp" => s
                .command_selected_index
                .set(s.command_selected_index.get_untracked().saturating_sub(1)),
            "Tab" => {
                let nx = match s.command_category.get_untracked() {
                    SC::All => SC::Messages,
                    SC::Messages => SC::Channels,
                    SC::Channels => SC::Members,
                    SC::Members => SC::All,
                };
                s.command_category.set(nx);
                s.command_selected_index.set(0);
            }
            "Enter" | "Return" => {
                rk.commit_composition();
                let picked = vis_m.with_untracked(|es| {
                    (!es.is_empty()).then(|| {
                        es[s.command_selected_index.get_untracked().min(es.len() - 1)].clone()
                    })
                });
                if let Some(e) = picked {
                    activate_palette_entry(s, e);
                }
            }
            "Escape" => {
                s.mark_escape_consumed();
                s.close_command_palette();
            }
            _ => {}
        }
    };
    let sinp = input()
        .element_ref(&iref)
        .test_id("cmd-palette-input")
        .auto_correct(false);
    let sinp = sinp.cursor(Cursor::Text).flex_1().min_w(px(0.0));
    let sinp = sinp.h(px([28.0, 40.0][t])).bg(P::transparent());
    let sinp = sinp.value(move || s.command_query.get());
    let sinp = sinp.placeholder(s.tr("searchHint"));
    let sinp = sinp.text_size(px([16.0, 15.0][t])).text_color(P::ink());
    let sinp = sinp.on_change(on_chg).on_key_down(on_key);
    let sinp = sinp.on_composition_change(move |c: &Composition| comp.set(c.composing));
    let sic = move |sz: f32| {
        dynamic(move || {
            let sc = !s.command_query.get().trim().is_empty()
                || s.command_channel_filter.get().is_some()
                || s.command_sender_filter.get().is_some();
            ico(Ic::Search, sz, [P::ink3(), P::ink()][sc as usize])
        })
    };
    let hrow = if mob {
        let clr = dynamic(move || {
            if s.command_query.get().is_empty() {
                view()
            } else {
                let u7 = view().test_id("cmd-palette-clear").role(BTN);
                let z2 = ico(Ic::Close, 16.0, P::ink3());
                let u7 = u7.cursor_pointer().wh(44.0, 44.0).rounded(px(R::FULL));
                let u7 = u7.center();
                let u7 = u7.on_press(move |_: &()| {
                    s.command_query.set(String::new());
                    s.command_selected_index.set(0);
                    trigger_palette_search(s, true);
                });
                u7.child(z2)
            }
        });
        let z3 = ui_txt(s.t("cancel"), 15.0, MED, P::ink2());
        let well = grow_row(8.0).min_h(px(40.0)).px(px(12.0));
        let well = well.rounded(px(R::MD)).bg(P::well()).child(sic(18.0));
        let well = well.c2(sinp, clr);
        let cls = ui_pressable("cmd-palette-close", move || {
            s.pop_mobile_screen(move || {
                s.mark_escape_consumed();
                s.close_command_palette();
            });
        });
        let cls = cls.min_w(px(44.0)).min_h(px(44.0)).px(px(10.0));
        let cls = cls.rounded(px(R::SM)).hov_sub();
        let cls = cls.active(|st| st.opacity(0.80)).center().child(z3);
        let u8 = ui_row(4.0).w_full().min_h(px(52.0)).pl(px(16.0));
        u8.pr(px(6.0)).py(px(6.0)).c2(well, cls)
    } else {
        let z5 = ui_txt("ESC", 11.0, SB, P::ink3()).font_family(F::MONO);
        let esc = ui_pressable("cmd-palette-close", move || s.close_command_palette());
        let esc = esc.pad_xy(7.0, 3.5).rounded(px(6.0)).bg(P::surface());
        let esc = esc.bdr(P::line_strong()).shadow_xs().hov_sub();
        let esc = esc.active(|st| st.opacity(0.82)).center().child(z5);
        let u9 = ui_row(10.0).w_full().pl(px(16.0)).pr(px(14.0)).pt(px(13.0));
        u9.pb(px(12.0)).c3(sic(20.0), sinp, esc)
    };
    let qi = (SC::Messages, "cmd-cat-messages", "sectionMessages");
    let qj = (SC::Channels, "cmd-cat-channels", "sectionChannels");
    let qk = (SC::Members, "cmd-cat-members", "sectionMembers");
    let ql = [(SC::All, "cmd-cat-all", "threadsFilterAll"), qi, qj, qk];
    let ql = ql.into_iter();
    let ql = ql.fold(ui_row(6.0), |r, (cat, tid, lk)| {
        r.child(cat_chip(cat, tid, lk))
    });
    let ql = ql.child(view().wh(1.0, 14.0).mx(px(2.0)).bg(P::line()));
    let fitems = ql.c2(ch_chip, snd_chip);
    let fbar = if mob {
        let z9 = view().pad_xy(12.0, 3.0).child(fitems);
        let z8 = scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .w_full()
            .child(z9);
        let ua = view().w_full().bg(P::surface()).border_b_1();
        ua.border_color(P::line()).child(z8)
    } else {
        let z9 = ui_row(0.0).pad_xy(12.0, 7.0).child(fitems);
        let z8 = scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .w_full()
            .child(z9);
        view()
            .w_full()
            .flex_shrink_0()
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .child(z8)
    };
    let body = palette_results_body(s, mob, hints, data_m, vis_m);
    let zb = if mob {
        body.flex_1().min_h(px(0.0))
    } else {
        body.flex_shrink(1.0).min_h(px(0.0))
    };
    let pcol = view()
        .w_full()
        .flex_col()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .c2(hrow, ui_divider());
    let mut pcol = pcol.c2(fbar, zb);
    if hints {
        pcol = pcol.child(palette_desktop_footer(s));
    }
    if mob {
        let zc = abs0().test_id("command-palette-dialog").bg(P::surface());
        let zc = zc.pt(move || {
            let chrome = s.viewport_chrome_memo.get();
            px(
                if chrome.titlebar_height > 0.0 && !s.viewport_flags_memo.get().is_touch {
                    chrome.titlebar_height
                } else {
                    chrome.safe_top
                },
            )
        });
        let uc = zc.pb(move || {
            let kb = keyboard_height().0.max(0.0);
            let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(kb.max(sb))
        });
        let uc = uc.pl(move || px(s.viewport_chrome_memo.get().safe_left));
        let uc = uc.pr(move || px(s.viewport_chrome_memo.get().safe_right));
        uc.flex_col().child(pcol.flex_1().min_h(px(0.0)))
    } else {
        let vp_now = s.viewport.get_untracked();
        let rm = vp_now.reduce_motion;
        let full_bleed_top = vp_now.chrome.full_bleed_top_inset();
        let fold_insets = computed(move || {
            let vp = s.viewport.get();
            let pad = if vp.width < 600.0 { 16.0 } else { 32.0 };
            s.fold_geometry.get().modal_horizontal_insets(&vp, pad)
        });
        let scrim = abs0().test_id("command-palette-scrim").bg(P::backdrop());
        let scrim = fade_backdrop(scrim.on_press(move |_: &()| s.close_command_palette()), rm);
        let dlg = boxed(R::LG, P::surface(), P::line_strong()).test_id("command-palette-dialog");
        let dlg = dlg
            .relative()
            .w_full()
            .max_w(move || px(fold_insets.get().2.map_or(640.0, |cap| 640.0_f32.min(cap))))
            .max_h(move || {
                let wh = window().height.0;
                px(if wh > 0.0 {
                    (wh - 32.0).clamp(280.0, 560.0)
                } else {
                    560.0
                })
            });
        let dlg =
            enter_command_palette(dlg.shadow_lg().overflow_hidden().flex_col().child(pcol), rm);
        let ud = abs0()
            .center()
            .pl(move || px(fold_insets.get().0))
            .pr(move || px(fold_insets.get().1))
            .pt(move || {
                let wh = window().height.0;
                let base: f32 = if wh > 0.0 && wh <= 620.0 { 16.0 } else { 48.0 };
                px(base.max(full_bleed_top + 12.0))
            })
            .pb(move || {
                let kb = keyboard_height().0.max(0.0);
                let wh = window().height.0;
                let base = if wh > 0.0 && wh <= 620.0 { 16.0 } else { 48.0 };
                px(if kb > 0.0 { kb + 16.0 } else { base })
            });
        ud.c2(scrim, dlg)
    }
}
fn is_valid_untrusted_image_uri(u: &str) -> bool {
    let trimmed = u.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    oarchat_markdown::is_safe_link_url(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("blob:"))
        || oarchat_ui::is_safe_raster_data_uri(trimmed)
}
fn is_valid_resolved_image_uri(u: &str) -> bool {
    const MAX_RESOLVED_IMAGE_DATA_URI_LEN: usize =
        (crate::state::MAX_UPLOAD_BYTES as usize) * 4 / 3 + 128;
    let trimmed = u.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    oarchat_markdown::is_safe_link_url(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("blob:"))
        || oarchat_ui::is_safe_raster_data_uri_with_limit(trimmed, MAX_RESOLVED_IMAGE_DATA_URI_LEN)
}
fn is_valid_av_media_uri(u: &str) -> bool {
    let trimmed = u.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    if oarchat_markdown::is_safe_link_url(trimmed)
        || trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("blob:"))
        || (trimmed
            .get(..8)
            .is_some_and(|p| p.eq_ignore_ascii_case("file:///"))
            && !trimmed.contains("/../")
            && !trimmed.ends_with("/.."))
    {
        return true;
    }
    let Some((prefix, _)) = trimmed.split_once(',') else {
        return false;
    };
    let lower = prefix.to_ascii_lowercase();
    (lower.starts_with("data:audio/") || lower.starts_with("data:video/"))
        && lower.ends_with(";base64")
}
fn resolve_file_url_untracked(s: S, fid: UId, fb: &Option<SS>) -> String {
    fid.and_then(|id| {
        s.resolved_file_urls
            .get_untracked(&(id, MV::Original))
            .or_else(|| s.resolved_file_urls.get_untracked(&(id, MV::Thumbnail)))
            .map(|x| x.to_string())
    })
    .filter(|x| !x.is_empty())
    .unwrap_or_else(|| fb.as_ref().map(|x| x.to_string()).unwrap_or_default())
}
fn create_channel_member_picker(s: S, p: VP, touch: bool) -> View {
    let toggle_member = move |uid: Uuid| {
        if touch {
            s.trigger_haptic(nsh_core::Haptic::Selection);
        }
        s.new_channel_member_ids.update(|list| {
            if let Some(pos) = list.iter().position(|id| *id == uid) {
                list.remove(pos);
            } else {
                list.push(uid);
            }
        });
    };

    let clear_btn_h = if touch { 44.0 } else { 24.0 };
    let header_row = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_txt(
                        s.t("createChannelMembersLabel"),
                        T::scaled(T::CAPTION, p.text_scale),
                        SB,
                        P::ink2(),
                    )
                    .line_height(px(T::scaled_line_height(17.0, p.text_scale)))
                    .truncate(),
                )
                .child(dynamic(move || {
                    let cnt = s.new_channel_member_ids.with(Vec::len);
                    if cnt == 0 {
                        return view();
                    }
                    view()
                        .test_id("create-channel-members-count")
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .child(
                            ui_txt(
                                s.tr_args(
                                    "createChannelMembersSelectedBadge",
                                    &[("count", &cnt.to_string())],
                                ),
                                T::scaled(T::MICRO, p.text_scale),
                                SB,
                                P::accent(),
                            )
                            .line_height(px(T::scaled_line_height(14.0, p.text_scale)))
                            .tabular_nums(),
                        )
                })),
        )
        .child(dynamic(move || {
            let cnt = s.new_channel_member_ids.with(Vec::len);
            if cnt == 0 {
                txt(
                    s.t("channelSettingsTopicOptional"),
                    T::scaled(T::MICRO, p.text_scale),
                    P::ink4(),
                )
                .line_height(px(T::scaled_line_height(15.0, p.text_scale)))
                .flex_shrink_0()
                .into_element()
            } else {
                ui_pressable("create-channel-members-clear", move || {
                    if touch {
                        s.trigger_haptic(nsh_core::Haptic::Selection);
                    }
                    s.new_channel_member_ids.set(Vec::new());
                })
                .flex_shrink_0()
                .min_h(px(clear_btn_h))
                .px(px(if touch { 10.0 } else { 8.0 }))
                .rounded(px(R::SM))
                .hover(|st| st.bg(P::subtle()))
                .active(|st| st.opacity(0.80))
                .items_center()
                .justify_center()
                .child(
                    ui_txt(
                        s.t("createChannelMembersClear"),
                        T::scaled(T::MICRO, p.text_scale),
                        MED,
                        P::ink3(),
                    )
                    .line_height(px(T::scaled_line_height(15.0, p.text_scale))),
                )
                .into_element()
            }
        }));

    let hint_line = txt(
        move || {
            s.tr(if s.new_channel_private.get() {
                "createChannelMembersHintPrivate"
            } else {
                "createChannelMembersHintPublic"
            })
        },
        T::scaled(T::MICRO, p.text_scale),
        P::ink3(),
    )
    .line_height(px(T::scaled_line_height(16.0, p.text_scale)));

    let selected_chips = dynamic(move || {
        let sel_ids = s.new_channel_member_ids.get();
        if sel_ids.is_empty() {
            return view();
        }
        let by_id: HashMap<Uuid, Mb> = s.members.with(|ms| {
            ms.iter()
                .filter(|m| !m.deactivated)
                .map(|m| (m.id, m.clone()))
                .collect()
        });
        let mut wrap = view()
            .test_id("create-channel-selected-members")
            .w_full()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0));
        for uid in sel_ids {
            let Some(m) = by_id.get(&uid) else {
                continue;
            };
            let nm = m.display_name.clone();
            let av = reactive_user_avatar(
                s,
                Some(uid),
                &nm,
                m.avatar_url.as_deref(),
                20.0,
                false,
                None,
            );
            let pill_inner = ui_row(6.0)
                .h(px(if touch { 34.0 } else { 28.0 }))
                .pl(px(4.0))
                .pr(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border(px(1.5))
                .border_color(P::selection_border())
                .child(av)
                .child(
                    ui_txt(nm, T::scaled(T::CAPTION, p.text_scale), MED, P::ink())
                        .line_height(px(T::scaled_line_height(16.0, p.text_scale)))
                        .max_w(px(if touch { 116.0 } else { 132.0 }))
                        .truncate(),
                )
                .child(ico(Ic::Close, 12.0, P::ink3()));
            let chip = ui_pressable(&format!("create-channel-selected-chip-{uid}"), move || {
                toggle_member(uid);
            })
            .key(format!("create-channel-selected-chip-{uid}"))
            .min_h(px(if touch { 44.0 } else { 28.0 }))
            .items_center()
            .justify_center()
            .active(|st| st.opacity(0.82))
            .child(pill_inner);
            wrap = wrap.child(chip);
        }
        wrap
    });

    // Statically mounted search box (kept OUTSIDE `dynamic` so typing CJK pinyin
    // never unmounts the input, drops focus, or interrupts IME composition).
    // On touch, outer 46pt height with 1pt border guarantees inner input >= 44pt.
    let search_h = if touch { 46.0 } else { 36.0 };
    let clear_search_sz = if touch { 44.0 } else { 26.0 };
    let search_inp = input()
        .test_id("create-channel-member-search")
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(P::transparent())
        .value(move || s.new_channel_member_query.get())
        .placeholder(move || s.tr("createChannelMembersSearchPlaceholder"))
        .text_size(px(T::scaled(
            if touch { T::BODY_MOBILE } else { T::SUBHEAD },
            p.text_scale,
        )))
        .text_color(P::ink())
        .on_change(move |v: &str| s.new_channel_member_query.set(v.to_string()));
    let search_clear = when(
        move || !s.new_channel_member_query.with(String::is_empty),
        move || {
            ui_pressable("create-channel-member-search-clear", move || {
                s.new_channel_member_query.set(String::new());
            })
            .flex_shrink_0()
            .w(px(clear_search_sz))
            .h(px(clear_search_sz))
            .rounded(px(R::SM))
            .hover(|st| st.bg(P::subtle()))
            .active(|st| st.opacity(0.78))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(s.t("freeCopyClear")))
            .child(ico(Ic::Close, 13.5, P::ink3()))
        },
    );
    let search_box = ui_row(8.0)
        .w_full()
        .h(px(search_h))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .focus_within(|st| st.border_color(P::accent()))
        .child(
            view()
                .flex_shrink_0()
                .child(ico(Ic::Search, 15.0, P::ink3())),
        )
        .child(search_inp)
        .child(search_clear);

    // Candidate list reacts ONLY to workspace members, current user, and search query
    // (NOT `new_channel_member_ids`), so toggling checkboxes updates in O(1) with zero
    // node teardown or scroll jump.
    let list_body = dynamic(move || {
        let me = s.current_user_id.get();
        let q_raw = s.new_channel_member_query.get();
        let ql = q_raw.trim().to_lowercase();
        let mut total_other = 0usize;
        let mut matched: Vec<(Mb, Option<String>)> = s.members.with(|ms| {
            let mut out = Vec::new();
            for m in ms {
                if m.deactivated || Some(m.id) == me {
                    continue;
                }
                total_other += 1;
                if ql.is_empty() {
                    out.push((m.clone(), None));
                    continue;
                }
                let direct_hit = m.display_name.to_lowercase().contains(&ql)
                    || m.title.to_lowercase().contains(&ql)
                    || m.email.to_lowercase().contains(&ql);
                if direct_hit {
                    out.push((m.clone(), None));
                } else if let Some((_, py)) =
                    oarchat_i18n::pinyin::match_pinyin(&m.display_name, &ql)
                {
                    out.push((m.clone(), Some(py)));
                } else if oarchat_i18n::pinyin::match_pinyin(&m.title, &ql).is_some() {
                    out.push((m.clone(), None));
                }
            }
            out
        });

        if total_other == 0 {
            return view()
                .key("cc-members-empty-ws")
                .w_full()
                .px(px(12.0))
                .py(px(16.0))
                .items_center()
                .justify_center()
                .child(
                    txt(
                        s.t("createChannelMembersEmptyWorkspace"),
                        T::scaled(T::CAPTION, p.text_scale),
                        P::ink3(),
                    )
                    .line_height(px(T::scaled_line_height(18.0, p.text_scale))),
                );
        }
        if matched.is_empty() {
            return view()
                .key("cc-members-empty-search")
                .w_full()
                .px(px(12.0))
                .py(px(16.0))
                .items_center()
                .justify_center()
                .child(
                    txt(
                        s.t("createChannelMembersEmptyNoMatch"),
                        T::scaled(T::CAPTION, p.text_scale),
                        P::ink3(),
                    )
                    .line_height(px(T::scaled_line_height(18.0, p.text_scale))),
                );
        }

        s.online_user_ids.with_untracked(|on| {
            matched.sort_by(|(a, _), (b, _)| {
                let oa = on.contains(&a.id);
                let ob = on.contains(&b.id);
                ob.cmp(&oa)
                    .then_with(|| {
                        a.display_name
                            .to_lowercase()
                            .cmp(&b.display_name.to_lowercase())
                    })
                    .then_with(|| a.id.cmp(&b.id))
            });
        });

        let total_rows = matched.len();
        let items: Arc<Vec<(usize, Mb, Option<String>)>> = Arc::new(
            matched
                .into_iter()
                .enumerate()
                .map(|(idx, (m, py))| (idx, m, py))
                .collect(),
        );
        let row_min_h = if touch { 48.0 } else { 42.0 };
        let av_sz = if touch { 32.0 } else { 28.0 };
        let list_h = if touch { 196.0 } else { 216.0 };

        adaptive_list_or_col(
            items,
            (6, row_min_h, list_h, 0.0),
            |(_, m, _)| format!("cc-m-{}", m.id),
            move |(_idx, m, py)| {
                let uid = m.id;
                let nm = m.display_name.clone();
                let is_guest = m.role == "guest";
                let sub_txt = if let Some(py_hint) = py {
                    Some(s.tr_args("mentionPickerPinyinHint", &[("pinyin", py_hint)]))
                } else if !m.title.trim().is_empty() {
                    Some(m.title.clone())
                } else if !m.email.trim().is_empty() {
                    Some(m.email.clone())
                } else {
                    None
                };
                let is_sel = move || s.new_channel_member_ids.with(|v| v.contains(&uid));
                let av = view().flex_shrink_0().child(reactive_user_avatar(
                    s,
                    Some(uid),
                    &nm,
                    m.avatar_url.as_deref(),
                    av_sz,
                    false,
                    Some(uid),
                ));
                let mut name_row = ui_row(6.0).w_full().min_w(px(0.0)).child(
                    ui_txt(
                        nm,
                        T::scaled(
                            if touch { T::BODY_MOBILE } else { T::SUBHEAD },
                            p.text_scale,
                        ),
                        MED,
                        P::ink(),
                    )
                    .line_height(px(T::scaled_line_height(
                        if touch { 20.0 } else { 18.0 },
                        p.text_scale,
                    )))
                    .truncate(),
                );
                if is_guest {
                    name_row = name_row.child(
                        view()
                            .flex_shrink_0()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(R::XS))
                            .bg(P::well())
                            .child(
                                ui_txt(
                                    s.t("createChannelMembersGuestBadge"),
                                    T::scaled(11.0, p.text_scale),
                                    MED,
                                    P::ink3(),
                                )
                                .line_height(px(T::scaled_line_height(13.0, p.text_scale))),
                            ),
                    );
                }
                let mut info = ui_col(1.5).flex_1().min_w(px(0.0)).child(name_row);
                if let Some(sub) = sub_txt {
                    info = info.child(
                        txt(sub, T::scaled(T::MICRO, p.text_scale), P::ink3())
                            .line_height(px(T::scaled_line_height(15.0, p.text_scale)))
                            .truncate(),
                    );
                }
                let checkbox = view()
                    .flex_shrink_0()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(6.0))
                    .border_1()
                    .bg(move || {
                        if is_sel() {
                            P::brand_surface()
                        } else {
                            P::surface()
                        }
                    })
                    .border_color(move || {
                        if is_sel() {
                            P::brand_surface()
                        } else {
                            P::line_strong()
                        }
                    })
                    .items_center()
                    .justify_center()
                    .child(when(is_sel, move || ico(Ic::Check, 12.5, P::on_brand())));
                let row = ui_pressable(&format!("create-channel-member-{uid}"), move || {
                    toggle_member(uid);
                })
                .role(AccessibilityRole::Checkbox)
                .w_full()
                .min_h(px(row_min_h))
                .px(px(12.0))
                .py(px(6.0))
                .bg(move || {
                    if is_sel() {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    }
                })
                .hover(move |st| {
                    st.bg(move || {
                        if is_sel() {
                            P::accent_soft()
                        } else {
                            P::subtle()
                        }
                    })
                })
                .active(|st| st.opacity(0.86))
                .flex_row()
                .items_center()
                .gap(px(10.0))
                .child(av)
                .child(info)
                .child(checkbox);

                let _ = total_rows;
                row.key(format!("cc-row-{uid}"))
            },
        )
    });

    let list_card = view()
        .test_id("create-channel-member-list")
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(list_body);

    ui_col(8.0)
        .test_id("create-channel-member-picker")
        .w_full()
        .child(ui_col(3.0).w_full().child(header_row).child(hint_line))
        .child(selected_chips)
        .child(search_box)
        .child(list_card)
}

fn overlay_create_channel(cx: Cx) -> View {
    let (qc, q3, s) = (Some("channelSettingsTopicOptional"), "create-channel", cx.s);
    let (q9, q5) = ("channelSettingsPrivateDesc", "channelSettingsPublicDesc");
    let (in_open, p, q4) = (signal(false), cx.p, "create-channel-kind-public");
    let (q8, qg) = ("create-channel-kind-private", "dialog-create-channel");
    let compact = p.is_compact_overlay();
    let (in_nm, touch) = (signal(String::new()), p.is_touch || compact);
    let vp_btn = ViewportProfile {
        is_touch: touch,
        ..p
    };
    let q0 = move |secs: &[(ChannelCategoryItem, Vec<ChannelItem>)]| {
        let def = secs
            .iter()
            .find(|(c, _)| c.is_default_channels())
            .or_else(|| secs.first())
            .map(|(c, _)| c.id);
        s.new_channel_category_id
            .get()
            .filter(|id| secs.iter().any(|(c, _)| c.id == *id))
            .or(def)
    };
    let q2 = move |cid: Uuid| s.new_channel_category_id.set(Some(cid));
    let q1 = move |nm: String| {
        ext::create_channel_category_with_select(s, nm, Some(s.new_channel_category_id))
    };
    let ps = s.new_channel_private;
    let cat_picker = channel_category_picker(s, p, touch, q3, false, in_open, in_nm, q0, q2, q1);
    let (q7, q6) = (move || !ps.get(), move || ps.set(false));
    let pub_c = vis_choice_card(s, q4, Ic::Hash, "public", q5, touch, false, q7, q6);
    let (qb, qa) = (move || ps.get(), move || ps.set(true));
    let prv_c = vis_choice_card(s, q8, Ic::Lock, "private", q9, touch, false, qb, qa);
    let lbl = |k, opt| fld_lbl(s, k, opt, false, None);
    let z0 = cx.inp("new-channel-name", s.new_channel_name, "channelNameHint");
    let nf = ui_col(6.0)
        .w_full()
        .child(lbl("channelName", None))
        .child(z0);
    let z1 = lbl("channelSettingsTopicLabel", qc);
    let z2 = cx.inp("new-channel-topic", s.new_channel_topic, "channelTopicHint");
    let tf = ui_col(6.0).w_full().c2(z1, z2);
    let z3 = vis_choice_group(p.width < 440.0, pub_c, prv_c);
    let vf = ui_col(6.0)
        .w_full()
        .child(lbl("visibility", None))
        .child(z3);
    let members_sec = create_channel_member_picker(s, p, touch);
    let body = ui_col(16.0)
        .w_full()
        .child(nf)
        .child(tf)
        .child(cat_picker)
        .child(vf)
        .child(members_sec);
    let reset = move || {
        batch(|| {
            s.new_channel_name.set(String::new());
            s.new_channel_topic.set(String::new());
            s.new_channel_private.set(false);
            s.new_channel_category_id.set(None);
            s.new_channel_member_ids.set(Vec::new());
            s.new_channel_member_query.set(String::new());
            s.overlay.set(None);
        });
    };
    let on_confirm = move || {
        let name = s.new_channel_name.get_untracked().trim().to_string();
        if name.is_empty() {
            return;
        }
        let topic = s.new_channel_topic.get_untracked().trim().to_string();
        let kind =
            ["public", "private"][s.new_channel_private.get_untracked() as usize].to_string();
        let tcat = s.new_channel_category_id.get_untracked();
        let me = s.current_user_id.get_untracked();
        let mut member_ids: Vec<Uuid> = Vec::new();
        for uid in s.new_channel_member_ids.get_untracked() {
            if Some(uid) != me && !uid.is_nil() && !member_ids.contains(&uid) {
                member_ids.push(uid);
            }
        }
        if s.is_live_connected() {
            live_api::create_live_channel(s, name, topic, kind, tcat, member_ids);
        } else {
            let (nid, mut list) = (Uuid::new_v4(), s.channels.get_untracked());
            let mut ch = mock_ch(nid, name, topic, &kind, true);
            let mut participants: Vec<ChannelParticipantItem> = Vec::new();
            s.members.with_untracked(|ms| {
                if let Some(me_id) = me
                    && let Some(m) = ms.iter().find(|x| x.id == me_id)
                {
                    participants.push(ChannelParticipantItem {
                        id: m.id,
                        display_name: m.display_name.clone(),
                        online: m.online,
                        avatar_url: m.avatar_url.clone(),
                        title: (!m.title.is_empty()).then(|| m.title.clone()),
                        status_emoji: m.status_emoji.clone(),
                        status_text: m.status_text.clone(),
                        status_expires_at: m.status_expires_at,
                    });
                }
                for uid in &member_ids {
                    if let Some(m) = ms.iter().find(|x| x.id == *uid && !x.deactivated) {
                        participants.push(ChannelParticipantItem {
                            id: m.id,
                            display_name: m.display_name.clone(),
                            online: m.online,
                            avatar_url: m.avatar_url.clone(),
                            title: (!m.title.is_empty()).then(|| m.title.clone()),
                            status_emoji: m.status_emoji.clone(),
                            status_text: m.status_text.clone(),
                            status_expires_at: m.status_expires_at,
                        });
                    }
                }
            });
            ch.participants = participants;
            list.push(ch);
            s.channels.set(list);
            if let Some(cid) = tcat {
                ext::assign_channel_to_category(s, cid, nid);
            }
            s.select_channel(nid);
            s.mobile_chat_open.set(true);
        }
        reset();
    };

    let cancel_btn = oarchat_ui::oarchat_action_button(
        "create-channel-cancel",
        None,
        s.t("cancel"),
        V::Secondary,
        vp_btn,
        true,
        compact,
        false,
        reset,
    );
    let confirm_btn = dynamic(move || {
        let can_submit = s.new_channel_name.with(|n| !n.trim().is_empty());
        oarchat_ui::oarchat_action_button(
            "create-channel-confirm",
            None,
            s.t("create"),
            V::Primary,
            vp_btn,
            can_submit,
            compact,
            false,
            on_confirm,
        )
    });
    let footer_actions = if compact {
        ui_row(8.0)
            .w_full()
            .child(view().flex_1().child(cancel_btn))
            .child(view().flex_1().child(confirm_btn))
    } else {
        ui_row(8.0).child(cancel_btn).child(confirm_btn)
    };
    let footer_leading = (!compact).then(|| {
        txt(
            move || {
                let cnt = s.new_channel_member_ids.with(Vec::len);
                if cnt == 0 {
                    s.tr("createChannelMembersFooterCreatorOnly")
                } else {
                    s.tr_args(
                        "createChannelMembersFooterSelected",
                        &[
                            ("count", &cnt.to_string()),
                            ("total", &(cnt + 1).to_string()),
                        ],
                    )
                }
            },
            T::scaled(T::CAPTION, p.text_scale),
            P::ink3(),
        )
        .line_height(px(T::scaled_line_height(17.0, p.text_scale)))
        .tabular_nums()
        .into_element()
    });
    let sub_el = txt(
        s.t("createChannelSubtitle"),
        T::scaled(T::CAPTION, p.text_scale),
        P::ink3(),
    )
    .line_height(px(T::scaled_line_height(17.5, p.text_scale)))
    .into_element();

    oarchat_ui::oarchat_rich_dialog_reactive(
        qg,
        Some((Ic::Hash, oarchat_ui::OarChatDialogIconTone::Accent)),
        s.t("newChannel"),
        Some(sub_el),
        520.0,
        p,
        || true,
        reset,
        body,
        footer_leading,
        footer_actions,
    )
}
fn mobile_sheet_backdrop(s: S, bd_tid: K, wrap: View) -> View {
    let rm = s.viewport.get_untracked().reduce_motion;
    let fold_insets = computed(move || {
        let vp = s.viewport.get();
        s.fold_geometry.get().modal_horizontal_insets(&vp, 0.0)
    });
    let scrim = fade_backdrop(
        abs0().bg(P::backdrop()).pointer_events(PointerEvents::None),
        rm,
    );
    let bd = view()
        .test_id(bd_tid)
        .relative()
        .flex_1()
        .min_h(px(24.0))
        .w_full();
    let bd = bd.on_press(move |_: &()| s.overlay.set(None));
    let u0 = abs0()
        .flex_col()
        .items_center()
        .pl(move || px(fold_insets.get().0))
        .pr(move || px(fold_insets.get().1))
        .pt(move || px(s.viewport_chrome_memo.get().safe_top.max(0.0)))
        .pb(move || px(keyboard_height().0.max(0.0)));
    let u0 = u0
        .on_press(move |_: &()| s.overlay.set(None))
        .child(scrim)
        .child(bd);
    u0.child(enter_modal_sheet(wrap.relative(), rm))
}
fn plus_big_tile(
    s: S,
    tid: K,
    ic: Ic,
    lk: K,
    sub_k: K,
    colors: (Col, Col, Col),
    cb: impl Act,
) -> View {
    let (acc, bg, bdr) = colors;
    let title = ui_txt(s.t(lk), 13.0, SB, P::ink()).truncate();
    let sub = txt(s.t(sub_k), 11.0, P::ink3()).truncate();
    let labels = ui_col(2.0).w_full().c2(title, sub);
    let icon = view()
        .flex_shrink_0()
        .w(px(40.0))
        .h(px(40.0))
        .rounded(px(11.0))
        .bg(bg)
        .border_1()
        .border_color(bdr)
        .center()
        .child(ico(ic, 19.0, acc));
    let tile = ui_pressable(tid, cb).w_full().min_h(px(94.0)).p(px(11.0));
    let tile = tile.rounded(px(14.0)).bg(P::subtle()).bdr(P::line());
    let tile = tile
        .flex_col()
        .items_start()
        .justify_between()
        .gap(px(10.0));
    let tile = tile.hover(|st| st.bg(P::sheet_bg()).border_color(P::accent_border()));
    tile.c2(icon, labels)
}
fn overlay_mobile_plus_tray(s: S, scope: ComposerScope) -> View {
    let ftile = |tid: K, ic: Ic, acc: Col, lk: K, kd: cmp_mod::ComposerBlockKind| {
        let v = ui_pressable(tid, move || {
            s.overlay.set(None);
            match scope {
                ComposerScope::Main => cmp_mod::apply_composer_block(s, kd),
                ComposerScope::Thread => apply_thread_block(s, kd),
            }
        });
        let u0 = v.w_full().min_h(px(58.0)).pad_xy(10.0, 9.0);
        let u1 = ui_txt(s.t(lk), T::CAPTION, MED, P::ink()).truncate();
        let u0 = u0.rounded(px(12.0)).bg(P::subtle()).bdr(P::line());
        let u0 = u0.flex_col().center().gap(px(5.0));
        let u0 = u0.hover(|st| st.bg(P::paper2()).border_color(P::line_strong()));
        u0.c2(ico(ic, 16.0, acc), u1)
    };
    let col1 = |el| flex1().child(el);
    let q9 = s.t("mobilePlusQuickFormatTitle");
    let (q4, q2) = ("mobile-plus-files-tile", "mobile-plus-media-tile");
    let q1 = move || {
        s.overlay.set(None);
        cmp_mod::trigger_composer_pick_media_for_scope(s, scope);
    };
    let t1 = plus_big_tile(
        s,
        q2,
        Ic::Image,
        "photosAndVideos",
        "mobilePlusMediaSubtitle",
        (P::accent(), P::accent_soft(), P::accent_border()),
        q1,
    );
    let q_cam = move || {
        s.overlay.set(None);
        crate::media_staging::trigger_mobile_camera_for_scope(s, scope, None);
    };
    let t_cam = plus_big_tile(
        s,
        "mobile-plus-camera-tile",
        Ic::Camera,
        "mobilePlusCameraTitle",
        "mobilePlusCameraSubtitle",
        (P::amber_text(), P::amber_soft(), P::amber_border()),
        q_cam,
    );
    let q3 = move || {
        s.overlay.set(None);
        cmp_mod::trigger_composer_pick_files_for_scope(s, scope);
    };
    let vp_now = s.viewport.get_untracked();
    let narrow_or_large_text = vp_now.width < 360.0 || vp_now.text_scale > 1.15;
    let top_r = if narrow_or_large_text {
        // 320px narrow screens & 130% accessibility text scale use a 2 + 1 layout so
        // Media, Camera, and Files titles never clip to unreadable fragments.
        let files_row = ui_pressable(q4, q3)
            .w_full()
            .min_h(px(54.0))
            .pad_xy(12.0, 10.0)
            .rounded(px(14.0))
            .bg(P::subtle())
            .bdr(P::line())
            .hover(|st| st.bg(P::sheet_bg()).border_color(P::accent_border()))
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
                        view()
                            .flex_shrink_0()
                            .w(px(36.0))
                            .h(px(36.0))
                            .rounded(px(10.0))
                            .bg(P::green_soft())
                            .border_1()
                            .border_color(P::green_border())
                            .center()
                            .child(ico(Ic::Paperclip, 17.0, P::green())),
                    )
                    .child(ui_col(2.0).flex_1().min_w(px(0.0)).c2(
                        ui_txt(s.t("avatarBrowseFiles"), 14.0, SB, P::ink()).truncate(),
                        txt(s.t("mobilePlusFilesSubtitle"), 11.0, P::ink3()).truncate(),
                    )),
            )
            .child(ico(Ic::ChevronRight, 16.0, P::ink3()));
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .gap(px(8.0))
                    .child(col1(t1))
                    .child(col1(t_cam)),
            )
            .child(files_row)
    } else {
        let t2 = plus_big_tile(
            s,
            q4,
            Ic::Paperclip,
            "avatarBrowseFiles",
            "mobilePlusFilesSubtitle",
            (P::green(), P::green_soft(), P::green_border()),
            q3,
        );
        view()
            .w_full()
            .flex_row()
            .gap(px(8.0))
            .child(col1(t1))
            .child(col1(t_cam))
            .child(col1(t2))
    };
    use cmp_mod::ComposerBlockKind as BK;
    let u4 = ui_txt(q9, T::CAPTION, SB, P::ink3());
    let f1 = ftile(
        "mobile-plus-format-code",
        Ic::Code,
        P::purple(),
        "markdownCode",
        BK::CodeFence,
    );
    let f2 = ftile(
        "mobile-plus-format-quote",
        Ic::Quote,
        P::amber_text(),
        "blockquote",
        BK::Quote,
    );
    let f3 = ftile(
        "mobile-plus-format-ul",
        Ic::ListBulleted,
        P::green(),
        "bulletedList",
        BK::BulletList,
    );
    let fmt_r = view().w_full().flex_row().gap(px(8.0)).child(col1(f1));
    let fmt_r = fmt_r.c2(col1(f2), col1(f3));
    let u2 = view().wh(36.0, 4.0).rounded(px(999.0)).bg(P::line_strong());
    let hdl = view().w_full().items_center().child(u2);
    let max_s = crate::state::MAX_ATTACHMENTS_PER_MSG.to_string();
    let title_row = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(
            ui_txt(s.t("mobilePlusSheetTitle"), 16.0, BLD, P::ink())
                .min_w(px(0.0))
                .truncate(),
        )
        .child(
            ui_txt(
                move || {
                    let limit_lbl = crate::billing_view::format_upload_limit_label(
                        s.effective_max_upload_bytes() as i64,
                    );
                    SharedString::from(s.tr_args(
                        "composerDropChipLimit",
                        &[("limit", &limit_lbl), ("max", &max_s)],
                    ))
                },
                11.0,
                MED,
                P::ink3(),
            )
            .test_id("mobile-plus-limit-label")
            .flex_shrink_0()
            .tabular_nums(),
        );
    let sh = ui_col(13.0).test_id("mobile-plus-tray-sheet").w_full();
    let sh = sh.rounded_t(px(24.0)).bg(P::surface()).border_t_1();
    let sh = sh.border_color(P::line_strong()).shadow_lg().px(px(16.0));
    let sh = sh.pt(px(10.0));
    let sh = sh.pb(move || {
        let sb = if keyboard_height().0 > 0.5 {
            0.0
        } else {
            s.viewport_chrome_memo.get().safe_bottom
        };
        px(16.0 + sb)
    });
    let sh = sh.c4(hdl, title_row, top_r, u4).child(fmt_r);
    let q8 = view().w_full().max_w(px(520.0)).on_press(|_: &()| {});
    let q8 = q8.child(sh);
    mobile_sheet_backdrop(s, "mobile-plus-tray-backdrop", q8)
}
fn quick_act_row(s: S, tid: K, ic: Ic, lk: K, cb: impl Act) -> View {
    let u2 = s0(ico(Ic::ChevronRight, 16.0, P::ink3()));
    let u0 = ui_txt(s.t(lk), T::BODY_MOBILE, MED, P::ink()).flex_1();
    let u0 = u0.min_w(px(0.0)).truncate();
    let l = grow_row(12.0).c2(s0(ico(ic, 17.0, P::ink2())), u0);
    let u1 = ui_pressable(tid, cb).w_full().min_h(px(48.0)).px(px(16.0));
    let u1 = with_row_press_feedback(u1, s).row_btw();
    u1.gap(px(12.0)).c2(l, u2)
}
fn overlay_mobile_quick_actions(s: S) -> View {
    let u0 = view().wh(36.0, 4.0).rounded(px(R::FULL));
    let q0 = move || s.open_create_channel(None);
    let q1 = "mobile-hub-compose-new-channel";
    let q3 = "mobile-hub-compose-browse-channels";
    let q5 = "mobile-hub-compose-new-category";
    let q7 = "mobile-hub-compose-invite";
    let div = || view().w_full().px(px(16.0)).child(ui_divider());
    let u0 = u0.bg(P::line_strong());
    let hdl = view().w_full().pt(px(10.0)).items_center().child(u0);
    let u1 = ui_txt(s.t("mobileHubQuickActions"), 13.0, SB, P::ink3());
    let ttl = view().w_full().px(px(16.0)).pt(px(10.0)).pb(px(8.0));
    let ttl = ttl.child(u1);
    let r0 = quick_act_row(s, q1, Ic::Hash, "newChannel", q0);
    let q2 = move || {
        ext::fetch_channel_directory(s);
        s.overlay.set(Some(AO::ChannelDirectory));
    };
    let r1 = quick_act_row(s, q3, Ic::Compass, "browseChannels", q2);
    let q4 = move || {
        s.new_category_name_input.set(String::new());
        s.overlay.set(Some(AO::CreateCategory));
    };
    let sh = boxed(20.0, P::surface(), P::line());
    let q6 = move || s.open_invite_workspace();
    let r2 = quick_act_row(s, q5, Ic::Folder, "newCategory", q4);
    let r3 = quick_act_row(s, q7, Ic::UserPlus, "inviteMembers", q6);
    let sh = sh.test_id("mobile-quick-compose-sheet").w_full();
    let sh = sh.shadow_lg().overflow_hidden().flex_col().child(hdl);
    let sh = sh.c4(ttl, ui_divider(), r0, div());
    let sh = sh.c4(r1, div(), r2, div()).child(r3);
    let wrap = view().w_full().max_w(px(520.0)).px(px(12.0));
    let wrap = wrap.pb(move || {
        let sb = if keyboard_height().0 > 0.5 {
            0.0
        } else {
            s.viewport_chrome_memo.get().safe_bottom
        };
        px(12.0 + sb)
    });
    let wrap = wrap.on_press(|_: &()| {}).child(sh);
    mobile_sheet_backdrop(s, "mobile-quick-actions-backdrop", wrap)
}
fn overlay_message_actions(cx: Cx, mid: Uuid) -> View {
    let (sheet_id, s, p) = ("sheet-message-actions", cx.s, cx.p);
    let tgt = s
        .messages
        .with_untracked(|ms| {
            ms.iter()
                .find(|m| m.id == mid || m.stable_key() == mid)
                .cloned()
        })
        .or_else(|| {
            s.threads_list.with_untracked(|tl| {
                tl.iter()
                    .find(|m| m.id == mid || m.stable_key() == mid)
                    .cloned()
            })
        });
    let mid = tgt.as_ref().map_or(mid, |m| m.id);
    let is_pending = tgt.as_ref().is_some_and(|m| m.pending_outbox);
    let is_thread_reply = tgt.as_ref().is_some_and(|m| m.parent_id.is_some());
    let in_this_thread = s.right_panel.get_untracked() == RP::Thread
        && (is_thread_reply || s.active_thread_root_id.get_untracked() == Some(mid));
    let can_mod = !is_pending
        && tgt
            .as_ref()
            .is_some_and(|m| untracked(|| ms::can_modify_message(s, m)));
    let can_quote = tgt
        .as_ref()
        .is_some_and(|m| !m.pending_outbox && m.parent_id.is_none() && !in_this_thread);
    let is_lat = s.later_ids.with_untracked(|set| set.contains(&mid));
    let reactions_snap = tgt
        .as_ref()
        .map(|m| m.reactions.clone())
        .unwrap_or_default();
    let is_edited = tgt.as_ref().is_some_and(|m| m.edited);
    let edited_at = tgt.as_ref().and_then(|m| m.edited_at);
    let q_msg = tgt.clone();
    let eb = tgt.map(|m| m.body).unwrap_or_default();
    let has_text = !eb.trim().is_empty();

    let mut spec = BottomSheetSpec::new(sheet_id);

    if !is_pending {
        // On ultra-narrow viewports (e.g. 320pt where inner card width is 292pt), reduce the
        // inline emoji count so every reaction button AND the 44pt "more" trigger stay inside
        // the sheet bounds with zero clipping and full >= 44pt touch targets.
        let max_emojis = if p.width < 360.0 {
            4
        } else if p.width < 390.0 {
            5
        } else {
            6
        };
        let quick_emojis = s.quick_reaction_emojis(max_emojis);
        let mut row = ui_row(4.0)
            .test_id("message-action-quick-reactions")
            .w_full()
            .px(px(8.0))
            .py(px(6.0))
            .justify_between();
        for (idx, em) in quick_emojis.into_iter().enumerate() {
            let mine = reactions_snap.iter().any(|r| r.emoji == em && r.mine);
            let em_click = em.clone();
            let btn = ui_pressable(&format!("message-action-rx-{idx}"), move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                s.toggle_reaction(mid, &em_click);
            })
            .flex_1()
            .min_w(px(40.0))
            .h(px(44.0))
            .rounded(px(10.0))
            .bg(if mine {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if mine {
                P::accent_border()
            } else {
                P::transparent()
            })
            .hover(|st| st.bg(P::subtle()))
            .active(|st| st.scale(0.90).bg(P::well()))
            .items_center()
            .justify_center()
            .child(text(em).text_size(px(19.0)).line_height(px(23.0)));
            row = row.child(btn);
        }
        let more_rx = ui_pressable("message-action-rx-more", move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.emoji_target_message_id.set(Some(mid));
            s.reaction_picker_anchor
                .set(crate::state::ReactionPickerAnchor::None);
            s.emoji_picker_for_thread.set(false);
            s.emoji_search_query.set(String::new());
            s.emoji_category.set(0);
            s.overlay.set(Some(AO::EmojiPicker));
        })
        .flex_shrink_0()
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(10.0))
        .bg(P::sheet_icon_bg())
        .hover(|st| st.bg(P::well()))
        .active(|st| st.scale(0.90))
        .items_center()
        .justify_center()
        .child(ico(Ic::Plus, 16.0, P::ink2()));
        spec = spec.top_slot(oarchat_sheet_inset_card(
            SheetSurfaceTone::Ceramic,
            row.child(more_rx),
        ));
    } else {
        spec = spec.header(SheetHeader::title_only(
            s.tr("messageActions"),
            None,
            Some(format!("{sheet_id}-cancel")),
            s.tr("cancel"),
        ));
    }

    let mut tiles = Vec::with_capacity(4);
    if !is_pending && can_quote {
        let qm = q_msg.clone();
        tiles.push(SheetQuickTile::new(
            format!("{sheet_id}-action-quote"),
            Ic::Reply,
            s.tr("quoteActionLabel"),
            true,
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                if let Some(ref m) = qm {
                    let _ = s.set_reply_target(m);
                }
            },
        ));
    }
    if !is_pending && !in_this_thread && !is_thread_reply {
        tiles.push(SheetQuickTile::new(
            format!("{sheet_id}-action-reply"),
            Ic::Threads,
            s.tr("sheetQuickThread"),
            tiles.is_empty(),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                s.open_thread(mid);
            },
        ));
    }
    if has_text {
        let eb_cp = eb.clone();
        tiles.push(SheetQuickTile::new(
            format!("{sheet_id}-action-copy"),
            Ic::Copy,
            s.tr("sheetQuickCopy"),
            tiles.is_empty(),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                ms::copy_message_plain_text(s, eb_cp.clone(), s.tr("nshToastCopiedText"));
            },
        ));
    }
    if !is_pending {
        tiles.push(SheetQuickTile::new(
            format!("{sheet_id}-action-save"),
            Ic::Saved,
            s.tr("sheetQuickSaveBookmark"),
            false,
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                s.toggle_saved(mid);
            },
        ));
    }
    if !tiles.is_empty() {
        spec = spec.quick_tiles(tiles);
    }

    let mut rows = Vec::with_capacity(5);
    if has_text {
        let eb_fc = eb.clone();
        let qm_fc = q_msg;
        rows.push(SheetRow::action(
            format!("{sheet_id}-action-free_copy"),
            Ic::TextSelect,
            s.tr("nshCtxFreeCopy"),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                let into_thread = qm_fc.as_ref().is_some_and(|m| m.parent_id.is_some())
                    || (s.right_panel.get_untracked() == RP::Thread
                        && s.active_thread_root_id.get_untracked() == Some(mid));
                s.overlay.set(Some(AO::FreeCopyDialog {
                    body: eb_fc.clone(),
                    into_thread,
                }));
            },
        ));
    }
    if !is_pending {
        rows.push(SheetRow::action(
            format!("{sheet_id}-action-multiselect"),
            Ic::ListChecks,
            s.tr("nshCtxMultiSelect"),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.multi_select_ids.update(|sel| {
                    sel.insert(mid);
                });
                s.overlay.set(None);
            },
        ));
        rows.push(SheetRow::action(
            format!("{sheet_id}-action-later"),
            Ic::Clock,
            s.tr(if is_lat {
                "nshCtxUnlater"
            } else {
                "nshCtxLater"
            }),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                s.toggle_later(mid);
            },
        ));
        rows.push(SheetRow::action(
            format!("{sheet_id}-action-clip-notebook"),
            Ic::BookOpen,
            s.tr("notebookClipToNotebook"),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(None);
                crate::notebook_api::clip_message_to_notebook(s, mid);
            },
        ));
        if !is_thread_reply {
            rows.push(SheetRow::action(
                format!("{sheet_id}-action-pin"),
                Ic::Pin,
                s.tr("nshSheetPinToggle"),
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.overlay.set(None);
                    s.toggle_pin(mid);
                },
            ));
        }
        if can_mod {
            let in_thread_ctx = is_thread_reply
                || (s.right_panel.get_untracked() == RP::Thread
                    && s.active_thread_root_id.get_untracked() == Some(mid));
            rows.push(SheetRow::action(
                format!("{sheet_id}-action-edit"),
                Ic::Edit,
                s.tr("edit"),
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.overlay.set(None);
                    s.start_edit_message(mid, in_thread_ctx);
                },
            ));
        }
    }
    if !rows.is_empty() {
        spec = spec.group(rows);
    }

    if can_mod {
        spec = spec.group(vec![SheetRow::danger(
            format!("{sheet_id}-action-delete"),
            Ic::Trash,
            s.tr("nshCtxDelete"),
            move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.overlay.set(Some(AO::ConfirmDeleteMessage(mid)));
            },
        )]);
    }

    if is_edited {
        spec = spec.footnote(ms::format_edited_tooltip(s, edited_at));
    }

    oarchat_bottom_sheet_overlay(
        None,
        Some("message-action-sheet-scrim"),
        spec,
        p,
        move || {
            let c = s.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        move || s.overlay.set(None),
    )
}
fn preview_close_btn(s: S, id: &str, on_close: impl Fn() + 'static) -> View {
    ui_pressable(id, on_close)
        .flex_shrink_0()
        .w(px(32.0))
        .h(px(32.0))
        .rounded(px(R::FULL))
        .bg(P::lightbox_chrome_bg())
        .border_1()
        .border_color(P::lightbox_border())
        .hover(|st| {
            st.bg(P::lightbox_chrome_hover())
                .border_color(P::lightbox_border_strong())
        })
        .tooltip(oarchat_tooltip(move || {
            SS::from(s.tr("imagePreviewCloseLabel"))
        }))
        .items_center()
        .justify_center()
        .child(ico(Ic::Close, 15.0, P::lightbox_ink_soft()))
}

fn preview_dock_btn(
    id: &str,
    icon: Ic,
    label: Option<String>,
    tip: impl Fn() -> SS + 'static,
    enabled: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let has_lbl = label.as_deref().is_some_and(|l| !l.is_empty());
    let fg = move || [P::lightbox_ink_disabled(), P::lightbox_ink_soft()][enabled() as usize];
    let mut b = ui_pressable(id, move || {
        if enabled() {
            on_press();
        }
    })
    .cursor(move || [Cursor::Default, Cursor::Pointer][enabled() as usize])
    .min_w(px(if has_lbl { 30.0 } else { 32.0 }))
    .h(px(30.0))
    .px(px(if has_lbl { 9.0 } else { 7.0 }))
    .rounded(px(R::FULL))
    .bg(P::transparent())
    .hover(move |st| {
        st.bg(move || [P::transparent(), P::lightbox_dock_hover()][enabled() as usize])
    })
    .tooltip(oarchat_tooltip(tip))
    .flex_row()
    .items_center()
    .justify_center()
    .gap(px(5.0))
    .child(ico(icon, 15.0, fg));
    if let Some(l) = label.filter(|x| !x.is_empty()) {
        b = b.child(ui_txt(l, 12.0, MED, P::lightbox_ink_soft()).text_color(fg));
    }
    b
}

fn preview_circle_btn(
    id: &str,
    icon: Ic,
    icon_sz: f32,
    hit_sz: f32,
    vis_sz: f32,
    tip: impl Fn() -> SS + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let circle = view()
        .w(px(vis_sz))
        .h(px(vis_sz))
        .rounded(px(R::FULL))
        .bg(P::lightbox_circle_bg())
        .border_1()
        .border_color(P::lightbox_border())
        .hover(|st| {
            st.bg(P::lightbox_circle_hover())
                .border_color(P::lightbox_border_strong())
        })
        .center()
        .child(ico(icon, icon_sz, P::lightbox_ink()));
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(hit_sz))
        .h(px(hit_sz))
        .center()
        .tooltip(oarchat_tooltip(tip))
        .child(circle)
}

fn preview_dock_divider() -> View {
    view()
        .w(px(1.0))
        .h(px(16.0))
        .mx(px(4.0))
        .flex_shrink_0()
        .bg(P::lightbox_border())
}

fn preview_dock_primary_btn(
    id: &str,
    icon: Ic,
    label: Option<String>,
    tip: impl Fn() -> SS + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    let has_lbl = label.as_deref().is_some_and(|l| !l.is_empty());
    let mut b = ui_pressable(id, on_press)
        .cursor_pointer()
        .min_w(px(if has_lbl { 36.0 } else { 32.0 }))
        .h(px(30.0))
        .px(px(if has_lbl { 12.0 } else { 8.0 }))
        .rounded(px(R::FULL))
        .bg(P::brand_surface())
        .hover(|st| st.bg(P::brand_surface_deep()))
        .tooltip(oarchat_tooltip(tip))
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(ico(icon, 14.5, P::on_brand()));
    if let Some(l) = label.filter(|x| !x.is_empty()) {
        b = b.child(ui_txt(l, 12.0, SB, P::on_brand()));
    }
    b
}

fn preview_header_ghost_btn(
    id: &str,
    icon: Ic,
    label: String,
    active: impl Fn() -> bool + Copy + 'static,
    on_press: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(move || {
            if active() {
                P::accent_soft()
            } else {
                P::lightbox_keycap_bg()
            }
        })
        .border_1()
        .border_color(move || {
            if active() {
                P::accent_border()
            } else {
                P::lightbox_border()
            }
        })
        .hover(|st| {
            st.bg(P::lightbox_chrome_hover())
                .border_color(P::lightbox_border_strong())
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(ico(icon, 13.5, P::lightbox_ink_soft()))
        .child(ui_txt(label, 12.0, MED, P::lightbox_ink_soft()))
}

#[allow(clippy::too_many_arguments)]
fn media_obsidian_bottom_sheet_overlay(
    s: S,
    sheet_id: &'static str,
    title: String,
    subtitle: String,
    thumb_src: Option<ImageSrc>,
    fallback_icon: Ic,
    quick_tiles: Vec<SheetQuickTile>,
    rows: Vec<SheetRow>,
    p: VP,
    on_cancel: impl Fn() + Copy + 'static,
) -> View {
    let header = if let Some(src) = thumb_src {
        let thumb = view()
            .w(px(40.0))
            .h(px(40.0))
            .rounded(px(10.0))
            .overflow_hidden()
            .bg(P::obsidian_sheet_icon_bg())
            .border_1()
            .border_color(P::obsidian_sheet_border())
            .child(image(src).w_full().h_full().object_fit(ResizeMode::Cover));
        SheetHeader::with_thumb(
            thumb,
            title,
            (!subtitle.is_empty()).then_some(subtitle),
            Some(format!("{sheet_id}-cancel")),
            s.tr("cancel"),
        )
    } else {
        SheetHeader::with_icon(
            fallback_icon,
            SheetBadgeTone::Accent,
            title,
            (!subtitle.is_empty()).then_some(subtitle),
            Some(format!("{sheet_id}-cancel")),
            s.tr("cancel"),
        )
    };
    let spec = BottomSheetSpec::obsidian(sheet_id)
        .header(header)
        .quick_tiles(quick_tiles)
        .group(rows);
    oarchat_bottom_sheet_overlay(
        None,
        Some(&format!("{sheet_id}-scrim")),
        spec,
        p,
        move || {
            let c = s.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        on_cancel,
    )
}

#[allow(clippy::too_many_arguments)]
fn preview_dark_desktop_header(
    s: S,
    icon: Ic,
    close_id: &'static str,
    title_fn: impl Fn() -> String + 'static,
    meta_fn: impl Fn() -> String + 'static,
    extra_right: Option<View>,
    on_close: impl Fn() + Copy + 'static,
) -> View {
    let c = s.viewport.get_untracked().chrome;
    if c.controls_side == Wcs::Trailing {
        let win_bar = ui_row(7.0)
            .test_id("lightbox-windows-titlebar")
            .w_full()
            .h(px(c.titlebar_height.max(32.0)))
            .pl(px(14.0))
            .pr(px(c.top_trailing_inset.max(150.0)))
            .bg(P::lightbox_windows_bar())
            .border_b_1()
            .border_color(P::lightbox_border())
            .window_drag(true)
            .child(
                view()
                    .flex_shrink_0()
                    .child(ico(icon, 14.0, P::lightbox_ink_muted())),
            )
            .child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .overflow_hidden()
                    .child(
                        ui_txt(
                            move || SS::from(title_fn()),
                            12.0,
                            SB,
                            P::lightbox_ink_soft(),
                        )
                        .truncate(),
                    ),
            )
            .child(dynamic(move || {
                let m = meta_fn();
                if m.is_empty() {
                    view()
                } else {
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .overflow_hidden()
                        .child(
                            txt(format!("\u{00B7} {m}"), 11.0, P::lightbox_ink_muted())
                                .tabular_nums()
                                .truncate(),
                        )
                }
            }));
        let mut sub_row = ui_row(6.0)
            .test_id("lightbox-top-bar")
            .w_full()
            .h(px(44.0))
            .px(px(16.0))
            .justify_end();
        if let Some(er) = extra_right {
            sub_row = sub_row.child(er);
        }
        sub_row = sub_row.child(preview_close_btn(s, close_id, on_close));
        view().w_full().flex_col().c2(win_bar, sub_row)
    } else {
        let initial_leading = c.controls_side == Wcs::Leading;
        let row = ui_row(0.0)
            .test_id("lightbox-top-bar")
            .w_full()
            .min_h(move || px(s.viewport_chrome_memo.get().safe_top + 52.0))
            .pt(move || px(s.viewport_chrome_memo.get().safe_top + 10.0))
            .pb(px(10.0))
            .pl(move || {
                let ch = s.viewport_chrome_memo.get();
                let has_leading = ch.controls_side == Wcs::Leading && ch.top_leading_inset > 0.5;
                px(if has_leading {
                    ch.top_leading_inset.max(85.0) + ch.safe_left
                } else {
                    16.0 + ch.safe_left
                })
            })
            .pr(move || px(16.0 + s.viewport_chrome_memo.get().safe_right))
            .border_b_1()
            .border_color(P::lightbox_border())
            .window_drag(initial_leading)
            .child(when(
                move || {
                    let ch = s.viewport_chrome_memo.get();
                    ch.controls_side == Wcs::Leading && ch.top_leading_inset > 0.5
                },
                || {
                    view()
                        .test_id("image-preview-chrome-divider")
                        .w(px(1.0))
                        .h(px(18.0))
                        .mr(px(10.0))
                        .flex_shrink_0()
                        .bg(P::lightbox_border())
                },
            ));
        let titles = grow_col(1.0)
            .overflow_hidden()
            .child(
                ui_txt(move || SS::from(title_fn()), 13.0, SB, P::lightbox_ink())
                    .truncate()
                    .line_height(px(17.0)),
            )
            .child(dynamic(move || {
                let m = meta_fn();
                if m.is_empty() {
                    view()
                } else {
                    view().overflow_hidden().child(
                        txt(m, 11.0, P::lightbox_ink_muted())
                            .tabular_nums()
                            .truncate()
                            .line_height(px(15.0)),
                    )
                }
            }));
        let mut right_box = ui_row(6.0).flex_shrink_0();
        if let Some(er) = extra_right {
            right_box = right_box.child(er);
        }
        right_box = right_box.child(preview_close_btn(s, close_id, on_close));
        row.child(titles)
            .child(view().w(px(12.0)).flex_shrink_0())
            .child(right_box)
    }
}

fn jump_to_preview_origin(s: S, orig: crate::state::FileOriginInfo, on_close: impl Fn()) {
    let resolve_id = |id: Uuid| -> Uuid {
        s.messages
            .with_untracked(|ms| {
                ms.iter()
                    .find(|m| m.id == id || m.stable_key() == id)
                    .map(|m| m.id)
            })
            .or_else(|| {
                s.threads_list.with_untracked(|tl| {
                    tl.iter()
                        .find(|m| m.id == id || m.stable_key() == id)
                        .map(|m| m.id)
                })
            })
            .unwrap_or(id)
    };
    let resolved_msg_id = resolve_id(orig.message_id);
    let resolved_parent_id = orig.parent_id.map(resolve_id);
    on_close();
    batch(|| {
        s.right_panel.set(RP::None);
        s.rail_view.set(RV::Home);
        if let Some(root_id) = resolved_parent_id {
            s.jump_to_message(orig.channel_id, root_id);
            s.open_thread(root_id);
            s.thread_scroll_to_message_request
                .set(Some(resolved_msg_id));
            s.trigger_message_highlight(resolved_msg_id);
        } else {
            s.jump_to_message(orig.channel_id, resolved_msg_id);
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn overlay_image_lightbox(
    cx: Cx,
    fid: UId,
    title: String,
    url: Option<SS>,
    size_bytes: u64,
    width: Option<u32>,
    height: Option<u32>,
    gallery: Vec<AttachmentItem>,
    initial_index: usize,
    origin: Option<crate::state::PreviewOrigin>,
) -> View {
    let (s, p) = (cx.s, cx.p);
    // Distinguish touch-native full-screen mobile vs desktop strictly by `p.is_touch` so
    // narrow desktop windows (<900px) keep macOS/Windows chrome clearance & wheel zoom.
    let is_mobile = p.is_touch;
    let narrow_desktop = p.width < 720.0;
    let gallery_arc = Arc::new(gallery);
    let gallery_len = gallery_arc.len();
    let cur_idx = signal(if gallery_len > 0 {
        initial_index.min(gallery_len - 1)
    } else {
        0
    });
    s.lightbox_mobile_sheet_open.set(false);
    let mobile_drag_y = signal(0.0f32);
    let mobile_drag_x_anim = animated_value(0.0f32);
    let swipe_state: Stored<GallerySwipeState> = stored(GallerySwipeState::default());
    let pan_active: Stored<bool> = stored(false);
    let last_pan_end_ms: Stored<i64> = stored(0);
    let in_post_pan_guard = move || {
        let last = last_pan_end_ms.get();
        last > 0 && chrono::Utc::now().timestamp_millis().saturating_sub(last) < 260
    };
    let mobile_zoom_pill_visible = signal(false);
    let desktop_inspector_open = signal(false);
    let stage_bounds = signal((0.0f32, 0.0f32));
    let loaded_dims: Sig<Option<(f32, f32)>> = signal(None);
    let drag_anchor: Stored<Option<(f32, f32)>> = stored(None);
    let tap_gen: Stored<u64> = stored(0);
    let zoom_pill_gen: Stored<u64> = stored(0);
    let ov_owner = nsh_core::prelude::Owner::current();
    let initial_scale = s.lightbox_zoom.get_untracked().scale.clamp(1.0, 5.0);
    let pinch_anim = animated_value(initial_scale);
    // Smooth rubber-band outside [1.0, 5.0] during active two-finger pinch; snaps back on release.
    let live_pinch_scale = pinch_anim.interpolate(&[0.5, 1.0, 5.0, 7.0], &[0.82, 1.0, 5.0, 5.45]);
    let pinching: Stored<bool> = stored(false);
    let pinch_start_scale: Stored<f32> = stored(initial_scale);
    let pinch_anim_synced_to: Stored<f32> = stored(initial_scale);
    let pinch_consumed_touch: Stored<bool> = stored(false);
    let last_pinch_end_ms: Stored<i64> = stored(0);
    let in_post_pinch_guard = move || {
        let last = last_pinch_end_ms.get();
        last > 0 && chrono::Utc::now().timestamp_millis().saturating_sub(last) < 180
    };
    effect(move || {
        let sc = s.lightbox_zoom.get().scale;
        if !pinching.get() && (pinch_anim_synced_to.get() - sc).abs() > 1e-4 {
            pinch_anim_synced_to.replace(sc);
            pinch_anim.set(sc);
        }
    });
    let stage_vw_vh = move || -> (f32, f32) {
        let (sw, sh) = stage_bounds.get_untracked();
        let vw = if sw > 1.0 {
            sw
        } else {
            s.viewport.with_untracked(|v| v.width.max(320.0))
        };
        let vh = if sh > 1.0 {
            sh
        } else {
            s.viewport_height.get_untracked().max(480.0)
        };
        (vw, vh)
    };

    type LightboxItemMeta = (
        UId,
        String,
        String,
        Option<SS>,
        u64,
        Option<u32>,
        Option<u32>,
        Option<String>,
    );
    let title_arc = Arc::new(title);
    let url_arc = Arc::new(url);
    let cur_item = {
        let g = Arc::clone(&gallery_arc);
        let t = Arc::clone(&title_arc);
        let u = Arc::clone(&url_arc);
        move || -> LightboxItemMeta {
            if !g.is_empty() {
                let it = &g[cur_idx.get().min(g.len() - 1)];
                (
                    Some(it.id),
                    att::display_attachment_name(&it.name).to_string(),
                    it.mime.clone(),
                    None,
                    it.size_bytes,
                    it.width,
                    it.height,
                    it.thumbhash.clone(),
                )
            } else {
                (
                    fid,
                    att::display_attachment_name(t.as_str()).to_string(),
                    String::new(),
                    (*u).clone(),
                    size_bytes,
                    width,
                    height,
                    None,
                )
            }
        }
    };
    let cur_item_untracked = {
        let g = Arc::clone(&gallery_arc);
        let t = Arc::clone(&title_arc);
        let u = Arc::clone(&url_arc);
        move || -> LightboxItemMeta {
            if !g.is_empty() {
                let it = &g[cur_idx.get_untracked().min(g.len() - 1)];
                (
                    Some(it.id),
                    att::display_attachment_name(&it.name).to_string(),
                    it.mime.clone(),
                    None,
                    it.size_bytes,
                    it.width,
                    it.height,
                    it.thumbhash.clone(),
                )
            } else {
                (
                    fid,
                    att::display_attachment_name(t.as_str()).to_string(),
                    String::new(),
                    (*u).clone(),
                    size_bytes,
                    width,
                    height,
                    None,
                )
            }
        }
    };

    let close_cb = move || {
        s.lightbox_mobile_sheet_open.set(false);
        s.lightbox_zoom.set(Default::default());
        s.lightbox_rotation_deg.set(0);
        s.close_overlay();
    };
    let reset_zoom = move || {
        s.lightbox_zoom.set(Default::default());
        s.lightbox_rotation_deg.set(0);
    };
    let step_zoom = move |factor: f32| {
        let (vw, vh) = stage_vw_vh();
        let mut z = s.lightbox_zoom.get_untracked();
        z.zoom_by(factor, vw, vh);
        s.lightbox_zoom.set(z);
    };
    let rotate_90 = move || {
        s.lightbox_rotation_deg
            .set((s.lightbox_rotation_deg.get_untracked() + 90) % 360);
    };
    let prefetch_gallery_around = {
        let g = Arc::clone(&gallery_arc);
        move |center: usize| {
            if !s.is_live_connected_untracked() {
                return;
            }
            if let Some(it) = g.get(center) {
                live_api::resolve_file_media_url_priority(s, it.id, "original", &it.mime, true);
            }
            for adj in [center.checked_sub(1), Some(center + 1)]
                .into_iter()
                .flatten()
            {
                if let Some(it) = g.get(adj) {
                    live_api::resolve_file_media_url(s, it.id, "original", &it.mime);
                }
            }
        }
    };
    let step_gallery = {
        let g = Arc::clone(&gallery_arc);
        let prefetch = prefetch_gallery_around.clone();
        move |delta: isize| {
            if g.len() <= 1 {
                return;
            }
            let cur = cur_idx.get_untracked() as isize;
            let next = (cur + delta).clamp(0, (g.len() - 1) as isize) as usize;
            if next != cur as usize {
                loaded_dims.set(None);
                cur_idx.set(next);
                reset_zoom();
                prefetch(next);
            }
        }
    };

    let matching_support_att = move |cfid: Option<Uuid>, curl: &Option<SharedString>| {
        if cfid.is_some() {
            return None;
        }
        let target_u = curl.as_ref()?;
        s.support.lightbox_attachment.with_untracked(|opt| {
            opt.as_ref()
                .filter(|(u, _)| u == target_u)
                .map(|(_, att)| att.clone())
        })
    };

    let do_copy_image = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, _, _, curl, _, _, _, _) = ci();
            ext::copy_image_to_clipboard(s, cfid, curl);
        }
    };
    let do_save = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, nm, mm, curl, _, _, _, _) = ci();
            if let Some(id) = cfid {
                ext::save_file_to_device(
                    s,
                    id,
                    (!nm.trim().is_empty()).then_some(nm),
                    (!mm.trim().is_empty()).then_some(mm),
                );
            } else if let Some(att) = matching_support_att(cfid, &curl) {
                crate::support_api::download_support_attachment(s, att);
            } else {
                open_safe_url(s, &resolve_file_url_untracked(s, cfid, &curl));
            }
        }
    };
    let do_share = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, nm, mm, curl, _, _, _, _) = ci();
            if let Some(id) = cfid {
                ext::share_file_native(
                    s,
                    id,
                    (!nm.trim().is_empty()).then_some(nm),
                    (!mm.trim().is_empty()).then_some(mm),
                );
            } else if let Some(att) = matching_support_att(cfid, &curl) {
                crate::support_api::download_support_attachment(s, att);
            } else {
                open_safe_url(s, &resolve_file_url_untracked(s, cfid, &curl));
            }
        }
    };
    let do_open_ext = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, nm, mm, curl, _, _, _, _) = ci();
            if let Some(id) = cfid {
                ext::open_file_with_system_app(
                    s,
                    id,
                    (!nm.trim().is_empty()).then_some(nm),
                    (!mm.trim().is_empty()).then_some(mm),
                );
            } else if let Some(att) = matching_support_att(cfid, &curl) {
                crate::support_api::download_support_attachment(s, att);
            } else {
                let u = resolve_file_url_untracked(s, cfid, &curl);
                if !u.is_empty() && oarchat_markdown::is_safe_link_url(&u) {
                    open_safe_url(s, &u);
                }
            }
        }
    };
    let do_forward = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, nm, mm, _, sb, w_o, h_o, th) = ci();
            if let Some(id) = cfid {
                let (rn, rm, rsz, rw, rh, rth) = s.resolve_known_file_meta(
                    id,
                    (!nm.trim().is_empty()).then_some(nm.as_str()),
                    (!mm.trim().is_empty()).then_some(mm.as_str()),
                );
                s.lightbox_mobile_sheet_open.set(false);
                s.overlay.set(Some(AO::ForwardAttachment {
                    file_id: id,
                    name: rn,
                    mime: rm,
                    size_bytes: if sb > 0 { sb } else { rsz },
                    width: w_o.or(rw),
                    height: h_o.or(rh),
                    thumbhash: th.or(rth),
                }));
            }
        }
    };
    let do_jump_origin = {
        let ci = cur_item_untracked.clone();
        move || {
            let (cfid, _, _, _, _, _, _, _) = ci();
            if let Some(orig) = s.resolve_file_origin(cfid, origin) {
                jump_to_preview_origin(s, orig, close_cb);
            }
        }
    };

    // Keyboard shortcuts strictly scoped to this mounted overlay's Owner.
    let key_opts = KeyOptions {
        when: When::Always,
        ..Default::default()
    };
    on_key_with("plus", key_opts, move |_| step_zoom(1.25));
    on_key_with("shift+=", key_opts, move |_| step_zoom(1.25));
    on_key_with("minus", key_opts, move |_| step_zoom(0.8));
    on_key_with("0", key_opts, move |_| reset_zoom());
    on_key_with("r", key_opts, move |_| rotate_90());
    {
        let ext_k = do_open_ext.clone();
        on_key_with("o", key_opts, move |_| ext_k());
    }
    {
        let cp_k1 = do_copy_image.clone();
        let cp_k2 = do_copy_image.clone();
        let sv_k1 = do_save.clone();
        let sv_k2 = do_save.clone();
        on_key_with("cmd+c", key_opts, move |_| cp_k1());
        on_key_with("ctrl+c", key_opts, move |_| cp_k2());
        on_key_with("cmd+s", key_opts, move |_| sv_k1());
        on_key_with("ctrl+s", key_opts, move |_| sv_k2());
    }
    if gallery_len > 1 {
        let prev_k = step_gallery.clone();
        let next_k = step_gallery.clone();
        on_key_with("left", key_opts, move |_| prev_k(-1));
        on_key_with("right", key_opts, move |_| next_k(1));
    }

    let preset_svg: Memo<Option<&'static str>> = {
        let ci = cur_item.clone();
        computed(move || {
            let (_, _, _, curl, _, _, _, _) = ci();
            curl.as_deref()
                .and_then(|u| u.strip_prefix("preset:"))
                .and_then(oarchat_theme::preset_avatar_by_id)
                .map(|pr| pr.svg_markup())
        })
    };
    let msrc: Memo<Option<ImageSrc>> = {
        let ci = cur_item.clone();
        computed(move || {
            let (cfid, _, _, curl, _, _, _, _) = ci();
            if let Some(u) = watch_resolved_url(s, cfid).filter(|u| is_valid_resolved_image_uri(u))
            {
                return Some(ImageSrc::from(u));
            }
            if let Some(th) = cfid.and_then(|id| s.thumbhash_srcs.watch(id)) {
                return Some(th);
            }
            if let Some(bundled) = curl.as_deref().and_then(oarchat_ui::bundled_avatar_uri) {
                return Some(ImageSrc::from(SharedString::from(bundled)));
            }
            curl.as_ref()
                .filter(|u| {
                    if matching_support_att(cfid, &curl).is_some() {
                        is_valid_resolved_image_uri(u)
                    } else {
                        is_valid_untrusted_image_uri(u)
                    }
                })
                .map(|u| ImageSrc::from(u.clone()))
        })
    };
    let is_original_ready: Memo<bool> = {
        let ci = cur_item.clone();
        computed(move || {
            let (cfid, _, _, curl, _, _, _, _) = ci();
            cfid.is_some_and(|id| {
                s.resolved_file_urls
                    .watch((id, MV::Original))
                    .is_some_and(|u| is_valid_resolved_image_uri(&u))
            }) || curl.as_ref().is_some_and(|u| {
                if matching_support_att(cfid, &curl).is_some() {
                    is_valid_resolved_image_uri(u)
                } else {
                    is_valid_untrusted_image_uri(u)
                }
            })
        })
    };

    let lb_img_err = signal(false);
    let lb_retried_id: Stored<Option<Uuid>> = stored(None);
    let ci_reset_err = cur_item.clone();
    effect(move || {
        let (cfid, _, mm, _, _, _, _, _) = ci_reset_err();
        lb_img_err.set(false);
        if let Some(id) = cfid
            && s.is_live_connected_untracked()
            && s.resolved_file_urls
                .get_untracked(&(id, MV::Original))
                .is_none()
        {
            let eff_mime = if mm.trim().is_empty() {
                "image/png"
            } else {
                mm.as_str()
            };
            live_api::resolve_file_media_url_priority(s, id, "original", eff_mime, true);
        }
    });

    let has_msrc = computed(move || msrc.with(Option::is_some));
    let ci_err = cur_item_untracked.clone();
    let ci_load = cur_item_untracked.clone();
    let ci_retry = cur_item_untracked.clone();
    let ci_stage_key = cur_item.clone();
    let media_stage = dynamic(move || {
        let active_fid = ci_stage_key().0;
        if lb_img_err.get() {
            let ci_r = ci_retry.clone();
            let retry_btn = ui_pressable("lightbox-retry-btn", move || {
                lb_img_err.set(false);
                lb_retried_id.replace(None);
                let (cfid, _, mm, _, _, _, _, _) = ci_r();
                if let Some(id) = cfid {
                    s.evict_resolved_file_url(id, None);
                    let eff_mime = if mm.trim().is_empty() {
                        "image/png"
                    } else {
                        mm.as_str()
                    };
                    live_api::resolve_file_media_url_priority(s, id, "original", eff_mime, true);
                }
            })
            .mt(px(4.0))
            .px(px(14.0))
            .py(px(7.0))
            .rounded(px(R::FULL))
            .bg(P::lightbox_chrome_bg())
            .hover(|st| st.bg(P::lightbox_chrome_hover()))
            .border_1()
            .border_color(P::lightbox_border())
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .child(ico(Ic::RefreshCw, 13.0, P::lightbox_ink()))
            .child(ui_txt(s.t("mediaTapToRetry"), 12.0, MED, P::lightbox_ink()));
            view()
                .key("lb-error")
                .w(px([360.0, 260.0][is_mobile as usize]))
                .h(px([240.0, 180.0][is_mobile as usize]))
                .rounded(px(R::LG))
                .bg(P::video_error_card_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .flex_col()
                .gap(px(10.0))
                .center()
                .child(ico(Ic::Image, 28.0, P::lightbox_ink_muted()))
                .child(txt(
                    s.t("mediaOriginalFailedRetry"),
                    T::SUBHEAD,
                    P::lightbox_ink_muted(),
                ))
                .child(retry_btn)
                .into_element()
        } else if has_msrc.get() {
            let ci_e = ci_err.clone();
            let ci_l = ci_load.clone();
            let wrap_key =
                active_fid.map_or_else(|| "lb-img-url".to_string(), |id| format!("lb-img-{id}"));
            let mut lb_wrap = view().key(wrap_key).w_full().h_full().center();
            if !s.reduce_motion_memo.get_untracked()
                && let Some(id) = active_fid
            {
                lb_wrap = lb_wrap
                    .shared_bounds(Some(std::sync::Arc::<str>::from(format!(
                        "lightbox-img-{id}"
                    ))))
                    .shared_scope(Some(std::sync::Arc::<str>::from("lightbox")))
                    .shared_resize(nsh_core::SharedResize::Layout);
            }
            lb_wrap
                .child(
                    image(move || msrc.get().unwrap_or_else(|| ImageSrc::from("")))
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Contain)
                        .on_load(move |sz: &Size<DevicePixels>| {
                            if ci_l().0 != active_fid {
                                return;
                            }
                            let (w, h) = (sz.width.0 as f32, sz.height.0 as f32);
                            if w > 1.0 && h > 1.0 {
                                loaded_dims.set(Some((w, h)));
                            }
                        })
                        .on_error(move |_: &str| {
                            let (cfid, _, mm, _, _, _, _, _) = ci_e();
                            if cfid != active_fid {
                                return;
                            }
                            if let Some(id) = cfid {
                                let already = lb_retried_id.with(|r| {
                                    let same = *r == Some(id);
                                    *r = Some(id);
                                    same
                                });
                                s.evict_resolved_file_url(id, None);
                                if !already && s.is_live_connected_untracked() {
                                    let eff_mime = if mm.trim().is_empty() {
                                        "image/png"
                                    } else {
                                        mm.as_str()
                                    };
                                    live_api::resolve_file_media_url_priority(
                                        s, id, "original", eff_mime, true,
                                    );
                                } else {
                                    lb_img_err.set(true);
                                }
                            } else {
                                lb_img_err.set(true);
                            }
                        }),
                )
                .into_element()
        } else if let Some(markup) = preset_svg.get() {
            view()
                .key("lb-preset-svg")
                .w_full()
                .h_full()
                .center()
                .child(svg(ImageSrc::svg_markup(markup)).w(px(320.0)).h(px(320.0)))
                .into_element()
        } else {
            let q6 = move || {
                s.tr_args(
                    "nshImagePreviewScale",
                    &[(
                        "pct",
                        &format!("{:.0}", s.lightbox_zoom.get().scale * 100.0),
                    )],
                )
            };
            view()
                .key("lb-placeholder")
                .w(px([360.0, 260.0][is_mobile as usize]))
                .h(px([240.0, 180.0][is_mobile as usize]))
                .rounded(px(R::LG))
                .bg(P::video_error_card_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .flex_col()
                .gap(px(10.0))
                .center()
                .child(ico(Ic::Image, 28.0, P::lightbox_ink_muted()))
                .child(txt(q6, T::SUBHEAD, P::lightbox_ink_muted()).tabular_nums())
                .into_element()
        }
    });

    if is_mobile {
        // True Edge-to-Edge Full-Screen Mobile Image Preview:
        // - OS status bar auto-hidden via `NavPage::status_bar` in `mobile_hub_shell`
        // - ZERO permanent top bar or bottom action bar
        // - Single tap / elastic pull-down dismisses cleanly back to chat
        // - Double tap / pinch zooms; horizontal swipe navigates multi-image galleries
        // - Long press (350ms + medium haptic) reveals Quiet Precision bottom action sheet
        let transformed = view()
            .w_full()
            .h_full()
            .center()
            .translate_x(move || px(s.lightbox_zoom.get().offset_x))
            .translate_y(move || px(s.lightbox_zoom.get().offset_y))
            .child(
                view()
                    .w_full()
                    .h_full()
                    .center()
                    .bind_scale(&live_pinch_scale)
                    .rotate(move || deg(s.lightbox_rotation_deg.get() as f32))
                    .child(media_stage),
            );
        let slide_stride = move || -> f32 {
            let (sw, _) = stage_bounds.get();
            let w = if sw > 1.0 {
                sw
            } else {
                s.viewport.get().width.max(320.0)
            };
            w + GALLERY_SLIDE_GAP
        };
        let slide_stride_untracked = move || -> f32 { stage_vw_vh().0 + GALLERY_SLIDE_GAP };
        let render_neighbor_slide = |offset_delta: isize| {
            let g_adj = Arc::clone(&gallery_arc);
            let adj_item = computed(move || {
                let target = cur_idx.get() as isize + offset_delta;
                if target >= 0 && (target as usize) < g_adj.len() {
                    Some(g_adj[target as usize].id)
                } else {
                    None
                }
            });
            view()
                .absolute()
                .inset_0()
                .center()
                .pointer_events(PointerEvents::None)
                .translate_x(move || px((offset_delta as f32) * slide_stride()))
                .opacity(move || {
                    if s.lightbox_zoom.get().scale <= 1.02 && mobile_drag_y.get() <= 0.5 {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                })
                .child(dynamic(move || {
                    let Some(adj_id) = adj_item.get() else {
                        return view().key("lb-adj-empty").into_element();
                    };
                    let adj_src = computed(move || {
                        watch_resolved_url(s, Some(adj_id))
                            .filter(|u| is_valid_resolved_image_uri(u))
                            .map(ImageSrc::from)
                            .or_else(|| s.thumbhash_srcs.watch(adj_id))
                    });
                    view()
                        .key(format!("lb-adj-{offset_delta}-{adj_id}"))
                        .w_full()
                        .h_full()
                        .center()
                        .child(dynamic(move || {
                            if let Some(src) = adj_src.get() {
                                image(src)
                                    .w_full()
                                    .h_full()
                                    .object_fit(ResizeMode::Contain)
                                    .into_element()
                            } else {
                                view().into_element()
                            }
                        }))
                        .into_element()
                }))
        };
        let drag_scale = move || {
            let p_d = (mobile_drag_y.get().abs() / 220.0).clamp(0.0, 1.0);
            1.0 - p_d * 0.10
        };
        let drag_opacity = move || {
            let p_d = (mobile_drag_y.get().abs() / 220.0).clamp(0.0, 1.0);
            (1.0 - p_d * 0.58).clamp(0.32, 1.0)
        };
        let flash_zoom_pill = move || {
            let g = zoom_pill_gen.with(|c| {
                *c = c.wrapping_add(1);
                *c
            });
            mobile_zoom_pill_visible.set(true);
            ov_owner.run(|| {
                drop(nsh_core::prelude::spawn(async move {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(900)).await;
                    if zoom_pill_gen.try_with(|c| *c == g) == Some(true) {
                        mobile_zoom_pill_visible.try_set(false);
                    }
                }));
            });
        };

        let mut carousel_track = view()
            .w_full()
            .h_full()
            .relative()
            .center()
            .bind_translate_x(&mobile_drag_x_anim)
            .child(
                view()
                    .w_full()
                    .h_full()
                    .center()
                    .translate_y(move || px(mobile_drag_y.get()))
                    .scale(drag_scale)
                    .child(transformed),
            );
        if gallery_len > 1 {
            carousel_track = carousel_track
                .child(render_neighbor_slide(-1))
                .child(render_neighbor_slide(1));
        }

        let pan_prev: Stored<Option<(f32, f32)>> = stored(None);
        let swipe_step = step_gallery.clone();
        #[allow(unused_mut)]
        let mut canvas = view()
            .test_id("image-preview-canvas")
            .w_full()
            .h_full()
            .center()
            .overflow_hidden()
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
                if s.lightbox_mobile_sheet_open.get_untracked() {
                    pinch_anim.set(s.lightbox_zoom.get_untracked().scale);
                    return;
                }
                tap_gen.with(|c| *c = c.wrapping_add(1));
                pinching.replace(true);
                pinch_start_scale.replace(s.lightbox_zoom.get_untracked().scale);
                pan_prev.replace(None);
                swipe_state.with(GallerySwipeState::reset);
                mobile_drag_y.set(0.0);
                mobile_drag_x_anim.set(0.0);
                zoom_pill_gen.with(|c| *c = c.wrapping_add(1));
                mobile_zoom_pill_visible.set(true);
            })
            .on_pinch_end(move |ev: &GestureEvent| {
                let was_pinching = pinching.replace(false);
                if !was_pinching {
                    // Restore visual scale in case native pinch moved `pinch_anim` while
                    // the bottom sheet was open and suppressed `on_pinch_start`.
                    pinch_anim.set(s.lightbox_zoom.get_untracked().scale);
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
                let mut z = s.lightbox_zoom.get_untracked();
                z.set_scale(raw_next, vw, vh);
                pinch_anim_synced_to.replace(z.scale);
                s.lightbox_zoom.set(z);
                let overshot = raw_next < z.min_scale - 0.01 || raw_next > z.max_scale + 0.01;
                if overshot && !s.reduce_motion_memo.get_untracked() {
                    drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(220.0)));
                } else {
                    pinch_anim.set(z.scale);
                }
                flash_zoom_pill();
            })
            .on_long_press(move |_: &()| {
                if pinching.get() || pan_active.get() || in_post_pan_guard() {
                    return;
                }
                tap_gen.with(|c| *c = c.wrapping_add(1));
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.lightbox_mobile_sheet_open.set(true);
            })
            .claim_touches(nsh_core::element::TouchClaim::on_pan(
                nsh_core::PanActivation::default(),
            ))
            .on_responder_grant(move |_: &nsh_core::element::ResponderEvent| {
                tap_gen.with(|c| *c = c.wrapping_add(1));
                pan_active.replace(true);
                pan_prev.replace(None);
                swipe_state.with(GallerySwipeState::reset);
                mobile_drag_y.set(0.0);
                mobile_drag_x_anim.set(0.0);
            })
            .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                tap_gen.with(|c| *c = c.wrapping_add(1));
                pan_active.replace(true);
                if pinching.get() || ev.gesture.active_touches >= 2 {
                    pinch_consumed_touch.replace(true);
                    pan_prev.replace(None);
                    swipe_state.with(GallerySwipeState::reset);
                    mobile_drag_y.set(0.0);
                    mobile_drag_x_anim.set(0.0);
                    return;
                }
                if pinch_consumed_touch.get() {
                    return;
                }
                let z_cur = s.lightbox_zoom.get_untracked();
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
                        s.lightbox_zoom.set(z);
                    }
                } else {
                    if in_post_pinch_guard() {
                        pinch_consumed_touch.replace(true);
                        swipe_state.with(GallerySwipeState::reset);
                        mobile_drag_x_anim.set(0.0);
                        mobile_drag_y.set(0.0);
                        return;
                    }
                    let (vw, _) = stage_vw_vh();
                    let (dx, dy) = swipe_state.with(|sw| {
                        sw.update(
                            ev.gesture.delta.x.0,
                            ev.gesture.delta.y.0,
                            cur_idx.get_untracked(),
                            gallery_len,
                            vw,
                            true,
                        )
                    });
                    mobile_drag_x_anim.set(dx);
                    mobile_drag_y.set(dy);
                }
            })
            .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
                tap_gen.with(|c| *c = c.wrapping_add(1));
                pan_active.replace(false);
                last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
                pan_prev.replace(None);
                mobile_drag_y.set(0.0);
                if pinch_consumed_touch.replace(false) || pinching.get() || in_post_pinch_guard() {
                    swipe_state.with(GallerySwipeState::reset);
                    mobile_drag_x_anim.set(0.0);
                    return;
                }
                if s.lightbox_zoom.get_untracked().scale <= 1.02 {
                    let (vw, _) = stage_vw_vh();
                    let (release, final_drag_x) = swipe_state.with(|sw| {
                        sw.finish(
                            ev.gesture.vx,
                            ev.gesture.vy,
                            cur_idx.get_untracked(),
                            gallery_len,
                            vw,
                            true,
                        )
                    });
                    match release {
                        GallerySwipeRelease::Dismiss => {
                            mobile_drag_x_anim.set(0.0);
                            close_cb();
                        }
                        GallerySwipeRelease::Step(delta) => {
                            swipe_step(delta);
                            if !s.reduce_motion_memo.get_untracked() {
                                let stride = slide_stride_untracked();
                                let start_x = final_drag_x + (delta as f32) * stride;
                                let vel = (start_x * ev.gesture.vx < 0.0)
                                    .then(|| ev.gesture.vx.clamp(-2400.0, 2400.0));
                                mobile_drag_x_anim.set(start_x);
                                drop(mobile_drag_x_anim.spring(
                                    0.0,
                                    nsh_core::element::Spring {
                                        velocity: vel,
                                        ..nsh_core::element::Spring::new(260.0)
                                    },
                                ));
                            } else {
                                mobile_drag_x_anim.set(0.0);
                            }
                        }
                        GallerySwipeRelease::None => {
                            if final_drag_x.abs() > 0.5 && !s.reduce_motion_memo.get_untracked() {
                                drop(
                                    mobile_drag_x_anim
                                        .spring(0.0, nsh_core::element::Spring::new(240.0)),
                                );
                            } else {
                                mobile_drag_x_anim.set(0.0);
                            }
                        }
                    }
                } else {
                    swipe_state.with(GallerySwipeState::reset);
                    mobile_drag_x_anim.set(0.0);
                }
            })
            .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                tap_gen.with(|c| *c = c.wrapping_add(1));
                pan_active.replace(false);
                last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
                pinch_consumed_touch.replace(false);
                pan_prev.replace(None);
                swipe_state.with(GallerySwipeState::reset);
                mobile_drag_y.set(0.0);
                mobile_drag_x_anim.set(0.0);
            })
            .child(carousel_track);
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            canvas = canvas.on_pinch(move |ev: &PinchEvent| {
                let factor = (1.0 + ev.delta.0).clamp(0.5, 2.0);
                step_zoom(factor);
                flash_zoom_pill();
            });
        }
        // Separate parent press surface from child pan-gate + pinch surface so iOS
        // `PanGate::canPreventGestureRecognizer:` / `set_js_responder` and Android
        // `Box::forwardTap` / `SetJsResponder` natively cancel single-tap & long-press
        // whenever a swipe begins, while still keeping pan & pinch coexistent on `canvas`.
        let tap_canvas = view()
            .w_full()
            .h_full()
            .center()
            .on_press(move |ev: &PressEvent| {
                if s.lightbox_mobile_sheet_open.get_untracked()
                    || pinching.get()
                    || in_post_pinch_guard()
                    || pan_active.get()
                    || in_post_pan_guard()
                {
                    return;
                }
                if ev.clicks >= 2 {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    let (vw, vh) = stage_vw_vh();
                    let mut z = s.lightbox_zoom.get_untracked();
                    z.toggle_double_tap_at(ev.position.x.0, ev.position.y.0, vw, vh);
                    pinch_anim_synced_to.replace(z.scale);
                    s.lightbox_zoom.set(z);
                    if !s.reduce_motion_memo.get_untracked() {
                        drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(240.0)));
                    } else {
                        pinch_anim.set(z.scale);
                    }
                    flash_zoom_pill();
                } else {
                    let g = tap_gen.with(|c| {
                        *c = c.wrapping_add(1);
                        *c
                    });
                    let zoomed = s.lightbox_zoom.get_untracked().scale > 1.05;
                    ov_owner.run(|| {
                        drop(nsh_core::prelude::spawn(async move {
                            nsh_core::prelude::timer(std::time::Duration::from_millis(220)).await;
                            if tap_gen.try_with(|c| *c == g) == Some(true)
                                && !s.lightbox_mobile_sheet_open.get_untracked()
                                && !pinching.try_with(|p| *p).unwrap_or(false)
                                && !pan_active.try_with(|p| *p).unwrap_or(false)
                            {
                                if zoomed {
                                    reset_zoom();
                                    flash_zoom_pill();
                                } else {
                                    close_cb();
                                }
                            }
                        }));
                    });
                }
            })
            .child(canvas);

        // Whisper-quiet gallery indicator ONLY when viewing multiple images (tucked above Home Indicator)
        let gallery_indicator = if gallery_len > 1 {
            let prefetch_dots = prefetch_gallery_around.clone();
            when(
                move || mobile_drag_y.get() <= 2.0,
                move || {
                    let mut row = ui_row(6.0)
                        .test_id("image-preview-counter-pill")
                        .px(px(11.0))
                        .py(px(5.0))
                        .rounded(px(R::FULL))
                        .bg(P::lightbox_counter_bg())
                        .child(
                            ui_txt(
                                move || SS::from(format!("{} / {gallery_len}", cur_idx.get() + 1)),
                                11.0,
                                SB,
                                P::lightbox_ink(),
                            )
                            .tabular_nums()
                            .mr(px(2.0)),
                        );
                    for i in 0..gallery_len.min(9) {
                        let pf_i = prefetch_dots.clone();
                        row = row.child(
                            ui_pressable(&format!("lightbox-dot-{i}"), move || {
                                loaded_dims.set(None);
                                mobile_drag_x_anim.set(0.0);
                                cur_idx.set(i);
                                reset_zoom();
                                pf_i(i);
                            })
                            .h(px(16.0))
                            .px(px(2.0))
                            .center()
                            .child(
                                view()
                                    .w(move || px(if cur_idx.get() == i { 14.0 } else { 6.0 }))
                                    .h(px(6.0))
                                    .rounded(px(R::FULL))
                                    .bg(move || {
                                        if cur_idx.get() == i {
                                            P::lightbox_ink()
                                        } else {
                                            P::lightbox_ink_disabled()
                                        }
                                    }),
                            ),
                        );
                    }
                    view()
                        .absolute()
                        .left(px(16.0))
                        .right(px(16.0))
                        .bottom(move || px(14.0 + s.viewport_chrome_memo.get().safe_bottom))
                        .center()
                        .pointer_events(PointerEvents::BoxNone)
                        .child(row)
                },
            )
        } else {
            when(|| false, view)
        };

        let zoom_badge = when(
            move || mobile_zoom_pill_visible.get(),
            move || {
                view()
                    .absolute()
                    .left(px(16.0))
                    .right(px(16.0))
                    .bottom(move || px(54.0 + s.viewport_chrome_memo.get().safe_bottom))
                    .center()
                    .pointer_events(PointerEvents::None)
                    .child(
                        view()
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(R::FULL))
                            .bg(P::lightbox_dock_bg())
                            .border_1()
                            .border_color(P::lightbox_border())
                            .child(
                                ui_txt(
                                    move || {
                                        let pct =
                                            (s.lightbox_zoom.get().scale * 100.0).round() as i32;
                                        SS::from(format!("{pct}%"))
                                    },
                                    12.0,
                                    SB,
                                    P::lightbox_ink(),
                                )
                                .tabular_nums(),
                            ),
                    )
            },
        );

        let mobile_sheet = {
            let ci = cur_item_untracked.clone();
            let fwd_s = do_forward.clone();
            let sh_s = do_share.clone();
            let sv_s = do_save.clone();
            let cp_s = do_copy_image.clone();
            let jp_s = do_jump_origin.clone();
            when(
                move || s.lightbox_mobile_sheet_open.get(),
                move || {
                    let (cfid, nm, _, _, sb, w_o, h_o, _) = ci();
                    let mut mparts = Vec::new();
                    if sb > 0 {
                        mparts.push(att::format_file_size(sb));
                    }
                    if let (Some(w), Some(h)) = (w_o, h_o) {
                        mparts.push(format!("{w}\u{00D7}{h}"));
                    }
                    let sub = mparts.join(" \u{00B7} ");
                    let cur_thumb = msrc.get_untracked();
                    let is_transformed = s.lightbox_zoom.get_untracked().scale > 1.05
                        || s.lightbox_rotation_deg.get_untracked() != 0;
                    let origin_ch = s.resolve_file_origin(cfid, origin).map(|o| o.channel_name);

                    let sheet_id = "sheet-image-preview-actions";
                    let mut tiles = Vec::with_capacity(4);
                    if cfid.is_some() {
                        let f_cb = fwd_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-forward"),
                            Ic::ArrowUpRight,
                            s.tr("mediaForwardShortLabel"),
                            true,
                            move || {
                                s.lightbox_mobile_sheet_open.set(false);
                                f_cb();
                            },
                        ));
                    }
                    {
                        let s_cb = sh_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-share"),
                            Ic::Share,
                            s.tr("mediaShareAction"),
                            tiles.is_empty(),
                            move || {
                                s.lightbox_mobile_sheet_open.set(false);
                                s_cb();
                            },
                        ));
                    }
                    {
                        let sv_cb = sv_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-save"),
                            Ic::Download,
                            s.tr("mediaSaveShortLabel"),
                            false,
                            move || {
                                s.lightbox_mobile_sheet_open.set(false);
                                sv_cb();
                            },
                        ));
                    }
                    {
                        let cp_cb = cp_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-copy"),
                            Ic::Copy,
                            s.tr("sheetQuickCopy"),
                            false,
                            move || {
                                s.lightbox_mobile_sheet_open.set(false);
                                cp_cb();
                            },
                        ));
                    }

                    let mut rows = Vec::with_capacity(3);
                    rows.push(SheetRow::action(
                        format!("{sheet_id}-action-rotate"),
                        Ic::RefreshCw,
                        s.tr("nshRotate90Tooltip"),
                        move || {
                            s.lightbox_mobile_sheet_open.set(false);
                            rotate_90();
                        },
                    ));
                    if is_transformed {
                        let pct = (s.lightbox_zoom.get_untracked().scale * 100.0).round() as i32;
                        rows.push(
                            SheetRow::action(
                                format!("{sheet_id}-action-reset"),
                                Ic::RotateCcw,
                                s.tr("imagePreviewResetZoomTooltip"),
                                move || {
                                    s.lightbox_mobile_sheet_open.set(false);
                                    reset_zoom();
                                },
                            )
                            .with_trailing(format!("{pct}%")),
                        );
                    }
                    if let Some(ch_lbl) = origin_ch {
                        let j_cb = jp_s.clone();
                        let mut r = SheetRow::action(
                            format!("{sheet_id}-action-jump"),
                            Ic::Chat,
                            s.tr("mediaJumpToMessageAction"),
                            move || {
                                s.lightbox_mobile_sheet_open.set(false);
                                j_cb();
                            },
                        );
                        if !ch_lbl.is_empty() {
                            r = r.with_trailing(format!("{ch_lbl} \u{203A}"));
                        }
                        rows.push(r);
                    }

                    media_obsidian_bottom_sheet_overlay(
                        s,
                        sheet_id,
                        if nm.trim().is_empty() {
                            s.tr("attachment")
                        } else {
                            nm
                        },
                        sub,
                        cur_thumb,
                        Ic::Image,
                        tiles,
                        rows,
                        p,
                        move || s.lightbox_mobile_sheet_open.set(false),
                    )
                },
            )
        };

        return abs0()
            .test_id("overlay-image-lightbox")
            .child(abs0().bg(P::lightbox_mobile_bg()).opacity(drag_opacity))
            .child(tap_canvas)
            .child(gallery_indicator)
            .child(zoom_badge)
            .child(mobile_sheet);
    }

    // Desktop Lightbox: unified obsidian backdrop + traffic-light-safe draggable top bar
    // + responsive rotated-aware canvas + collapsible details inspector + bottom filmstrip
    // + centered floating frosted glass dock pill (single Tide Slate Save primary CTA).
    let title_fn = {
        let ci = cur_item.clone();
        move || {
            let (_, t, _, _, _, _, _, _) = ci();
            if t.trim().is_empty() {
                s.tr("attachment")
            } else {
                t
            }
        }
    };
    let meta_fn = {
        let ci = cur_item.clone();
        move || {
            let (_, _, _, _, sb, w_o, h_o, _) = ci();
            let mut parts = Vec::new();
            if sb > 0 {
                parts.push(att::format_file_size(sb));
            }
            if let (Some(w), Some(h)) = (w_o, h_o) {
                parts.push(format!("{w}\u{00D7}{h}"));
            }
            parts.join(" \u{00B7} ")
        }
    };
    let has_origin = {
        let ci = cur_item.clone();
        computed(move || {
            let (cfid, _, _, _, _, _, _, _) = ci();
            s.resolve_file_origin(cfid, origin).is_some()
        })
    };
    let more_menu_open = signal(false);
    let more_anchor = element_ref();
    let stage_ctx_open = signal(false);
    let stage_ctx_pos: Signal<Option<Point<Points>>> = signal(None);
    let stage_ref = element_ref();
    let more_menu_ov = {
        let cp_m = do_copy_image.clone();
        let sv_m = do_save.clone();
        let ext_m = do_open_ext.clone();
        let jp_m = do_jump_origin.clone();
        when(
            move || more_menu_open.get(),
            move || {
                let cp = cp_m.clone();
                let sv = sv_m.clone();
                let qbar = vec![
                    ContextMenuQuickBtn {
                        id: "lightbox-more-copy".to_string(),
                        icon: Ic::Copy,
                        label: s.tr("sheetQuickCopy"),
                        on_press: Box::new(move || {
                            more_menu_open.set(false);
                            cp();
                        }),
                    },
                    ContextMenuQuickBtn {
                        id: "lightbox-more-save".to_string(),
                        icon: Ic::Download,
                        label: s.tr("mediaSaveShortLabel"),
                        on_press: Box::new(move || {
                            more_menu_open.set(false);
                            sv();
                        }),
                    },
                ];

                let ext_cb = ext_m.clone();
                let mut g1 = vec![
                    ContextMenuRow::action(
                        "lightbox-more-rotate",
                        Ic::RefreshCw,
                        s.tr("nshRotate90Tooltip"),
                        move || {
                            more_menu_open.set(false);
                            rotate_90();
                        },
                    )
                    .with_shortcut("R"),
                    ContextMenuRow::action(
                        "lightbox-more-open-ext",
                        Ic::ExternalLink,
                        s.tr("mediaOpenWithSystemApp"),
                        move || {
                            more_menu_open.set(false);
                            ext_cb();
                        },
                    )
                    .with_shortcut("O"),
                ];
                if has_origin.get_untracked() {
                    let jp = jp_m.clone();
                    g1.push(ContextMenuRow::action(
                        "lightbox-more-jump",
                        Ic::Chat,
                        s.tr("mediaJumpToMessageAction"),
                        move || {
                            more_menu_open.set(false);
                            jp();
                        },
                    ));
                }
                let g2 = vec![
                    ContextMenuRow::action(
                        "lightbox-more-details",
                        Ic::Info,
                        s.tr("mediaDetailsTitle"),
                        move || {
                            more_menu_open.set(false);
                            desktop_inspector_open.set(!desktop_inspector_open.get_untracked());
                        },
                    )
                    .with_shortcut("I"),
                ];
                let spec = ContextMenuSpec::obsidian("lightbox-more-menu", 252.0)
                    .quick_bar(qbar)
                    .group(ContextMenuGroup::unnamed(g1))
                    .group(ContextMenuGroup::unnamed(g2));
                let card = oarchat_context_menu_card(spec, p.reduce_motion, false);
                overlay()
                    .anchor(&more_anchor)
                    .placement(Placement::Bottom)
                    .align(Align::End)
                    .offset(Points(6.0))
                    .margin(Points(8.0))
                    .on_press_outside(move |_: &Point<Points>| more_menu_open.set(false))
                    .on_cancel(move |_: &()| {
                        s.mark_escape_consumed();
                        more_menu_open.set(false);
                    })
                    .child(card)
            },
        )
    };
    let jp_header = do_jump_origin.clone();
    let header_actions = ui_row(6.0)
        .child(when(
            move || has_origin.get() && !narrow_desktop,
            move || {
                let jp = jp_header.clone();
                preview_header_ghost_btn(
                    "lightbox-jump-origin",
                    Ic::ArrowUpRight,
                    s.tr("mediaJumpToMessageAction"),
                    || false,
                    jp,
                )
            },
        ))
        .child(preview_header_ghost_btn(
            "lightbox-details-toggle",
            Ic::Info,
            s.tr("mediaDetailsAction"),
            move || desktop_inspector_open.get(),
            move || desktop_inspector_open.set(!desktop_inspector_open.get_untracked()),
        ))
        .child(
            preview_header_ghost_btn(
                "lightbox-more-btn",
                Ic::MoreHoriz,
                s.tr("mediaMoreActions"),
                move || more_menu_open.get(),
                move || {
                    stage_ctx_open.set(false);
                    more_menu_open.set(!more_menu_open.get_untracked());
                },
            )
            .element_ref(&more_anchor),
        )
        .child(more_menu_ov);
    let top_bar = preview_dark_desktop_header(
        s,
        Ic::Image,
        "lightbox-close",
        title_fn,
        meta_fn,
        Some(header_actions),
        close_cb,
    );

    let h_pad = [64.0, 36.0][narrow_desktop as usize];
    let bottom_clear = if gallery_len > 1 { 132.0 } else { 82.0 };
    let fit_dims = {
        let ci = cur_item.clone();
        computed(move || {
            let (_, _, _, _, _, w_o, h_o, _) = ci();
            let (sw, sh) = stage_bounds.get();
            let nat = match (w_o, h_o) {
                (Some(iw), Some(ih)) if iw > 0 && ih > 0 => Some((iw as f32, ih as f32)),
                _ => loaded_dims.get(),
            };
            match nat {
                Some((iw, ih)) if iw > 0.0 && ih > 0.0 && sw > 1.0 && sh > 1.0 => {
                    let quarter_turn = s.lightbox_rotation_deg.get().rem_euclid(180) == 90;
                    let (eff_w, eff_h) = if quarter_turn { (ih, iw) } else { (iw, ih) };
                    let avail_w = (sw - 2.0 * h_pad).max(120.0);
                    let avail_h = (sh - bottom_clear).max(120.0);
                    let sc = (avail_w / eff_w).min(avail_h / eff_h).min(1.0);
                    Some(((iw * sc).max(48.0), (ih * sc).max(48.0)))
                }
                _ => None,
            }
        })
    };
    let nat_dims = {
        let ci = cur_item.clone();
        computed(move || {
            let (_, _, _, _, _, w_o, h_o, _) = ci();
            match (w_o, h_o) {
                (Some(iw), Some(ih)) if iw > 0 && ih > 0 => Some((iw as f32, ih as f32)),
                _ => loaded_dims.get(),
            }
        })
    };
    let desktop_img_frame = view()
        .test_id("image-preview-image-frame")
        .w(move || fit_dims.get().map_or(relative(1.0), |(w, _)| px(w).into()))
        .h(move || fit_dims.get().map_or(relative(1.0), |(_, h)| px(h).into()))
        .max_w(move || {
            nat_dims
                .get()
                .map_or(relative(1.0), |(iw, _)| px(iw).into())
        })
        .max_h(move || {
            nat_dims
                .get()
                .map_or(relative(1.0), |(_, ih)| px(ih).into())
        })
        .center()
        .on_press(move |ev: &PressEvent| {
            if ev.clicks >= 2 {
                let (vw, vh) = stage_vw_vh();
                let mut z = s.lightbox_zoom.get_untracked();
                z.toggle_double_tap(vw, vh);
                pinch_anim_synced_to.replace(z.scale);
                s.lightbox_zoom.set(z);
                if !s.reduce_motion_memo.get_untracked() {
                    drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(220.0)));
                } else {
                    pinch_anim.set(z.scale);
                }
            }
        })
        .translate_x(move || px(s.lightbox_zoom.get().offset_x))
        .translate_y(move || px(s.lightbox_zoom.get().offset_y))
        .child(
            view()
                .w_full()
                .h_full()
                .center()
                .bind_scale(&live_pinch_scale)
                .rotate(move || deg(s.lightbox_rotation_deg.get() as f32))
                .child(media_stage),
        );
    let stage_ctx_ov = {
        let cp_c = do_copy_image.clone();
        let sv_c = do_save.clone();
        let ext_c = do_open_ext.clone();
        let jp_c = do_jump_origin.clone();
        when(
            move || stage_ctx_open.get(),
            move || {
                let cp = cp_c.clone();
                let sv = sv_c.clone();
                let ext_cb = ext_c.clone();
                let g1 = vec![
                    ContextMenuRow::action(
                        "lightbox-ctx-copy",
                        Ic::Copy,
                        s.tr("mediaCopyImageAction"),
                        move || {
                            stage_ctx_open.set(false);
                            cp();
                        },
                    )
                    .with_shortcut("\u{2318}C"),
                    ContextMenuRow::action(
                        "lightbox-ctx-save",
                        Ic::Download,
                        s.tr("mediaSaveImageDesktopAction"),
                        move || {
                            stage_ctx_open.set(false);
                            sv();
                        },
                    )
                    .with_shortcut("\u{2318}S"),
                ];
                let mut g2 = vec![
                    ContextMenuRow::action(
                        "lightbox-ctx-rotate",
                        Ic::RefreshCw,
                        s.tr("nshRotate90Tooltip"),
                        move || {
                            stage_ctx_open.set(false);
                            rotate_90();
                        },
                    )
                    .with_shortcut("R"),
                    ContextMenuRow::action(
                        "lightbox-ctx-open-ext",
                        Ic::ExternalLink,
                        s.tr("mediaOpenWithSystemApp"),
                        move || {
                            stage_ctx_open.set(false);
                            ext_cb();
                        },
                    )
                    .with_shortcut("O"),
                ];
                if has_origin.get_untracked() {
                    let jp = jp_c.clone();
                    g2.push(ContextMenuRow::action(
                        "lightbox-ctx-jump",
                        Ic::Chat,
                        s.tr("mediaJumpToMessageAction"),
                        move || {
                            stage_ctx_open.set(false);
                            jp();
                        },
                    ));
                }
                let spec = ContextMenuSpec::obsidian("lightbox-image-context-menu", 228.0)
                    .group(ContextMenuGroup::unnamed(g1))
                    .group(ContextMenuGroup::unnamed(g2));
                let card = oarchat_context_menu_card(spec, p.reduce_motion, false);
                let ov = if let Some(pt) = stage_ctx_pos.get_untracked() {
                    overlay()
                        .anchor_point(move || pt)
                        .placement(Placement::Bottom)
                        .align(Align::Start)
                        .offset(Points(2.0))
                } else {
                    overlay()
                        .anchor(&stage_ref)
                        .placement(Placement::Bottom)
                        .align(Align::Center)
                        .offset(Points(4.0))
                };
                ov.margin(Points(8.0))
                    .on_press_outside(move |_: &Point<Points>| stage_ctx_open.set(false))
                    .on_cancel(move |_: &()| {
                        s.mark_escape_consumed();
                        stage_ctx_open.set(false);
                    })
                    .child(card)
            },
        )
    };
    let wheel_step_gallery = step_gallery.clone();
    let wheel_accum_x: Stored<f32> = stored(0.0);
    let last_wheel_tick_ms: Stored<i64> = stored(0);
    let last_wheel_step_ms: Stored<i64> = stored(0);
    #[allow(unused_mut)]
    let mut stage = view()
        .test_id("image-preview-canvas")
        .element_ref(&stage_ref)
        .relative()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .px(px(h_pad))
        .pt(px(8.0))
        .pb(px(bottom_clear - 8.0))
        .center()
        .overflow_hidden()
        .on_context_menu(move |ev: &ContextMenuEvent| {
            more_menu_open.set(false);
            let pt = (ev.pointer_type.is_some()
                && (ev.page_position.x.0 > 0.0 || ev.page_position.y.0 > 0.0))
                .then_some(ev.page_position);
            stage_ctx_pos.set(pt);
            stage_ctx_open.set(true);
        })
        .on_layout(move |b: &Bounds<Points>| {
            let (w, h) = (b.size.width.0, b.size.height.0);
            if w > 1.0 && h > 1.0 {
                let (pw, ph) = stage_bounds.get_untracked();
                if (pw - w).abs() > 0.5 || (ph - h).abs() > 0.5 {
                    stage_bounds.set((w, h));
                }
            }
        })
        .cursor(move || {
            if s.lightbox_zoom.get().scale > 1.01 {
                Cursor::Grab
            } else {
                Cursor::Default
            }
        })
        .on_wheel(move |ev: &WheelEvent| {
            let delta = ev.delta.points(px(28.0));
            let (dx, dy) = (delta.x.0, delta.y.0);
            if gallery_len > 1
                && s.lightbox_zoom.get_untracked().scale <= 1.01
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
                    wheel_step_gallery(if acc > 0.0 { 1 } else { -1 });
                }
                return;
            }
            if dy.abs() > 0.1 {
                step_zoom(if dy < 0.0 { 1.12 } else { 0.89 });
            }
        })
        .pinch_value(&pinch_anim)
        .on_pinch_start(move |_: &GestureEvent| {
            pinching.replace(true);
            pinch_start_scale.replace(s.lightbox_zoom.get_untracked().scale);
            drag_anchor.replace(None);
        })
        .on_pinch_end(move |ev: &GestureEvent| {
            let was_pinching = pinching.replace(false);
            if !was_pinching {
                return;
            }
            let start = pinch_start_scale.get();
            let raw_next = if ev.value.is_finite() && ev.value > 0.0 {
                start * ev.value
            } else {
                start
            };
            let (vw, vh) = stage_vw_vh();
            let mut z = s.lightbox_zoom.get_untracked();
            z.set_scale(raw_next, vw, vh);
            pinch_anim_synced_to.replace(z.scale);
            s.lightbox_zoom.set(z);
            let overshot = raw_next < z.min_scale - 0.01 || raw_next > z.max_scale + 0.01;
            if overshot && !s.reduce_motion_memo.get_untracked() {
                drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(220.0)));
            } else {
                pinch_anim.set(z.scale);
            }
        })
        .on_press_down(move |ev: &PressEvent| {
            if s.lightbox_zoom.get_untracked().scale > 1.01 {
                drag_anchor.replace(Some((ev.page_position.x.0, ev.page_position.y.0)));
            }
        })
        .on_mouse_move(move |ev: &MouseEvent| {
            if ev.pressed_button.is_none() {
                drag_anchor.replace(None);
                return;
            }
            if let Some((lx, ly)) = drag_anchor.with(|a| *a) {
                let (dx, dy) = (ev.page_position.x.0 - lx, ev.page_position.y.0 - ly);
                drag_anchor.replace(Some((ev.page_position.x.0, ev.page_position.y.0)));
                let (vw, vh) = stage_vw_vh();
                let mut z = s.lightbox_zoom.get_untracked();
                z.pan_by(dx, dy, vw, vh);
                s.lightbox_zoom.set(z);
            }
        })
        .on_mouse_up(move |_: &MouseEvent| {
            drag_anchor.replace(None);
        })
        .child(
            abs0()
                .test_id("lightbox-backdrop-dismiss")
                .on_press(move |_: &()| {
                    if stage_ctx_open.get_untracked() {
                        stage_ctx_open.set(false);
                    } else if s.lightbox_zoom.get_untracked().scale <= 1.01 {
                        close_cb();
                    }
                }),
        )
        .child(desktop_img_frame)
        .child(stage_ctx_ov);
    #[cfg(any(
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        stage = stage.on_pinch(move |ev: &PinchEvent| {
            let factor = (1.0 + ev.delta.0).clamp(0.5, 2.0);
            step_zoom(factor);
        });
    }

    let show_labels = !narrow_desktop;
    let zoom_readout = ui_pressable("lightbox-zoom-reset", reset_zoom)
        .min_w(px(46.0))
        .h(px(30.0))
        .px(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::transparent())
        .hover(|st| st.bg(P::lightbox_dock_hover()))
        .tooltip(oarchat_tooltip(move || {
            SS::from(s.tr("imagePreviewResetZoomTooltip"))
        }))
        .center()
        .child(
            ui_txt(
                move || {
                    let pct = (s.lightbox_zoom.get().scale * 100.0).round() as i32;
                    let deg_v = s.lightbox_rotation_deg.get();
                    if deg_v == 0 {
                        SS::from(format!("{pct}%"))
                    } else {
                        SS::from(format!("{pct}% \u{00B7} {deg_v}\u{00B0}"))
                    }
                },
                11.0,
                SB,
                P::lightbox_ink_muted(),
            )
            .font_family(F::MONO)
            .tabular_nums(),
        );

    let mut dock_row = ui_row(0.0)
        .test_id("image-preview-dock")
        .h(px(40.0))
        .px(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::lightbox_dock_bg())
        .backdrop_blur(px(16.0))
        .border_1()
        .border_color(P::lightbox_border())
        .shadow_lg()
        .child(preview_dock_btn(
            "lightbox-zoom-out",
            Ic::Minus,
            None,
            move || SS::from(s.tr("avatarCropZoomOut")),
            move || s.lightbox_zoom.get().scale > 1.01,
            move || step_zoom(0.8),
        ))
        .child(zoom_readout)
        .child(preview_dock_btn(
            "lightbox-zoom-in",
            Ic::Plus,
            None,
            move || SS::from(s.tr("avatarCropZoomIn")),
            move || s.lightbox_zoom.get().scale < 4.99,
            move || step_zoom(1.25),
        ))
        .child(preview_dock_divider())
        .child(preview_dock_btn(
            "lightbox-rotate",
            Ic::RefreshCw,
            None,
            move || SS::from(s.tr("nshRotate90Tooltip")),
            || true,
            rotate_90,
        ))
        .child(preview_dock_btn(
            "lightbox-copy-image",
            Ic::Copy,
            show_labels.then(|| s.tr("mediaCopyImageAction")),
            move || SS::from(s.tr("mediaCopyImageAction")),
            || true,
            do_copy_image,
        ))
        .child(preview_dock_divider())
        .child(preview_dock_btn(
            "lightbox-open-external",
            Ic::ExternalLink,
            None,
            move || SS::from(s.tr("mediaOpenWithSystemApp")),
            || true,
            do_open_ext,
        ))
        .child(view().w(px(4.0)).flex_shrink_0())
        .child(preview_dock_primary_btn(
            "lightbox-download",
            Ic::Download,
            show_labels.then(|| s.tr("mediaSaveShortLabel")),
            move || SS::from(s.tr("downloadFile")),
            do_save,
        ));
    if gallery_len > 1 {
        dock_row = dock_row.child(preview_dock_divider()).child(
            view()
                .test_id("image-preview-dock-counter")
                .pl(px(4.0))
                .pr(px(8.0))
                .child(
                    ui_txt(
                        move || SS::from(format!("{} / {gallery_len}", cur_idx.get() + 1)),
                        11.0,
                        MED,
                        P::lightbox_ink_muted(),
                    )
                    .font_family(F::MONO)
                    .tabular_nums(),
                ),
        );
    }

    // Multi-image thumbnail filmstrip above the floating dock
    let filmstrip = if gallery_len > 1 {
        let mut strip = ui_row(6.0)
            .test_id("image-preview-filmstrip")
            .p(px(5.0))
            .rounded(px(R::MD))
            .bg(P::lightbox_chrome_bg())
            .border_1()
            .border_color(P::lightbox_border());
        for (idx, it) in gallery_arc.iter().enumerate() {
            let it_id = it.id;
            let it_name = att::display_attachment_name(&it.name).to_string();
            let pf_film = prefetch_gallery_around.clone();
            let thumb_m = computed(move || {
                watch_resolved_url(s, Some(it_id))
                    .filter(|u| is_valid_resolved_image_uri(u))
                    .map(ImageSrc::from)
                    .or_else(|| s.thumbhash_srcs.watch(it_id))
            });
            let tile = ui_pressable(&format!("lightbox-film-{idx}"), move || {
                loaded_dims.set(None);
                cur_idx.set(idx);
                reset_zoom();
                pf_film(idx);
            })
            .w(px(40.0))
            .h(px(40.0))
            .rounded(px(7.0))
            .overflow_hidden()
            .bg(P::video_stage_bg())
            .border_2()
            .border_color(move || {
                if cur_idx.get() == idx {
                    P::selection_border()
                } else {
                    P::transparent()
                }
            })
            .opacity(move || {
                if cur_idx.get() == idx {
                    1.0_f32
                } else {
                    0.62_f32
                }
            })
            .tooltip(oarchat_tooltip(move || SS::from(it_name.clone())))
            .center()
            .child(dynamic(move || {
                if let Some(src) = thumb_m.get() {
                    image(src)
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Cover)
                        .into_element()
                } else {
                    ico(Ic::Image, 15.0, P::lightbox_ink_muted()).into_element()
                }
            }));
            strip = strip.child(tile);
        }
        view().mb(px(8.0)).child(strip)
    } else {
        view()
    };

    let dock_overlay = view()
        .absolute()
        .left(px(16.0))
        .right(px(16.0))
        .bottom(move || px(16.0 + s.viewport_chrome_memo.get().safe_bottom))
        .flex_col()
        .items_center()
        .pointer_events(PointerEvents::BoxNone)
        .child(filmstrip)
        .child(dock_row);

    // Collapsible Right File Details Inspector Drawer
    let inspector_drawer = {
        let ci = cur_item.clone();
        when(
            move || desktop_inspector_open.get(),
            move || {
                let ci_i = ci.clone();
                let content = dynamic(move || {
                    let (cfid, nm, _, _, sb, w_o, h_o, _) = ci_i();
                    let dims = match (w_o, h_o) {
                        (Some(w), Some(h)) => format!("{w} \u{00D7} {h} px"),
                        _ => loaded_dims
                            .get()
                            .map(|(w, h)| format!("{:.0} \u{00D7} {:.0} px", w, h))
                            .unwrap_or_else(|| "-".to_string()),
                    };
                    let sz_lbl = if sb > 0 {
                        att::format_file_size(sb)
                    } else {
                        "-".to_string()
                    };
                    let qual_lbl = if is_original_ready.get() {
                        s.tr("mediaDetailsQualityOriginal")
                    } else {
                        s.tr("mediaDetailsQualityPreview")
                    };
                    let origin_info = s.resolve_file_origin(cfid, origin);
                    let row_kv = |k: String, v: String| {
                        ui_row(8.0)
                            .w_full()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .justify_between()
                            .child(txt(k, 11.0, P::lightbox_ink_muted()).flex_shrink_0())
                            .child(
                                ui_txt(v, 11.0, MED, P::lightbox_ink())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_right()
                                    .tabular_nums()
                                    .truncate(),
                            )
                    };
                    let card_meta = ui_col(8.0)
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::lightbox_keycap_bg())
                        .border_1()
                        .border_color(P::lightbox_border())
                        .child(row_kv(
                            s.tr("filesSortName"),
                            if nm.trim().is_empty() {
                                s.tr("attachment")
                            } else {
                                nm
                            },
                        ))
                        .child(row_kv(s.tr("mediaDetailsDimensions"), dims))
                        .child(row_kv(s.tr("filesSortLargest"), sz_lbl))
                        .child(row_kv(s.tr("mediaDetailsQuality"), qual_lbl));
                    let mut col = ui_col(12.0).w_full().child(card_meta);
                    if let Some(orig) = origin_info {
                        let time_str = oarchat_i18n::formatters::format_local_short_datetime(
                            s.locale.get_untracked(),
                            orig.created_at,
                        );
                        let mut orig_card = ui_col(8.0)
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(R::MD))
                            .bg(P::lightbox_keycap_bg())
                            .border_1()
                            .border_color(P::lightbox_border());
                        if !orig.sender_name.trim().is_empty() {
                            orig_card =
                                orig_card.child(row_kv(s.tr("nshMemberLabel"), orig.sender_name));
                        }
                        if !orig.channel_name.trim().is_empty() {
                            orig_card =
                                orig_card.child(row_kv(s.tr("channels"), orig.channel_name));
                        }
                        orig_card = orig_card.child(row_kv(s.tr("filesSortNewest"), time_str));
                        col = col.child(orig_card);
                    }
                    let is_mac =
                        nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
                    let mod_pfx = if is_mac { "\u{2318}" } else { "Ctrl+" };
                    col.child(
                        txt(
                            s.tr_args("mediaDetailsShortcutsHint", &[("mod", mod_pfx)]),
                            11.0,
                            P::lightbox_ink_muted(),
                        )
                        .line_height(px(17.0)),
                    )
                });
                ui_col(12.0)
                    .test_id("lightbox-inspector-drawer")
                    .w(px(268.0))
                    .h_full()
                    .flex_shrink_0()
                    .p(px(14.0))
                    .bg(P::video_error_card_bg())
                    .border_l_1()
                    .border_color(P::lightbox_border())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(ui_txt(
                                s.tr("mediaDetailsTitle"),
                                12.0,
                                SB,
                                P::lightbox_ink(),
                            ))
                            .child(
                                ui_pressable("lightbox-inspector-close", move || {
                                    desktop_inspector_open.set(false)
                                })
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(6.0))
                                .hover(|st| st.bg(P::lightbox_dock_hover()))
                                .center()
                                .child(ico(
                                    Ic::Close,
                                    13.5,
                                    P::lightbox_ink_muted(),
                                )),
                            ),
                    )
                    .child(
                        scroll()
                            .flex_1()
                            .w_full()
                            .min_h(px(0.0))
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(content),
                    )
            },
        )
    };

    let mut stage_col = view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .flex_col()
        .child(enter_lightbox_content(stage, p.reduce_motion))
        .child(dock_overlay);

    if gallery_len > 1 {
        let prev_d = step_gallery.clone();
        let next_d = step_gallery;
        stage_col = stage_col
            .child(when(
                move || cur_idx.get() > 0,
                move || {
                    let f = prev_d.clone();
                    view()
                        .absolute()
                        .top(px(16.0))
                        .bottom(px(bottom_clear))
                        .left(px(16.0))
                        .center()
                        .child(preview_circle_btn(
                            "lightbox-prev",
                            Ic::ChevronLeft,
                            18.0,
                            36.0,
                            36.0,
                            move || SS::from(s.tr("imagePreviewPreviousTooltip")),
                            move || f(-1),
                        ))
                },
            ))
            .child(when(
                move || cur_idx.get() + 1 < gallery_len,
                move || {
                    let f = next_d.clone();
                    view()
                        .absolute()
                        .top(px(16.0))
                        .bottom(px(bottom_clear))
                        .right(px(16.0))
                        .center()
                        .child(preview_circle_btn(
                            "lightbox-next",
                            Ic::ChevronRight,
                            18.0,
                            36.0,
                            36.0,
                            move || SS::from(s.tr("imagePreviewNextTooltip")),
                            move || f(1),
                        ))
                },
            ));
    }

    let main_row = view()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .flex_row()
        .child(stage_col)
        .child(inspector_drawer);

    abs0()
        .test_id("overlay-image-lightbox")
        .bg(P::lightbox_scrim())
        .backdrop_blur(px(10.0))
        .flex_col()
        .child(top_bar)
        .child(main_row)
}

fn file_modal_tool_btn(
    id: &str,
    icon: Ic,
    tip: impl Fn() -> SS + 'static,
    active: impl Fn() -> bool + Copy + 'static,
    touch_sized: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let ext = [30.0, 44.0][touch_sized as usize];
    let rad = [7.0, 9.0][touch_sized as usize];
    let isz = [15.0, 17.0][touch_sized as usize];
    ui_pressable(id, on_press)
        .flex_shrink_0()
        .w(px(ext))
        .h(px(ext))
        .rounded(px(rad))
        .bg(move || [P::transparent(), P::accent_soft()][active() as usize])
        .hover(move |st| st.bg(move || [P::subtle(), P::accent_soft()][active() as usize]))
        .tooltip(oarchat_tooltip(tip))
        .center()
        .child(ico(icon, isz, move || {
            [P::ink2(), P::accent()][active() as usize]
        }))
}

fn file_segmented_toggle(
    s: S,
    selected: Sig<usize>,
    left_key: &'static str,
    right_key: &'static str,
    touch_sized: bool,
) -> View {
    let tab = |id: &str, idx: usize, key: &'static str| {
        let mut b = ui_pressable(id, move || selected.set(idx))
            .px(px([8.0, 12.0][touch_sized as usize]))
            .py(px([4.0, 0.0][touch_sized as usize]))
            .rounded(px(6.0))
            .bg(move || [P::transparent(), P::surface()][(selected.get() == idx) as usize])
            .border_1()
            .border_color(move || [P::transparent(), P::line()][(selected.get() == idx) as usize])
            .hover(move |st| {
                st.bg(move || [P::subtle(), P::surface()][(selected.get() == idx) as usize])
            })
            .center();
        if touch_sized {
            b = b.min_h(px(44.0));
        }
        b.child(
            ui_txt(s.t(key), [11.0, 13.0][touch_sized as usize], SB, P::ink3())
                .text_color(move || [P::ink3(), P::ink()][(selected.get() == idx) as usize]),
        )
    };
    ui_row(2.0)
        .test_id("file-preview-mode-toggle")
        .flex_shrink_0()
        .p(px(2.0))
        .rounded(px(8.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tab("file-preview-tab-preview", 0, left_key))
        .child(tab("file-preview-tab-source", 1, right_key))
}

fn file_preview_ov(
    cx: Cx,
    fid: UId,
    name: String,
    mime: String,
    sz_b: u64,
    snip: String,
    origin: Option<crate::state::PreviewOrigin>,
) -> View {
    let (badge, s, p) = (att::file_badge_style(&name, &mime), cx.s, cx.p);
    let compact = p.is_compact_overlay();
    let full_bleed_mobile = compact;
    let is_md = matches!(
        att::file_extension_lower(&name).as_str(),
        "md" | "markdown" | "mkd"
    );
    let previewable = att::is_inline_previewable(&name, &mime, sz_b);
    let clang = att::code_language_for_filename(&name);
    let view_mode = signal(0usize);
    let wrap_lines = signal(true);
    let copied_ok = signal(false);
    let search_query = signal(String::new());
    let search_ref = element_ref();

    let sub = if sz_b > 0 {
        format!(
            "{} \u{00B7} {}",
            badge.short_label,
            att::format_file_size(sz_b)
        )
    } else {
        badge.short_label.clone()
    };

    let close_cb = move || s.overlay.set(None);
    let has_origin = s.resolve_file_origin(fid, origin).is_some();
    let jump_cb = move || {
        if let Some(orig) = s.resolve_file_origin(fid, origin) {
            jump_to_preview_origin(s, orig, close_cb);
        }
    };
    let (n_dl, m_dl) = (name.clone(), mime.clone());
    let dl_cb = move || {
        if let Some(id) = fid {
            ext::save_file_to_device(s, id, Some(n_dl.clone()), Some(m_dl.clone()));
        }
    };
    let (n_sh, m_sh) = (name.clone(), mime.clone());
    let share_cb = move || {
        if let Some(id) = fid {
            ext::share_file_native(s, id, Some(n_sh.clone()), Some(m_sh.clone()));
        }
    };
    let allow_open_ext = if cfg!(target_arch = "wasm32") {
        ext::is_web_tab_previewable(&name, &mime)
    } else {
        ext::is_safe_system_open_file(&name, &mime)
    };
    let (n_ex, m_ex) = (name.clone(), mime.clone());
    let ext_cb = move || {
        if let Some(id) = fid {
            ext::open_file_with_system_app(s, id, Some(n_ex.clone()), Some(m_ex.clone()));
        }
    };
    let (n_fw, m_fw) = (name.clone(), mime.clone());
    let fwd_cb = move || {
        if let Some(id) = fid {
            s.overlay.set(Some(AO::ForwardAttachment {
                file_id: id,
                name: n_fw.clone(),
                mime: m_fw.clone(),
                size_bytes: sz_b,
                width: None,
                height: None,
                thumbhash: None,
            }));
        }
    };
    let modal_owner = nsh_core::prelude::Owner::current();
    let copy_gen: Stored<u64> = stored(0);
    let snip_cp = snip.clone();
    let copy_cb = move || {
        let content = fid
            .and_then(|id| {
                s.file_preview_content
                    .get_untracked()
                    .and_then(|(k, b)| (k == id).then_some(b))
            })
            .unwrap_or_else(|| snip_cp.clone());
        copy_checked(s, content, s.tr("nshToastCopiedFileDetail"));
        let g = copy_gen.with(|c| {
            *c = c.wrapping_add(1);
            *c
        });
        copied_ok.set(true);
        modal_owner.run(|| {
            drop(nsh_core::prelude::spawn(async move {
                nsh_core::prelude::timer(std::time::Duration::from_secs(2)).await;
                if copy_gen.try_with(|c| *c == g) == Some(true) {
                    copied_ok.try_set(false);
                }
            }));
        });
    };

    if previewable && !full_bleed_mobile {
        let key_opts = KeyOptions {
            when: When::Always,
            ..Default::default()
        };
        on_key_with("cmd+f", key_opts, move |_| search_ref.focus());
        on_key_with("ctrl+f", key_opts, move |_| search_ref.focus());
    }

    let emblem = att::file_emblem_box(&badge, full_bleed_mobile, true);
    let title_col = grow_col(2.0)
        .overflow_hidden()
        .child(
            ui_txt(
                if name.trim().is_empty() {
                    s.tr("attachment")
                } else {
                    name.clone()
                },
                14.0,
                SB,
                P::ink(),
            )
            .truncate(),
        )
        .child(txt(sub.clone(), 11.0, P::ink3()).tabular_nums().truncate());

    let mut hdr = ui_row(0.0)
        .test_id("file-preview-header")
        .w_full()
        .min_h(px([48.0, 52.0][full_bleed_mobile as usize]))
        .pl(move || {
            px(if full_bleed_mobile {
                12.0 + s.viewport_chrome_memo.get().safe_left
            } else {
                16.0
            })
        })
        .pr(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_right
            } else {
                16.0
            })
        })
        .pt(move || {
            px(if full_bleed_mobile {
                6.0 + s.viewport_chrome_memo.get().safe_top
            } else {
                10.0
            })
        })
        .pb(px([10.0, 6.0][full_bleed_mobile as usize]))
        .bg(P::paper2())
        .border_b_1()
        .border_color(P::line())
        .child(emblem)
        .child(view().w(px(11.0)).flex_shrink_0())
        .child(title_col)
        .child(view().w(px(8.0)).flex_shrink_0());

    if !full_bleed_mobile {
        if is_md && previewable {
            hdr = hdr
                .child(file_segmented_toggle(
                    s,
                    view_mode,
                    "nshFilePreviewTabPreview",
                    "nshFilePreviewTabSource",
                    false,
                ))
                .child(view().w(px(6.0)).flex_shrink_0());
        }
        if previewable {
            hdr = hdr.child(when(
                move || !is_md || view_mode.get() == 1,
                move || {
                    view().mr(px(4.0)).child(file_modal_tool_btn(
                        "file-preview-wrap-toggle",
                        Ic::WrapText,
                        move || SS::from(s.tr("nshFilePreviewWrapLines")),
                        move || wrap_lines.get(),
                        false,
                        move || wrap_lines.set(!wrap_lines.get_untracked()),
                    ))
                },
            ));
            let cp_d = copy_cb.clone();
            hdr = hdr
                .child(dynamic(move || {
                    let ok = copied_ok.get();
                    file_modal_tool_btn(
                        "file-preview-copy",
                        if ok { Ic::Check } else { Ic::Copy },
                        move || {
                            SS::from(s.tr(if copied_ok.get() {
                                "copiedShortLabel"
                            } else {
                                "nshCopyContent"
                            }))
                        },
                        move || copied_ok.get(),
                        false,
                        cp_d.clone(),
                    )
                }))
                .child(view().w(px(4.0)).flex_shrink_0());
        }
        if has_origin {
            hdr = hdr
                .child(file_modal_tool_btn(
                    "file-preview-jump-origin",
                    Ic::Chat,
                    move || SS::from(s.tr("mediaJumpToMessageAction")),
                    || false,
                    false,
                    jump_cb,
                ))
                .child(view().w(px(4.0)).flex_shrink_0());
        }
        if fid.is_some() {
            let (dl_d, ex_d) = (dl_cb.clone(), ext_cb.clone());
            hdr = hdr.child(file_modal_tool_btn(
                "file-preview-download",
                Ic::Download,
                move || SS::from(s.tr("downloadFile")),
                || false,
                false,
                dl_d,
            ));
            if allow_open_ext {
                hdr = hdr
                    .child(view().w(px(4.0)).flex_shrink_0())
                    .child(file_modal_tool_btn(
                        "file-preview-open-external",
                        Ic::ExternalLink,
                        move || SS::from(s.tr("mediaOpenWithSystemApp")),
                        || false,
                        false,
                        ex_d,
                    ));
            }
            hdr = hdr.child(view().w(px(6.0)).flex_shrink_0());
        }
    }
    hdr = hdr.child(file_modal_tool_btn(
        "file-preview-close",
        Ic::Close,
        move || SS::from(s.tr("close")),
        || false,
        full_bleed_mobile,
        close_cb,
    ));

    const MAX_PREVIEW_SEARCH_RESULTS: usize = 400;
    let search_bar = if previewable && !full_bleed_mobile {
        let snip_s = snip.clone();
        when(
            move || !is_md || view_mode.get() == 1,
            move || {
                let snip_c = snip_s.clone();
                let match_count = computed(move || {
                    let q = search_query.get();
                    let qt = q.trim().to_ascii_lowercase();
                    if qt.is_empty() {
                        return 0usize;
                    }
                    let txt_src = fid
                        .and_then(|id| {
                            s.file_preview_content
                                .get()
                                .and_then(|(k, b)| (k == id).then_some(b))
                        })
                        .unwrap_or_else(|| snip_c.clone());
                    txt_src
                        .lines()
                        .filter(|l| l.to_ascii_lowercase().contains(&qt))
                        .take(MAX_PREVIEW_SEARCH_RESULTS)
                        .count()
                });
                ui_row(8.0)
                    .test_id("file-preview-search-bar")
                    .w_full()
                    .px(px(14.0))
                    .py(px(6.0))
                    .bg(P::subtle())
                    .border_b_1()
                    .border_color(P::line())
                    .child(ico(Ic::Search, 14.0, P::ink3()))
                    .child(
                        input()
                            .test_id("file-preview-search-input")
                            .element_ref(&search_ref)
                            .auto_correct(false)
                            .flex_1()
                            .h(px(28.0))
                            .text_size(px(12.0))
                            .text_color(P::ink())
                            .placeholder(s.tr("mediaFileSearchPlaceholder"))
                            .value(move || search_query.get())
                            .on_change(move |v: &str| search_query.set(v.to_string())),
                    )
                    .child(dynamic(move || {
                        let q = search_query.get();
                        if q.trim().is_empty() {
                            view()
                        } else {
                            let c = match_count.get();
                            ui_row(6.0)
                                .child(
                                    txt(
                                        s.tr_args(
                                            "mediaFileSearchCount",
                                            &[("count", &c.to_string())],
                                        ),
                                        11.0,
                                        if c > 0 { P::accent() } else { P::ink3() },
                                    )
                                    .tabular_nums(),
                                )
                                .child(
                                    ui_pressable("file-preview-search-clear", move || {
                                        search_query.set(String::new())
                                    })
                                    .w(px(22.0))
                                    .h(px(22.0))
                                    .rounded(px(R::SM))
                                    .hover(|st| st.bg(P::well()))
                                    .center()
                                    .child(ico(
                                        Ic::Close,
                                        12.0,
                                        P::ink3(),
                                    )),
                                )
                        }
                    }))
            },
        )
    } else {
        when(|| false, view)
    };

    // Explicit truncation banner when preview exceeded 256 KB (strictly scoped to active file)
    let dl_trunc = dl_cb.clone();
    let trunc_banner = when(
        move || {
            previewable
                && s.file_preview_truncated.get()
                && s.file_preview_content
                    .with(|c| c.as_ref().is_some_and(|(id, _)| Some(*id) == fid))
        },
        move || {
            let dl_b = dl_trunc.clone();
            ui_row(10.0)
                .test_id("file-preview-truncated-banner")
                .w_full()
                .px(px(14.0))
                .py(px(7.0))
                .bg(P::amber_soft())
                .border_b_1()
                .border_color(P::amber_border())
                .justify_between()
                .child(
                    txt(s.tr("mediaFileTruncatedBanner"), 12.0, P::amber_text())
                        .flex_1()
                        .min_w(px(0.0)),
                )
                .child(oarchat_button(
                    "file-preview-download-full",
                    s.tr("mediaFileDownloadFullAction"),
                    V::Secondary,
                    p,
                    dl_b,
                ))
        },
    );

    let mobile_strip = if full_bleed_mobile && (previewable || fid.is_some() || has_origin) {
        let mut strip = ui_row(4.0);
        if is_md && previewable {
            strip = strip
                .child(file_segmented_toggle(
                    s,
                    view_mode,
                    "nshFilePreviewTabPreview",
                    "nshFilePreviewTabSource",
                    true,
                ))
                .child(view().w(px(4.0)).flex_shrink_0());
        }
        if previewable {
            strip = strip.child(when(
                move || !is_md || view_mode.get() == 1,
                move || {
                    file_modal_tool_btn(
                        "file-preview-wrap-toggle",
                        Ic::WrapText,
                        move || SS::from(s.tr("nshFilePreviewWrapLines")),
                        move || wrap_lines.get(),
                        true,
                        move || wrap_lines.set(!wrap_lines.get_untracked()),
                    )
                },
            ));
            let cp_m = copy_cb.clone();
            strip = strip.child(dynamic(move || {
                let ok = copied_ok.get();
                file_modal_tool_btn(
                    "file-preview-copy",
                    if ok { Ic::Check } else { Ic::Copy },
                    move || {
                        SS::from(s.tr(if copied_ok.get() {
                            "copiedShortLabel"
                        } else {
                            "nshCopyContent"
                        }))
                    },
                    move || copied_ok.get(),
                    true,
                    cp_m.clone(),
                )
            }));
        }
        if has_origin {
            strip = strip.child(file_modal_tool_btn(
                "file-preview-jump-origin",
                Ic::Chat,
                move || SS::from(s.tr("mediaJumpToMessageAction")),
                || false,
                true,
                jump_cb,
            ));
        }
        if fid.is_some() {
            let (fw_m, sh_m, ex_m, dl_m) = (
                fwd_cb.clone(),
                share_cb.clone(),
                ext_cb.clone(),
                dl_cb.clone(),
            );
            strip = strip
                .child(file_modal_tool_btn(
                    "file-preview-forward",
                    Ic::ArrowUpRight,
                    move || SS::from(s.tr("mediaForwardAction")),
                    || false,
                    true,
                    fw_m,
                ))
                .child(file_modal_tool_btn(
                    "file-preview-share",
                    Ic::Share,
                    move || SS::from(s.tr("mediaSystemShareAction")),
                    || false,
                    true,
                    sh_m,
                ));
            if allow_open_ext {
                strip = strip.child(file_modal_tool_btn(
                    "file-preview-open-external",
                    Ic::ExternalLink,
                    move || SS::from(s.tr("mediaOpenWithSystemApp")),
                    || false,
                    true,
                    ex_m,
                ));
            }
            strip = strip.child(file_modal_tool_btn(
                "file-preview-download",
                Ic::Download,
                move || SS::from(s.tr("downloadFile")),
                || false,
                true,
                dl_m,
            ));
        }
        view()
            .test_id("file-preview-mobile-actions")
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .child(strip),
            )
    } else {
        view()
    };

    let body_view = if !previewable {
        let mut pills = ui_row(6.0).flex_wrap().justify_center();
        if !badge.short_label.is_empty() {
            pills = pills.child(
                view()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(P::paper2())
                    .border_1()
                    .border_color(P::line())
                    .child(ui_txt(badge.short_label.clone(), 11.0, MED, P::ink3())),
            );
        }
        if sz_b > 0 {
            pills = pills.child(
                view()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(P::paper2())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_txt(att::format_file_size(sz_b), 11.0, MED, P::ink3()).tabular_nums(),
                    ),
            );
        }
        if !mime.trim().is_empty() {
            pills = pills.child(
                view()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(P::paper2())
                    .border_1()
                    .border_color(P::line())
                    .child(ui_txt(mime.clone(), 11.0, MED, P::ink3())),
            );
        }
        let info_icon = view()
            .w(px(68.0))
            .h(px(68.0))
            .rounded(px(18.0))
            .bg(badge.bg)
            .border_1()
            .border_color(badge.border)
            .center()
            .child(ico(badge.icon, 30.0, badge.fg));
        let ctas = if fid.is_some() {
            let (ex_cta, dl_cta, sh_cta, fw_cta) = (
                ext_cb.clone(),
                dl_cb.clone(),
                share_cb.clone(),
                fwd_cb.clone(),
            );
            let mut row = ui_row(8.0).flex_wrap().justify_center();
            if allow_open_ext {
                row = row
                    .child(cx.btn(
                        "file-preview-open-external-cta",
                        "mediaOpenWithSystemApp",
                        V::Primary,
                        ex_cta,
                    ))
                    .child(cx.btn(
                        "file-preview-download-cta",
                        "download",
                        V::Secondary,
                        dl_cta,
                    ));
            } else {
                row =
                    row.child(cx.btn("file-preview-download-cta", "download", V::Primary, dl_cta));
            }
            if full_bleed_mobile {
                row = row
                    .child(cx.btn(
                        "file-preview-share-cta",
                        "mediaShareAction",
                        V::Secondary,
                        sh_cta,
                    ))
                    .child(cx.btn(
                        "file-preview-forward-cta",
                        "mediaForwardShortLabel",
                        V::Ghost,
                        fw_cta,
                    ));
            }
            if has_origin {
                row = row.child(cx.btn(
                    "file-preview-jump-origin-cta",
                    "mediaJumpToMessageAction",
                    V::Ghost,
                    jump_cb,
                ));
            }
            row
        } else if has_origin {
            ui_row(8.0).flex_wrap().justify_center().child(cx.btn(
                "file-preview-jump-origin-cta",
                "mediaJumpToMessageAction",
                V::Ghost,
                jump_cb,
            ))
        } else {
            view()
        };
        view()
            .test_id("file-preview-info-card")
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .center()
            .p(px(24.0))
            .child(
                ui_col(12.0)
                    .w_full()
                    .max_w(px(440.0))
                    .items_center()
                    .child(info_icon)
                    .child(ui_txt(name.clone(), 16.0, SB, P::ink()).text_center())
                    .child(pills)
                    .child(
                        txt(s.t("nshFilePreviewUnsupportedHint"), 12.0, P::ink3())
                            .line_height(px(19.0))
                            .text_center(),
                    )
                    .child(view().mt(px(8.0)).child(ctas)),
            )
    } else {
        let content_body = dynamic(move || {
            let loaded = fid.and_then(|id| {
                s.file_preview_content
                    .get()
                    .and_then(|(k, b)| (k == id).then_some(b))
            });
            let (has_loaded, btxt) = (loaded.is_some(), loaded.unwrap_or_else(|| snip.clone()));
            let is_loading = !has_loaded && s.is_live_connected() && btxt.is_empty();
            let status_txt = if is_loading {
                s.tr("mediaLoadingPreview")
            } else {
                let line_count = if btxt.is_empty() {
                    0
                } else {
                    btxt.lines().count().max(1)
                };
                let char_count = btxt.chars().count();
                let stats = s.tr_args(
                    "nshFilePreviewStats",
                    &[
                        ("lines", &line_count.to_string()),
                        ("chars", &char_count.to_string()),
                    ],
                );
                if is_md && view_mode.get() == 0 {
                    format!("Markdown \u{00B7} {stats}")
                } else if let Some(l) = clang {
                    format!("{stats} \u{00B7} {} \u{00B7} UTF-8", l.to_ascii_uppercase())
                } else {
                    format!("{stats} \u{00B7} UTF-8")
                }
            };
            let ready = has_loaded || !s.is_live_connected();
            let q_filter = search_query.get().trim().to_ascii_lowercase();
            let should_wrap = wrap_lines.get();
            let (pane_key, main_pane) = if is_loading {
                let rm = s.viewport.get_untracked().reduce_motion;
                let line = |indent: f32, width_pct: f32, h: f32| {
                    view().w_full().pl(px(indent)).child(
                        view()
                            .w(relative(width_pct))
                            .h(px(h))
                            .rounded(px(4.5))
                            .bg(P::well()),
                    )
                };
                let doc_skel = ui_col(10.0)
                    .w_full()
                    .max_w(px(680.0))
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .pb(px(6.0))
                            .child(
                                view()
                                    .w(relative(0.42))
                                    .h(px(16.0))
                                    .rounded(px(5.0))
                                    .bg(P::well()),
                            )
                            .child(view().wh(56.0, 14.0).rounded(px(R::FULL)).bg(P::subtle())),
                    )
                    .child(line(0.0, 0.92, 11.0))
                    .child(line(0.0, 0.84, 11.0))
                    .child(line(0.0, 0.62, 11.0))
                    .child(
                        ui_col(8.0)
                            .w_full()
                            .my(px(4.0))
                            .p(px(14.0))
                            .rounded(px(R::MD))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(line(0.0, 0.56, 10.5))
                            .child(line(16.0, 0.78, 10.5))
                            .child(line(16.0, 0.66, 10.5))
                            .child(line(0.0, 0.34, 10.5)),
                    )
                    .child(line(0.0, 0.88, 11.0))
                    .child(line(0.0, 0.72, 11.0));
                (
                    "fp-loading",
                    view()
                        .test_id("file-preview-loading")
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .flex_col()
                        .items_center()
                        .px(px([36.0, 16.0][full_bleed_mobile as usize]))
                        .py(px([24.0, 16.0][full_bleed_mobile as usize]))
                        .gap(px(16.0))
                        .child(skeleton_pulse(doc_skel, rm))
                        .child(txt(s.t("mediaLoadingPreview"), 12.0, P::ink3()))
                        .into_element(),
                )
            } else if is_md && view_mode.get() == 0 && ready && !btxt.trim().is_empty() {
                let md_key = ClientStore::markdown_content_key(&btxt);
                if !s.parsed_markdown_cache.contains_key_untracked(&md_key) {
                    ms::schedule_markdown_parse(s, vec![(md_key, btxt.clone())]);
                }
                let body_sz = [14.0, 15.0][full_bleed_mobile as usize];
                let body_lh = [23.5, 24.5][full_bleed_mobile as usize];
                let fallback_txt = btxt.clone();
                let rendered = dynamic(move || {
                    if let Some(entry) = s.parsed_markdown_cache.watch(md_key) {
                        view()
                            .key("fp-md-ready")
                            .w_full()
                            .child(ms::render_markdown_blocks(
                                s,
                                fid.unwrap_or_else(Uuid::nil),
                                &entry.content.blocks,
                                body_sz,
                                body_lh,
                                false,
                            ))
                    } else {
                        view().key("fp-md-loading").w_full().child(
                            txt(fallback_txt.clone(), body_sz, P::ink2())
                                .line_height(px(body_lh))
                                .select_text(),
                        )
                    }
                });
                (
                    "fp-md",
                    scroll()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(
                            view()
                                .w_full()
                                .items_center()
                                .px(px([36.0, 16.0][full_bleed_mobile as usize]))
                                .py(px([24.0, 14.0][full_bleed_mobile as usize]))
                                .child(
                                    view()
                                        .w_full()
                                        .max_w(px(760.0))
                                        .selectable(true)
                                        .child(rendered),
                                ),
                        )
                        .into_element(),
                )
            } else if !q_filter.is_empty() && ready {
                // Render the exact matched lines (up to MAX_PREVIEW_SEARCH_RESULTS) with
                // true 1-based line numbers so matches past line 400 remain visible and
                // match_count strictly equals the rendered result set.
                let mut rows_col = ui_col(0.0).w_full();
                for (idx, line) in btxt
                    .lines()
                    .enumerate()
                    .filter(|(_, line)| line.to_ascii_lowercase().contains(&q_filter))
                    .take(MAX_PREVIEW_SEARCH_RESULTS)
                {
                    let row = ui_row(10.0)
                        .w_full()
                        .px(px(14.0))
                        .py(px(3.0))
                        .bg(P::accent_soft())
                        .child(
                            txt(format!("{:>4}", idx + 1), 11.0, P::ink3())
                                .font_family(F::MONO)
                                .tabular_nums()
                                .flex_shrink_0(),
                        )
                        .child(
                            txt(line.to_string(), 12.0, P::ink())
                                .font_family(F::MONO)
                                .line_height(px(20.0))
                                .select_text(),
                        );
                    rows_col = rows_col.child(row);
                }
                (
                    "fp-search",
                    scroll()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .bg(P::code_surface())
                        .child(view().w_full().py(px(10.0)).child(rows_col))
                        .into_element(),
                )
            } else if ready
                && !btxt.trim().is_empty()
                && let Some(l) = clang
            {
                let mut blk = CodeBlock::new(Some(l.to_string()), btxt);
                blk.wrap = should_wrap;
                let tv = text_view()
                    .document(Some(Document::new(vec![Block::CodeBlock(blk)])))
                    .styles(ms::oarchat_code_text_view_styles())
                    .selectable(true)
                    .code_block_language_label(false)
                    .code_block_scrollbar(!should_wrap);
                let inner = if should_wrap {
                    view()
                        .w_full()
                        .p(px([14.0, 10.0][full_bleed_mobile as usize]))
                        .child(tv)
                        .into_element()
                } else {
                    scroll()
                        .horizontal()
                        .w_full()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .child(
                            view()
                                .p(px([14.0, 10.0][full_bleed_mobile as usize]))
                                .child(tv),
                        )
                        .into_element()
                };
                (
                    "fp-code",
                    scroll()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .bg(P::code_surface())
                        .child(inner)
                        .into_element(),
                )
            } else {
                let mono = txt(btxt, 12.0, P::ink2())
                    .font_family(F::MONO)
                    .line_height(px(20.0))
                    .select_text();
                let inner = if should_wrap {
                    view()
                        .w_full()
                        .p(px([16.0, 12.0][full_bleed_mobile as usize]))
                        .child(mono)
                        .into_element()
                } else {
                    scroll()
                        .horizontal()
                        .w_full()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .child(
                            view()
                                .p(px([16.0, 12.0][full_bleed_mobile as usize]))
                                .child(mono),
                        )
                        .into_element()
                };
                (
                    "fp-plain",
                    scroll()
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .bg(P::code_surface())
                        .child(inner)
                        .into_element(),
                )
            };
            let status_bar = ui_row(0.0)
                .w_full()
                .min_h(px(30.0))
                .px(px(16.0))
                .pt(px(6.0))
                .pb(move || {
                    px(if full_bleed_mobile {
                        6.0 + s.viewport_chrome_memo.get().safe_bottom
                    } else {
                        6.0
                    })
                })
                .bg(P::paper2())
                .border_t_1()
                .border_color(P::line())
                .child(txt(status_txt, 11.0, P::ink3()).tabular_nums());
            view()
                .key(pane_key)
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .flex_col()
                .c2(main_pane, status_bar)
        });
        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .flex_col()
            .child(content_body)
    };

    if full_bleed_mobile {
        // Mobile full-bleed document screen: zero outer floating dialog margins (+170px reading area)
        let card = view()
            .test_id("dialog-file-preview")
            .relative()
            .w_full()
            .h_full()
            .bg(P::surface())
            .overflow_hidden()
            .flex_col()
            .child(hdr)
            .child(mobile_strip)
            .child(trunc_banner)
            .child(body_view);
        return abs0().child(enter_surface_fade(card, p.reduce_motion));
    }

    let card = view()
        .test_id("dialog-file-preview")
        .relative()
        .w_full()
        .h_full()
        .max_w(px(960.0))
        .max_h(px(720.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {})
        .child(hdr)
        .child(search_bar)
        .child(trunc_banner)
        .child(body_view);

    let card = enter_dialog(card, p.reduce_motion);

    let mut backdrop = abs0()
        .test_id("dialog-file-preview-backdrop")
        .bg(P::backdrop())
        .on_press(move |_: &()| close_cb());
    if !p.is_touch {
        backdrop = backdrop.backdrop_blur(px(6.0));
    }
    let backdrop = fade_backdrop(backdrop, p.reduce_motion);

    let c = p.chrome;
    let side = if p.width < 760.0 { 24.0 } else { 48.0 };
    abs0()
        .center()
        .pl(px(side))
        .pr(px(side))
        .pt(px(c.dialog_top_inset(36.0)))
        .pb(px(36.0))
        .child(backdrop)
        .child(card)
}

static OVERLAY_MEDIA_SESSION_GEN: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

/// Builds `MediaMetadata` for the audio/video preview overlay.
/// When screen-capture privacy protection is active, redacts title & channel/DM name
/// so private filenames or DM peers never leak to the OS lock-screen Now Playing card.
/// In normal mode, DMs omit the `#` channel prefix.
pub(crate) fn build_overlay_media_metadata(
    title: &str,
    channel: Option<(&str, &str)>,
    privacy_blocked: bool,
) -> nsh_core::media_session::MediaMetadata {
    use nsh_core::media_session::MediaMetadata;
    if privacy_blocked {
        return MediaMetadata::new("OarChat");
    }
    let artist = match channel {
        Some((name, "dm")) => name.to_string(),
        Some((name, _)) => format!("#{name}"),
        None => "OarChat".to_string(),
    };
    MediaMetadata::new(title.to_string())
        .artist(artist)
        .album("OarChat")
}

fn overlay_video_player(
    cx: Cx,
    fid: UId,
    title: String,
    url: Option<SS>,
    size_bytes: u64,
    origin: Option<crate::state::PreviewOrigin>,
) -> View {
    let (u_op, s, p, u_vid, t_vid) = (url.clone(), cx.s, cx.p, url, title.clone());
    let backend = oarchat_nshm::active_video_backend().display_name();
    let aud = att::is_audio_attachment(&title, "");
    let playback_rate = signal(1.0f32);
    let playback_err: Sig<Option<String>> = signal(None);
    let mob_hud_visible = signal(true);
    let mob_drag_y = signal(0.0f32);
    s.video_mobile_sheet_open.set(false);

    // Never fall back to `MV::Thumbnail` for video/audio playback: a WebP/JPEG poster
    // stored at `(id, MV::Thumbnail)` must never be passed into `<video src=...>`.
    let src_m = computed(move || {
        fid.and_then(|id| s.resolved_file_urls.watch((id, MV::Original)))
            .filter(|x| !x.is_empty())
            .or_else(|| u_vid.clone())
            .unwrap_or_default()
    });
    if !aud
        && let Some(id) = fid
        && s.is_live_connected_untracked()
        && s.resolved_file_urls
            .get_untracked(&(id, MV::Thumbnail))
            .is_none()
    {
        live_api::resolve_file_media_url(s, id, "thumbnail", "video/mp4");
    }
    let poster_m = computed(move || {
        fid.and_then(|id| {
            s.resolved_file_urls
                .watch((id, MV::Thumbnail))
                .filter(|u| is_valid_resolved_image_uri(u))
                .map(|u| u.to_string())
        })
        .unwrap_or_default()
    });
    let poster_img_m = computed(move || {
        fid.and_then(|id| {
            s.resolved_file_urls
                .watch((id, MV::Thumbnail))
                .filter(|u| is_valid_resolved_image_uri(u))
                .map(ImageSrc::from)
                .or_else(|| s.thumbhash_srcs.watch(id))
        })
    });
    let close_cb = move || {
        s.video_mobile_sheet_open.set(false);
        s.overlay.set(None);
    };
    let has_origin = s.resolve_file_origin(fid, origin).is_some();
    let jump_cb = move || {
        if let Some(orig) = s.resolve_file_origin(fid, origin) {
            jump_to_preview_origin(s, orig, close_cb);
        }
    };
    let cycle_rate = move || {
        let cur = playback_rate.get_untracked();
        let next = if cur < 1.15 {
            1.25
        } else if cur < 1.4 {
            1.5
        } else if cur < 1.8 {
            2.0
        } else {
            1.0
        };
        playback_rate.set(next);
    };
    let rate_label = move || {
        let r = playback_rate.get();
        if (r - 1.0).abs() < 0.05 {
            "1.0x".to_string()
        } else if (r - 1.25).abs() < 0.05 {
            "1.25x".to_string()
        } else if (r - 1.5).abs() < 0.05 {
            "1.5x".to_string()
        } else {
            "2.0x".to_string()
        }
    };

    let t_save = title.clone();
    let dl_cb = {
        let u_d = u_op.clone();
        move || {
            if let Some(id) = fid {
                ext::save_file_to_device(s, id, Some(t_save.clone()), None);
            } else if let Some(ref u) = u_d {
                open_safe_url(s, u);
            }
        }
    };
    let t_share = title.clone();
    let share_cb = {
        let u_sh = u_op.clone();
        move || {
            if let Some(id) = fid {
                ext::share_file_native(s, id, Some(t_share.clone()), None);
            } else if let Some(ref u) = u_sh {
                open_safe_url(s, u);
            }
        }
    };
    let t_ext = title.clone();
    let ext_cb = {
        let u_e = u_op.clone();
        move || {
            if let Some(id) = fid {
                ext::open_file_with_system_app(s, id, Some(t_ext.clone()), None);
            } else {
                let resolved = fid
                    .and_then(|id| s.resolved_file_urls.get_untracked(&(id, MV::Original)))
                    .map(|x| x.to_string())
                    .filter(|x| !x.is_empty())
                    .unwrap_or_else(|| u_e.as_ref().map(|x| x.to_string()).unwrap_or_default());
                if !resolved.is_empty() && oarchat_markdown::is_safe_link_url(&resolved) {
                    open_safe_url(s, &resolved);
                }
            }
        }
    };
    let t_fwd = title.clone();
    let fwd_cb = move || {
        if let Some(id) = fid {
            let (rn, rm, rsz, rw, rh, rth) = s.resolve_known_file_meta(id, Some(&t_fwd), None);
            s.video_mobile_sheet_open.set(false);
            s.overlay.set(Some(AO::ForwardAttachment {
                file_id: id,
                name: rn,
                mime: rm,
                size_bytes: if size_bytes > 0 { size_bytes } else { rsz },
                width: rw,
                height: rh,
                thumbhash: rth,
            }));
        }
    };

    // Bind NSH 0.11 `MediaSession` (Now Playing / Control Center / Android MediaStyle /
    // Windows SMTC / Linux MPRIS / Web MediaSession) for both audio & video overlays.
    let media_paused = signal(false);
    let last_progress_time: Stored<Option<f32>> = stored(None);
    {
        use nsh_core::media_session::{MediaSessionAction, MediaSessionPlaybackState};
        use std::sync::atomic::Ordering;

        let session_gen = OVERLAY_MEDIA_SESSION_GEN.fetch_add(1, Ordering::SeqCst) + 1;
        let meta_title = title.clone();
        effect(move || {
            if OVERLAY_MEDIA_SESSION_GEN.load(Ordering::SeqCst) != session_gen {
                return;
            }
            let private = s.is_screen_capture_blocked();
            let ch_info = s
                .active_channel_meta_memo
                .with(|m| m.as_ref().map(|c| (c.name.clone(), c.kind.clone())));
            let ch_ref = ch_info
                .as_ref()
                .map(|(name, kind)| (name.as_str(), kind.as_str()));
            nsh_core::prelude::set_media_metadata(Some(build_overlay_media_metadata(
                &meta_title,
                ch_ref,
                private,
            )));
        });
        effect(move || {
            if OVERLAY_MEDIA_SESSION_GEN.load(Ordering::SeqCst) != session_gen {
                return;
            }
            let uri = src_m.get();
            let st = if !is_valid_av_media_uri(&uri) || playback_err.get().is_some() {
                MediaSessionPlaybackState::None
            } else if media_paused.get() {
                MediaSessionPlaybackState::Paused
            } else {
                MediaSessionPlaybackState::Playing
            };
            nsh_core::prelude::set_media_playback_state(st);
        });
        // `set_media_action_handler` registers its own owner-scoped `ClearActionIf`
        // cleanup keyed by its unique handler ID, so we must NOT call the unconditional
        // `clear_media_action_handler` inside `cleanup`.
        nsh_core::prelude::set_media_action_handler(MediaSessionAction::Play, move || {
            media_paused.set(false);
        });
        nsh_core::prelude::set_media_action_handler(MediaSessionAction::Pause, move || {
            last_progress_time.replace(None);
            media_paused.set(true);
        });
        nsh_core::prelude::set_media_action_handler(MediaSessionAction::Stop, move || {
            last_progress_time.replace(None);
            media_paused.set(true);
            s.video_mobile_sheet_open.set(false);
            s.overlay.set(None);
        });
        nsh_core::prelude::cleanup(move || {
            if OVERLAY_MEDIA_SESSION_GEN.load(Ordering::SeqCst) == session_gen {
                nsh_core::prelude::set_media_playback_state(MediaSessionPlaybackState::None);
                nsh_core::prelude::set_media_metadata(None);
            }
        });
    }

    // Audio attachments stay in a calm, centered dedicated audio preview card.
    if aud {
        let sub = if size_bytes > 0 {
            format!(
                "{} \u{00B7} {} \u{00B7} {backend}",
                s.t("fileAudioLabel"),
                att::format_file_size(size_bytes)
            )
        } else {
            format!("{} \u{00B7} {backend}", s.t("fileAudioLabel"))
        };
        let stage = dynamic(move || {
            let r = src_m.get();
            if is_valid_av_media_uri(&r) && playback_err.get().is_none() {
                view()
                    .key("aud-live")
                    .w_full()
                    .h(px(76.0))
                    .rounded(px(R::MD))
                    .overflow_hidden()
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        video(r.as_ref())
                            .controls(true)
                            .paused(move || media_paused.get())
                            .audio_session(|| nsh_core::AudioSession::Playback)
                            .rate(move || playback_rate.get())
                            .on_progress(move |prog: &nsh_core::prelude::VideoProgress| {
                                let prev = last_progress_time.replace(Some(prog.current_time));
                                if media_paused.get_untracked()
                                    && prev.is_some_and(|p| {
                                        prog.current_time > p && (prog.current_time - p) <= 2.5
                                    })
                                {
                                    media_paused.set(false);
                                }
                            })
                            .on_end(move |_: &()| {
                                last_progress_time.replace(None);
                                media_paused.set(true);
                            })
                            .on_error(move |err: &str| playback_err.set(Some(err.to_string())))
                            .w_full()
                            .h(px(76.0)),
                    )
            } else {
                boxed(R::MD, P::subtle(), P::line())
                    .key("aud-fallback")
                    .w_full()
                    .h(px(96.0))
                    .flex_col()
                    .center()
                    .gap(px(6.0))
                    .child(ico(Ic::Music, 22.0, P::accent()))
                    .child(ui_txt(t_vid.clone(), T::SUBHEAD, SB, P::ink()).truncate())
                    .child(txt(backend, T::MICRO, P::ink3()).font_family(F::MONO))
            }
        });
        let actions_bar = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .justify_between()
            .child(oarchat_button(
                "audio-speed-btn",
                move || SS::from(rate_label()),
                V::Secondary,
                p,
                cycle_rate,
            ))
            .child({
                let mut right_actions = ui_row(6.0).flex_wrap();
                if has_origin {
                    right_actions = right_actions.child(cx.btn(
                        "audio-jump-origin",
                        "mediaJumpToMessageAction",
                        V::Secondary,
                        jump_cb,
                    ));
                }
                if p.is_touch {
                    right_actions = right_actions
                        .child(cx.btn(
                            "audio-forward-btn",
                            "mediaForwardShortLabel",
                            V::Secondary,
                            fwd_cb,
                        ))
                        .child(cx.btn(
                            "audio-share-btn",
                            "mediaShareAction",
                            V::Secondary,
                            share_cb,
                        ));
                }
                right_actions.child(cx.btn(
                    "audio-save-btn",
                    "mediaSaveShortLabel",
                    V::Secondary,
                    dl_cb,
                ))
            });
        let ft = cx.pair_cb(
            ("video-open-external", "nshOpenExternalPlayer", V::Secondary),
            ext_cb,
            ("video-close", "close", V::Primary),
            close_cb,
        );
        return oarchat_dialog_dismissible(
            "dialog-video-player",
            &title,
            Some(&sub),
            p,
            || true,
            close_cb,
            ui_col(12.0).w_full().child(stage).child(actions_bar),
            ft,
        );
    }

    // Video attachments: touch mobile = full-screen obsidian (hidden status bar + long-press sheet),
    // desktop = unified dark cinema lightbox (strictly by `p.is_touch`, never `is_compact_shell`).
    let is_mobile = p.is_touch;
    let narrow_desktop = p.width < 720.0;
    let meta_s = if size_bytes > 0 {
        format!("{} \u{00B7} {backend}", att::format_file_size(size_bytes))
    } else {
        backend.to_string()
    };
    let (t_hdr, m_hdr) = (Arc::new(title), Arc::new(meta_s));

    let ext_err = ext_cb.clone();
    let dl_err = dl_cb.clone();
    let stage_inner = dynamic(move || {
        let r = src_m.get();
        let err_msg = playback_err.get();
        if is_valid_av_media_uri(&r) && err_msg.is_none() {
            let mut v = video(r.as_ref())
                .controls(true)
                .paused(move || media_paused.get())
                .audio_session(|| nsh_core::AudioSession::Playback)
                .rate(move || playback_rate.get())
                .on_progress(move |prog: &nsh_core::prelude::VideoProgress| {
                    let prev = last_progress_time.replace(Some(prog.current_time));
                    if media_paused.get_untracked()
                        && prev.is_some_and(|p| {
                            prog.current_time > p && (prog.current_time - p) <= 2.5
                        })
                    {
                        media_paused.set(false);
                    }
                })
                .on_end(move |_: &()| {
                    last_progress_time.replace(None);
                    media_paused.set(true);
                })
                .on_error(move |e: &str| playback_err.set(Some(e.to_string())))
                .w_full()
                .h_full();
            let post = poster_m.get();
            if !post.is_empty() && !post.starts_with("data:") {
                v = v.poster(post);
            }
            view()
                .key("vid-live")
                .test_id("vid-live-box")
                .w_full()
                .h_full()
                // Bind mobile max_w reactively to live viewport width so rotating portrait ->
                // landscape expands the video seamlessly without remounting the player node.
                .max_w(move || {
                    px(if is_mobile {
                        s.viewport.get().width.max(320.0)
                    } else {
                        1120.0
                    })
                })
                .rounded(px([12.0, 0.0][is_mobile as usize]))
                .bg(P::video_stage_bg())
                .overflow_hidden()
                .child(v)
        } else if err_msg.is_none()
            && let Some(poster_src) = poster_img_m.get()
        {
            let mut card = view()
                .key("vid-fallback")
                .test_id("vid-poster-buffering")
                .relative()
                .w_full()
                .h_full()
                .max_w(move || {
                    px(if is_mobile {
                        s.viewport.get().width.max(320.0)
                    } else {
                        960.0
                    })
                })
                .rounded(px([12.0, 0.0][is_mobile as usize]))
                .bg(P::video_stage_bg())
                .overflow_hidden()
                .child(
                    image(poster_src)
                        .w_full()
                        .h_full()
                        .object_fit(ResizeMode::Contain),
                )
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .bg(P::backdrop())
                        .flex_col()
                        .center()
                        .gap(px(12.0))
                        .child(
                            view()
                                .px(px(14.0))
                                .py(px(8.0))
                                .rounded(px(R::FULL))
                                .bg(P::media_badge_bg())
                                .backdrop_blur(px(12.0))
                                .border_1()
                                .border_color(P::lightbox_border())
                                .row_c()
                                .gap(px(8.0))
                                .child(ico(Ic::Play, 14.0, P::lightbox_ink()))
                                .child(
                                    ui_txt(s.tr("videoLoadingLabel"), 12.0, MED, P::lightbox_ink())
                                        .truncate(),
                                ),
                        ),
                );
            if is_mobile {
                let ex_c = ext_err.clone();
                let dl_c = dl_err.clone();
                card = card.child(
                    view()
                        .absolute()
                        .left(px(16.0))
                        .right(px(16.0))
                        .bottom(px(28.0))
                        .center()
                        .child(
                            ui_row(8.0)
                                .flex_wrap()
                                .justify_center()
                                .child(preview_dock_btn(
                                    "video-stage-open-external",
                                    Ic::ExternalLink,
                                    Some(s.tr("mediaOpenWithSystemApp")),
                                    move || SS::from(s.tr("mediaOpenWithSystemApp")),
                                    || true,
                                    ex_c,
                                ))
                                .child(preview_dock_primary_btn(
                                    "video-stage-download",
                                    Ic::Download,
                                    Some(s.tr("mediaSaveShortLabel")),
                                    move || SS::from(s.tr("downloadFile")),
                                    dl_c,
                                )),
                        ),
                );
            }
            card
        } else {
            let mut card = view()
                .key("vid-fallback")
                .w_full()
                .max_w(px(360.0))
                .p(px(20.0))
                .rounded(px(R::LG))
                .bg(P::video_error_card_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(
                    view()
                        .w(px(46.0))
                        .h(px(46.0))
                        .rounded(px(R::MD))
                        .bg(P::lightbox_keycap_bg())
                        .center()
                        .child(ico(Ic::Video, 22.0, P::lightbox_ink())),
                )
                .child(
                    ui_txt(t_vid.clone(), 15.0, SB, P::lightbox_ink())
                        .truncate()
                        .text_center(),
                )
                .child(
                    txt(
                        if err_msg.is_some() {
                            s.tr("mediaVideoPlaybackFailed")
                        } else {
                            backend.to_string()
                        },
                        11.0,
                        P::lightbox_ink_muted(),
                    )
                    .line_height(px(18.0))
                    .text_center(),
                );
            // Desktop already renders the persistent `bottom_dock` with `video-open-external`
            // and the single `video-download` Primary CTA; only render fallback action buttons
            // on touch mobile where no persistent bottom dock exists.
            if is_mobile {
                let ex_c = ext_err.clone();
                let dl_c = dl_err.clone();
                card = card.child(
                    ui_row(8.0)
                        .flex_wrap()
                        .justify_center()
                        .child(preview_dock_btn(
                            "video-stage-open-external",
                            Ic::ExternalLink,
                            Some(s.tr("mediaOpenWithSystemApp")),
                            move || SS::from(s.tr("mediaOpenWithSystemApp")),
                            || true,
                            ex_c,
                        ))
                        .child(preview_dock_primary_btn(
                            "video-stage-download",
                            Ic::Download,
                            Some(s.tr("mediaSaveShortLabel")),
                            move || SS::from(s.tr("downloadFile")),
                            dl_c,
                        )),
                );
            }
            card
        }
    });

    if is_mobile {
        // Mobile Full-Screen Video:
        // - Status bar auto-hidden via `NavPage::status_bar`
        // - Clean edge-to-edge video clearing Home Indicator (`safe_bottom`)
        // - Zero permanent 4-button bottom toolbar; long-press reveals Quiet Precision bottom sheet!
        let drag_opacity = move || {
            let d = (mob_drag_y.get().abs() / 220.0).clamp(0.0, 1.0);
            (1.0 - d * 0.55).clamp(0.35, 1.0)
        };
        let multi_touch_seen: Stored<bool> = stored(false);
        let vid_stage = view()
            .test_id("video-preview-stage")
            .w_full()
            .h_full()
            .pb(move || px(s.viewport_chrome_memo.get().safe_bottom))
            .center()
            .on_press(move |_: &()| {
                if !s.video_mobile_sheet_open.get_untracked() {
                    mob_hud_visible.set(!mob_hud_visible.get_untracked());
                }
            })
            .on_long_press(move |_: &()| {
                s.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                s.video_mobile_sheet_open.set(true);
            })
            .claim_touches(nsh_core::element::TouchClaim::on_pan(
                nsh_core::PanActivation::default(),
            ))
            .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                if ev.gesture.active_touches >= 2 {
                    multi_touch_seen.replace(true);
                    mob_drag_y.set(0.0);
                    return;
                }
                if multi_touch_seen.get() {
                    return;
                }
                if ev.gesture.delta.y.0 > 0.0
                    && ev.gesture.delta.y.0.abs() >= ev.gesture.delta.x.0.abs()
                {
                    mob_drag_y.set(ev.gesture.delta.y.0.clamp(0.0, 320.0));
                }
            })
            .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
                let cur = mob_drag_y.get_untracked();
                mob_drag_y.set(0.0);
                if multi_touch_seen.replace(false) {
                    return;
                }
                if cur > 100.0 || ev.gesture.vy > 600.0 {
                    close_cb();
                }
            })
            .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                multi_touch_seen.replace(false);
                mob_drag_y.set(0.0);
            })
            .translate_y(move || px(mob_drag_y.get()))
            .child(stage_inner);

        let minimal_close = when(
            move || mob_hud_visible.get() && mob_drag_y.get() <= 2.0,
            move || {
                view()
                    .test_id("video-fullscreen-header")
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .pt(move || px(s.viewport_chrome_memo.get().safe_top + 10.0))
                    .pl(move || px(s.viewport_chrome_memo.get().safe_left + 12.0))
                    .child(preview_circle_btn(
                        "video-close",
                        Ic::Close,
                        17.0,
                        44.0,
                        36.0,
                        move || SS::from(s.tr("close")),
                        close_cb,
                    ))
            },
        );

        let vid_sheet = {
            let (tm, mm) = (Arc::clone(&t_hdr), Arc::clone(&m_hdr));
            let (fw_s, sh_s, sv_s, ex_s) = (
                fwd_cb.clone(),
                share_cb.clone(),
                dl_cb.clone(),
                ext_cb.clone(),
            );
            when(
                move || s.video_mobile_sheet_open.get(),
                move || {
                    let sheet_id = "sheet-video-preview-actions";
                    let mut tiles = Vec::with_capacity(4);
                    if fid.is_some() {
                        let f_cb = fw_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-forward"),
                            Ic::ArrowUpRight,
                            s.tr("mediaForwardShortLabel"),
                            true,
                            move || {
                                s.video_mobile_sheet_open.set(false);
                                f_cb();
                            },
                        ));
                    }
                    {
                        let s_cb = sh_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-share"),
                            Ic::Share,
                            s.tr("mediaShareAction"),
                            tiles.is_empty(),
                            move || {
                                s.video_mobile_sheet_open.set(false);
                                s_cb();
                            },
                        ));
                    }
                    {
                        let sv_cb = sv_s.clone();
                        tiles.push(SheetQuickTile::new(
                            format!("{sheet_id}-action-save"),
                            Ic::Download,
                            s.tr("mediaSaveShortLabel"),
                            false,
                            move || {
                                s.video_mobile_sheet_open.set(false);
                                sv_cb();
                            },
                        ));
                    }
                    tiles.push(SheetQuickTile::new(
                        format!("{sheet_id}-action-speed"),
                        Ic::Clock,
                        rate_label(),
                        false,
                        move || {
                            s.video_mobile_sheet_open.set(false);
                            cycle_rate();
                        },
                    ));

                    let e_cb = ex_s.clone();
                    let mut rows = vec![SheetRow::action(
                        format!("{sheet_id}-action-open"),
                        Ic::ExternalLink,
                        s.tr("mediaOpenWithSystemApp"),
                        move || {
                            s.video_mobile_sheet_open.set(false);
                            e_cb();
                        },
                    )];
                    if let Some(orig) = s.resolve_file_origin(fid, origin) {
                        let mut r = SheetRow::action(
                            format!("{sheet_id}-action-jump"),
                            Ic::Chat,
                            s.tr("mediaJumpToMessageAction"),
                            move || {
                                s.video_mobile_sheet_open.set(false);
                                jump_cb();
                            },
                        );
                        if !orig.channel_name.is_empty() {
                            r = r.with_trailing(format!("{} \u{203A}", orig.channel_name));
                        }
                        rows.push(r);
                    }

                    media_obsidian_bottom_sheet_overlay(
                        s,
                        sheet_id,
                        (*tm).clone(),
                        (*mm).clone(),
                        poster_img_m.get_untracked(),
                        Ic::Video,
                        tiles,
                        rows,
                        p,
                        move || s.video_mobile_sheet_open.set(false),
                    )
                },
            )
        };

        return enter_surface_fade(
            abs0()
                .test_id("dialog-video-player")
                .child(abs0().bg(P::lightbox_mobile_bg()).opacity(drag_opacity))
                .child(vid_stage)
                .child(minimal_close)
                .child(vid_sheet),
            p.reduce_motion,
        );
    }

    let (td, md) = (Arc::clone(&t_hdr), Arc::clone(&m_hdr));
    let extra_right = has_origin.then(|| {
        preview_header_ghost_btn(
            "video-jump-origin",
            Ic::ArrowUpRight,
            s.tr("mediaJumpToMessageAction"),
            || false,
            jump_cb,
        )
    });
    let top_bar = preview_dark_desktop_header(
        s,
        Ic::Video,
        "video-close",
        move || (*td).clone(),
        move || (*md).clone(),
        extra_right,
        close_cb,
    );

    let stage = view()
        .test_id("video-preview-stage")
        .relative()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .px(px(48.0))
        .pt(px(8.0))
        .pb(px(74.0))
        .center()
        .child(
            abs0()
                .test_id("video-backdrop-dismiss")
                .on_press(move |_: &()| close_cb()),
        )
        .child(stage_inner);

    let show_lbl = !narrow_desktop;
    let speed_pill = ui_pressable("video-speed-toggle", cycle_rate)
        .min_w(px(44.0))
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(R::FULL))
        .bg(P::transparent())
        .hover(|st| st.bg(P::lightbox_dock_hover()))
        .tooltip(oarchat_tooltip(move || {
            SS::from(s.tr("mediaPlaybackSpeedAction"))
        }))
        .center()
        .child(
            ui_txt(
                move || SS::from(rate_label()),
                11.0,
                SB,
                P::lightbox_ink_soft(),
            )
            .font_family(F::MONO)
            .tabular_nums(),
        );
    let dock = ui_row(0.0)
        .test_id("video-preview-dock")
        .h(px(40.0))
        .px(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::lightbox_dock_bg())
        .backdrop_blur(px(16.0))
        .border_1()
        .border_color(P::lightbox_border())
        .shadow_lg()
        .child(speed_pill)
        .child(preview_dock_divider())
        .child(preview_dock_btn(
            "video-open-external",
            Ic::ExternalLink,
            show_lbl.then(|| s.tr("imagePreviewOpenShortLabel")),
            move || SS::from(s.tr("mediaOpenWithSystemApp")),
            || true,
            ext_cb,
        ))
        .child(view().w(px(4.0)).flex_shrink_0())
        .child(preview_dock_primary_btn(
            "video-download",
            Ic::Download,
            show_lbl.then(|| s.tr("mediaSaveShortLabel")),
            move || SS::from(s.tr("downloadFile")),
            dl_cb,
        ));
    let bottom_dock = view()
        .absolute()
        .left(px(16.0))
        .right(px(16.0))
        .bottom(move || px(18.0 + s.viewport_chrome_memo.get().safe_bottom))
        .center()
        .child(dock);

    let root = abs0()
        .test_id("dialog-video-player")
        .bg(P::lightbox_scrim())
        .backdrop_blur(px(10.0))
        .flex_col()
        .c3(top_bar, stage, bottom_dock);
    enter_surface_fade(root, p.reduce_motion)
}

#[allow(clippy::too_many_arguments)]
fn overlay_web_share_ready(
    cx: Cx,
    file_id: Uuid,
    name: String,
    mime: String,
    size_bytes: u64,
    width: Option<u32>,
    height: Option<u32>,
    thumbhash: Option<String>,
) -> View {
    let (s, p) = (cx.s, cx.p);
    let badge = att::file_badge_style(&name, &mime);
    let sub = if size_bytes > 0 {
        format!(
            "{} · {}",
            badge.short_label,
            att::format_file_size(size_bytes)
        )
    } else {
        badge.short_label.to_string()
    };
    let preview_att = crate::state::AttachmentItem {
        id: file_id,
        name: name.clone(),
        mime: mime.clone(),
        size_bytes,
        thumbhash: thumbhash.clone(),
        width,
        height,
    };
    let preview_thumb = crate::pinned_view::render_att_thumb(s, &preview_att, 40.0, 8.0);
    let preview_card = ui_row(10.0)
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(preview_thumb)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(ui_txt(name.clone(), 13.0, SB, P::ink()).truncate())
                .child(txt(sub, 11.0, P::ink3()).tabular_nums().truncate()),
        );
    let body = ui_col(12.0)
        .w_full()
        .child(preview_card)
        .child(txt(s.tr("mediaWebShareReadyBody"), 13.0, P::ink2()).line_height(px(19.0)));

    let (nm_sh, mm_sh, th_sh) = (name.clone(), mime.clone(), thumbhash.clone());
    let (nm_fw, mm_fw, th_fw) = (name, mime, thumbhash);
    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .flex_wrap()
        .child(oarchat_button(
            "web-share-ready-cancel",
            s.tr("cancel"),
            V::Ghost,
            p,
            move || s.close_overlay(),
        ))
        .child(oarchat_button(
            "web-share-ready-forward",
            s.tr("mediaWebShareReadyForward"),
            V::Secondary,
            p,
            move || {
                batch(|| {
                    s.web_share_ready_bytes.set(None);
                    s.overlay.set(Some(AO::ForwardAttachment {
                        file_id,
                        name: nm_fw.clone(),
                        mime: mm_fw.clone(),
                        size_bytes,
                        width,
                        height,
                        thumbhash: th_fw.clone(),
                    }));
                });
            },
        ))
        .child(oarchat_button(
            "web-share-ready-trigger",
            s.tr("mediaWebShareReadyAction"),
            V::Primary,
            p,
            move || {
                ext::trigger_prepared_web_share_from_click(
                    s,
                    file_id,
                    nm_sh.clone(),
                    mm_sh.clone(),
                    size_bytes,
                    width,
                    height,
                    th_sh.clone(),
                );
            },
        ));

    oarchat_dialog_dismissible(
        "dialog-web-share-ready",
        &s.tr("mediaWebShareReadyTitle"),
        None,
        p,
        || true,
        move || {
            batch(|| {
                s.web_share_ready_bytes.set(None);
                s.overlay.set(None);
            });
        },
        body,
        footer,
    )
}

#[allow(clippy::too_many_arguments)]
fn overlay_forward_attachment(
    cx: Cx,
    file_id: Uuid,
    name: String,
    mime: String,
    size_bytes: u64,
    width: Option<u32>,
    height: Option<u32>,
    thumbhash: Option<String>,
) -> View {
    let (s, p) = (cx.s, cx.p);
    let badge = att::file_badge_style(&name, &mime);
    let query = signal(String::new());
    let note = signal(String::new());
    let selected_ids: Sig<Vec<Uuid>> = signal(Vec::new());
    let touch = p.is_touch || p.is_compact_overlay();

    let close_cb = move || s.overlay.set(None);

    let preview_att = crate::state::AttachmentItem {
        id: file_id,
        name: name.clone(),
        mime: mime.clone(),
        size_bytes,
        thumbhash: thumbhash.clone(),
        width,
        height,
    };
    let preview_pill = ui_row(10.0)
        .w_full()
        .p(px(10.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(crate::pinned_view::render_att_thumb(
            s,
            &preview_att,
            38.0,
            8.0,
        ))
        .child(
            grow_col(2.0)
                .overflow_hidden()
                .child(ui_txt(name.clone(), 13.0, SB, P::ink()).truncate())
                .child(
                    txt(
                        if size_bytes > 0 {
                            format!(
                                "{} \u{00B7} {}",
                                badge.short_label,
                                att::format_file_size(size_bytes)
                            )
                        } else {
                            badge.short_label.clone()
                        },
                        11.0,
                        P::ink3(),
                    )
                    .tabular_nums()
                    .truncate(),
                ),
        );

    let search_input = oarchat_input(
        "forward-attachment-search",
        query,
        &s.tr("mediaForwardSearchPlaceholder"),
        p,
        false,
    );

    #[derive(Clone)]
    enum ForwardTargetRow {
        SectionHeader {
            id: &'static str,
            title: String,
            count: usize,
            top_divider: bool,
        },
        Target {
            ch: Box<Ch>,
            has_divider: bool,
        },
    }

    let win_h = untracked(window).height.0;
    let list_h = if touch {
        if win_h > 0.0 {
            (win_h * 0.34).clamp(180.0, 276.0)
        } else {
            268.0
        }
    } else {
        264.0
    };
    let est_h = if touch { 48.0 } else { 42.0 };
    let av_sz = if touch { 28.0 } else { 24.0 };
    let div_inset_l = 12.0 + av_sz + 10.0;
    let targets_list = dynamic(move || {
        let q = query.get().trim().to_lowercase();
        let (reg_chs, dm_chs) = s.ordered_channels_and_dms();
        let channels: Vec<Ch> = reg_chs
            .into_iter()
            .filter(|c| ClientStore::channel_matches_query(c, &q))
            .collect();
        let dms: Vec<Ch> = dm_chs
            .into_iter()
            .filter(|c| ClientStore::channel_matches_query(c, &q))
            .collect();
        if channels.is_empty() && dms.is_empty() {
            return view()
                .key("forward-targets-empty")
                .w_full()
                .py(px(24.0))
                .center()
                .child(txt(s.tr("mediaForwardNoTargets"), 12.0, P::ink3()));
        }

        let mut rows: Vec<ForwardTargetRow> = Vec::with_capacity(channels.len() + dms.len() + 2);
        if !channels.is_empty() {
            rows.push(ForwardTargetRow::SectionHeader {
                id: "forward-section-channels",
                title: s.tr("sectionChannels"),
                count: channels.len(),
                top_divider: false,
            });
            for (idx, ch) in channels.into_iter().enumerate() {
                rows.push(ForwardTargetRow::Target {
                    ch: Box::new(ch),
                    has_divider: idx > 0,
                });
            }
        }
        if !dms.is_empty() {
            let has_prev = !rows.is_empty();
            rows.push(ForwardTargetRow::SectionHeader {
                id: "forward-section-dms",
                title: s.tr("directMessages"),
                count: dms.len(),
                top_divider: has_prev,
            });
            for (idx, ch) in dms.into_iter().enumerate() {
                rows.push(ForwardTargetRow::Target {
                    ch: Box::new(ch),
                    has_divider: idx > 0,
                });
            }
        }

        let render_row = move |item: &ForwardTargetRow| -> View {
            match item {
                ForwardTargetRow::SectionHeader {
                    id,
                    title,
                    count,
                    top_divider,
                } => {
                    let hdr = ui_row(8.0)
                        .test_id(id)
                        .w_full()
                        .pl(px(12.0))
                        .pr(px(16.0))
                        .pt(px(8.0))
                        .pb(px(6.0))
                        .bg(P::sheet_bg())
                        .border_b_1()
                        .border_color(P::line())
                        .justify_between()
                        .child(ui_eyebrow(title.clone(), P::ink3()))
                        .child(
                            txt(count.to_string(), T::MICRO, P::ink4())
                                .tabular_nums()
                                .line_height(px(T::MICRO_LINE_HEIGHT_PX)),
                        );
                    if *top_divider {
                        view().w_full().pt(px(10.0)).child(hdr)
                    } else {
                        hdr
                    }
                }
                ForwardTargetRow::Target { ch, has_divider } => {
                    let cid = ch.id;
                    let is_dm = ch.is_direct();
                    let is_group = ch.is_group_direct();
                    let is_priv = ch.kind == "private";
                    let label = non_empty_or(
                        &ch.name,
                        s.t(if is_dm {
                            "directMessages"
                        } else {
                            "channelFallback"
                        }),
                    );
                    let lead = if is_group {
                        view()
                            .flex_shrink_0()
                            .w(px(av_sz))
                            .h(px(av_sz))
                            .rounded(px(R::XS))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .center()
                            .child(ico(Ic::Users, if touch { 14.0 } else { 13.0 }, P::ink2()))
                    } else if is_dm {
                        let (pid, av) = s.dm_peer_avatar_info(ch);
                        view().flex_shrink_0().child(reactive_avatar(
                            s,
                            &label,
                            av.as_deref(),
                            av_sz,
                            true,
                            pid,
                        ))
                    } else {
                        view()
                            .flex_shrink_0()
                            .w(px(av_sz))
                            .h(px(av_sz))
                            .rounded(px(R::XS))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .center()
                            .child(ico(
                                if is_priv { Ic::Lock } else { Ic::Hash },
                                if touch { 14.0 } else { 13.0 },
                                P::ink2(),
                            ))
                    };
                    let row = ui_pressable(&format!("forward-target-{cid}"), move || {
                        if touch {
                            s.trigger_haptic(nsh_core::Haptic::Selection);
                        }
                        selected_ids.update(|ids| {
                            if let Some(pos) = ids.iter().position(|&x| x == cid) {
                                ids.remove(pos);
                            } else {
                                ids.push(cid);
                            }
                        });
                    })
                    .w_full()
                    .min_h(px(est_h))
                    .pl(px(12.0))
                    .pr(px(16.0))
                    .py(px(if touch { 10.0 } else { 8.0 }))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .bg(move || {
                        if selected_ids.with(|ids| ids.contains(&cid)) {
                            P::subtle()
                        } else {
                            P::transparent()
                        }
                    })
                    .hover(|st| st.bg(P::subtle()))
                    .child(
                        ui_row(10.0).min_w(px(0.0)).flex_1().child(lead).child(
                            ui_txt(label, if touch { 14.0 } else { 13.0 }, MED, P::ink())
                                .line_height(px(if touch { 20.0 } else { 19.0 }))
                                .truncate(),
                        ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(20.0))
                            .h(px(20.0))
                            .rounded(px(R::FULL))
                            .border(move || {
                                px(if selected_ids.with(|ids| ids.contains(&cid)) {
                                    1.5
                                } else {
                                    1.0
                                })
                            })
                            .border_color(move || {
                                if selected_ids.with(|ids| ids.contains(&cid)) {
                                    P::selection_border()
                                } else {
                                    P::line_strong()
                                }
                            })
                            .bg(move || {
                                if selected_ids.with(|ids| ids.contains(&cid)) {
                                    P::surface()
                                } else {
                                    P::transparent()
                                }
                            })
                            .center()
                            .child(when(
                                move || selected_ids.with(|ids| ids.contains(&cid)),
                                move || ico(Ic::Check, 12.0, P::accent()),
                            )),
                    );
                    if *has_divider {
                        ui_col(0.0)
                            .w_full()
                            .child(
                                view()
                                    .w_full()
                                    .pl(px(div_inset_l))
                                    .pr(px(16.0))
                                    .child(ui_divider()),
                            )
                            .child(row)
                    } else {
                        row
                    }
                }
            }
        };

        if rows.len() <= 6 {
            let content = rows.iter().fold(ui_col(0.0).w_full(), |col, it| {
                let k = match it {
                    ForwardTargetRow::SectionHeader { id, .. } => format!("hdr:{id}"),
                    ForwardTargetRow::Target { ch, .. } => format!("ch:{}", ch.id),
                };
                col.child(render_row(it).key(k))
            });
            let mut sc = scroll()
                .key("forward-targets-scroll")
                .w_full()
                .max_h(px(list_h))
                .bounces(false)
                .oarchat_vertical_scroll(false);
            if touch {
                sc = sc.keyboard_dismiss_mode(KeyboardDismissMode::OnDrag);
            }
            return view()
                .key("forward-targets-scroll-wrap")
                .w_full()
                .child(sc.child(content));
        }
        let arc = Arc::new(rows);
        let (cnt, k_it, r_it) = (arc.len(), arc.clone(), arc);
        let mut lst = list(cnt, move |pos: Position| {
            let (items, rf) = (r_it.clone(), render_row);
            dynamic(move || items.get(pos.index()).map_or_else(view, rf))
        })
        .estimated_item_size(px(est_h))
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .fading_edge_length(move || vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
        .key_at(move |i: usize| match k_it.get(i) {
            Some(ForwardTargetRow::SectionHeader { id, .. }) => format!("hdr:{id}"),
            Some(ForwardTargetRow::Target { ch, .. }) => format!("ch:{}", ch.id),
            None => i.to_string(),
        });
        if touch {
            lst = lst.keyboard_dismiss_mode(KeyboardDismissMode::OnDrag);
        }
        view()
            .key("forward-targets-virt-wrap")
            .w_full()
            .child(lst.w_full().h(px(list_h)))
    });

    let targets_box = view()
        .w_full()
        .max_h(px(list_h))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(targets_list);

    let note_ref = element_ref();
    let note_input = oarchat_input(
        "forward-attachment-note",
        note,
        &s.tr("mediaForwardNotePlaceholder"),
        p,
        false,
    )
    .element_ref(&note_ref);

    let body = ui_col(10.0)
        .w_full()
        .child(preview_pill)
        .child(search_input)
        .child(targets_box)
        .child(note_input);

    let (nm_s, mm_s, th_s) = (name, mime, thumbhash);
    let submit_cb = move || {
        note_ref.commit_composition();
        let targets = selected_ids.get_untracked();
        if targets.is_empty() {
            return;
        }
        let msg_note = note.get_untracked();
        s.overlay.set(None);
        ext::forward_attachment_to_channels(
            s,
            file_id,
            nm_s.clone(),
            mm_s.clone(),
            size_bytes,
            width,
            height,
            th_s.clone(),
            targets,
            msg_note,
        );
    };
    let cancel_btn = oarchat_button(
        "forward-attachment-cancel",
        s.tr("cancel"),
        V::Secondary,
        p,
        close_cb,
    );
    let submit_cb = std::rc::Rc::new(submit_cb);
    let send_btn = dynamic(move || {
        let n = selected_ids.with(Vec::len);
        let label = if n > 1 {
            SS::from(format!("{} ({n})", s.tr("mediaForwardSendAction")))
        } else {
            SS::from(s.tr("mediaForwardSendAction"))
        };
        let cb = std::rc::Rc::clone(&submit_cb);
        oarchat_ui::oarchat_action_button(
            "forward-attachment-submit",
            None,
            label,
            V::Primary,
            p,
            n > 0,
            touch,
            false,
            move || cb(),
        )
    });

    let footer = if touch {
        ui_row(8.0)
            .w_full()
            .child(view().flex_1().child(cancel_btn))
            .child(view().flex_1().child(send_btn))
    } else {
        ui_row(8.0).child(cancel_btn).child(send_btn)
    };

    oarchat_ui::oarchat_rich_dialog_reactive(
        "dialog-forward-attachment",
        Some((Ic::ArrowUpRight, oarchat_ui::OarChatDialogIconTone::Accent)),
        move || SS::from(s.tr("mediaForwardDialogTitle")),
        None,
        440.0,
        p,
        || true,
        close_cb,
        body,
        None,
        footer,
    )
}
fn overlay_start_dm(cx: Cx) -> View {
    let (q5, s) = ("dialog-start-dm", cx.s);
    let lst = dynamic(move || {
        let me = s.current_user_id.get();
        let cands = Arc::new(s.members.with(|ms| {
            ms.iter()
                .filter(|m| Some(m.id) != me)
                .cloned()
                .collect::<Vec<_>>()
        }));
        let q3 = (10, 60.0, 360.0, 6.0);
        let q2 = |m: &MemberItem| m.id.to_string();
        let q1 = move |m: &MemberItem| {
            let (uid, nm, ncb) = (m.id, m.display_name.clone(), m.display_name.clone());
            let av = reactive_user_avatar(
                s,
                Some(uid),
                &nm,
                m.avatar_url.as_deref(),
                32.0,
                false,
                Some(uid),
            );
            let q6 = move || s.t(["offline", "online"][s.watch_user_online(uid) as usize]);
            let st = txt(q6, T::MICRO, P::ink3());
            let z1 = ui_txt(nm, T::SUBHEAD, SB, P::ink());
            let z0 = view().flex_col().c2(z1, st);
            let l = ui_row(10.0).c2(av, z0);
            let z3 = ico(Ic::ArrowRight, 15.0, P::ink3());
            let u0 = ui_card(10.0, R::MD).role(BTN).cursor_pointer().transition();
            let u0 = u0.w_full().active(|st| st.opacity(0.86)).row_btw();
            let u0 = u0.hover(|st| st.bg(P::subtle()).border_color(P::line_strong()));
            let u0 = u0.on_press(move |_: &()| ext::start_direct_message(s, uid, ncb.clone()));
            u0.c2(l, z3)
        };
        adaptive_list_or_col(cands, q3, q2, q1)
    });
    let close = cx.btn("dm-close", "close", V::Secondary, move || s.close_overlay());
    let q4 = view().w_full().child(lst);
    cx.dlg(q5, "nshStartDmTitle", "nshStartDmSub", q4, close)
}
fn overlay_channel_directory(cx: Cx) -> View {
    let (q4, s) = ("dialog-channel-directory", cx.s);
    let body = view().w_full().child(dynamic(move || {
        let dir = Arc::new(s.channel_directory.with(|d| d.clone()));
        if dir.is_empty() {
            let z0 = txt(s.t("nshDirAllJoined"), T::SUBHEAD, P::ink3());
            view().py(px(16.0)).child(z0)
        } else {
            let q2 = (10, 64.0, 360.0, 8.0);
            let q1 = |c: &ChannelItem| c.id.to_string();
            let q0 = move |ch: &ChannelItem| {
                let cid = ch.id;
                let z1 = ui_txt(format!("# {}", ch.name), T::SUBHEAD, SB, P::ink()).truncate();
                let z2 = txt(ch.topic.clone(), T::MICRO, P::ink3()).truncate();
                let info = grow_col(2.0).overflow_hidden().c2(z1, z2);
                let q6 = format!("join-ch-{cid}");
                let q5 = move || ext::join_live_channel(s, cid);
                let btn = cx.btn(&q6, "joinChannel", V::Secondary, q5);
                let z4 = s0(btn);
                let u0 = subtle_box(10.0, R::MD).w_full().row_btw().gap(px(10.0));
                u0.overflow_hidden().c2(info, z4)
            };
            adaptive_list_or_col(dir, q2, q1, q0)
        }
    }));
    let q3 = cx.btn("dir-close", "close", V::Primary, move || s.close_overlay());
    cx.dlg(q4, "nshDirTitle", "nshDirSub", body, q3)
}
fn invite_qr_svg_view(s: S, url: String, sz: f32, pad: f32, rad: f32, rm: bool) -> View {
    let qr_st: Signal<Option<Option<SharedString>>> =
        signal(s.qr_svg_cache.with(|c| c.get(&url).cloned()).map(Some));
    if qr_st.get_untracked().is_none() {
        let u_enc = url.clone();
        let finish = move |k: String, enc: Option<SharedString>| {
            if let Some(ref sv) = enc {
                s.qr_svg_cache.with(|c| {
                    c.insert(k.clone(), sv.clone(), k.len() + sv.len());
                });
            }
            qr_st.try_set(Some(enc));
        };
        #[cfg(not(target_arch = "wasm32"))]
        drop(nsh_core::prelude::spawn(async move {
            let k = u_enc.clone();
            let enc = blocking(move || media::try_encode_qr_svg(&u_enc))
                .await
                .ok()
                .flatten()
                .map(SharedString::from);
            finish(k, enc);
        }));
        #[cfg(target_arch = "wasm32")]
        {
            let enc = media::try_encode_qr_svg(&u_enc).map(SharedString::from);
            finish(u_enc, enc);
        }
    }
    let box_sz = sz + pad * 2.0;
    let finder_sz = (sz * 0.24).clamp(18.0, 42.0);
    let inner_sz = (finder_sz * 0.44).clamp(8.0, 18.0);
    view().child(dynamic(move || match qr_st.get() {
        Some(Some(m)) => enter_surface_fade(
            boxed(rad, P::surface(), P::line())
                .key("qr-svg")
                .p(px(pad))
                .child(svg(ImageSrc::svg_markup(m.as_ref())).w(px(sz)).h(px(sz))),
            rm,
        ),
        Some(None) => subtle_box(12.0, R::MD).key("qr-err").w_full().child(txt(
            s.t("errQrPayloadTooLong"),
            T::CAPTION,
            P::ink2(),
        )),
        None => {
            let finder = || {
                view()
                    .wh(finder_sz, finder_sz)
                    .rounded(px((finder_sz * 0.18).max(4.0)))
                    .border_2()
                    .border_color(P::line_strong())
                    .center()
                    .child(view().wh(inner_sz, inner_sz).rounded(px(3.0)).bg(P::well()))
            };
            let sk = boxed(rad, P::subtle(), P::line())
                .key("qr-loading")
                .test_id("qr-loading-skeleton")
                .w(px(box_sz))
                .h(px(box_sz))
                .p(px((pad + 4.0).min(18.0)))
                .flex_col()
                .justify_between()
                .child(
                    ui_row(0.0)
                        .w_full()
                        .justify_between()
                        .child(finder())
                        .child(finder()),
                )
                .child(
                    ui_row(6.0)
                        .w_full()
                        .justify_between()
                        .items_end()
                        .child(finder())
                        .child(
                            ui_col(5.0)
                                .items_end()
                                .child(view().wh(finder_sz, 8.0).rounded(px(3.0)).bg(P::well()))
                                .child(
                                    view()
                                        .wh(finder_sz * 0.65, 8.0)
                                        .rounded(px(3.0))
                                        .bg(P::well()),
                                ),
                        ),
                );
            skeleton_pulse(sk, rm)
        }
    }))
}
fn overlay_invite_qr(cx: Cx, code: String, url: String) -> View {
    let (s, u_cp) = (cx.s, url.clone());
    let qbox = invite_qr_svg_view(s, url.clone(), 176.0, 14.0, R::LG, cx.p.reduce_motion);
    let z0 = ui_txt(format_invite_code_display(&code), 18.0, BLD, P::ink())
        .font_family(F::MONO)
        .tabular_nums();
    let z1 = txt(display_short_invite_url(&url), T::MICRO, P::ink3())
        .font_family(F::MONO)
        .truncate();
    let body = ui_col(12.0).items_center().c3(qbox, z0, z1);
    let q2 = ("qr-copy-link", "nshCopyInviteLink", V::Secondary);
    let q1 = move || copy_toast(s, u_cp.clone(), s.tr("nshToastCopiedInvite"));
    let q3 = ("qr-close", "close", V::Primary);
    let ft = cx.pair_cb(q2, q1, q3, move || s.overlay.set(None));
    cx.dlg("dialog-invite-qr", "nshQrTitle", "nshQrSub", body, ft)
}
fn overlay_channel_webhooks(cx: Cx) -> View {
    let (q9, s, p) = ("dialog-channel-webhooks", cx.s, cx.p);
    let touch = p.is_touch;
    let init_cid = s.active_channel_id.get_untracked();
    if !init_cid.is_nil() {
        crate::integrations_api::load_channel_email_inbox(s, init_cid);
    }

    let tab_btn = move |idx: u8, id: &'static str, key: &'static str| {
        ui_pressable(id, move || {
            s.channel_integrations_tab.set(idx);
            if idx == 1 {
                let cid = s.active_channel_id.get_untracked();
                crate::integrations_api::load_channel_email_inbox(s, cid);
            }
        })
        .min_h(px([32.0, 44.0][touch as usize]))
        .px(px(12.0))
        .rounded(px(R::MD))
        .bg(move || {
            if s.channel_integrations_tab.get() == idx {
                P::surface()
            } else {
                P::transparent()
            }
        })
        .border(px(1.5))
        .border_color(move || {
            if s.channel_integrations_tab.get() == idx {
                P::selection_border()
            } else {
                P::transparent()
            }
        })
        .items_center()
        .justify_center()
        .child(
            text(s.t(key))
                .text_size(px(12.0))
                .font_weight(SB)
                .text_color(move || {
                    if s.channel_integrations_tab.get() == idx {
                        P::ink()
                    } else {
                        P::ink3()
                    }
                }),
        )
    };

    let tab_bar = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .p(px(4.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tab_btn(
            0,
            "channel-integrations-tab-webhooks",
            "channelIntegrationsTabWebhooks",
        ))
        .child(tab_btn(
            1,
            "channel-integrations-tab-email",
            "channelIntegrationsTabEmail",
        ));

    // Tab 0: Slack-compatible Incoming Webhooks
    let z0 = dynamic(move || {
        let cid = s.active_channel_id.get();
        let hooks = Arc::new(s.channel_webhooks.with(|ws| {
            ws.iter()
                .filter(|h| h.channel_id == cid)
                .cloned()
                .collect::<Vec<_>>()
        }));
        let q4 = (8, 76.0, 300.0, 8.0);
        let q3 = |h: &WebhookItem| h.id.to_string();
        let q2 = move |h: &WebhookItem| {
            let (hid, ucp, ucurl, nm) = (h.id, h.url.clone(), h.url.clone(), h.name.clone());
            let red = h.url.starts_with("hooks/");
            let z1 = ui_txt(h.name.clone(), T::SUBHEAD, SB, P::ink()).truncate();
            let z2 = txt(h.url.clone(), T::MICRO, P::ink3())
                .font_family(F::MONO)
                .truncate();
            let info = grow_col(2.0).overflow_hidden().c2(z1, z2);
            let test_btn = cx.btn(
                &format!("test-hook-{hid}"),
                "webhookTestSend",
                V::Secondary,
                move || crate::integrations_api::test_channel_webhook(s, hid),
            );
            let curl_btn = if red {
                view()
            } else {
                let curl_cmd = format!(
                    "curl -X POST {ucurl} -H \"Content-Type: application/json\" -d '{{\"username\":\"CI\",\"icon_emoji\":\":rocket:\",\"text\":\"Deploy succeeded\"}}'"
                );
                cx.btn(
                    &format!("curl-hook-{hid}"),
                    "webhookCopyCurl",
                    V::Ghost,
                    move || copy_toast(s, curl_cmd.clone(), s.tr("webhookCopiedCurlToast")),
                )
            };
            let cp = if red {
                view()
            } else {
                let qa = format!("copy-hook-{hid}");
                let q6 = move || copy_toast(s, ucp.clone(), s.tr("nshToastCopiedWebhook"));
                cx.btn(&qa, "nshCodeCopy", V::Secondary, q6)
            };
            let qc = format!("del-hook-{hid}");
            let qb = move || {
                s.overlay.set(Some(AO::ConfirmRevokeWebhook {
                    webhook_id: hid,
                    name: nm.clone(),
                }))
            };
            let del = cx.btn(&qc, "settingsInvitesRevoke", V::Ghost, qb);
            let acts = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .justify_end()
                .child(test_btn)
                .child(curl_btn)
                .child(cp)
                .child(del);
            subtle_box(10.0, R::MD)
                .w_full()
                .flex_col()
                .gap(px(8.0))
                .child(info)
                .child(acts)
        };
        adaptive_list_or_col(hooks, q4, q3, q2)
    });
    let (hlist, q5) = (view().w_full().child(z0), s.new_webhook_name_input);
    let z6 = cx.inp("new-webhook-name", q5, "nshWebhookNameHint");
    let z5 = flex1().child(z6);
    let z8 = cx.btn("create-webhook-btn", "create", V::Primary, move || {
        ext::create_channel_webhook(s, s.active_channel_id.get(), s.new_webhook_name_input.get())
    });
    let z7 = s0(z8);
    let crow = ui_row(8.0).w_full().c2(z5, z7);
    let slack_hint = view()
        .w_full()
        .p(px(10.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            text(s.t("webhookSlackCompatHint"))
                .text_size(px(12.0))
                .line_height(px(17.0))
                .text_color(P::ink2()),
        );
    let webhooks_panel = when(
        move || s.channel_integrations_tab.get() == 0,
        move || {
            ui_col(12.0)
                .w_full()
                .child(slack_hint.clone())
                .child(crow.clone())
                .child(hlist.clone())
        },
    );

    // Tab 1: Email-to-Channel (input statically mounted inside `when` so CJK IME never resets!)
    let domains_inp = cx.inp(
        "email-inbox-domains-input",
        s.email_inbox_domains_draft,
        "emailInboxDomainsHint",
    );
    let email_panel = when(
        move || s.channel_integrations_tab.get() == 1,
        move || {
            let last_seeded_cid = std::rc::Rc::new(std::cell::Cell::new(Uuid::nil()));
            let info_card = dynamic(move || {
                let cid = s.active_channel_id.get();
                let live = s.is_live_connected();
                let inbox = s.channel_email_inboxes.with(|m| m.get(&cid).cloned());
                if last_seeded_cid.get() != cid {
                    last_seeded_cid.set(cid);
                    crate::integrations_api::sync_email_inbox_busy_for_active(s);
                    if !cid.is_nil() {
                        let cached_domains = inbox
                            .as_ref()
                            .map(|i| i.allowed_sender_domains.join(", "))
                            .unwrap_or_default();
                        s.email_inbox_domains_draft.set(cached_domains);
                        if live && inbox.is_none() {
                            crate::integrations_api::load_channel_email_inbox(s, cid);
                        }
                    }
                }
                let loaded = inbox.is_some() || !live;
                let busy = s.email_inbox_busy.get();
                let can_mutate = loaded && !busy;
                let enabled = inbox.as_ref().is_some_and(|i| i.enabled);
                let allow_reply = inbox.as_ref().is_none_or(|i| i.allow_outbound_reply);
                let addr_opt = inbox.as_ref().map(|i| i.address.clone()).or_else(|| {
                    (!live)
                        .then(|| format!("ch-{}@in.oarchat.mail", &cid.simple().to_string()[..12]))
                });
                let addr_display = addr_opt.clone().unwrap_or_else(|| s.tr("nshLoading"));
                let addr_cp = addr_opt.clone();

                let enable_sig = signal(enabled);
                let enable_switch =
                    oarchat_switch("email-inbox-enable-switch", enable_sig, move |next| {
                        let cur_loaded = !s.is_live_connected()
                            || s.channel_email_inboxes
                                .with_untracked(|m| m.contains_key(&cid));
                        if !cur_loaded || s.email_inbox_busy.get_untracked() {
                            enable_sig.set(enabled);
                            return;
                        }
                        crate::integrations_api::save_channel_email_inbox(
                            s,
                            cid,
                            Some(next),
                            None,
                            None,
                        );
                    })
                    .opacity(if can_mutate { 1.0 } else { 0.45 });
                let enable_row = ui_row(10.0)
                    .w_full()
                    .min_h(px([40.0, 44.0][touch as usize]))
                    .justify_between()
                    .items_center()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(s.t("emailInboxEnableLabel"), 13.0, SB, P::ink()))
                            .child(
                                text(s.t("emailInboxEnableHint"))
                                    .text_size(px(11.0))
                                    .line_height(px(16.0))
                                    .text_color(P::ink3()),
                            ),
                    )
                    .child(enable_switch);

                let copy_btn = cx
                    .btn(
                        "email-inbox-copy-btn",
                        "emailInboxCopyAddress",
                        V::Secondary,
                        move || {
                            if let Some(ref addr) = addr_cp {
                                copy_toast(s, addr.clone(), s.tr("emailInboxCopiedToast"));
                            }
                        },
                    )
                    .opacity(if loaded { 1.0 } else { 0.45 });
                let rotate_btn = cx
                    .btn(
                        "email-inbox-rotate-btn",
                        "emailInboxRotateAddress",
                        V::Ghost,
                        move || {
                            let cur_loaded = !s.is_live_connected()
                                || s.channel_email_inboxes
                                    .with_untracked(|m| m.contains_key(&cid));
                            if cur_loaded && !s.email_inbox_busy.get_untracked() {
                                s.overlay
                                    .set(Some(AO::ConfirmRotateEmailInbox { channel_id: cid }));
                            }
                        },
                    )
                    .opacity(if can_mutate { 1.0 } else { 0.45 });

                let addr_box = ui_col(6.0)
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(ui_txt(s.t("emailInboxAddressLabel"), 11.0, SB, P::ink3()))
                    .child(
                        text(addr_display)
                            .test_id("channel-email-inbox-address")
                            .font_family(F::MONO)
                            .text_size(px(12.0))
                            .line_height(px(18.0))
                            .text_color(if loaded { P::ink() } else { P::ink3() })
                            .selectable(loaded),
                    )
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .flex_wrap()
                            .child(copy_btn)
                            .child(rotate_btn),
                    );

                let reply_sig = signal(allow_reply);
                let reply_switch =
                    oarchat_switch("email-inbox-reply-switch", reply_sig, move |next| {
                        let cur_loaded = !s.is_live_connected()
                            || s.channel_email_inboxes
                                .with_untracked(|m| m.contains_key(&cid));
                        if !cur_loaded || s.email_inbox_busy.get_untracked() {
                            reply_sig.set(allow_reply);
                            return;
                        }
                        crate::integrations_api::save_channel_email_inbox(
                            s,
                            cid,
                            None,
                            Some(next),
                            None,
                        );
                    })
                    .opacity(if can_mutate { 1.0 } else { 0.45 });
                let reply_row = ui_row(10.0)
                    .w_full()
                    .min_h(px([40.0, 44.0][touch as usize]))
                    .justify_between()
                    .items_center()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(s.t("emailInboxAllowReplyLabel"), 13.0, SB, P::ink()))
                            .child(
                                text(s.t("emailInboxAllowReplyHint"))
                                    .text_size(px(11.0))
                                    .line_height(px(16.0))
                                    .text_color(P::ink3()),
                            ),
                    )
                    .child(reply_switch);

                ui_col(12.0)
                    .w_full()
                    .child(enable_row)
                    .child(addr_box)
                    .child(reply_row)
            });

            let save_btn = dynamic(move || {
                let cid = s.active_channel_id.get();
                let live = s.is_live_connected();
                let loaded = !live || s.channel_email_inboxes.with(|m| m.contains_key(&cid));
                let busy = s.email_inbox_busy.get();
                let can_save = loaded && !busy;
                cx.btn(
                    "email-inbox-save-btn",
                    "emailInboxSave",
                    V::Primary,
                    move || {
                        let cur_cid = s.active_channel_id.get_untracked();
                        let cur_loaded = !s.is_live_connected()
                            || s.channel_email_inboxes
                                .with_untracked(|m| m.contains_key(&cur_cid));
                        if !cur_loaded || s.email_inbox_busy.get_untracked() {
                            return;
                        }
                        let domains = s.email_inbox_domains_draft.get_untracked();
                        crate::integrations_api::save_channel_email_inbox(
                            s,
                            cur_cid,
                            None,
                            None,
                            Some(domains),
                        );
                    },
                )
                .opacity(if can_save { 1.0 } else { 0.45 })
            });
            ui_col(12.0)
                .test_id("channel-email-inbox-panel")
                .w_full()
                .child(info_card)
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(s.t("emailInboxDomainsLabel"), 12.0, SB, P::ink2()))
                        .child(domains_inp.clone()),
                )
                .child(ui_row(8.0).w_full().justify_end().child(save_btn))
        },
    );

    let q8 = ui_col(12.0)
        .w_full()
        .child(tab_bar)
        .child(webhooks_panel)
        .child(email_panel);
    let q7 = cx.cbtn("webhooks-close", "done", V::Secondary);
    cx.dlg(q9, "nshWebhooksTitle", "nshWebhooksSub", q8, q7)
}
fn submit_insert_link(s: S) {
    let lbl = s.insert_link_text.get().trim().to_string();
    let raw_url = s.insert_link_url.get().trim().to_string();
    if !raw_url.is_empty() {
        let Some(url) = lp::normalize_user_link_input(&raw_url) else {
            s.show_toast(s.tr("errLinkUnsupportedScheme"), Ot::Warning);
            return;
        };
        if !s.dispatch_composer_editor_action(ComposerEditorAction::InsertLink {
            label: lbl.clone(),
            url: url.clone(),
        }) {
            let md = if lbl.is_empty() {
                url
            } else {
                format!("[{lbl}]({url})")
            };
            let (cur, sel) = (s.composer_draft.get(), s.composer_selection.get());
            let (sr, er) = if sel.0 <= sel.1 { sel } else { (sel.1, sel.0) };
            let st = cmp_mod::utf16_to_byte_offset(&cur, sr);
            let en = cmp_mod::utf16_to_byte_offset(&cur, er);
            let (nx, caret_u16) = if st < en && en <= cur.len() {
                let c = cur[..st].encode_utf16().count() + md.encode_utf16().count();
                (format!("{}{md}{}", &cur[..st], &cur[en..]), c)
            } else {
                let at = if sr == 0 && er == 0 && !cur.is_empty() {
                    cur.len()
                } else {
                    st.min(cur.len())
                };
                let c = cur[..at].encode_utf16().count() + md.encode_utf16().count();
                (format!("{}{md}{}", &cur[..at], &cur[at..]), c)
            };
            cmp_mod::apply_source_draft_update(s, nx, Some((caret_u16, caret_u16)));
        }
    }
    s.overlay.set(None);
}
fn overlay_insert_link(cx: Cx) -> View {
    let (q2, q3, s) = ("nshInsertLinkSubmit", "dialog-insert-link", cx.s);
    let q1 = "insert-link-confirm";
    let body = ui_col(10.0)
        .child(cx.inp(
            "insert-link-text",
            s.insert_link_text,
            "nshInsertLinkTextHint",
        ))
        .child(
            oarchat_input(
                "insert-link-url",
                s.insert_link_url,
                "https://oarchat.com/docs",
                cx.p,
                false,
            )
            .on_submit(move |_: &str| submit_insert_link(s)),
        );
    let q0 = move || submit_insert_link(s);
    let ft = cx.pair("insert-link-cancel", "cancel", q1, q2, q0);
    cx.dlg(q3, "nshInsertLinkTitle", "nshInsertLinkSub", body, ft)
}
fn overlay_link_action_sheet(
    cx: Cx,
    url: String,
    collapse_key: Option<String>,
    collapsed: bool,
) -> View {
    let s = cx.s;
    let header_title = lp::format_compact_url_display(&url, 42);
    let (u_op, u_cp) = (url.clone(), url);

    let mut spec = BottomSheetSpec::new("link-action-sheet")
        .header(SheetHeader::with_icon(
            Ic::ExternalLink,
            SheetBadgeTone::Accent,
            header_title,
            None,
            Some("link-action-sheet-cancel".to_string()),
            s.tr("cancel"),
        ))
        .group(vec![
            SheetRow::action(
                "link-action-sheet-action-open",
                Ic::ExternalLink,
                s.tr("linkOpenAction"),
                move || {
                    s.overlay.set(None);
                    lp::open_link_url(s, u_op.clone());
                },
            )
            .with_badge_tone(SheetBadgeTone::Accent),
            SheetRow::action(
                "link-action-sheet-action-copy",
                Ic::Copy,
                s.tr("linkCopyTooltip"),
                move || {
                    s.overlay.set(None);
                    lp::copy_link_url(s, u_cp.clone());
                },
            ),
        ]);

    if let Some(ck) = collapse_key {
        spec = spec.group(vec![SheetRow::action(
            "link-action-sheet-action-toggle_collapse",
            if collapsed { Ic::Eye } else { Ic::EyeOff },
            s.tr(if collapsed {
                "linkExpandPreview"
            } else {
                "linkDismissPreview"
            }),
            move || {
                s.overlay.set(None);
                s.toggle_link_preview_collapsed(ck.clone());
            },
        )]);
    }

    oarchat_bottom_sheet_overlay(
        None,
        Some("link-action-sheet-scrim"),
        spec,
        cx.p,
        move || {
            let c = s.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        move || s.overlay.set(None),
    )
}
fn overlay_channel_context_menu(cx: Cx, cid: Uuid) -> View {
    let (menu_id, s, p) = ("dialog-channel-context", cx.s, cx.p);
    let ch = s
        .channels
        .with_untracked(|cs| cs.iter().find(|c| c.id == cid).cloned());
    let is_dm = ch.as_ref().is_some_and(|c| c.kind == "dm");
    let is_group_dm = ch.as_ref().is_some_and(ChannelItem::is_group_direct);
    let cnm = ch
        .as_ref()
        .map_or_else(|| s.tr("auditCategoryChannels"), |c| c.name.clone());
    let is_def = ch.as_ref().is_some_and(|c| c.is_default);
    let (secs, (_, dms), cur_cat) = untracked(|| {
        (
            s.resolved_regular_channel_sections(),
            s.resolved_dm_section(),
            s.channel_category_id_for(cid),
        )
    });
    let sbnd = |xs: &[ChannelItem]| {
        xs.iter()
            .position(|c| c.id == cid)
            .map(|i| (i > 0, i + 1 < xs.len()))
    };
    let (up, dn) = if is_dm {
        sbnd(&dms).unwrap_or((false, false))
    } else {
        secs.iter()
            .find_map(|(_, xs)| sbnd(xs))
            .unwrap_or((false, false))
    };

    let settings_lbl = if is_group_dm {
        "groupDmSettingsTitle"
    } else if is_dm {
        "dmDetailsTitle"
    } else {
        "channelSettingsMenu"
    };
    let export_lbl = if is_dm {
        "dmExportMenu"
    } else {
        "exportChannelMenu"
    };
    let hdr_icon = if is_dm { Ic::Chat } else { Ic::Hash };
    let ttl = format!("{} {cnm}", ["#", "@"][is_dm as usize]);

    if s.viewport_flags_memo.get_untracked().is_touch_or_compact {
        let ex_nm = cnm.clone();
        let quick_tiles = vec![
            SheetQuickTile::new(
                "ch-ctx-mark-read",
                Ic::Check,
                s.tr("sheetQuickMarkRead"),
                true,
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    ext::mark_channel_read_live(s, cid);
                    s.overlay.set(None);
                },
            ),
            SheetQuickTile::new(
                "ch-ctx-notify",
                Ic::Bell,
                s.tr("sheetQuickNotify"),
                false,
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.select_channel(cid);
                    if s.viewport_flags_memo.get_untracked().is_compact_shell {
                        s.mobile_chat_open.set(true);
                    }
                    s.overlay.set(None);
                    s.channel_notify_menu_open.set(true);
                },
            ),
            SheetQuickTile::new(
                "ch-ctx-settings",
                Ic::Settings,
                s.tr("sheetQuickSettings"),
                false,
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.select_channel(cid);
                    s.open_channel_settings(cid);
                },
            ),
            SheetQuickTile::new(
                "ch-ctx-export",
                Ic::Share,
                s.tr("sheetQuickExport"),
                false,
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.overlay.set(Some(AO::ExportChannel {
                        channel_id: cid,
                        name: ex_nm.clone(),
                    }));
                },
            ),
        ];

        let mut spec = BottomSheetSpec::new(menu_id)
            .header(SheetHeader::with_icon(
                hdr_icon,
                SheetBadgeTone::Accent,
                ttl,
                Some(s.tr("nshChCtxSub")),
                Some("ch-ctx-close".to_string()),
                s.tr("close"),
            ))
            .quick_tiles(quick_tiles);

        let mut order_rows = Vec::new();
        if up {
            order_rows.push(SheetRow::action(
                "ch-ctx-move-up",
                Ic::ChevronUp,
                s.tr("moveUpLabel"),
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    ext::step_channel_in_category(s, cid, true);
                    s.overlay.set(None);
                },
            ));
        }
        if dn {
            order_rows.push(SheetRow::action(
                "ch-ctx-move-down",
                Ic::ChevronDown,
                s.tr("moveDownLabel"),
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    ext::step_channel_in_category(s, cid, false);
                    s.overlay.set(None);
                },
            ));
        }
        if !order_rows.is_empty() {
            spec = spec.group(order_rows);
        }

        if !is_dm {
            let mut cat_rows = Vec::with_capacity(secs.len() + 1);
            for (cat, _) in secs {
                let (cat_id, cur) = (cat.id, cur_cat == Some(cat.id));
                let lbl = s.tr_args("nshChCtxMoveCat", &[("name", &cat.display_name(s))]);
                cat_rows.push(
                    SheetRow::action(format!("ch-ctx-cat-{cat_id}"), Ic::Folder, lbl, move || {
                        s.trigger_haptic(nsh_core::Haptic::Selection);
                        if !cur {
                            ext::assign_channel_to_category(s, cat_id, cid);
                        }
                        s.overlay.set(None);
                    })
                    .with_selected(cur),
                );
            }
            cat_rows.push(SheetRow::action(
                "ch-ctx-new-cat",
                Ic::Plus,
                s.tr("nshChCtxNewCat"),
                move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.new_category_name_input.set(String::new());
                    s.overlay.set(Some(AO::CreateCategory));
                },
            ));
            spec = spec.group(cat_rows);

            if !is_def {
                let nm = cnm.clone();
                spec = spec.group(vec![SheetRow::danger(
                    "ch-ctx-leave",
                    Ic::LogOut,
                    s.tr("leaveChannel"),
                    move || {
                        s.overlay.set(Some(AO::ConfirmLeaveChannel {
                            channel_id: cid,
                            name: nm.clone(),
                        }));
                    },
                )]);
            }
        } else {
            spec = spec.group(vec![SheetRow::action(
                "ch-ctx-hide-dm",
                Ic::EyeOff,
                s.tr("dmCtxHide"),
                move || {
                    s.overlay.set(None);
                    ext::hide_direct_channel_live(s, cid);
                },
            )]);
            let nm_clr = cnm.clone();
            let mut danger_rows = vec![SheetRow::danger(
                "ch-ctx-clear-dm",
                Ic::Trash,
                s.tr("dmClearHistoryTitle"),
                move || {
                    s.overlay.set(Some(AO::ConfirmClearDmHistory {
                        channel_id: cid,
                        name: nm_clr.clone(),
                    }));
                },
            )];
            if is_group_dm {
                let nm_lv = cnm;
                danger_rows.push(SheetRow::danger(
                    "ch-ctx-leave-group-dm",
                    Ic::LogOut,
                    s.tr("dmLeaveGroupTitle"),
                    move || {
                        s.overlay.set(Some(AO::ConfirmLeaveGroupDm {
                            channel_id: cid,
                            name: nm_lv.clone(),
                        }));
                    },
                ));
            }
            spec = spec.group(danger_rows);
        }

        return oarchat_bottom_sheet_overlay(
            None,
            Some("channel-ctx-sheet-scrim"),
            spec,
            p,
            move || {
                let c = s.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            },
            move || s.overlay.set(None),
        );
    }

    let ex_nm = cnm.clone();
    let mut primary_rows = vec![
        ContextMenuRow::action(
            "ch-ctx-mark-read",
            Ic::Check,
            s.tr("nshChCtxMarkRead"),
            move || {
                ext::mark_channel_read_live(s, cid);
                s.overlay.set(None);
            },
        )
        .with_shortcut("\u{21E7}\u{238B}"),
        ContextMenuRow::action(
            "ch-ctx-notify",
            Ic::Bell,
            s.tr("nshChCtxNotify"),
            move || {
                s.select_channel(cid);
                s.overlay.set(None);
                s.channel_notify_menu_open.set(true);
            },
        ),
        ContextMenuRow::action(
            "ch-ctx-settings",
            Ic::Settings,
            s.tr(settings_lbl),
            move || {
                s.select_channel(cid);
                s.open_channel_settings(cid);
            },
        ),
        ContextMenuRow::action("ch-ctx-export", Ic::Share, s.tr(export_lbl), move || {
            s.overlay.set(Some(AO::ExportChannel {
                channel_id: cid,
                name: ex_nm.clone(),
            }));
        }),
    ];
    if up {
        primary_rows.push(ContextMenuRow::action(
            "ch-ctx-move-up",
            Ic::ChevronUp,
            s.tr("moveUpLabel"),
            move || {
                ext::step_channel_in_category(s, cid, true);
                s.overlay.set(None);
            },
        ));
    }
    if dn {
        primary_rows.push(ContextMenuRow::action(
            "ch-ctx-move-down",
            Ic::ChevronDown,
            s.tr("moveDownLabel"),
            move || {
                ext::step_channel_in_category(s, cid, false);
                s.overlay.set(None);
            },
        ));
    }

    let mut menu_spec = ContextMenuSpec::new(menu_id, 258.0)
        .header(ContextMenuHeader {
            thumb: None,
            icon: Some((hdr_icon, SheetBadgeTone::Accent)),
            title: ttl,
            subtitle: Some(s.tr("nshChCtxSub")),
        })
        .group(ContextMenuGroup::unnamed(primary_rows));

    if !is_dm {
        let mut cat_rows = Vec::with_capacity(secs.len() + 1);
        for (cat, _) in secs {
            let (cat_id, cur) = (cat.id, cur_cat == Some(cat.id));
            let lbl = s.tr_args("nshChCtxMoveCat", &[("name", &cat.display_name(s))]);
            cat_rows.push(
                ContextMenuRow::action(
                    format!("ch-ctx-cat-{cat_id}"),
                    Ic::Folder,
                    lbl,
                    move || {
                        if !cur {
                            ext::assign_channel_to_category(s, cat_id, cid);
                        }
                        s.overlay.set(None);
                    },
                )
                .with_selected(cur),
            );
        }
        cat_rows.push(ContextMenuRow::action(
            "ch-ctx-new-cat",
            Ic::Plus,
            s.tr("nshChCtxNewCat"),
            move || {
                s.new_category_name_input.set(String::new());
                s.overlay.set(Some(AO::CreateCategory));
            },
        ));
        menu_spec = menu_spec.group(ContextMenuGroup::titled(
            s.tr("channelMenuCategoriesHeading"),
            cat_rows,
        ));

        if !is_def {
            let nm = cnm;
            menu_spec = menu_spec.group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
                "ch-ctx-leave",
                Ic::LogOut,
                s.tr("leaveChannel"),
                move || {
                    s.overlay.set(Some(AO::ConfirmLeaveChannel {
                        channel_id: cid,
                        name: nm.clone(),
                    }));
                },
            )]));
        }
    } else {
        menu_spec = menu_spec.group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
            "ch-ctx-hide-dm",
            Ic::EyeOff,
            s.tr("dmCtxHide"),
            move || {
                s.overlay.set(None);
                ext::hide_direct_channel_live(s, cid);
            },
        )]));
        let nm_clr = cnm.clone();
        let mut danger_rows = vec![ContextMenuRow::danger(
            "ch-ctx-clear-dm",
            Ic::Trash,
            s.tr("dmClearHistoryTitle"),
            move || {
                s.overlay.set(Some(AO::ConfirmClearDmHistory {
                    channel_id: cid,
                    name: nm_clr.clone(),
                }));
            },
        )];
        if is_group_dm {
            let nm_lv = cnm;
            danger_rows.push(ContextMenuRow::danger(
                "ch-ctx-leave-group-dm",
                Ic::LogOut,
                s.tr("dmLeaveGroupTitle"),
                move || {
                    s.overlay.set(Some(AO::ConfirmLeaveGroupDm {
                        channel_id: cid,
                        name: nm_lv.clone(),
                    }));
                },
            ));
        }
        menu_spec = menu_spec.group(ContextMenuGroup::unnamed(danger_rows));
    }

    let card = oarchat_context_menu_card(menu_spec.bounded_height(), p.reduce_motion, false);
    let left_off = if p.width >= 900.0 {
        264.0_f32.min((p.width - 274.0).max(16.0))
    } else {
        16.0
    };
    let top_off = (p.chrome.titlebar_height.max(p.chrome.safe_top) + 54.0).max(64.0);
    abs0()
        .test_id("ch-ctx-close")
        .bg(P::transparent())
        .on_press(move |_: &()| s.overlay.set(None))
        .child(
            view()
                .absolute()
                .top(px(top_off))
                .bottom(px(16.0))
                .left(px(left_off))
                .flex_col()
                .items_start()
                .child(card),
        )
}
fn details_card(rows: Vec<View>) -> View {
    if rows.is_empty() {
        return view();
    }
    let c = boxed(10.0, P::subtle(), P::line()).w_full();
    let mut c = c.overflow_hidden().flex_col().py(px(4.0)).gap(px(4.0));
    for r in rows {
        c = c.child(r);
    }
    c
}
fn overlay_member_profile(cx: Cx, uid: Uuid) -> View {
    let (q6, s, p) = ("dialog-member-profile", cx.s, cx.p);
    let Some(m) = s
        .member_index_memo
        .with_untracked(|ix| ix.by_id(uid).cloned())
    else {
        s.overlay.set(None);
        return view();
    };
    let (unset, is_self) = (s.tr("settingsAccountTitleUnset"), is_me_member(s, &m));
    let rlbl = role_badge_lbl(s, &m.role);
    let jt =
        (!m.title.trim().is_empty() && m.title.trim() != unset).then(|| m.title.trim().to_string());
    let ast = m.active_status().or_else(|| {
        is_self
            .then(|| s.active_user_status_untracked().map(|(e, t, _)| (e, t)))
            .flatten()
    });
    let on_m = computed(move || s.watch_user_online(uid));
    let (email, lact) = (m.email.trim().to_string(), m.last_active.trim().to_string());
    let z0 = ui_txt(m.display_name.clone(), 17.0, BLD, P::ink());
    let mut nrow = ui_row(6.0).flex_wrap().child(z0);
    if let Some(rl) = rlbl {
        let u1 = boxed(5.0, P::amber_soft(), P::amber_border());
        let u2 = ui_txt(rl, 11.0, SB, P::amber_text());
        let u1 = u1.pad_xy(6.5, 2.0).child(u2);
        nrow = nrow.child(u1);
    }
    if is_self {
        nrow = nrow.child(oarchat_badge(s.t("settingsMembersYou"), false));
    }
    let live_av_ref =
        s.resolve_user_avatar_ref_untracked(Some(uid), &m.display_name, m.avatar_url.as_deref());
    if let Some(fid) = crate::state::parse_avatar_file_id(live_av_ref.as_deref())
        && s.resolved_avatar_urls.get_untracked(&fid).is_none()
    {
        live_api::resolve_avatar_media_url_priority(s, fid, true);
    }
    let dot = view().wh(7.0, 7.0).rounded(px(R::FULL));
    let q0 = m.avatar_url.as_deref();
    let dot = dot.bg(move || [P::ink4(), P::green_dot()][on_m.get() as usize]);
    let ptxt = text(move || s.t(["offline", "online"][on_m.get() as usize]));
    let ptxt = ptxt.text_size(px(12.0)).font_weight(MED);
    let ptxt = ptxt.text_color(move || [P::ink3(), P::green()][on_m.get() as usize]);
    let z1 = reactive_user_avatar(s, Some(uid), &m.display_name, q0, 56.0, false, Some(uid));
    let z3 = ui_row(5.0).c2(dot, ptxt);
    let z2 = grow_col(4.0).c2(nrow, z3);
    let ident = ui_row(14.0).w_full().c2(z1, z2);
    let irow = |ic: Ic, lk: &'static str, val: String| {
        let z7 = ui_txt(val, 13.0, MED, P::ink()).truncate();
        let u3 = ui_row(9.0).w_full().pad_xy(11.0, 8.0);
        let z6 = ui_txt(s.t(lk), 11.0, MED, P::ink3());
        let z5 = grow_col(1.5).c2(z6, z7);
        u3.c2(ico(ic, 14.0, P::ink3()), z5)
    };
    let mut rows = Vec::new();
    if let Some(j) = jt {
        rows.push(irow(Ic::Briefcase, "nshMemberJobTitleLabel", j));
    }
    if let Some((em, tx)) = ast {
        let st = match (em.is_empty(), tx.is_empty()) {
            (false, false) => format!("{em} {tx}"),
            (false, true) => em,
            _ => tx,
        };
        rows.push(irow(Ic::Sparkles, "nshMemberStatusLabel", st));
    }
    if !email.is_empty() {
        rows.push(irow(Ic::Mail, "email", email));
    }
    if !lact.is_empty() && lact != "\u{2014}" {
        rows.push(irow(Ic::Clock, "nshMemberLastActiveLabel", lact));
    }
    let (dnm, details) = (m.display_name.clone(), details_card(rows));
    let mnm = m.display_name.clone();
    let mlbl = SharedString::from(s.tr_args("mentionSenderAction", &[("name", &m.display_name)]));
    let dm_cb = move || {
        s.overlay.set(None);
        if s.is_live_connected() {
            ext::start_direct_message(s, uid, dnm.clone());
        } else if let Some(ch) = s
            .channels
            .get()
            .into_iter()
            .find(|c| c.kind == "dm" && c.name == dnm)
        {
            s.select_channel(ch.id);
            s.mobile_chat_open.set(true);
        } else {
            let (id, mut chs) = (Uuid::new_v4(), s.channels.get());
            chs.push(mock_ch(id, dnm.clone(), String::new(), "dm", false));
            s.channels.set(chs);
            s.select_channel(id);
            s.mobile_chat_open.set(true);
        }
    };
    let men_cb = move || {
        s.trigger_haptic(nsh_core::Haptic::Selection);
        s.mention_member_in_composer(uid, mnm.clone());
    };
    let body = ui_col(14.0).test_id(&format!("member-profile-card-{uid}"));
    let body = body.w_full().c2(ident, details);
    let ft = if !is_self {
        if p.is_compact_overlay() {
            let q1 = "member-profile-dm-btn";
            let z9 = cx.btn(q1, "sendDirectMessage", V::Primary, dm_cb);
            let z8 = view().w_full().child(z9);
            let zb = cx.btn_s("member-profile-mention-btn", mlbl, V::Secondary, men_cb);
            let za = view().w_full().child(zb);
            ui_col(8.0).w_full().c2(z8, za)
        } else {
            let q2 = "member-profile-dm-btn";
            let zc = cx.btn_s("member-profile-mention-btn", mlbl, V::Secondary, men_cb);
            let zd = cx.btn(q2, "sendDirectMessage", V::Primary, dm_cb);
            ui_row(8.0).c2(zc, zd)
        }
    } else {
        let q4 = ("member-profile-settings-btn", "settings", V::Secondary);
        let q3 = move || {
            batch(|| {
                s.overlay.set(None);
                s.open_settings_section_direct(SettingsSection::Account);
            });
        };
        let q5 = ("member-profile-close", "close", V::Ghost);
        cx.pair_cb(q4, q3, q5, move || s.overlay.set(None))
    };
    cx.dlg(q6, "nshMemberProfileTitle", "", body, ft)
}
fn my_workspace_role(s: S) -> String {
    s.current_user_id
        .get_untracked()
        .and_then(|id| {
            s.member_index_memo
                .with_untracked(|ix| ix.by_id(id).map(|m| m.role.clone()))
        })
        .or_else(|| {
            let wid = s.active_workspace_id.get_untracked();
            s.workspaces
                .with_untracked(|ws| ws.iter().find(|w| w.id == wid).map(|w| w.role.clone()))
        })
        .unwrap_or_else(|| "member".to_string())
}
/// Centered `OarChatDialog`, `OarChatConfirmDialog`, bottom `OarChatModalSheet`,
/// and Dark Fullscreen Media Overlays.
pub fn active_overlay_layer(s: ClientStore) -> AnyElement {
    let lkey = computed(move || {
        let vf = s.viewport_flags_memo.get();
        let chrome = s.viewport_chrome_memo.get();
        let is_media_viewer = s.overlay.with(|ov| {
            matches!(
                ov,
                Some(
                    AO::ImageLightbox { .. }
                        | AO::VideoPlayer { .. }
                        | AO::NotebookImageLightbox { .. }
                )
            )
        });
        let is_media_staging = s.overlay.with(|ov| matches!(ov, Some(AO::MediaStaging)));
        let q3 = vf.text_scale_pct;
        let q6 = chrome.controls_side;
        if is_media_viewer {
            // Keep ImageLightbox & VideoPlayer mounted across phone rotation & safe-area
            // updates so video playback never restarts from 0:00 and zoom stays intact.
            return (false, false, vf.is_touch, q3, q6, 0, 0, 0, false);
        }
        if is_media_staging {
            // Keep MediaStaging mounted across phone rotation & safe-area updates so mobile
            // caption IME focus is never dropped, while still adapting when crossing desktop
            // <-> compact shell breakpoints.
            return (
                vf.is_compact_shell,
                false,
                vf.is_touch,
                q3,
                q6,
                0,
                0,
                0,
                false,
            );
        }
        let q5 = vf.is_compact_overlay;
        let q2 = chrome.titlebar_height.round() as i32;
        let q1 = chrome.top_leading_inset.round() as i32;
        let q4 = chrome.safe_top.round() as i32;
        let short_h = window().height.0 > 0.0 && window().height.0 <= 500.0;
        (
            vf.is_compact_shell,
            q5,
            vf.is_touch,
            q3,
            q6,
            q2,
            q1,
            q4,
            short_h,
        )
    });
    let prev_ov_disc: Stored<Option<std::mem::Discriminant<AO>>> = stored(None);
    dynamic(move || {
        let (p, _l, _loc) = (s.viewport.get_untracked(), lkey.get(), s.locale.get());
        s.overlay.get().map_or_else(
            || {
                prev_ov_disc.replace(None);
                view().key("ov-none")
            },
            |ov| {
                let disc = std::mem::discriminant(&ov);
                let opened_or_switched = prev_ov_disc.with(|slot| {
                    if *slot == Some(disc) {
                        false
                    } else {
                        *slot = Some(disc);
                        true
                    }
                });
                if opened_or_switched {
                    // Immediately blur any focused background composer/search input when opening
                    // or switching overlays so the mobile software keyboard never covers sheets,
                    // action menus, dialogs, or media viewers. Never fires again on re-renders of
                    // the same overlay so typing inside an overlay's own input stays uninterrupted.
                    dismiss_keyboard();
                }
                let k = format!("ov-{disc:?}");
                on_key_with(
                    "Escape",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        ..Default::default()
                    },
                    move |_| {
                        if !s.is_escape_consumed_untracked() && s.request_cancel_active_overlay() {
                            s.mark_escape_consumed();
                        }
                    },
                );
                // Isolate overlay construction from outer `active_overlay_layer` tracking so
                // fine-grained dialog/sheet state changes never remount & replay entrance
                // animations (`fade_backdrop` / `enter_dialog` / `enter_modal_sheet`).
                untracked(|| render_active_overlay(Cx { s, p }, ov)).key(k)
            },
        )
    })
}
fn render_active_overlay(cx: Cx, ov: AO) -> View {
    let Cx { s, p } = cx;
    match ov {
        AO::CreateChannel => overlay_create_channel(cx),
        AO::DesktopUpdateDialog => crate::desktop_updater::desktop_updater_dialog_view(s),
        AO::ChannelSettings(cid) => channel_settings_dialog_view(s, cid, p),
        AO::MobileComposerPlusTray => overlay_mobile_plus_tray(s, ComposerScope::Main),
        AO::MobileThreadPlusTray => overlay_mobile_plus_tray(s, ComposerScope::Thread),
        AO::MediaStaging => crate::media_staging::overlay_media_staging(s, p),
        AO::MobileCameraModeSheet(scope) => {
            crate::media_staging::overlay_mobile_camera_mode_sheet(s, scope, p)
        }
        AO::CameraPermissionDenied { is_ios, scope } => {
            crate::media_staging::overlay_camera_permission_denied(s, is_ios, scope, p)
        }
        AO::MobileQuickActions => overlay_mobile_quick_actions(s),
        AO::InviteWorkspace => invite_workspace_dialog(s, p),
        AO::WorkspaceRename => crate::settings::overlay_rename_workspace(s, p),
        AO::WorkspaceSsoConfig => crate::workspace_enterprise::overlay_workspace_sso(s, p),
        AO::WorkspaceScimTokens => crate::workspace_enterprise::overlay_workspace_scim(s, p),
        AO::WorkspaceWhiteLabel => crate::workspace_enterprise::overlay_workspace_white_label(s, p),
        AO::ConfirmDeleteMessage(mid) => {
            let q9 = "nshConfirmDeleteMsgBody";
            let q8 = ["confirm-delete-message", "nshCtxDelete", q9, "nshCtxDelete"];
            cx.cfm_k(q8, move || s.delete_message(mid))
        }
        AO::ConfirmSignOut => {
            let qc = "nshConfirmSignOutBody";
            let qb = ["confirm-sign-out", "logoutTooltip", qc, "logoutTooltip"];
            let qa = move || {
                batch(|| {
                    s.overlay.set(None);
                    s.close_settings();
                });
                live_api::live_logout(s);
            };
            cx.cfm_k(qb, qa)
        }
        AO::ConfirmClearCache => {
            let q9 = "settingsAdvancedClearCacheConfirmBody";
            let q8 = [
                "confirm-clear-cache",
                "settingsAdvancedClearCacheConfirmTitle",
                q9,
                "settingsAdvancedClearCacheAction",
            ];
            cx.cfm_k(q8, move || s.execute_clear_local_cache())
        }
        AO::CustomStatusSheet => acct::overlay_custom_status(s, p),
        AO::MobileFocusSheet => crate::workspace_chrome::overlay_mobile_focus_sheet(s),
        AO::MessageActionSheet(mid) => overlay_message_actions(cx, mid),
        AO::MentionActionSheet(mid) => crate::mentions_view::overlay_mention_action_sheet(s, mid),
        AO::LaterActionSheet(mid) => crate::later_view::overlay_later_action_sheet(s, mid),
        AO::SavedActionSheet(mid) => crate::saved_view::overlay_saved_action_sheet(s, mid),
        AO::PinnedActionSheet(mid) => crate::pinned_view::overlay_pinned_action_sheet(s, mid),
        AO::ThreadActionSheet(rid) => crate::threads_view::overlay_thread_action_sheet(s, rid),
        AO::ConfirmMarkAllThreadsRead => {
            crate::threads_view::overlay_confirm_mark_all_threads_read(s, p)
        }
        AO::ConfirmMarkAllMentionsRead => {
            crate::mentions_view::overlay_confirm_mark_all_mentions_read(s, p)
        }
        AO::ConfirmMarkAllDmsRead => {
            crate::workspace_chrome::overlay_confirm_mark_all_dms_read(s, p)
        }
        AO::ConfirmClearComposerAttachments {
            scope,
            channel_id,
            thread_root_id,
        } => crate::attachments::overlay_confirm_clear_composer_attachments(
            s,
            scope,
            channel_id,
            thread_root_id,
            p,
        ),
        AO::LinkActionSheet {
            url,
            collapse_key,
            collapsed,
        } => overlay_link_action_sheet(cx, url, collapse_key, collapsed),
        AO::MentionPicker => crate::mention_picker::mobile_mention_picker_sheet(s, p),
        AO::EmojiPicker
            if {
                let vf = s.viewport_flags_memo.get_untracked();
                if s.emoji_picker_for_status.get_untracked() {
                    vf.is_compact_overlay
                } else {
                    vf.is_compact_shell
                }
            } =>
        {
            epk::mobile_emoji_picker_sheet(s, p)
        }
        AO::EmojiPicker => {
            let sc = abs0().test_id("emoji-picker-scrim").bg(P::transparent());
            let sc = sc.on_press(move |_: &()| {
                s.emoji_target_message_id.set(None);
                s.reaction_picker_anchor
                    .set(crate::state::ReactionPickerAnchor::None);
                s.composer_emoji_open.set(false);
                s.thread_emoji_open.set(false);
                s.emoji_picker_for_thread.set(false);
                s.emoji_search_query.set(String::new());
                if s.emoji_picker_for_status.get_untracked() {
                    s.emoji_picker_for_status.set(false);
                    s.overlay.set(Some(AO::CustomStatusSheet));
                } else {
                    s.overlay.set(None);
                }
            });
            let u0 = epk::desktop_emoji_popover_surface(s, p);
            let pop = view().relative().child(u0);
            abs0().center().c2(sc, pop)
        }
        AO::ExpandedTable(tbl) => {
            let compact = s.viewport_flags_memo.get_untracked().is_compact_shell;
            let lh = ([22.0, 24.0][compact as usize] * p.text_scale.clamp(1.0, 1.3)).round();
            let body = view().w_full().max_h(px(520.0));
            let tbl_v =
                untracked(|| ms::render_markdown_table(s, &tbl, p.chat_body_size(), lh, false));
            let body = body.child(
                scroll()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(tbl_v),
            );
            let u2 = cx.cbtn("expanded-table-close", "close", V::Secondary);
            let ft = view().flex_row().justify_end().child(u2);
            cx.dlg("dialog-expanded-table", "tableExpandView", "", body, ft)
        }
        AO::FreeCopyDialog {
            body: b,
            into_thread,
        } => {
            let raw_text = b;
            let rendered_sig = signal(raw_text.clone());
            {
                let b_bg = raw_text.clone();
                crate::live_api::spawn_app(async move {
                    #[cfg(not(target_arch = "wasm32"))]
                    let plain = nsh_core::prelude::blocking(move || {
                        oarchat_markdown::plain_text_from_markdown(&b_bg)
                    })
                    .await
                    .unwrap_or_default();
                    #[cfg(target_arch = "wasm32")]
                    let plain = {
                        nsh_core::prelude::next_frame().await;
                        oarchat_markdown::plain_text_from_markdown(&b_bg)
                    };
                    if !plain.trim().is_empty() {
                        rendered_sig.try_set(plain);
                    }
                });
            }
            let show_source = signal(false);
            let dialog_owner = nsh_core::prelude::Owner::current();
            let sel_sig = signal(String::new());
            let btn_pressed: Stored<bool> = stored(false);
            let clear_gen: Stored<u64> = stored(0);
            let touch = p.is_touch || p.is_compact_overlay();
            let s_for_text = raw_text.clone();
            let active_full = move || {
                if show_source.get_untracked() {
                    s_for_text.clone()
                } else {
                    rendered_sig.get_untracked()
                }
            };

            let s_disp = raw_text.clone();
            let text_content = dynamic(move || {
                let is_src = show_source.get();
                let content = if is_src {
                    s_disp.clone()
                } else {
                    rendered_sig.get()
                };
                let mut tx = txt(content, p.chat_body_size(), P::ink())
                    .line_height(px(p.chat_line_height_px()))
                    .select_text();
                if is_src {
                    tx = tx.font_family(F::MONO);
                }
                tx
            });

            let active_full_menu = active_full.clone();
            let text_box = view()
                .w_full()
                .max_h(px(if touch { 380.0 } else { 360.0 }))
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .selectable(true)
                .selection_menu(move || {
                    let fb = active_full_menu();
                    vec![
                        MenuItem::new(s.tr("freeCopyQuoteSelection")).on_select(move || {
                            let chosen = sel_sig.get_untracked();
                            let excerpt = if chosen.is_empty() {
                                fb.clone()
                            } else {
                                chosen
                            };
                            if into_thread {
                                s.quote_excerpt_into_thread_composer(&excerpt);
                            } else {
                                s.quote_excerpt_into_composer(&excerpt);
                            }
                            s.overlay.set(None);
                            s.show_toast(s.tr("toastQuotedExcerpt"), Ot::Success);
                        }),
                    ]
                })
                .on_text_selection_change(move |ev: &TextSelectionEvent| {
                    let t = ev.text.trim().to_string();
                    let g = clear_gen.with(|c| {
                        *c = c.wrapping_add(1);
                        *c
                    });
                    if !t.is_empty() {
                        if sel_sig.with_untracked(|cur| cur != &t) {
                            sel_sig.set(t);
                        }
                    } else if !btn_pressed.get() {
                        dialog_owner.run(|| {
                            drop(nsh_core::prelude::spawn(async move {
                                nsh_core::prelude::timer(std::time::Duration::from_millis(160))
                                    .await;
                                if clear_gen.try_with(|c| *c == g) == Some(true)
                                    && btn_pressed.try_with(|p| !*p) == Some(true)
                                {
                                    sel_sig.try_set(String::new());
                                }
                            }));
                        });
                    }
                })
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(if touch { 352.0 } else { 332.0 }))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .scrollbar(if touch {
                            nsh_core::ScrollbarSetting::Hidden
                        } else {
                            nsh_core::ScrollbarSetting::Shown
                        })
                        .child(text_content),
                );

            let raw_for_diff = raw_text.clone();
            let top_meta = dynamic(move || {
                let sel_len = sel_sig.with(|t| t.chars().count());
                let is_src = show_source.get();
                let has_source_diff = rendered_sig
                    .with(|r| raw_for_diff.trim() != r.trim() && !raw_for_diff.trim().is_empty());
                if !has_source_diff && sel_len == 0 {
                    return view();
                }
                let mode_bar = has_source_diff.then(|| {
                    ui_row(6.0)
                        .child(crate::mentions_view::filter_chip(
                            "free-copy-mode-rendered",
                            s.tr("freeCopyViewRendered"),
                            None,
                            !is_src,
                            touch,
                            move || {
                                if show_source.get_untracked() {
                                    s.trigger_haptic(nsh_core::Haptic::Selection);
                                    sel_sig.set(String::new());
                                    show_source.set(false);
                                }
                            },
                        ))
                        .child(crate::mentions_view::filter_chip(
                            "free-copy-mode-source",
                            s.tr("freeCopyViewSource"),
                            None,
                            is_src,
                            touch,
                            move || {
                                if !show_source.get_untracked() {
                                    s.trigger_haptic(nsh_core::Haptic::Selection);
                                    sel_sig.set(String::new());
                                    show_source.set(true);
                                }
                            },
                        ))
                });
                let sel_badge = (sel_len > 0).then(|| {
                    let lbl =
                        s.tr_args("freeCopySelectedCount", &[("count", &sel_len.to_string())]);
                    view()
                        .test_id("free-copy-selection-badge")
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .child(ui_txt(lbl, T::MICRO, SB, P::accent()).tabular_nums())
                });
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(mode_bar)
                    .child(sel_badge)
            });

            let bv = ui_col(8.0).w_full().child(top_meta).child(text_box);

            let af_quote = active_full.clone();
            let quote_btn = oarchat_button(
                "free-copy-quote-btn",
                s.t("freeCopyQuoteSelection"),
                V::Secondary,
                p,
                move || {
                    btn_pressed.replace(false);
                    let chosen = sel_sig.get_untracked();
                    let excerpt = if chosen.is_empty() {
                        af_quote()
                    } else {
                        chosen
                    };
                    if into_thread {
                        s.quote_excerpt_into_thread_composer(&excerpt);
                    } else {
                        s.quote_excerpt_into_composer(&excerpt);
                    }
                    s.overlay.set(None);
                    s.show_toast(s.tr("toastQuotedExcerpt"), Ot::Success);
                },
            )
            .on_press_down(move |_: &PressEvent| {
                btn_pressed.replace(true);
            })
            .on_press_up(move |_: &PressEvent| {
                btn_pressed.replace(false);
            });
            let close_btn = cx.cbtn("free-copy-close", "close", V::Ghost);
            let af_copy = active_full;
            let copy_btn = oarchat_button(
                "free-copy-all",
                move || {
                    let key = if sel_sig.with(|t| !t.is_empty()) {
                        "copySelection"
                    } else {
                        "nshCopyAll"
                    };
                    SharedString::from(s.tr(key))
                },
                V::Primary,
                p,
                move || {
                    btn_pressed.replace(false);
                    let chosen = sel_sig.get_untracked();
                    let to_copy = if chosen.is_empty() { af_copy() } else { chosen };
                    copy_checked(s, to_copy, s.tr("nshToastCopiedClipboard"));
                    s.overlay.set(None);
                },
            )
            .on_press_down(move |_: &PressEvent| {
                btn_pressed.replace(true);
            })
            .on_press_up(move |_: &PressEvent| {
                btn_pressed.replace(false);
            });
            let ft = ui_row(8.0)
                .flex_wrap()
                .justify_end()
                .child(close_btn)
                .child(quote_btn)
                .child(copy_btn);
            cx.dlg(
                "dialog-free-copy",
                "nshCtxFreeCopy",
                "freeCopyExcerptHint",
                bv,
                ft,
            )
        }
        AO::ImageLightbox {
            file_id,
            title,
            url,
            size_bytes,
            width,
            height,
            gallery,
            index,
            origin,
        } => overlay_image_lightbox(
            cx, file_id, title, url, size_bytes, width, height, gallery, index, origin,
        ),
        AO::FilePreview {
            file_id,
            name,
            mime,
            size_bytes,
            snippet,
            origin,
        } => file_preview_ov(cx, file_id, name, mime, size_bytes, snippet, origin),
        AO::VideoPlayer {
            file_id,
            title,
            url,
            size_bytes,
            origin,
        } => overlay_video_player(cx, file_id, title, url, size_bytes, origin),
        AO::ForwardAttachment {
            file_id,
            name,
            mime,
            size_bytes,
            width,
            height,
            thumbhash,
        } => overlay_forward_attachment(
            cx, file_id, name, mime, size_bytes, width, height, thumbhash,
        ),
        AO::WebShareReady {
            file_id,
            name,
            mime,
            size_bytes,
            width,
            height,
            thumbhash,
        } => overlay_web_share_ready(
            cx, file_id, name, mime, size_bytes, width, height, thumbhash,
        ),
        AO::AvatarCrop => acct::overlay_avatar_picker_or_crop(s, p),
        AO::AvatarActionSheet => acct::overlay_avatar_action_sheet(s, p),
        AO::ConfirmRemoveAvatar => acct::overlay_confirm_remove_avatar(s, p),
        AO::QuietHourPicker { is_start } => {
            crate::settings::overlay_quiet_hour_picker(s, p, is_start)
        }
        AO::ChannelNotifyLevelSheet { channel_id, title } => {
            crate::settings::overlay_channel_notify_level_sheet(s, p, channel_id, title)
        }
        AO::StartDirectMessage => overlay_start_dm(cx),
        AO::ChannelDirectory => overlay_channel_directory(cx),
        AO::VerifyEmail => acct::overlay_verify_email(s, p),
        AO::ChangePassword => acct::overlay_change_password(s, p),
        AO::ForgotPassword => acct::overlay_forgot_password(s, p),
        AO::ManageSessions => acct::overlay_manage_sessions(s, p),
        AO::InviteQrCode { code, url } => overlay_invite_qr(cx, code, url),
        AO::EditProfileName => acct::overlay_edit_profile_name(s, p),
        AO::EditProfileTitle => acct::overlay_edit_profile_title(s, p),
        AO::ChannelWebhooks => overlay_channel_webhooks(cx),
        AO::CreateWorkspace => {
            let (q1m, q1o) = (s.new_workspace_name_input, "nshCreateWsTitle");
            let (q1p, q1r, q1s) = ("create-ws-cancel", "nshCreateWsHint", "nshCreateWsSub");
            let (q1q, q1n) = ("create-ws-submit", "dialog-create-workspace");
            let q1k = [q1n, q1o, q1s, "new-ws-name", q1r, q1p, q1q, "create"];
            let q1l = move || {
                ext::create_live_workspace(s, s.new_workspace_name_input.get());
                s.new_workspace_name_input.set(String::new());
                s.overlay.set(None);
            };
            cx.inp_dlg(q1k, q1m, q1l)
        }
        AO::JoinWorkspace => {
            let (q1t, q1y) = (s.join_invite_code_input, "dialog-join-workspace");
            let q1w = "nshJoinWsSubmit";
            let inp = cx.inp("join-ws-code-input", q1t, "nshJoinWsHint");
            let q1u = move || s.overlay.set(Some(AO::CreateWorkspace));
            let alt = cx.btn("join-ws-create-instead", "nshCreateWsTitle", V::Soft, q1u);
            let q1v = move || {
                ext::accept_invite_code(s, s.join_invite_code_input.get());
                s.join_invite_code_input.set(String::new());
                s.overlay.set(None);
            };
            let cancel = cx.cbtn("join-ws-cancel", "cancel", V::Secondary);
            let submit = cx.btn("join-ws-submit", q1w, V::Primary, q1v);
            let q1x = ui_row(8.0)
                .w_full()
                .flex_wrap()
                .justify_end()
                .c3(alt, cancel, submit);
            cx.dlg(q1y, "nshJoinWsTitle", "nshJoinWsSub", inp, q1x)
        }
        AO::InsertLink => overlay_insert_link(cx),
        AO::CreateCategory => {
            let (q21, q23) = (s.new_category_name_input, "nshCreateCatSubmit");
            let (q24, q25, q28) = ("nshCreateCatTitle", "new-category-name", "nshCreateCatHint");
            let (q26, q27) = ("create-cat-cancel", "create-cat-submit");
            let q22 = "dialog-create-category";
            let q1z = [q22, q24, "nshCreateCatSub", q25, q28, q26, q27, q23];
            let q20 = move || {
                if ext::create_channel_category(s, s.new_category_name_input.get()) {
                    s.new_category_name_input.set(String::new());
                    s.overlay.set(None);
                }
            };
            cx.inp_dlg(q1z, q21, q20)
        }
        AO::ChannelContextMenu(cid) => overlay_channel_context_menu(cx, cid),
        AO::MemberProfile(uid) => overlay_member_profile(cx, uid),
        AO::MemberActionSheet(uid) => crate::members_view::overlay_member_action_sheet(s, uid, p),
        AO::AuditFilterSheet => crate::audit_view::overlay_audit_filter_sheet(s, p),
        AO::FileActionSheet(fid) => crate::files_view::overlay_file_action_sheet(s, fid),
        AO::ConfirmDeleteFile { file_id, name } => {
            crate::files_view::overlay_confirm_delete_file(s, file_id, name, p)
        }
        AO::ConfirmLocalFileUpload {
            scope,
            channel_id,
            paths,
            file_sizes,
        } => {
            let file_list = paths
                .iter()
                .enumerate()
                .map(|(idx, (path, _))| {
                    let sz_opt = file_sizes.get(idx).copied().filter(|&v| v > 0);
                    match sz_opt {
                        Some(sz) => {
                            format!("• {path} ({})", oarchat_i18n::formatters::format_bytes(sz))
                        }
                        None => format!("• {path}"),
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let body = s.tr_args("composerConfirmLocalFileBody", &[("files", &file_list)]);
            oarchat_confirm_dialog(
                "confirm-local-file-upload",
                s.t("composerConfirmLocalFileTitle"),
                &body,
                s.t("cancel"),
                s.t("composerConfirmLocalFileCta"),
                false,
                p,
                move || {
                    if s.media_staging.with_untracked(Option::is_some) {
                        s.overlay.set(Some(ActiveOverlay::MediaStaging));
                    } else {
                        s.overlay.set(None);
                    }
                },
                move || {
                    s.overlay.set(None);
                    crate::composer::execute_confirmed_local_file_upload(
                        s,
                        scope,
                        channel_id,
                        paths.clone(),
                    );
                },
            )
        }
        AO::ConfirmNotebookLocalFileDrop {
            note_id,
            paths,
            file_sizes,
            shared_channel_name,
        } => {
            let file_list = paths
                .iter()
                .enumerate()
                .map(|(idx, (path, _))| {
                    let display = std::path::Path::new(path)
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(path.as_str());
                    let sz_opt = file_sizes.get(idx).copied().filter(|&v| v > 0);
                    match sz_opt {
                        Some(sz) => {
                            format!(
                                "• {display} ({})",
                                oarchat_i18n::formatters::format_bytes(sz)
                            )
                        }
                        None => format!("• {display}"),
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut body = s.tr_args("composerConfirmLocalFileBody", &[("files", &file_list)]);
            if let Some(ch_name) = shared_channel_name
                .as_deref()
                .filter(|n| !n.trim().is_empty())
            {
                let warn = s.tr_args(
                    "notebookConfirmLocalFileSharedWarning",
                    &[("channel", ch_name.trim())],
                );
                body.push_str("\n\n");
                body.push_str(&warn);
            }
            oarchat_confirm_dialog(
                "confirm-notebook-local-file-drop",
                s.t("composerConfirmLocalFileTitle"),
                &body,
                s.t("cancel"),
                s.t("composerConfirmLocalFileCta"),
                false,
                p,
                move || s.overlay.set(None),
                move || {
                    s.overlay.set(None);
                    #[cfg(not(target_arch = "wasm32"))]
                    crate::notebook_api::execute_confirmed_notebook_local_file_drop(
                        s,
                        note_id,
                        paths.clone(),
                    );
                    #[cfg(target_arch = "wasm32")]
                    let _ = (note_id, &paths);
                },
            )
        }
        AO::UploadQuotaBlocked(info) => overlay_upload_quota_blocked(s, *info, p),
        AO::FilesChannelPickerSheet => crate::files_view::overlay_files_channel_picker_sheet(s),
        AO::FilesSortPickerSheet => crate::files_view::overlay_files_sort_picker_sheet(s),
        AO::ConfirmPromoteAdmin { user_id, name } => oarchat_confirm_dialog(
            "confirm-promote-admin",
            s.t("settingsRoleAdmin"),
            &s.tr_args("settingsMembersPromoteConfirm", &[("name", &name)]),
            s.t("cancel"),
            s.t("settingsRoleAdmin"),
            false,
            p,
            move || s.overlay.set(None),
            move || {
                s.overlay.set(None);
                ext::update_member_role(s, user_id, "admin".to_string());
            },
        ),
        AO::ConfirmRemoveMember { user_id, name } => {
            let is_guest = s.members.with_untracked(|list| {
                list.iter()
                    .find(|m| m.id == user_id)
                    .is_some_and(|m| m.role.eq_ignore_ascii_case("guest"))
            });
            let (q2a, q2b) = ("settingsMembersRemove", "settingsMembersRemoveConfirm");
            let q29 = ["confirm-remove-member", q2a, q2b, "settingsMembersRemove"];
            cx.cfm_nm(q29, &name, move || {
                if is_guest {
                    ext::revoke_workspace_guest(s, user_id);
                } else {
                    ext::remove_member(s, user_id);
                }
            })
        }
        AO::ConfirmDeactivateMember { user_id, name } => {
            let (q2e, q2g) = ("settingsMembersDeactivate", "confirm-deactivate-member");
            let q2f = "settingsMembersDeactivateConfirm";
            let q2c = [q2g, q2e, q2f, "settingsMembersDeactivate"];
            let q2d = move || ext::set_member_deactivated(s, user_id, true);
            cx.cfm_nm(q2c, &name, q2d)
        }
        AO::ConfirmLeaveChannel { channel_id, name } => {
            let (q2i, q2j) = ("confirmLeaveChannelTitle", "confirmLeaveChannelBody");
            let q2h = ["confirm-leave-channel", q2i, q2j, "leaveChannel"];
            cx.cfm_nm(q2h, &name, move || ext::leave_live_channel(s, channel_id))
        }
        AO::ConfirmLeaveGroupDm { channel_id, name } => cx.cfm(
            "confirm-leave-group-dm",
            s.tr_args("dmLeaveGroupConfirmTitle", &[("name", &name)]),
            s.t("dmLeaveGroupConfirmBody"),
            "dmLeaveGroupConfirmAction",
            move || ext::leave_group_dm_live(s, channel_id),
        ),
        AO::ConfirmClearDmHistory { channel_id, name } => cx.cfm(
            "confirm-clear-dm-history",
            s.tr_args("dmClearHistoryConfirmTitle", &[("name", &name)]),
            s.t("dmClearHistoryConfirmBody"),
            "dmClearHistoryConfirmAction",
            move || ext::clear_dm_history_live(s, channel_id),
        ),
        AO::ConfirmDeleteChannel { channel_id, name } => cx.cfm(
            "confirm-delete-channel",
            s.tr_args("channelSettingsDeleteConfirmTitle", &[("name", &name)]),
            s.tr_args("channelSettingsDeleteConfirmMessage", &[("name", &name)]),
            "channelSettingsDeleteConfirmAction",
            move || {
                s.right_panel.set(RP::None);
                ext::delete_live_channel(s, channel_id);
            },
        ),
        AO::ConfirmDeleteCategory { category_id, name } => {
            let (q2q, q2r) = ("confirmDeleteCategoryTitle", "confirmDeleteCategoryBody");
            let q2o = ["confirm-delete-category", q2q, q2r, "delete"];
            let q2p = move || ext::delete_channel_category(s, category_id);
            cx.cfm_nm(q2o, &name, q2p)
        }
        AO::ConfirmRevokeSession {
            session_id,
            device_label,
        } => {
            let (q2w, q2v) = ("settingsAccountSessionRevokeTitle", AO::ManageSessions);
            let q2s = [
                "confirm-revoke-session",
                q2w,
                "settingsAccountSessionRevoke",
            ];
            let q2t = format!(
                "{device_label} \u{2014} {}",
                s.t("settingsAccountSessionRevokeBody")
            );
            let q2u = move || ext::revoke_session(s, session_id.clone());
            cx.cfm_back(q2s, q2t, q2v, q2u)
        }
        AO::ConfirmRevokeOtherSessions => {
            let q2y = s.t("settingsAccountSessionsRevokeOthersBody");
            let q31 = "settingsAccountSessionsRevokeOthersTitle";
            let (q2z, q30) = (move || ext::revoke_other_sessions(s), AO::ManageSessions);
            let q32 = "confirm-revoke-other-sessions";
            let q2x = [q32, q31, "settingsAccountSessionsRevokeOthers"];
            cx.cfm_back(q2x, q2y, q30, q2z)
        }
        AO::ConfirmRevokeWebhook { webhook_id, name } => {
            let (q37, q36) = ("confirmRevokeWebhookTitle", AO::ChannelWebhooks);
            let q33 = ["confirm-revoke-webhook", q37, "settingsInvitesRevoke"];
            let q34 = s.tr_args("confirmRevokeWebhookBody", &[("name", &name)]);
            let q35 = move || ext::delete_channel_webhook(s, webhook_id);
            cx.cfm_back(q33, q34, q36, q35)
        }
        AO::ConfirmResetInvite { invite_id } => {
            let (q39, q3a) = ("inviteResetConfirmMessage", "inviteResetConfirmTitle");
            let q38 = ["confirm-reset-invite", q3a, q39, "inviteResetLink"];
            cx.cfm_k(q38, move || ext::reset_invite(s, invite_id.clone()))
        }
        AO::ConfirmRevokeInvite { invite_id } => {
            let (q3c, q3d) = ("inviteRevokeConfirmMessage", "inviteRevokeConfirmTitle");
            let q3b = ["confirm-revoke-invite", q3d, q3c, "settingsInvitesRevoke"];
            cx.cfm_k(q3b, move || ext::revoke_invite(s, invite_id.clone()))
        }
        AO::ConfirmForfeitFoundingLock {
            plan_code,
            founding_price,
            target_plan_label,
        } => {
            let body = s.tr_args(
                "settingsBillingForfeitFoundingBody",
                &[("plan", &target_plan_label), ("price", &founding_price)],
            );
            cx.cfm(
                "confirm-forfeit-founding-lock",
                s.t("settingsBillingForfeitFoundingTitle"),
                body,
                "settingsBillingForfeitFoundingConfirm",
                move || ext::open_billing_checkout_code(s, plan_code.clone()),
            )
        }
        AO::CreateWorkspaceExport { preset_public } => {
            overlay_create_workspace_export(cx, preset_public)
        }
        AO::ExportChannel { channel_id, name } => overlay_export_channel(cx, channel_id, name),
        AO::RequestPersonalExport => overlay_request_personal_export(cx),
        AO::CreateSiemToken => {
            let sig = s.new_siem_token_name_input;
            let keys = [
                "dialog-create-siem-token",
                "siemCreateTitle",
                "siemCreateSub",
                "siem-token-name-input",
                "siemCreateHint",
                "siem-create-cancel",
                "siem-create-submit",
                "siemCreateBtn",
            ];
            cx.inp_dlg(keys, sig, move || {
                let nm = s.new_siem_token_name_input.get();
                if !nm.trim().is_empty() {
                    s.new_siem_token_name_input.set(String::new());
                    s.overlay.set(None);
                    ext::create_siem_token(s, nm);
                }
            })
        }
        AO::SiemTokenCreated {
            workspace_id,
            name,
            token,
        } => overlay_siem_token_created(cx, workspace_id, name, token),
        AO::ConfirmCancelExport { job_id, label } => cx.cfm(
            "confirm-cancel-export",
            s.tr("confirmCancelExportTitle"),
            s.tr_args("confirmCancelExportBody", &[("name", &label)]),
            "confirmCancelExportAction",
            move || ext::cancel_export_job(s, job_id),
        ),
        AO::ConfirmRevokeSiemToken { token_id, name } => cx.cfm(
            "confirm-revoke-siem-token",
            s.tr("confirmRevokeSiemTitle"),
            s.tr_args("confirmRevokeSiemBody", &[("name", &name)]),
            "confirmRevokeSiemAction",
            move || ext::revoke_siem_token(s, token_id),
        ),
        AO::InviteGuest => {
            let channels: Vec<(Uuid, String)> = untracked(|| {
                s.ordered_regular_channels()
                    .into_iter()
                    .map(|c| (c.id, c.name))
                    .collect()
            });
            let ch_picker = dynamic(move || {
                let selected = s.guest_invite_channel_ids.get();
                let mut row = ui_row(6.0).w_full().flex_wrap();
                for (cid, cname) in &channels {
                    let cid_c = *cid;
                    let is_sel = selected.contains(&cid_c);
                    row = row.child(
                        ui_pressable(&format!("dlg-guest-ch-{cid_c}"), move || {
                            s.guest_invite_channel_ids.update(|ids| {
                                if ids.contains(&cid_c) {
                                    ids.retain(|id| *id != cid_c);
                                } else {
                                    ids.push(cid_c);
                                }
                            });
                        })
                        .min_h(px(if cx.p.is_touch { 44.0 } else { 30.0 }))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(if is_sel { P::surface() } else { P::subtle() })
                        .border_1()
                        .border_color(if is_sel {
                            P::selection_border()
                        } else {
                            P::line()
                        })
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(
                                format!("#{cname}"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                if is_sel { P::accent() } else { P::ink2() },
                            )
                            .line_height(px(18.0)),
                        ),
                    );
                }
                row
            });
            let body = ui_col(12.0)
                .w_full()
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("settingsGuestEmailLabel"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .child(oarchat_input(
                            "dlg-guest-email-input",
                            s.guest_invite_email,
                            "partner@client.com",
                            cx.p,
                            false,
                        )),
                )
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("settingsGuestNameLabel"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .child(oarchat_input(
                            "dlg-guest-name-input",
                            s.guest_invite_name,
                            s.t("settingsGuestNamePlaceholder"),
                            cx.p,
                            false,
                        )),
                )
                .child(
                    ui_col(6.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("settingsGuestChannelsLabel"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .child(ch_picker),
                );
            let foot = dynamic(move || {
                let busy = s.guest_invite_busy.get();
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .child(oarchat_ui::oarchat_action_button(
                        "dlg-guest-cancel",
                        None,
                        s.t("cancel"),
                        V::Secondary,
                        cx.p,
                        !busy,
                        false,
                        false,
                        move || {
                            if !s.guest_invite_busy.get_untracked() {
                                s.close_overlay();
                            }
                        },
                    ))
                    .child(oarchat_ui::oarchat_action_button(
                        "dlg-guest-submit",
                        None,
                        s.t("settingsGuestInviteSubmit"),
                        V::Primary,
                        cx.p,
                        !busy,
                        false,
                        false,
                        move || {
                            if s.guest_invite_busy.get_untracked() {
                                return;
                            }
                            let em = s.guest_invite_email.get_untracked();
                            let nm = s.guest_invite_name.get_untracked();
                            let chs = s.guest_invite_channel_ids.get_untracked();
                            ext::invite_workspace_guest(s, em, nm, chs);
                        },
                    ))
            });
            oarchat_dialog_dismissible(
                "dlg-invite-guest",
                s.t("settingsGuestInviteDialogTitle"),
                Some(s.t("settingsGuestInviteDialogSub")),
                cx.p,
                move || !s.guest_invite_busy.get(),
                move || s.close_overlay(),
                body,
                foot,
            )
        }
        AO::ConfirmRevokeGuest { user_id, name } => cx.cfm(
            "confirm-revoke-guest",
            s.tr("confirmRevokeGuestTitle"),
            s.tr_args("confirmRevokeGuestBody", &[("name", &name)]),
            "confirmRevokeGuestAction",
            move || ext::revoke_workspace_guest(s, user_id),
        ),
        AO::ConfirmRevokeScimToken { token_id, name } => {
            if !crate::settings::settings_uses_single_column(s)
                || s.workspace_subview.with_untracked(Option::is_none)
            {
                cx.cfm_back(
                    [
                        "confirm-revoke-scim-token",
                        "confirmRevokeScimTitle",
                        "confirmRevokeScimAction",
                    ],
                    s.tr_args("confirmRevokeScimBody", &[("name", &name)]),
                    AO::WorkspaceScimTokens,
                    move || ext::revoke_scim_token(s, token_id),
                )
            } else {
                cx.cfm(
                    "confirm-revoke-scim-token",
                    s.tr("confirmRevokeScimTitle"),
                    s.tr_args("confirmRevokeScimBody", &[("name", &name)]),
                    "confirmRevokeScimAction",
                    move || ext::revoke_scim_token(s, token_id),
                )
            }
        }
        AO::ConnectIntegration { provider } => {
            let (prov_name, prov_ic, sig_hdr) = match provider.as_str() {
                "github" => ("GitHub", Ic::BrandGithub, "X-Hub-Signature-256"),
                "gitlab" => ("GitLab", Ic::BrandGitlab, "X-Gitlab-Token"),
                "linear" => ("Linear", Ic::BrandLinear, "Linear-Signature"),
                "sentry" => ("Sentry", Ic::BrandSentry, "Sentry-Hook-Signature"),
                _ => ("Integration", Ic::Link, "X-Webhook-Signature"),
            };
            let prov_ent = provider.clone();
            let is_entitled = computed(move || {
                s.integration_templates.with(|ts| {
                    if ts.is_empty() {
                        true
                    } else if let Some(t) = ts.iter().find(|t| t.provider == prov_ent) {
                        t.entitled
                    } else {
                        ts.iter().any(|t| t.entitled)
                    }
                })
            });
            let prov_submit = provider.clone();
            let channels: Vec<(Uuid, String)> = untracked(|| {
                s.ordered_regular_channels()
                    .into_iter()
                    .map(|c| (c.id, c.name))
                    .collect()
            });
            let has_channels = !channels.is_empty();
            let ch_validation_err = signal(false);
            let plan_banner = dynamic(move || {
                if !is_entitled.get() && !s.is_mobile_store_billing_hidden() {
                    oarchat_ui::oarchat_dialog_banner(
                        "dlg-integration-plan-banner",
                        s.t("settingsIntegrationsPlanHint"),
                        oarchat_ui::OarChatDialogBannerTone::Info,
                    )
                } else {
                    view()
                }
            });
            let ch_picker = dynamic(move || {
                if channels.is_empty() {
                    return view()
                        .test_id("dlg-integration-no-channels")
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_txt(
                                s.t("settingsIntegrationsNoChannels"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .line_height(px(18.0)),
                        );
                }
                let sel = s.integration_target_channel_id.get();
                let locked = !is_entitled.get()
                    || s.integration_busy.get()
                    || s.integration_created_url.with(Option::is_some);
                let mut row = ui_row(6.0).w_full().flex_wrap();
                for (cid, cname) in &channels {
                    let cid_c = *cid;
                    let is_sel = sel == Some(cid_c);
                    let chip = if locked {
                        view().test_id(&format!("dlg-int-ch-{cid_c}")).opacity(0.6)
                    } else {
                        ui_pressable(&format!("dlg-int-ch-{cid_c}"), move || {
                            ch_validation_err.set(false);
                            s.integration_target_channel_id.set(Some(cid_c));
                        })
                    };
                    let chip = chip
                        .min_h(px(if cx.p.is_touch { 44.0 } else { 32.0 }))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(if is_sel {
                            P::selection_card_bg()
                        } else {
                            P::subtle()
                        });
                    let chip = if is_sel {
                        chip.border(px(1.5)).border_color(P::selection_border())
                    } else {
                        chip.border_1().border_color(P::line())
                    };
                    row = row.child(
                        chip.items_center().justify_center().child(
                            ui_txt(
                                format!("#{cname}"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                if is_sel { P::accent() } else { P::ink2() },
                            )
                            .line_height(px(18.0)),
                        ),
                    );
                }
                row
            });
            let created_box = dynamic(move || {
                let Some(url) = s.integration_created_url.get() else {
                    return view();
                };
                let url_cp = url.clone();
                ui_col(8.0)
                    .test_id("dlg-integration-created-url")
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border(px(1.5))
                    .border_color(P::selection_border())
                    .overflow_hidden()
                    .child(ui_txt(
                        s.t("settingsIntegrationsCreatedUrlLabel"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::ink3(),
                    ))
                    .child(
                        text(url)
                            .w_full()
                            .min_w(px(0.0))
                            .font_family(oarchat_theme::TideFontFamilies::MONO)
                            .text_size(px(12.0))
                            .line_height(px(17.0))
                            .text_color(P::accent())
                            .truncate(),
                    )
                    .child(ui_row(8.0).w_full().justify_end().child(oarchat_button(
                        "dlg-integration-copy-url",
                        s.t("settingsIntegrationsCopyUrlBtn"),
                        V::Secondary,
                        cx.p,
                        move || {
                            copy_checked(
                                s,
                                url_cp.clone(),
                                s.tr("settingsIntegrationsCopiedToast"),
                            );
                        },
                    )))
            });
            let ch_err_banner = when(
                move || ch_validation_err.get(),
                move || {
                    oarchat_ui::oarchat_dialog_banner(
                        "dlg-integration-channel-error",
                        s.t("settingsIntegrationsChannelRequired"),
                        oarchat_ui::OarChatDialogBannerTone::Error,
                    )
                },
            );
            let secret_lbl = s.tr_args(
                "settingsIntegrationsSecretLabelWithHeader",
                &[("header", sig_hdr)],
            );
            let body = ui_col(12.0)
                .w_full()
                .child(plan_banner)
                .child(
                    ui_col(6.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("settingsIntegrationsChannelLabel"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .child(ch_picker)
                        .child(ch_err_banner),
                )
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            secret_lbl,
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input(
                                "dlg-integration-secret-input",
                                s.integration_secret_input,
                                s.t("settingsIntegrationsSecretPlaceholder"),
                                cx.p,
                                true,
                            )
                            .w_full()
                            .disabled(move || {
                                !is_entitled.get()
                                    || s.integration_busy.get()
                                    || s.integration_created_url.with(Option::is_some)
                            })
                            .opacity(move || {
                                if !is_entitled.get()
                                    || s.integration_busy.get()
                                    || s.integration_created_url.with(Option::is_some)
                                {
                                    0.65_f32
                                } else {
                                    1.0_f32
                                }
                            }),
                        ),
                )
                .child(created_box);
            let foot = dynamic(move || {
                let busy = s.integration_busy.get();
                let entitled = is_entitled.get();
                let created = s.integration_created_url.with(Option::is_some);
                let prov_c = prov_submit.clone();
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .child(oarchat_ui::oarchat_action_button(
                        "dlg-integration-close",
                        None,
                        s.t("close"),
                        V::Secondary,
                        cx.p,
                        !busy,
                        false,
                        false,
                        move || {
                            if !s.integration_busy.get_untracked() {
                                s.close_overlay();
                            }
                        },
                    ))
                    .child(oarchat_ui::oarchat_action_button(
                        "dlg-integration-submit",
                        None,
                        s.t("settingsIntegrationsCreateBtn"),
                        V::Primary,
                        cx.p,
                        entitled && !busy && !created && has_channels,
                        false,
                        false,
                        move || {
                            if !is_entitled.get_untracked()
                                || s.integration_busy.get_untracked()
                                || s.integration_created_url.with_untracked(Option::is_some)
                            {
                                return;
                            }
                            if let Some(cid) = s.integration_target_channel_id.get_untracked() {
                                ch_validation_err.set(false);
                                let sec = s.integration_secret_input.get_untracked();
                                ext::create_official_integration(s, prov_c.clone(), cid, sec);
                            } else {
                                ch_validation_err.set(true);
                            }
                        },
                    ))
            });
            let dlg_title = s.tr_args(
                "settingsIntegrationsDialogTitle",
                &[("provider", prov_name)],
            );
            let dlg_sub = text(s.tr("settingsIntegrationsDialogSub"))
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(P::ink3());
            oarchat_ui::oarchat_rich_dialog_reactive(
                "dlg-integration-setup",
                Some((prov_ic, oarchat_ui::OarChatDialogIconTone::Neutral)),
                dlg_title,
                Some(dlg_sub.into_element()),
                520.0,
                cx.p,
                move || {
                    !s.integration_busy.get() && s.integration_created_url.with(Option::is_none)
                },
                move || s.close_overlay(),
                body,
                None,
                foot,
            )
        }
        AO::ImportWizard { source } => overlay_import_wizard(cx, source),
        AO::ConfirmCancelImport { job_id, label } => cx.cfm(
            "confirm-cancel-import",
            s.tr("confirmCancelImportTitle"),
            s.tr_args("confirmCancelImportBody", &[("name", &label)]),
            "confirmCancelImportAction",
            move || ext::cancel_import_job(s, job_id),
        ),
        AO::ConfirmRollbackImport { job_id, label } => cx.cfm(
            "confirm-rollback-import",
            s.tr("confirmRollbackImportTitle"),
            s.tr_args("confirmRollbackImportBody", &[("name", &label)]),
            "confirmRollbackImportAction",
            move || ext::rollback_import_job(s, job_id),
        ),
        AO::RenameCategory {
            category_id,
            name: _,
        } => {
            let b = ui_col(12.0).child(cx.inp(
                "rename-category-input",
                s.rename_category_name_input,
                "nshCategoryNamePlaceholder",
            ));
            let q3g = ("rename-cat-cancel", "cancel", V::Secondary);
            let q3f = move || {
                s.rename_category_name_input.set(String::new());
                s.overlay.set(None);
            };
            let q3h = ("rename-cat-save", "save", V::Primary);
            let q3e = move || {
                if ext::rename_channel_category(s, category_id, s.rename_category_name_input.get())
                {
                    s.rename_category_name_input.set(String::new());
                }
            };
            let ft = cx.pair_cb(q3g, q3f, q3h, q3e);
            cx.dlg_guarded(
                "rename-category-dialog",
                "renameCategoryTitle",
                "",
                || true,
                q3f,
                b,
                ft,
            )
        }
        AO::NotebookSecurity
        | AO::NotebookForgotPassword
        | AO::NotebookShare(_)
        | AO::NotebookNewTemplate
        | AO::NotebookMoreSheet(_)
        | AO::NotebookFolderEditor { .. }
        | AO::ConfirmDeleteNotebookFolder(_)
        | AO::NotebookMoveToFolder(_)
        | AO::NotebookFolderActionsSheet(_)
        | AO::NotebookImageLightbox { .. }
        | AO::ConfirmTrashNotebookNote(_)
        | AO::ConfirmDestroyNotebookNote(_)
        | AO::ConfirmDeleteNotebookBlock { .. }
        | AO::ConfirmDeleteNotebookImage { .. }
        | AO::ConfirmResetNotebookVault => {
            crate::notebook_view::render_notebook_overlay(s, &ov).unwrap_or_else(view)
        }
        AO::ScheduledMessages => crate::schedules_view::overlay_scheduled_messages(s, p),
        AO::ScheduleComposer {
            channel_id,
            parent_id,
        } => crate::schedules_view::overlay_schedule_composer(s, channel_id, parent_id, p),
        AO::ConfirmDeleteScheduled { schedule_id } => {
            crate::schedules_view::overlay_confirm_delete_scheduled(s, schedule_id, p)
        }
        AO::ConfirmRotateEmailInbox { channel_id } => oarchat_confirm_dialog(
            "dialog-confirm-rotate-email-inbox",
            s.t("emailInboxRotateConfirmTitle"),
            s.t("emailInboxRotateConfirmBody"),
            s.t("cancel"),
            s.t("emailInboxRotateAddress"),
            true,
            p,
            move || s.overlay.set(Some(AO::ChannelWebhooks)),
            move || {
                crate::integrations_api::rotate_channel_email_inbox(s, channel_id);
                s.overlay.set(Some(AO::ChannelWebhooks));
            },
        ),
        AO::CreateBot => crate::developer_view::overlay_create_bot(s, p),
        AO::EditBot { bot_id } => crate::developer_view::overlay_edit_bot(s, bot_id, p),
        AO::BotTokenOnce {
            name,
            token,
            signing_secret,
        } => crate::developer_view::overlay_bot_token_once(s, name, token, signing_secret, p),
        AO::ConfirmRotateBotToken { bot_id, name } => {
            crate::developer_view::overlay_confirm_rotate_bot_token(s, bot_id, name, p)
        }
        AO::ConfirmRevokeBot { bot_id, name } => {
            crate::developer_view::overlay_confirm_revoke_bot(s, bot_id, name, p)
        }
        AO::CreateSlashCommand => crate::developer_view::overlay_create_slash_command(s, p),
        AO::EditSlashCommand { command_id } => {
            crate::developer_view::overlay_edit_slash_command(s, command_id, p)
        }
        AO::SlashSecretOnce { command, secret } => {
            crate::developer_view::overlay_slash_secret_once(s, command, secret, p)
        }
        AO::ConfirmRotateSlashSecret {
            command_id,
            command,
        } => crate::developer_view::overlay_confirm_rotate_slash_secret(s, command_id, command, p),
        AO::ConfirmDeleteSlashCommand {
            command_id,
            command,
        } => crate::developer_view::overlay_confirm_delete_slash_command(s, command_id, command, p),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InvitePicker {
    EmailRole,
    EmailExpiry,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InviteDialogTab {
    LinkQr,
    Email,
}
const INVITE_SEPS: [char; 9] = [
    ',', ';', ' ', '\n', '\r', '\t', '\u{FF0C}', '\u{FF1B}', '\u{3001}',
];
fn parse_invite_emails(raw: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in raw
        .split(INVITE_SEPS)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !out.iter().any(|e| e.eq_ignore_ascii_case(c)) {
            out.push(c.to_string());
        }
    }
    out
}
fn is_valid_invite_email(email: &str) -> bool {
    let t = email.trim();
    let Some((loc, dom)) = (!t.is_empty() && t.len() <= 254 && !t.contains(char::is_whitespace))
        .then(|| t.split_once('@'))
        .flatten()
    else {
        return false;
    };
    !loc.is_empty()
        && !dom.is_empty()
        && !dom.contains('@')
        && dom.contains('.')
        && !dom.starts_with('.')
        && !dom.ends_with('.')
        && !dom.contains("..")
        && dom.split('.').all(|s| !s.is_empty())
}
pub(crate) fn format_invite_code_display(code: &str) -> String {
    let trimmed = code.trim();
    let stripped: String = trimmed
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | '\u{2013}' | '\u{2014}'))
        .collect::<String>()
        .to_ascii_uppercase();
    if stripped.is_ascii() {
        if stripped.len() == 8 {
            return format!("{}-{}", &stripped[..4], &stripped[4..]);
        }
        return stripped;
    }
    trimmed.to_ascii_uppercase()
}
fn display_short_invite_url(url: &str) -> String {
    let t = url.trim();
    t.strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t)
        .to_string()
}
fn invite_role_label(s: S, r: &str) -> String {
    s.tr(match r {
        "owner" => "settingsRoleOwner",
        "admin" => "settingsRoleAdmin",
        _ => "settingsRoleMember",
    })
}
fn invite_expiry_label(s: S, d: i64) -> String {
    s.tr(match d {
        1 => "inviteExpiry1Day",
        30 => "inviteExpiry30Days",
        90 => "inviteExpiry90Days",
        _ => "inviteExpiry7Days",
    })
}
fn invite_max_uses_label(s: S, u: i64) -> String {
    if u >= 10_000 {
        s.tr("inviteMaxUsesUnlimited")
    } else {
        s.tr_args("inviteMaxUsesCount", &[("count", &u.to_string())])
    }
}
#[derive(Clone, Copy)]
struct InvLay {
    s: S,
    ap: IP,
    compact: bool,
    touch: bool,
    narrow: bool,
    ultra: bool,
    rm: bool,
}
impl InvLay {
    fn act(self, a: (&str, Option<Ic>, V, bool, bool), lbl: String, cb: impl Act) -> View {
        let (id, ic, var, exp, dis) = a;
        let (c, t, d) = (self.compact as usize, self.touch as usize, dis as usize);
        let (bg, fg, bc, hbg) = match var {
            V::Primary | V::Accent => {
                if dis {
                    (P::well(), P::ink3(), P::line(), P::well())
                } else {
                    let q0 = P::brand_surface_deep();
                    (P::brand_surface(), P::on_brand(), P::brand_surface(), q0)
                }
            }
            V::Secondary => {
                let q1 = [P::subtle(), P::surface()][d];
                (P::surface(), [P::ink(), P::ink4()][d], P::line_strong(), q1)
            }
            V::Soft => (P::subtle(), P::ink(), P::line(), P::well()),
            V::Ghost => (P::transparent(), P::ink2(), P::transparent(), P::subtle()),
            V::Danger => (P::red(), P::on_brand(), P::red(), P::red()),
            V::DangerSoft => (P::red_soft(), P::red(), P::danger_border(), P::red_soft()),
        };
        let b = boxed([R::MD, R::MD][c], bg, bc).test_id(id).role(BTN);
        let b = b.transition().min_h(px([38.0, 44.0][t]));
        let b = b.px(px([14.0, 14.0][c])).row_c().justify_center();
        let mut b = b.gap(px(7.0));
        if exp {
            b = b.w_full();
        }
        b = if dis {
            b.opacity(0.75)
        } else {
            let u1 = b.cursor_pointer().hover(move |s| s.bg(hbg));
            u1.active(|s| s.opacity(0.84)).on_press(move |_: &()| cb())
        };
        if let Some(i) = ic {
            b = b.child(ico(i, [15.0, 16.0][c], fg));
        }
        let fw = match var {
            V::Primary | V::Accent => SB,
            _ => MED,
        };
        b.child(ui_txt(lbl, [13.0, 14.0][c], fw, fg).truncate())
    }
    fn opt(self, id: &str, ic: Ic, lbl: String, sel: bool, cb: impl Act) -> View {
        let (c, t, ap) = (self.compact as usize, self.touch as usize, self.ap);
        let u2 = ico(ic, [15.0, 17.0][c], P::ink2());
        let u3 = ui_txt(lbl, [13.0, 14.0][c], [NRM, SB][sel as usize], P::ink());
        let l = ui_row(9.0).c2(u2, u3);
        let chk = view_if(sel, || ico(Ic::Check, [15.0, 16.0][c], P::ink()));
        let u4 = ui_pressable(id, move || {
            ap.set(None);
            cb();
        })
        .w_full();
        let u4 = u4.min_h(px([34.0, 44.0][t]));
        let u4 = u4.pad_xy([9.0, 11.0][c], [5.0, 8.0][c]);
        let u4 = u4.rounded(px([R::XS, R::SM][c])).bg(P::transparent());
        u4.hov_sub().row_btw().gap(px(8.0)).c2(l, chk)
    }
    fn pop(
        self,
        (id, mid, en, exp, tgt): (&str, &str, bool, bool, InvitePicker),
        ic_fn: impl Fn() -> Ic + 'static,
        lbl_fn: impl Fn() -> String + 'static,
        menu_fn: impl Fn() -> View + 'static,
    ) -> View {
        let (c, t, m_id, aref) = (
            self.compact as usize,
            self.touch as usize,
            mid.to_string(),
            element_ref(),
        );
        let (e, ap) = (en as usize, self.ap);
        let el = boxed([R::SM, R::MD][c], P::surface(), P::line_strong()).test_id(id);
        let el = el.element_ref(&aref).role(BTN).transition();
        let el = el.min_h(px([36.0, 44.0][t])).px(px(11.0)).row_btw();
        let mut el = el.gap(px(6.0));
        if exp {
            el = el.w_full();
        }
        el = if en {
            let u5 = el.cursor_pointer().hov_sub().active(|s| s.opacity(0.84));
            u5.on_press(move |_: &()| ap.set((ap.get() != Some(tgt)).then_some(tgt)))
        } else {
            el.opacity(0.65)
        };
        let u6 = dynamic(move || ico(ic_fn(), 14.0, [P::ink3(), P::ink2()][e]));
        let u7 = ui_txt(lbl_fn, [13.0, 14.0][c], MED, [P::ink3(), P::ink()][e])
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .truncate();
        let (l, q3, s) = (
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .c2(u6, u7),
            move || en && ap.get() == Some(tgt),
            self.s,
        );
        let q2 = move || {
            let dis = move || {
                if ap.get() == Some(tgt) {
                    ap.set(None);
                }
            };
            let card = boxed([R::MD, R::LG][c], P::menu_surface(), P::menu_border());
            let card = card.test_id(&m_id).w(px(180.0)).p(px(5.0)).shadow_lg();
            let card = card.flex_col().on_press(|_: &()| {}).child(menu_fn());
            anchor_pop(s, &aref, Align::Start, dis, card)
        };
        let pop = when(q3, q2);
        let u9 = view_if(en, || ico(Ic::ChevronDown, 13.0, P::ink3()));
        el.c3(l, u9, pop)
    }
    fn rule_chip(self, id: &str, lbl: String, active: bool, cb: impl Act) -> View {
        let (c, t) = (self.compact as usize, self.touch as usize);
        let bg = if active {
            P::selection_card_bg()
        } else {
            P::subtle()
        };
        let bdr = if active {
            P::selection_border()
        } else {
            P::line()
        };
        let fg = if active { P::ink() } else { P::ink2() };
        let fw = [MED, SB][active as usize];
        ui_pressable(id, cb)
            .min_h(px([30.0, 44.0][t]))
            .pad_xy([10.0, 11.0][c], [5.0, 6.0][c])
            .rounded(px(R::SM))
            .bg(bg)
            .bdr(bdr)
            .hover(move |st| {
                st.border_color(if active {
                    P::selection_border()
                } else {
                    P::line_strong()
                })
            })
            .center()
            .child(ui_txt(lbl, [12.0, 12.0][c], fw, fg))
    }
    fn role_btn(self, rsig: Sig<String>, can_adm: bool) -> View {
        let s = self.s;
        let q7 = (
            "invite-email-role-picker",
            "invite-email-role-menu",
            can_adm,
            self.narrow,
            IPk::EmailRole,
        );
        let q6 = move || [Ic::User, Ic::Shield][(rsig.get() == "admin") as usize];
        let q8 = move || invite_role_label(s, &rsig.get());
        let q5 = move || {
            let r = rsig.get();
            let m0 = self.opt(
                "invite-email-role-member",
                Ic::User,
                s.tr("settingsRoleMember"),
                r == "member",
                move || rsig.set("member".to_string()),
            );
            let m1 = self.opt(
                "invite-email-role-admin",
                Ic::Shield,
                s.tr("settingsRoleAdmin"),
                r == "admin",
                move || rsig.set("admin".to_string()),
            );
            view().w_full().flex_col().c2(m0, m1)
        };
        self.pop(q7, q6, q8, q5)
    }
    fn exp_btn(self, tsig: Sig<i64>) -> View {
        let s = self.s;
        let qa = (
            "invite-email-expiry-picker",
            "invite-email-expiry-menu",
            true,
            self.narrow,
            IPk::EmailExpiry,
        );
        let qb = move || invite_expiry_label(s, tsig.get());
        let q9 = move || {
            let ttl = tsig.get();
            [1_i64, 7, 30, 90]
                .into_iter()
                .fold(view().w_full().flex_col(), |m, d| {
                    let q1f = self.opt(
                        &format!("invite-email-expiry-{d}"),
                        Ic::Clock,
                        invite_expiry_label(s, d),
                        ttl == d,
                        move || tsig.set(d),
                    );
                    m.child(q1f)
                })
        };
        self.pop(qa, || Ic::Clock, qb, q9)
    }
    fn rule_drawer(
        self,
        cx: Cx,
        can_adm: bool,
        active_id: Option<String>,
        ls: (Sig<String>, Sig<i64>, Sig<i64>),
    ) -> View {
        let (lrole, lttl, lmax) = ls;
        let s = self.s;
        let role_row = dynamic(move || {
            let cur = lrole.get();
            let mut chips = ui_row(6.0).flex_wrap().child(self.rule_chip(
                "invite-link-role-member",
                s.tr("settingsRoleMember"),
                cur == "member",
                move || lrole.set("member".into()),
            ));
            if can_adm {
                chips = chips.child(self.rule_chip(
                    "invite-link-role-admin",
                    s.tr("settingsRoleAdmin"),
                    cur == "admin",
                    move || lrole.set("admin".into()),
                ));
            }
            ui_row(8.0)
                .w_full()
                .justify_between()
                .items_center()
                .c2(ui_txt(s.tr("inviteRoleLabel"), 12.0, MED, P::ink2()), chips)
        });
        let exp_row = dynamic(move || {
            let cur = lttl.get();
            let chips = [1_i64, 7, 30]
                .into_iter()
                .fold(ui_row(6.0).flex_wrap(), |r, d| {
                    r.child(self.rule_chip(
                        &format!("invite-link-expiry-{d}"),
                        invite_expiry_label(s, d),
                        cur == d,
                        move || lttl.set(d),
                    ))
                });
            ui_row(8.0).w_full().justify_between().items_center().c2(
                ui_txt(s.tr("inviteExpiryLabel"), 12.0, MED, P::ink2()),
                chips,
            )
        });
        let uses_row = dynamic(move || {
            let cur = lmax.get();
            let opts: &[i64] = if self.narrow {
                &[5, 20, 10_000]
            } else {
                &[5, 20, 100, 10_000]
            };
            let chips = opts.iter().copied().fold(ui_row(6.0).flex_wrap(), |r, u| {
                r.child(self.rule_chip(
                    &format!("invite-link-uses-{u}"),
                    invite_max_uses_label(s, u),
                    cur == u,
                    move || lmax.set(u),
                ))
            });
            ui_row(8.0).w_full().justify_between().items_center().c2(
                ui_txt(s.tr("inviteMaxUsesLabel"), 12.0, MED, P::ink2()),
                chips,
            )
        });
        let note_inp = cx.inp(
            "invite-link-note-input",
            s.invite_link_note_input,
            "inviteNotePlaceholder",
        );
        let t = self.touch as usize;
        let reset_btn = active_id.map(|iid| {
            ui_pressable("invite-reset-link-btn", move || {
                s.overlay.set(Some(AO::ConfirmResetInvite {
                    invite_id: iid.clone(),
                }));
            })
            .min_h(px([30.0, 44.0][t]))
            .pad_xy(8.0, 5.0)
            .rounded(px(R::SM))
            .hover(|st| st.bg(P::red_soft()))
            .row_c()
            .gap(px(5.0))
            .c2(
                ico(Ic::RefreshCw, 13.0, P::red()),
                ui_txt(
                    s.tr(if self.narrow {
                        "inviteResetLink"
                    } else {
                        "inviteResetCodeHint"
                    }),
                    12.0,
                    MED,
                    P::red(),
                ),
            )
        });
        // Keep the rule drawer open until `create_live_invite_with_options` succeeds
        // (`apply_created_live_invite` collapses it) and guard against re-entry while busy.
        let create_btn = dynamic(move || {
            let busy = s.invites_creating_quick.get();
            let mut b = boxed(R::SM, P::surface(), P::line_strong())
                .test_id("invite-create-custom-link")
                .role(BTN)
                .min_h(px([30.0, 44.0][t]))
                .pad_xy(12.0, 5.0)
                .center();
            b = if busy {
                b.opacity(0.65)
            } else {
                b.cursor_pointer()
                    .hov_sub()
                    .active(|st| st.opacity(0.84))
                    .on_press(move |_: &()| {
                        if s.invites_creating_quick.get_untracked() {
                            return;
                        }
                        let (r, ttl, m) = (lrole.get(), lttl.get(), lmax.get());
                        let note = Some(s.invite_link_note_input.get());
                        live_api::create_live_invite_with_options(s, r, ttl, m, note);
                    })
            };
            b.child(ui_txt(
                s.tr("inviteCreateWithRules"),
                12.0,
                MED,
                if busy { P::ink3() } else { P::ink() },
            ))
        });
        let footer = view()
            .w_full()
            .pt(px(8.0))
            .border_t_1()
            .border_color(P::line())
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .c2(reset_btn.unwrap_or_else(view), create_btn);

        boxed(R::MD, P::surface(), P::line())
            .test_id("invite-link-options-panel")
            .w_full()
            .p(px(12.0))
            .flex_col()
            .gap(px(10.0))
            .c4(role_row, exp_row, uses_row, note_inp)
            .child(footer)
    }
}
fn invite_alert_banner(msg: String, inf: bool) -> View {
    let i = inf as usize;
    let u1 = txt(msg, 12.0, [P::red(), P::ink2()][i]);
    let u0 = boxed(
        R::MD,
        [P::red_soft(), P::subtle()][i],
        [P::danger_border(), P::line()][i],
    );
    u0.w_full().pad_xy(12.0, 9.0).child(u1)
}
fn invite_email_chips_view(s: S) -> View {
    let chips = s.invite_email_chips.get();
    if chips.is_empty() {
        return view();
    }
    let w = view().w_full().pb(px(6.0)).flex_row().flex_wrap();
    let mut w = w.gap(px(6.0));
    for em in chips {
        let rm = view().role(BTN).cursor_pointer().p(px(2.0));
        let (v, erm) = (is_valid_invite_email(&em) as usize, em.clone());
        let rm = rm.on_press(move |_: &()| {
            let mut l = s.invite_email_chips.get();
            l.retain(|e| e != &erm);
            s.invite_email_chips.set(l);
            s.invite_email_banner.set(None);
        });
        let rm = rm.child(ico(Ic::Close, 13.0, P::ink3()));
        let u0 = ui_txt(em, 12.0, MED, [P::red(), P::ink()][v]);
        let pill = boxed(
            R::XS,
            [P::red_soft(), P::subtle()][v],
            [P::danger_border(), P::line()][v],
        );
        let pill = pill.pl(px(10.0)).pr(px(6.0)).py(px(4.0)).row_c();
        let pill = pill.gap(px(4.0)).c2(u0, rm);
        w = w.child(pill);
    }
    w
}
fn invite_workspace_dialog(s: S, p: VP) -> View {
    let compact = p.is_compact_overlay();
    let touch = p.is_touch || compact;
    let (c, t) = (compact as usize, touch as usize);
    let ap = signal(None);
    let cx = Cx { s, p };
    let lay = InvLay {
        s,
        ap,
        compact,
        touch,
        narrow: compact || p.width < 460.0,
        ultra: p.width < 360.0,
        rm: p.reduce_motion,
    };
    let active_tab = signal(InviteDialogTab::LinkQr);
    let qr_expanded = signal(false);
    let code_copied = signal(false);
    let (erole, ettl, show_note) = (signal("member".to_string()), signal(7_i64), signal(false));
    let (lrole, lttl, lmax) = (signal("member".to_string()), signal(7_i64), signal(20_i64));
    let ws_nm = untracked(|| s.active_workspace())
        .map_or_else(|| s.tr("workspaceFallbackName"), |w| w.name);
    let ws_initial = ws_nm
        .chars()
        .next()
        .map_or_else(|| "W".to_string(), |ch| ch.to_uppercase().to_string());
    let can_adm = my_workspace_role(s) == "owner";
    let collect_em = move || {
        let mut out = s.invite_email_chips.get();
        for ex in parse_invite_emails(&s.invite_email_input.get()) {
            if !out.iter().any(|e| e.eq_ignore_ascii_case(&ex)) {
                out.push(ex);
            }
        }
        out
    };
    let submit_em = move || {
        ap.set(None);
        let cands = collect_em();
        if cands.is_empty() {
            return;
        }
        s.invite_email_chips.set(cands.clone());
        s.invite_email_input.set(String::new());
        if let Some(bad) = cands.iter().find(|e| !is_valid_invite_email(e)) {
            s.invite_email_banner.set(Some((
                s.tr_args("inviteInvalidEmailInline", &[("email", bad)]),
                false,
            )));
            return;
        }
        let (q4, q5) = (erole.get(), ettl.get());
        let q3 = show_note.get().then(|| s.invite_email_note_input.get());
        ext::send_email_invite_with_options(s, cands, q4, q5, q3);
    };

    // 1. Crisp single-line header ("邀请成员" + single-line truncated workspace subtitle)
    let cls_b = ic_btn(
        "invite-header-close",
        px([30.0, 44.0][t]),
        [8.0, 10.0][c],
        Ic::Close,
        [16.0, 18.0][c],
        P::ink3(),
        move || s.overlay.set(None),
    );
    let ws_mini = view()
        .flex_shrink_0()
        .wh(15.0, 15.0)
        .rounded(px(4.0))
        .bg(P::ink())
        .center()
        .child(ui_txt(ws_initial, 9.5, BLD, P::surface()));
    let ws_sub = ui_row(5.0).w_full().min_w(px(0.0)).overflow_hidden().c2(
        ws_mini,
        txt(ws_nm.clone(), T::scaled(12.0, p.text_scale), P::ink3())
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .truncate(),
    );
    let h_titles = grow_col(2.0).min_w(px(0.0)).overflow_hidden().c2(
        ui_txt(
            s.tr("inviteMembers"),
            T::scaled([16.0, 16.5][c], p.text_scale),
            SB,
            P::ink(),
        )
        .truncate(),
        ws_sub,
    );
    let h_icon = icon_tile(34.0, R::MD, Ic::UserPlus, 17.0, P::ink(), false);
    let hband = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .pad4(
            [18.0, 16.0][c],
            [16.0, 14.0][c],
            [16.0, 14.0][c],
            [12.0, 10.0][c],
        )
        .c3(h_icon, h_titles, cls_b);

    // 2. Clean 2-Tab Segmented Control ("链接与扫码" | "邮箱邀请")
    let ecnt_m = computed(move || collect_em().len());
    let mk_tabs_bar = move || {
        view()
            .w_full()
            .px(px([18.0, 16.0][c]))
            .pb(px([14.0, 12.0][c]))
            .child(dynamic(move || {
                let cur = active_tab.get();
                let ecnt = ecnt_m.get();
                let mk_tab = |id: &str, tab: InviteDialogTab, ic: Ic, lbl: String, badge: usize| {
                    let is_on = cur == tab;
                    let fg = [P::ink2(), P::ink()][is_on as usize];
                    let fw = [MED, SB][is_on as usize];
                    let mut inner = ui_row(6.0).items_center().justify_center().c2(
                        ico(ic, [14.0, 15.0][c], fg),
                        ui_txt(lbl, [13.0, 14.0][c], fw, fg),
                    );
                    if badge > 0 {
                        inner = inner.child(
                            boxed(R::FULL, P::selection_card_bg(), P::selection_border())
                                .pad_xy(6.0, 1.0)
                                .child(
                                    ui_txt(badge.to_string(), 11.0, SB, P::accent()).tabular_nums(),
                                ),
                        );
                    }
                    let mut b = ui_pressable(id, move || {
                        ap.set(None);
                        qr_expanded.set(false);
                        active_tab.set(tab);
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px([34.0, 44.0][t]))
                    .rounded(px(R::SM))
                    .center()
                    .child(inner);
                    if is_on {
                        b = b
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .shadow_2xs();
                    } else {
                        b = b.bg(P::transparent()).hover(|st| st.bg(P::subtle()));
                    }
                    b
                };
                view()
                    .test_id("invite-tab-bar")
                    .w_full()
                    .p(px(3.0))
                    .rounded(px(11.0))
                    .bg(P::well())
                    .flex_row()
                    .gap(px(3.0))
                    .c2(
                        mk_tab(
                            "invite-tab-link",
                            InviteDialogTab::LinkQr,
                            Ic::Link,
                            s.tr("inviteTabLinkQr"),
                            0,
                        ),
                        mk_tab(
                            "invite-tab-email",
                            InviteDialogTab::Email,
                            Ic::Mail,
                            s.tr("inviteTabEmail"),
                            ecnt,
                        ),
                    )
            }))
    };

    // 3. Tab 1: Link & QR Panel
    let ws_for_link = ws_nm.clone();
    let mk_link_panel = move || {
        let ws_for_link = ws_for_link.clone();
        let active_inv = s
            .workspace_invites
            .get()
            .into_iter()
            .find(|i| i.is_link_invite() && i.is_valid_now() && i.has_code());
        let rules_open = s.invite_show_link_options.get();
        let lerr = s
            .invite_link_error
            .get()
            .map_or_else(view, |m| invite_alert_banner(m, false));

        if let Some(inv) = active_inv {
            let iid = inv.id.clone();
            let raw_code = inv.code.clone();
            let disp_code = format_invite_code_display(&raw_code);
            let full_url = inv.invite_url.clone();
            let short_url = display_short_invite_url(&full_url);
            let rsum = s.tr_args(
                "inviteRoleSummary",
                &[("role", &invite_role_label(s, &inv.role))],
            );
            let usum = match inv.max_uses {
                Some(m) if m < 10_000 => s.tr_args(
                    "inviteRemainingUses",
                    &[
                        ("remaining", &m.saturating_sub(inv.used_count).to_string()),
                        ("max", &m.to_string()),
                    ],
                ),
                _ => s.tr("inviteMaxUsesUnlimited"),
            };
            let meta_line = format!(
                "{rsum} \u{00B7} {usum} \u{00B7} {}",
                s.tr_args("settingsInvitesExpires", &[("date", &inv.expires_at)])
            );

            // Tap-to-copy 8-char invite code row
            let cp_code_val = disp_code.clone();
            let code_row = ui_pressable("invite-copy-code", move || {
                copy_toast(s, cp_code_val.clone(), s.tr("settingsInvitesCopied"));
                code_copied.set(true);
                crate::state::spawn_delayed(1600, move || {
                    let _ = code_copied.try_set(false);
                });
            })
            .w_full()
            .min_h(px([44.0, 50.0][c]))
            .pad_xy([12.0, 14.0][c], [8.0, 10.0][c])
            .rounded(px(R::MD))
            .bg(P::subtle())
            .bdr(P::line())
            .hover(|st| st.bg(P::well()).border_color(P::line_strong()))
            .row_btw()
            .gap(px(8.0))
            .c2(
                ui_txt(
                    disp_code.clone(),
                    if lay.ultra { 17.5 } else { [19.0, 21.0][c] },
                    SB,
                    P::ink(),
                )
                .font_family(F::MONO)
                .tabular_nums()
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .truncate()
                .test_id("invite-dialog-active-code"),
                dynamic(move || {
                    let ok = code_copied.get();
                    let fg = if ok { P::green() } else { P::ink2() };
                    boxed(R::XS, P::surface(), P::line())
                        .flex_shrink_0()
                        .pad_xy(8.0, 4.0)
                        .row_c()
                        .gap(px(4.0))
                        .c2(
                            ico(if ok { Ic::Check } else { Ic::Copy }, 12.5, fg),
                            ui_txt(
                                s.tr(if ok {
                                    "copiedShortLabel"
                                } else {
                                    "copyShortLabel"
                                }),
                                12.0,
                                MED,
                                fg,
                            ),
                        )
                }),
            );

            // Clean short URL row (strictly flex_1 + min_w(0) + overflow_hidden + truncate!)
            let url_row = boxed(R::SM, P::subtle(), P::line())
                .w_full()
                .min_h(px([36.0, 40.0][c]))
                .pad_xy([10.0, 12.0][c], [7.0, 8.0][c])
                .row_c()
                .gap(px(7.0))
                .c2(
                    view().flex_shrink_0().child(ico(Ic::Link, 14.0, P::ink3())),
                    ui_txt(short_url, 12.0, MED, P::ink2())
                        .font_family(F::MONO)
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .truncate(),
                );

            let code_hdr = ui_row(8.0).w_full().justify_between().c2(
                ui_txt(s.tr("inviteShortCodeLabel"), 11.0, MED, P::ink3()),
                ui_txt(s.tr("inviteTapToCopyHint"), 11.0, NRM, P::ink4()),
            );
            let left_col = ui_col(10.0).flex_1().min_w(px(0.0)).overflow_hidden().c2(
                ui_col(4.0).w_full().c2(code_hdr, code_row),
                if lay.narrow {
                    url_row
                } else {
                    ui_col(4.0).w_full().c2(
                        ui_txt(s.tr("inviteLinkLabel"), 11.0, MED, P::ink3()),
                        url_row,
                    )
                },
            );

            // Hero Share Card: side-by-side with inline QR tile on desktop, clean stack on mobile
            let hero_card = if lay.narrow {
                boxed(R::LG, P::surface(), P::line())
                    .test_id("invite-active-link-card")
                    .w_full()
                    .p(px(14.0))
                    .flex_col()
                    .child(left_col)
            } else {
                let qr_tile = ui_pressable("invite-show-qr", move || qr_expanded.set(true))
                    .flex_shrink_0()
                    .w(px(116.0))
                    .p(px(8.0))
                    .rounded(px(12.0))
                    .bg(P::subtle())
                    .bdr(P::line())
                    .hover(|st| st.border_color(P::line_strong()))
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(6.0))
                    .c2(
                        invite_qr_svg_view(s, full_url.clone(), 84.0, 6.0, R::SM, lay.rm),
                        ui_txt(s.tr("inviteQrScanExpand"), 11.0, MED, P::ink3()).truncate(),
                    );
                boxed(R::LG, P::surface(), P::line())
                    .test_id("invite-active-link-card")
                    .w_full()
                    .p(px(14.0))
                    .flex_row()
                    .items_stretch()
                    .gap(px(14.0))
                    .c2(left_col, qr_tile)
            };

            // Mobile inline expandable QR poster (zero modal-on-modal!)
            let mob_qr_url = full_url.clone();
            let mobile_qr_poster = view_if(lay.narrow && qr_expanded.get(), || {
                boxed(R::LG, P::surface(), P::line())
                    .test_id("invite-mobile-qr-poster")
                    .w_full()
                    .p(px(16.0))
                    .flex_col()
                    .items_center()
                    .gap(px(10.0))
                    .c2(
                        invite_qr_svg_view(s, mob_qr_url, 152.0, 10.0, R::MD, lay.rm),
                        txt(s.tr("inviteQrInlineHint"), 12.0, P::ink2()),
                    )
            });

            // 1-Line Rule Summary + Collapsible Rule Chip Drawer
            let rule_bar = ui_row(8.0).w_full().justify_between().items_center().c2(
                txt(meta_line, 12.0, P::ink3())
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .truncate(),
                ui_pressable("invite-link-options-toggle", move || {
                    s.invite_show_link_options
                        .set(!s.invite_show_link_options.get_untracked());
                })
                .flex_shrink_0()
                .min_h(px([30.0, 44.0][t]))
                .pad_xy(8.0, 4.0)
                .rounded(px(R::SM))
                .hover(|st| st.bg(P::subtle()))
                .row_c()
                .gap(px(4.0))
                .c2(
                    ui_txt(
                        s.tr(if rules_open {
                            "inviteDoneRules"
                        } else {
                            "inviteEditRules"
                        }),
                        [12.0, 13.0][c],
                        MED,
                        P::accent(),
                    ),
                    ico(
                        if rules_open {
                            Ic::ChevronUp
                        } else {
                            Ic::ChevronDown
                        },
                        13.5,
                        P::accent(),
                    ),
                ),
            );
            let rule_drawer = view_if(rules_open, || {
                lay.rule_drawer(cx, can_adm, Some(iid.clone()), (lrole, lttl, lmax))
            });

            // Single Primary CTA ("复制邀请链接") + Neutral Secondary Actions
            let cp_link_url = full_url.clone();
            let b_copy_link = lay.act(
                ("invite-copy-link", Some(Ic::Copy), V::Primary, true, false),
                s.tr("inviteCopyInviteLink"),
                move || copy_toast(s, cp_link_url.clone(), s.tr("nshToastCopiedInvite")),
            );
            let sh_ws = ws_for_link.clone();
            let sh_url = full_url.clone();
            let sh_code = disp_code.clone();
            let share_cb = move || {
                let ws_l = s.tr_args("inviteToWorkspace", &[("name", &sh_ws)]);
                let payload = format!(
                    "{ws_l}\n{sh_url}\n{}: {sh_code}",
                    s.tr("settingsInvitesTitle"),
                );
                copy_toast(s, payload, s.tr("inviteShareTextCopied"));
            };
            let actions = if lay.narrow {
                let qr_open = qr_expanded.get();
                let b_mob_qr = lay.act(
                    (
                        "invite-show-qr",
                        Some(Ic::QrCode),
                        V::Secondary,
                        true,
                        false,
                    ),
                    s.tr(if qr_open {
                        "inviteHideQr"
                    } else {
                        "inviteFaceToFaceQr"
                    }),
                    move || qr_expanded.set(!qr_expanded.get_untracked()),
                );
                let b_mob_share = lay.act(
                    (
                        "invite-copy-share",
                        Some(Ic::Share),
                        V::Secondary,
                        true,
                        false,
                    ),
                    s.tr("inviteShareShort"),
                    share_cb,
                );
                let pair = if lay.ultra {
                    ui_col(8.0).w_full().c2(b_mob_qr, b_mob_share)
                } else {
                    half_pair(b_mob_qr, b_mob_share)
                };
                ui_col(8.0).w_full().c2(b_copy_link, pair)
            } else {
                let b_share = lay.act(
                    (
                        "invite-copy-share",
                        Some(Ic::Share),
                        V::Secondary,
                        false,
                        false,
                    ),
                    s.tr("inviteCopyShareText"),
                    share_cb,
                );
                ui_row(8.0)
                    .w_full()
                    .c2(view().flex_1().min_w(px(0.0)).child(b_copy_link), b_share)
            };

            ui_col(12.0)
                .w_full()
                .c4(hero_card, mobile_qr_poster, rule_bar, rule_drawer)
                .c2(actions, lerr)
        } else {
            let empty_card = boxed(R::LG, P::surface(), P::line())
                .test_id("invite-empty-link-card")
                .w_full()
                .p(px(16.0))
                .flex_col()
                .gap(px(12.0))
                .c2(
                    ui_row(12.0).w_full().c2(
                        icon_tile(36.0, R::SM, Ic::Link, 16.0, P::ink2(), true),
                        flex1().child(txt(s.tr("inviteQuickShareEmpty"), 13.0, P::ink2())),
                    ),
                    dynamic(move || {
                        let busy = s.invites_creating_quick.get();
                        lay.act(
                            (
                                "invite-generate-new",
                                Some(Ic::Link),
                                V::Primary,
                                true,
                                busy,
                            ),
                            s.tr("inviteGenerateLink"),
                            move || {
                                if s.invites_creating_quick.get_untracked() {
                                    return;
                                }
                                let (r, ttl, m) = (lrole.get(), lttl.get(), lmax.get());
                                let note = Some(s.invite_link_note_input.get());
                                live_api::create_live_invite_with_options(s, r, ttl, m, note);
                            },
                        )
                    }),
                );
            let empty_rule_bar = ui_row(8.0).w_full().justify_end().items_center().child(
                ui_pressable("invite-link-options-toggle", move || {
                    s.invite_show_link_options
                        .set(!s.invite_show_link_options.get_untracked());
                })
                .flex_shrink_0()
                .min_h(px([30.0, 44.0][t]))
                .pad_xy(8.0, 4.0)
                .rounded(px(R::SM))
                .hover(|st| st.bg(P::subtle()))
                .row_c()
                .gap(px(4.0))
                .c2(
                    ui_txt(
                        s.tr(if rules_open {
                            "inviteDoneRules"
                        } else {
                            "inviteEditRules"
                        }),
                        [12.0, 13.0][c],
                        MED,
                        P::accent(),
                    ),
                    ico(
                        if rules_open {
                            Ic::ChevronUp
                        } else {
                            Ic::ChevronDown
                        },
                        13.5,
                        P::accent(),
                    ),
                ),
            );
            let rule_drawer = view_if(rules_open, || {
                lay.rule_drawer(cx, can_adm, None, (lrole, lttl, lmax))
            });
            ui_col(12.0)
                .w_full()
                .c4(empty_card, empty_rule_bar, rule_drawer, lerr)
        }
    };

    // 4. Tab 2: Email Invite Panel (Spacious, Calm, Single Primary CTA)
    let ws_for_email = ws_nm.clone();
    let mk_email_panel = move || {
        let einp_ref = element_ref();
        let einp = input()
            .test_id("invite-email-input")
            .element_ref(&einp_ref)
            .auto_correct(false)
            .cursor(Cursor::Text)
            .w_full()
            .min_h(px([36.0, 40.0][c]))
            .text_size(px([13.0, 14.0][c]))
            .text_color(P::ink())
            .placeholder(s.tr("inviteByEmailHint"))
            .value(move || s.invite_email_input.get())
            .on_change(move |val: &str| {
                if val.ends_with(&INVITE_SEPS[..]) {
                    let ps = parse_invite_emails(val);
                    if !ps.is_empty() {
                        let mut l = s.invite_email_chips.get();
                        for it in ps {
                            if !l.iter().any(|e| e.eq_ignore_ascii_case(&it)) {
                                l.push(it);
                            }
                        }
                        s.invite_email_chips.set(l);
                        s.invite_email_input.set(String::new());
                        s.invite_email_banner.set(None);
                        return;
                    }
                }
                s.invite_email_input.set(val.to_string());
                s.invite_email_banner.set(None);
            });
        let ebox = boxed(R::MD, P::surface(), P::line_strong())
            .w_full()
            .min_h(px([86.0, 92.0][c]))
            .pad_xy(12.0, 10.0)
            .cursor(Cursor::Text)
            .on_press(move |_: &()| einp_ref.focus())
            .flex_col()
            .c2(dynamic(move || invite_email_chips_view(s)), einp);
        let erb = lay.role_btn(erole, can_adm);
        let eeb = lay.exp_btn(ettl);
        let note_toggle = dynamic(move || {
            let open = show_note.get();
            ui_pressable("invite-email-note-toggle", move || {
                show_note.set(!show_note.get_untracked());
            })
            .min_h(px([34.0, 44.0][t]))
            .pad_xy(8.0, 4.0)
            .rounded(px(R::SM))
            .hov_sub()
            .row_c()
            .child(ui_txt(
                s.tr(if open {
                    "inviteHideNoteToggle"
                } else {
                    "inviteAddNoteToggle"
                }),
                [12.0, 13.0][c],
                MED,
                P::ink2(),
            ))
        });
        let email_opts_row = if lay.narrow {
            ui_col(8.0).w_full().c2(half_pair(erb, eeb), note_toggle)
        } else {
            ui_row(8.0)
                .w_full()
                .justify_between()
                .items_center()
                .c2(ui_row(8.0).c2(erb, eeb), note_toggle)
        };
        let enote = when(
            move || show_note.get(),
            move || {
                cx.inp(
                    "invite-email-note-input",
                    s.invite_email_note_input,
                    "inviteByEmailNoteHint",
                )
            },
        );
        let email_helper = txt(
            s.tr_args("inviteEmailHelper", &[("name", &ws_for_email)]),
            12.0,
            P::ink3(),
        );
        let esend = dynamic(move || {
            let n = ecnt_m.get();
            let lbl = if n > 1 {
                s.tr_args("inviteSendCountAction", &[("count", &n.to_string())])
            } else {
                s.tr("inviteSendAction")
            };
            lay.act(
                (
                    "invite-send-email-btn",
                    Some(Ic::Mail),
                    V::Primary,
                    true,
                    n == 0,
                ),
                lbl,
                submit_em,
            )
        });
        let ebanner = dynamic(move || {
            s.invite_email_banner
                .get()
                .map_or_else(view, |(m, i)| invite_alert_banner(m, i))
        });
        ui_col(12.0)
            .w_full()
            .c4(ebox, email_opts_row, enote, email_helper)
            .c2(esend, ebanner)
    };

    // 5. Desktop In-Dialog Enlarged QR View (replaces body cleanly, zero second modal stack!)
    let ws_for_qr = ws_nm.clone();
    let mk_desktop_qr_view = move || {
        let Some(inv) = s
            .workspace_invites
            .get()
            .into_iter()
            .find(|i| i.is_link_invite() && i.is_valid_now() && i.has_code())
        else {
            return view();
        };
        let disp_code = format_invite_code_display(&inv.code);
        let full_url = inv.invite_url.clone();
        let rsum = s.tr_args(
            "inviteRoleSummary",
            &[("role", &invite_role_label(s, &inv.role))],
        );
        let usum = match inv.max_uses {
            Some(m) if m < 10_000 => s.tr_args(
                "inviteRemainingUses",
                &[
                    ("remaining", &m.saturating_sub(inv.used_count).to_string()),
                    ("max", &m.to_string()),
                ],
            ),
            _ => s.tr("inviteMaxUsesUnlimited"),
        };
        let meta = format!(
            "{rsum} \u{00B7} {usum} \u{00B7} {}",
            s.tr_args("settingsInvitesExpires", &[("date", &inv.expires_at)])
        );
        let cp_u = full_url.clone();
        ui_col(12.0)
            .test_id("invite-qr-enlarge-view")
            .w_full()
            .items_center()
            .py(px(6.0))
            .c4(
                ui_txt(
                    s.tr_args("inviteQrTitle", &[("name", &ws_for_qr)]),
                    14.0,
                    SB,
                    P::ink(),
                )
                .truncate(),
                invite_qr_svg_view(s, full_url, 176.0, 12.0, R::LG, lay.rm),
                ui_txt(disp_code, 18.0, SB, P::ink())
                    .font_family(F::MONO)
                    .tabular_nums(),
                txt(meta, 12.0, P::ink3()),
            )
            .child(ui_row(8.0).mt(px(4.0)).c2(
                lay.act(
                    (
                        "invite-qr-back",
                        Some(Ic::ArrowLeft),
                        V::Secondary,
                        false,
                        false,
                    ),
                    s.tr("inviteBackAction"),
                    move || qr_expanded.set(false),
                ),
                lay.act(
                    (
                        "invite-qr-copy-link",
                        Some(Ic::Copy),
                        V::Primary,
                        false,
                        false,
                    ),
                    s.tr("inviteCopyInviteLink"),
                    move || copy_toast(s, cp_u.clone(), s.tr("nshToastCopiedInvite")),
                ),
            ))
    };

    let active_body = view()
        .w_full()
        .px(px([18.0, 16.0][c]))
        .pb(px([18.0, 16.0][c]))
        .flex_col()
        .child(dynamic(move || {
            if !lay.narrow && qr_expanded.get() {
                let has_active_link = s.workspace_invites.with(|all| {
                    all.iter()
                        .any(|i| i.is_link_invite() && i.is_valid_now() && i.has_code())
                });
                if has_active_link {
                    return mk_desktop_qr_view();
                }
                qr_expanded.set(false);
            }
            match active_tab.get() {
                InviteDialogTab::LinkQr => mk_link_panel(),
                InviteDialogTab::Email => mk_email_panel(),
            }
        }));

    // 6. Quiet Desktop-Only Footer (ESC hint on pointer devices + "管理历史邀请")
    let ft = view_if(!compact, || {
        let left = if p.is_touch {
            view()
        } else {
            let esc = boxed(R::XS, P::surface(), P::line_strong())
                .pad_xy(5.5, 2.0)
                .child(ui_txt("ESC", 10.0, SB, P::ink2()).tabular_nums());
            ui_row(6.0).c2(esc, txt(s.tr("close"), 11.0, P::ink3()))
        };
        let right = ui_pressable("invite-manage-history", move || {
            batch(|| {
                s.overlay.set(None);
                s.invites_drawer_expanded.set(true);
                s.open_settings_section_direct(crate::state::SettingsSection::Members);
            });
        })
        .min_h(px([28.0, 44.0][t]))
        .pad_xy(6.0, 4.0)
        .rounded(px(R::XS))
        .hov_sub()
        .row_c()
        .gap(px(4.0))
        .c2(
            ui_txt(s.tr("inviteManageRecords"), 12.0, MED, P::ink2()),
            ico(Ic::ChevronRight, 13.0, P::ink3()),
        );
        ui_row(0.0)
            .w_full()
            .pad_xy(18.0, 10.0)
            .bg(P::subtle())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .c2(left, right)
    });

    let bmh = if lay.ultra { 480.0 } else { [540.0, 560.0][c] };
    let win_h = untracked(window).height.0;
    let short_landscape =
        s.viewport_flags_memo.get_untracked().is_touch_or_compact && win_h > 0.0 && win_h <= 500.0;
    let card = boxed([R::LG, 20.0][c], P::menu_surface(), P::line())
        .test_id("dialog-invite-workspace")
        .relative()
        .w_full()
        .max_w(px([484.0, 368.0][c]))
        .max_h(relative(if short_landscape { 1.0 } else { 0.92 }))
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {});
    let tabs_shown = when(move || lay.narrow || !qr_expanded.get(), mk_tabs_bar);
    let card = if short_landscape {
        card.child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(
                    view()
                        .w_full()
                        .flex_col()
                        .c4(hband, tabs_shown, active_body, ft),
                ),
        )
    } else {
        let ut = scroll()
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .max_h(px(bmh))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(active_body);
        card.c4(hband, tabs_shown, ut, ft)
    };
    let card = enter_dialog(card.relative(), p.reduce_motion);
    let scrim = fade_backdrop(
        abs0()
            .test_id("dialog-invite-workspace-scrim")
            .bg(P::backdrop())
            .on_press(move |_: &()| s.overlay.set(None)),
        p.reduce_motion,
    );
    let uu = abs0()
        .test_id("dialog-invite-workspace-backdrop")
        .pt(move || {
            px(s.viewport_chrome_memo
                .get()
                .dialog_top_inset([20.0, 12.0][c]))
        })
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            if kb > 0.0 {
                px(12.0 + kb)
            } else if compact {
                let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
                px(16.0 + sb)
            } else {
                px(24.0)
            }
        });
    uu.pl(move || px([20.0, 12.0][c] + s.viewport_chrome_memo.get().safe_left))
        .pr(move || px([20.0, 12.0][c] + s.viewport_chrome_memo.get().safe_right))
        .center()
        .c2(scrim, card)
}

fn export_radio_card(
    id: &str,
    selected: bool,
    title: &str,
    desc: &str,
    on_press: impl Fn() + 'static,
) -> View {
    let sel = selected as usize;
    let rd = view()
        .flex_shrink_0()
        .wh(18.0, 18.0)
        .mt(px(2.0))
        .rounded(px(R::FULL))
        .border_1()
        .bg([P::surface(), P::brand_surface()][sel])
        .border_color([P::line_strong(), P::brand_surface()][sel])
        .center();
    let rd = if selected {
        rd.child(view().wh(6.0, 6.0).rounded(px(R::FULL)).bg(P::surface()))
    } else {
        rd
    };
    let text_col = grow_col(2.0)
        .min_w(px(0.0))
        .child(ui_txt(title.to_string(), T::BODY_DESKTOP, SB, P::ink()))
        .child(txt(desc.to_string(), T::CAPTION, P::ink3()));
    ui_pressable(id, on_press)
        .w_full()
        .pad_xy(14.0, 12.0)
        .rounded(px(R::MD))
        .bg([P::subtle(), P::selection_card_bg()][sel])
        .border_1()
        .border_color([P::line(), P::selection_border()][sel])
        .hover(move |s| s.border_color([P::line_strong(), P::selection_border()][sel]))
        .active(|s| s.opacity(0.86))
        .flex_row()
        .items_start()
        .gap(px(12.0))
        .c2(rd, text_col)
}

fn export_toggle_row(id: &str, title: String, sub: Option<String>, sig: Signal<bool>) -> View {
    let sw = view()
        .flex_shrink_0()
        .child(oarchat_switch_visual(&format!("{id}-sw"), sig));
    let mut l = grow_col(2.0)
        .min_w(px(0.0))
        .child(ui_txt(title, T::SUBHEAD, MED, P::ink()));
    if let Some(s) = sub {
        l = l.child(txt(s, T::MICRO, P::ink3()));
    }
    ui_pressable(id, move || sig.set(!sig.get()))
        .role(AccessibilityRole::Switch)
        .w_full()
        .pad_xy(14.0, 10.0)
        .hover(|s| s.bg(P::subtle()))
        .active(|s| s.opacity(1.0).bg(row_press_wash()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .c2(l, sw)
}

fn overlay_create_workspace_export(cx: Cx, preset_public: bool) -> View {
    let (s, p) = (cx.s, cx.p);
    let is_owner = my_workspace_role(s) == "owner";
    let scope = signal(if preset_public || !is_owner {
        "workspace_public".to_string()
    } else {
        "workspace_migration".to_string()
    });
    let format = signal("oarchat".to_string());
    let range = signal(0i32); // 0 = all, 90, 30
    let inc_att = signal(true);
    s.new_export_passphrase_input.set(String::new());

    let mode_cards = dynamic(move || {
        let cur = scope.get();
        let mut col = ui_col(8.0).w_full();
        if is_owner {
            col = col.child(export_radio_card(
                "dlg-export-mode-migration",
                cur == "workspace_migration",
                s.t("exportModeMigrationTitle"),
                s.t("exportModeMigrationSub"),
                move || scope.set("workspace_migration".into()),
            ));
        }
        col.child(export_radio_card(
            "dlg-export-mode-public",
            cur == "workspace_public",
            s.t("exportModePublicTitle"),
            s.t("exportModePublicSub"),
            move || scope.set("workspace_public".into()),
        ))
    });

    let format_cards = dynamic(move || {
        let cur = format.get();
        ui_col(6.0)
            .w_full()
            .child(ui_txt(
                s.t("exportDialogFormatLabel"),
                T::CAPTION,
                SB,
                P::ink2(),
            ))
            .child(
                ui_col(8.0)
                    .w_full()
                    .child(export_radio_card(
                        "dlg-export-format-oarchat",
                        cur != "slack_zip",
                        s.t("exportFormatOarChatTitle"),
                        s.t("exportFormatOarChatSub"),
                        move || format.set("oarchat".into()),
                    ))
                    .child(export_radio_card(
                        "dlg-export-format-slack-zip",
                        cur == "slack_zip",
                        s.t("exportFormatSlackZipTitle"),
                        s.t("exportFormatSlackZipSub"),
                        move || format.set("slack_zip".into()),
                    )),
            )
    });

    let ranges = dynamic(move || {
        let cur = range.get();
        let chip = |id: &str, val: i32, lk: &'static str| {
            let sel = signal(cur == val);
            oarchat_filter_chip(id, s.t(lk), sel, p, move || range.set(val))
        };
        let row = ui_row(8.0)
            .flex_wrap()
            .child(chip("dlg-export-range-all", 0, "exportRangeAll"))
            .child(chip("dlg-export-range-90d", 90, "exportRange90d"))
            .child(chip("dlg-export-range-30d", 30, "exportRange30d"));
        ui_col(6.0)
            .w_full()
            .child(ui_txt(
                s.t("exportDialogRangeLabel"),
                T::CAPTION,
                SB,
                P::ink2(),
            ))
            .child(row)
    });

    let att_card = boxed(R::MD, P::subtle(), P::line())
        .w_full()
        .child(export_toggle_row(
            "dlg-export-attach",
            s.tr("exportDialogAttachTitle"),
            Some(s.tr("exportDialogAttachSub")),
            inc_att,
        ));

    let pass_box = when(
        move || is_owner && scope.get() == "workspace_migration" && format.get() != "slack_zip",
        move || {
            ui_col(6.0)
                .w_full()
                .child(ui_txt(
                    s.t("exportDialogPassLabel"),
                    T::CAPTION,
                    SB,
                    P::ink2(),
                ))
                .child(oarchat_input(
                    "dlg-export-passphrase",
                    s.new_export_passphrase_input,
                    s.t("exportDialogPassPlaceholder"),
                    p,
                    true,
                ))
        },
    );

    let body = ui_col(12.0)
        .w_full()
        .child(mode_cards)
        .child(format_cards)
        .child(ranges)
        .child(att_card)
        .child(pass_box)
        .child(txt(s.t("exportModesFootnote"), T::MICRO, P::ink3()));

    let ft = cx.pair(
        "dlg-export-cancel",
        "cancel",
        "dlg-export-submit",
        "exportDialogSubmit",
        move || {
            let sc = scope.get();
            let fmt = format.get();
            let rd = match range.get() {
                0 => None,
                d => Some(d),
            };
            let pass = s.new_export_passphrase_input.get();
            let allow_pass = is_owner && sc == "workspace_migration" && fmt != "slack_zip";
            s.new_export_passphrase_input.set(String::new());
            s.overlay.set(None);
            ext::create_workspace_export(
                s,
                sc,
                (fmt == "slack_zip").then_some(fmt),
                rd,
                inc_att.get(),
                (allow_pass && !pass.trim().is_empty()).then_some(pass),
            );
        },
    );
    cx.dlg(
        "dialog-workspace-export",
        "exportDialogTitle",
        "exportDialogSub",
        body,
        ft,
    )
}

fn overlay_export_channel(cx: Cx, channel_id: Uuid, name: String) -> View {
    let (s, p) = (cx.s, cx.p);
    let fmt = signal("markdown".to_string());
    let range = signal(0i32);
    let inc_att = signal(true);

    let fmt_cards = dynamic(move || {
        let cur = fmt.get();
        let r1 = export_radio_card(
            "dlg-ch-export-md",
            cur == "markdown",
            s.t("exportFmtMdTitle"),
            s.t("exportFmtMdSub"),
            move || fmt.set("markdown".into()),
        );
        let r2 = export_radio_card(
            "dlg-ch-export-html",
            cur == "html",
            s.t("exportFmtHtmlTitle"),
            s.t("exportFmtHtmlSub"),
            move || fmt.set("html".into()),
        );
        let r3 = export_radio_card(
            "dlg-ch-export-jsonl",
            cur == "jsonl",
            s.t("exportFmtJsonlTitle"),
            s.t("exportFmtJsonlSub"),
            move || fmt.set("jsonl".into()),
        );
        ui_col(8.0).w_full().c3(r1, r2, r3)
    });

    let ranges = dynamic(move || {
        let cur = range.get();
        let chip = |id: &str, val: i32, lk: &'static str| {
            let sel = signal(cur == val);
            oarchat_filter_chip(id, s.t(lk), sel, p, move || range.set(val))
        };
        let row = ui_row(8.0)
            .flex_wrap()
            .child(chip("dlg-ch-range-all", 0, "exportRangeAll"))
            .child(chip("dlg-ch-range-30d", 30, "exportRange30d"))
            .child(chip("dlg-ch-range-7d", 7, "exportRange7d"));
        ui_col(6.0)
            .w_full()
            .child(ui_txt(
                s.t("exportDialogRangeLabel"),
                T::CAPTION,
                SB,
                P::ink2(),
            ))
            .child(row)
    });

    let att_card = boxed(R::MD, P::subtle(), P::line())
        .w_full()
        .child(export_toggle_row(
            "dlg-ch-export-attach",
            s.tr("exportDialogAttachTitle"),
            None,
            inc_att,
        ));

    let body = ui_col(12.0)
        .w_full()
        .child(fmt_cards)
        .child(ranges)
        .child(att_card);

    let is_dm = s.channels.with_untracked(|cs| {
        cs.iter()
            .find(|c| c.id == channel_id)
            .is_some_and(|c| c.kind == "dm")
    });
    let ch_name = name.clone();
    let ft = cx.pair(
        "dlg-ch-export-cancel",
        "cancel",
        "dlg-ch-export-submit",
        if is_dm {
            "dmExportSubmit"
        } else {
            "exportChannelSubmit"
        },
        move || {
            let rd = match range.get() {
                0 => None,
                d => Some(d),
            };
            s.overlay.set(None);
            ext::create_channel_export(
                s,
                channel_id,
                ch_name.clone(),
                fmt.get(),
                rd,
                inc_att.get(),
            );
        },
    );
    let ttl = s.tr_args(
        if is_dm {
            "dmExportTitle"
        } else {
            "exportChannelTitle"
        },
        &[("name", &name)],
    );
    oarchat_dialog_dismissible(
        "dialog-channel-export",
        &ttl,
        Some(s.t(if is_dm {
            "dmExportSub"
        } else {
            "exportChannelSub"
        })),
        p,
        || true,
        move || s.overlay.set(None),
        body,
        ft,
    )
}

fn overlay_request_personal_export(cx: Cx) -> View {
    let (s, p) = (cx.s, cx.p);
    let fmt = signal("zip_html_jsonl".to_string());
    let inc_msgs = signal(true);
    let inc_files = signal(true);
    let inc_prof = signal(true);

    let toggles = boxed(R::MD, P::surface(), P::line())
        .w_full()
        .overflow_hidden()
        .flex_col()
        .py(px(4.0))
        .gap(px(4.0))
        .child(export_toggle_row(
            "dlg-gdpr-msgs",
            s.tr("exportPersonalIncMsgs"),
            None,
            inc_msgs,
        ))
        .child(export_toggle_row(
            "dlg-gdpr-files",
            s.tr("exportPersonalIncFiles"),
            None,
            inc_files,
        ))
        .child(export_toggle_row(
            "dlg-gdpr-profile",
            s.tr("exportPersonalIncProfile"),
            None,
            inc_prof,
        ));

    let fmts = dynamic(move || {
        let cur = fmt.get();
        let chip = |id: &str, val: &'static str, lk: &'static str| {
            let sel = signal(cur == val);
            oarchat_filter_chip(id, s.t(lk), sel, p, move || fmt.set(val.into()))
        };
        let row = ui_row(8.0)
            .flex_wrap()
            .child(chip(
                "dlg-gdpr-fmt-html",
                "zip_html_jsonl",
                "exportPersonalFmtHtmlJson",
            ))
            .child(chip(
                "dlg-gdpr-fmt-md",
                "markdown",
                "exportPersonalFmtMdJson",
            ))
            .child(chip("dlg-gdpr-fmt-json", "json", "exportPersonalFmtJson"));
        ui_col(6.0)
            .w_full()
            .child(ui_txt(s.t("exportModesSection"), T::CAPTION, SB, P::ink2()))
            .child(row)
    });

    let body = ui_col(12.0).w_full().child(toggles).child(fmts);
    let ft = cx.pair(
        "dlg-gdpr-cancel",
        "cancel",
        "dlg-gdpr-submit",
        "exportPersonalSubmit",
        move || {
            let (m, f, pr) = (inc_msgs.get(), inc_files.get(), inc_prof.get());
            if !m && !f && !pr {
                inc_prof.set(true);
            }
            s.overlay.set(None);
            ext::create_personal_export(
                s,
                fmt.get(),
                inc_msgs.get(),
                inc_files.get(),
                inc_prof.get(),
            );
        },
    );
    cx.dlg(
        "dialog-personal-export",
        "exportPersonalTitle",
        "exportPersonalSub",
        body,
        ft,
    )
}

fn overlay_siem_token_created(cx: Cx, ws_id: Uuid, name: String, token: String) -> View {
    let (s, p) = (cx.s, cx.p);
    let base_url = s.api_base_url.get_untracked();
    let curl_cmd = crate::settings::build_siem_stream_curl_command(&base_url, ws_id, &token);
    let tok_lbl = s.tr_args("siemCreatedTokenLabel", &[("name", &name)]);
    let tok_box = boxed(R::MD, P::subtle(), P::line_strong())
        .w_full()
        .overflow_hidden()
        .pad_xy(12.0, 10.0)
        .child(
            ui_txt(token.clone(), T::CAPTION, SB, P::ink())
                .font_family(F::MONO)
                .selectable(true),
        );
    let curl_box = boxed(R::MD, P::subtle(), P::line())
        .w_full()
        .overflow_hidden()
        .pad_xy(12.0, 10.0)
        .child(
            txt(curl_cmd.clone(), T::MICRO, P::ink2())
                .font_family(F::MONO)
                .selectable(true),
        );
    let body = ui_col(12.0)
        .w_full()
        .child(
            ui_col(6.0)
                .w_full()
                .child(ui_txt(tok_lbl, T::CAPTION, SB, P::ink2()))
                .child(tok_box),
        )
        .child(
            ui_col(6.0)
                .w_full()
                .child(ui_txt(
                    s.t("siemCreatedCurlLabel"),
                    T::CAPTION,
                    SB,
                    P::ink2(),
                ))
                .child(curl_box),
        );

    let tok_copy = token;
    let curl_copy = curl_cmd;
    // Explicit secondary manual close button prevents any clipboard-failure soft-lock
    // while keeping the dialog backdrop & header X locked against accidental dismissal (H4).
    let b_close = oarchat_button("siem-created-close", s.t("close"), V::Ghost, p, move || {
        s.close_overlay();
    });
    let b_curl = oarchat_button(
        "siem-created-copy-curl",
        s.t("siemCopyCmdBtn"),
        V::Secondary,
        p,
        move || {
            s.copy_text_with_toast(curl_copy.clone(), s.tr("siemCopiedCmdToast"));
        },
    );
    let b_done = oarchat_button(
        "siem-created-copy-close",
        s.t("siemCreatedCopyTokenBtn"),
        V::Primary,
        p,
        move || {
            let write = set_clipboard_text(tok_copy.clone());
            crate::live_api::spawn_app(async move {
                // Verify clipboard write succeeds BEFORE auto-closing; on failure, keep open
                // so the user can copy manually and dismiss via `siem-created-close`.
                if matches!(write.await, ClipboardWrite::Failed) {
                    s.toast_err("toastCopyFailed");
                } else {
                    s.close_overlay_if(|ov| matches!(ov, AO::SiemTokenCreated { .. }));
                    s.toast_ok("siemCreatedToast");
                }
            });
        },
    );
    let ft = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .justify_end()
        .c3(b_close, b_curl, b_done);
    cx.dlg_locked(
        "dialog-siem-token-created",
        "siemCreatedDialogTitle",
        "siemCreatedDialogSub",
        body,
        ft,
    )
}

fn import_platform_label_key(src: &str) -> &'static str {
    match src {
        "mattermost" => "importSrcMattermostName",
        "zulip" => "importSrcZulipName",
        "rocketchat" => "importSrcRocketChatName",
        "discord" => "importSrcDiscordName",
        "oarchat" => "importSrcOarChatName",
        _ => "importSrcSlackName",
    }
}

fn import_platform_format_key(src: &str) -> &'static str {
    match src {
        "mattermost" => "importSrcMattermostFormats",
        "zulip" => "importSrcZulipFormats",
        "rocketchat" => "importSrcRocketChatFormats",
        "discord" => "importSrcDiscordFormats",
        "oarchat" => "importSrcOarChatFormats",
        _ => "importSrcSlackFormats",
    }
}

fn import_wizard_stage_key(stage: &str) -> &'static str {
    match stage {
        "parsing" | "validating" => "importStageValidating",
        "mapping_users" | "members" => "importStageMembers",
        "creating_channels" | "channels" => "importStageChannels",
        "writing_messages" | "messages" => "importStageMessages",
        "syncing_files" | "files" => "importStageFiles",
        "failed" => "importStatusFailed",
        "canceled" => "importStatusCanceled",
        "rolled_back" => "importStatusRolledBack",
        _ => "importStageDone",
    }
}

fn overlay_import_wizard(cx: Cx, initial_source: String) -> View {
    let (s, p) = (cx.s, cx.p);
    let is_owner = my_workspace_role(s) == "owner";
    let init_eff = if !is_owner && initial_source == "oarchat" {
        "slack".to_string()
    } else {
        initial_source
    };
    let active_src = signal(init_eff);
    let preview_tab = signal("channels".to_string()); // "channels" | "members" | "options"
    let visible_ch_limit = signal(80usize);
    let visible_mem_limit = signal(80usize);

    let stepper = dynamic(move || {
        let step = s.import_wizard_step.get();
        let mk_step = |num: u8, lk: &'static str| {
            let done = step > num;
            let cur = step == num;
            let dot = if done {
                ico(Ic::CheckCircle, 14.0, P::green())
            } else {
                view()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(if cur {
                        P::brand_surface()
                    } else {
                        P::line_strong()
                    })
            };
            let lbl = if cur {
                ui_txt(s.t(lk), T::CAPTION, SB, P::ink())
            } else if done {
                ui_txt(s.t(lk), T::CAPTION, MED, P::green())
            } else {
                txt(s.t(lk), T::CAPTION, P::ink3())
            };
            ui_row(6.0).child(dot).child(lbl)
        };
        boxed(R::MD, P::subtle(), P::line())
            .w_full()
            .pad_xy(12.0, 9.0)
            .flex_row()
            .items_center()
            .justify_between()
            .flex_wrap()
            .gap(px(8.0))
            .child(mk_step(1, "importStep1Label"))
            .child(mk_step(2, "importStep2Label"))
            .child(mk_step(3, "importStep3Label"))
    });

    let step_body = dynamic(move || {
        let step = s.import_wizard_step.get();
        if step == 1 {
            let cur_src = active_src.get();
            let loading = s.import_wizard_loading.get();
            let mut chips = ui_row(6.0).flex_wrap();
            for src in [
                "slack",
                "mattermost",
                "zulip",
                "rocketchat",
                "discord",
                "oarchat",
            ] {
                if src == "oarchat" && !is_owner {
                    continue;
                }
                let sel = signal(cur_src == src);
                let id = format!("wiz-src-{src}");
                chips = chips.child(oarchat_filter_chip(
                    &id,
                    s.t(import_platform_label_key(src)),
                    sel,
                    p,
                    move || {
                        active_src.set(src.to_string());
                        s.import_selected_source.set(src.to_string());
                    },
                ));
            }

            let src_pick = cur_src.clone();
            let upload_btn = oarchat_button(
                "wiz-choose-file-btn",
                s.t(if s.is_live_connected_untracked() {
                    "importUploadChooseBtn"
                } else {
                    "importUploadDemoBtn"
                }),
                V::Primary,
                p,
                move || {
                    if !s.import_wizard_loading.get_untracked() {
                        ext::pick_and_upload_import_archive(s, src_pick.clone());
                    }
                },
            );

            let drop_inner = if loading {
                ui_col(8.0)
                    .w_full()
                    .items_center()
                    .child(ico(Ic::RefreshCw, 18.0, P::accent()))
                    .child(ui_txt(
                        s.t("importUploadingLabel"),
                        T::SUBHEAD,
                        MED,
                        P::ink(),
                    ))
            } else {
                ui_col(8.0)
                    .w_full()
                    .items_center()
                    .child(ui_txt(
                        s.t("importUploadDropTitle"),
                        T::SUBHEAD,
                        SB,
                        P::ink(),
                    ))
                    .child(
                        txt(
                            s.t(import_platform_format_key(&cur_src)),
                            T::MICRO,
                            P::ink2(),
                        )
                        .font_family(F::MONO),
                    )
                    .child(txt(s.t("importUploadDropSub"), T::CAPTION, P::ink3()))
                    .child(view().mt(px(4.0)).child(upload_btn))
            };
            let dropzone = boxed(R::MD, P::subtle(), P::line())
                .w_full()
                .pad_xy(16.0, 16.0)
                .child(drop_inner);

            // Dynamic platform-specific context panel
            let ctx_panel = match cur_src.as_str() {
                "slack" => ui_col(6.0)
                    .w_full()
                    .child(ui_txt(
                        s.t("importSlackTokenLabel"),
                        T::CAPTION,
                        SB,
                        P::ink2(),
                    ))
                    .child(oarchat_input(
                        "wiz-slack-token-input",
                        s.import_slack_token_input,
                        s.t("importSlackTokenPlaceholder"),
                        p,
                        true,
                    ))
                    .child(txt(s.t("importSlackTokenNote"), T::MICRO, P::ink3())),
                "zulip" => {
                    let zm = s.import_zulip_topic_mode.get();
                    ui_col(8.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("importZulipModeLabel"),
                            T::CAPTION,
                            SB,
                            P::ink2(),
                        ))
                        .child(export_radio_card(
                            "wiz-zulip-mode-thread",
                            zm != "flat",
                            s.t("importZulipModeThread"),
                            s.t("importSrcZulipDesc"),
                            move || s.import_zulip_topic_mode.set("thread".into()),
                        ))
                        .child(export_radio_card(
                            "wiz-zulip-mode-flat",
                            zm == "flat",
                            s.t("importZulipModeFlat"),
                            s.t("importSrcZulipFormats"),
                            move || s.import_zulip_topic_mode.set("flat".into()),
                        ))
                }
                "oarchat" => ui_col(6.0)
                    .w_full()
                    .child(ui_txt(
                        s.t("importPassphraseLabel"),
                        T::CAPTION,
                        SB,
                        P::ink2(),
                    ))
                    .child(oarchat_input(
                        "wiz-oarchat-pass-input",
                        s.import_passphrase_input,
                        s.t("importPassphrasePlaceholder"),
                        p,
                        true,
                    )),
                "mattermost" => boxed(R::MD, P::subtle(), P::line())
                    .w_full()
                    .pad_xy(12.0, 10.0)
                    .child(txt(s.t("importSrcMattermostDesc"), T::CAPTION, P::ink2())),
                "rocketchat" => boxed(R::MD, P::subtle(), P::line())
                    .w_full()
                    .pad_xy(12.0, 10.0)
                    .child(txt(
                        s.t("importPlatformHintRocketChat"),
                        T::CAPTION,
                        P::ink2(),
                    )),
                _ => boxed(R::MD, P::subtle(), P::line())
                    .w_full()
                    .pad_xy(12.0, 10.0)
                    .child(txt(s.t("importPlatformHintDiscord"), T::CAPTION, P::ink2())),
            };

            return ui_col(12.0)
                .w_full()
                .child(chips)
                .child(dropzone)
                .child(ctx_panel);
        }

        if step == 2 {
            let Some(prev) = s.import_preview.get() else {
                return ui_col(8.0).w_full().items_center().child(txt(
                    s.t("importUploadingLabel"),
                    T::SUBHEAD,
                    P::ink2(),
                ));
            };
            let vp = s.viewport.get();
            let compact = vp.is_compact_overlay();
            let touch = compact || vp.is_touch;
            let selected_chs = prev
                .channels
                .iter()
                .filter(|c| c.selected && c.action != "skip")
                .count();
            let stat = |lk: &'static str, v: String| {
                boxed(R::SM, P::subtle(), P::line())
                    .flex_1()
                    .min_w(px(0.0))
                    .pad_xy(10.0, 8.0)
                    .flex_col()
                    .gap(px(2.0))
                    .child(txt(s.t(lk), T::MICRO, P::ink3()))
                    .child(ui_txt(v, T::SUBHEAD, SB, P::ink()).tabular_nums())
            };
            let stats_row = if compact {
                ui_col(8.0)
                    .w_full()
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .child(stat("importPreviewStatChannels", selected_chs.to_string()))
                            .child(stat(
                                "importPreviewStatMessages",
                                prev.total_messages.to_string(),
                            )),
                    )
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .child(stat(
                                "importPreviewStatMembers",
                                prev.members.len().to_string(),
                            ))
                            .child(stat("importPreviewStatFiles", prev.total_files.to_string())),
                    )
            } else {
                ui_row(8.0)
                    .w_full()
                    .child(stat("importPreviewStatChannels", selected_chs.to_string()))
                    .child(stat(
                        "importPreviewStatMessages",
                        prev.total_messages.to_string(),
                    ))
                    .child(stat(
                        "importPreviewStatMembers",
                        prev.members.len().to_string(),
                    ))
                    .child(stat("importPreviewStatFiles", prev.total_files.to_string()))
            };

            let mut top_extra = ui_col(8.0).w_full();
            if prev.encrypted && prev.channels.is_empty() {
                let jid = prev.job_id;
                let tf_u = prev.selected_team.clone();
                let zm_u = prev.zulip_topic_mode.clone();
                let is_busy = s.import_wizard_loading.get();
                let unlock_btn = oarchat_button(
                    "wiz-unlock-preview-btn",
                    s.t(if is_busy {
                        "importUploadingLabel"
                    } else {
                        "importEncryptedUnlockBtn"
                    }),
                    V::Primary,
                    p,
                    move || {
                        if s.import_wizard_loading.get_untracked() {
                            return;
                        }
                        if s.import_passphrase_input.get_untracked().trim().is_empty() {
                            s.toast_err("importEncryptedUnlockRequired");
                            return;
                        }
                        ext::repreview_import_job(s, jid, tf_u.clone(), Some(zm_u.clone()));
                    },
                );
                let unlock_row = if compact {
                    ui_col(8.0)
                        .w_full()
                        .child(oarchat_input(
                            "wiz-step2-pass-input",
                            s.import_passphrase_input,
                            s.t("importPassphrasePlaceholder"),
                            p,
                            true,
                        ))
                        .child(unlock_btn)
                } else {
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .child(view().flex_1().min_w(px(0.0)).child(oarchat_input(
                            "wiz-step2-pass-input",
                            s.import_passphrase_input,
                            s.t("importPassphrasePlaceholder"),
                            p,
                            true,
                        )))
                        .child(unlock_btn)
                };
                top_extra = top_extra.child(
                    boxed(R::MD, P::subtle(), P::line_strong())
                        .test_id("wiz-encrypted-unlock-card")
                        .w_full()
                        .pad_xy(12.0, 10.0)
                        .flex_col()
                        .gap(px(8.0))
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(ico(Ic::Lock, 14.0, P::ink()))
                                .child(ui_txt(
                                    s.t("importEncryptedUnlockTitle"),
                                    T::CAPTION,
                                    SB,
                                    P::ink(),
                                )),
                        )
                        .child(unlock_row),
                );
            }
            if !prev.warnings.is_empty() {
                let mut warn_col = ui_col(4.0).flex_1().min_w(px(0.0));
                for w in prev.warnings.iter().take(4) {
                    warn_col = warn_col.child(txt(w.clone(), T::MICRO, P::red()));
                }
                top_extra = top_extra.child(
                    boxed(R::MD, P::red_soft(), P::danger_border())
                        .test_id("wiz-preview-warnings")
                        .w_full()
                        .pad_xy(10.0, 8.0)
                        .flex_row()
                        .items_start()
                        .gap(px(8.0))
                        .child(ico(Ic::AlertTriangle, 14.0, P::red()))
                        .child(warn_col),
                );
            }
            if prev.source == "mattermost" && !prev.teams.is_empty() {
                let jid = prev.job_id;
                let zm_c = prev.zulip_topic_mode.clone();
                let cur_team = prev.selected_team.clone();
                let mut t_row = ui_row(6.0).flex_wrap();
                let all_sel = signal(cur_team.is_none());
                let zm_a = zm_c.clone();
                t_row = t_row.child(oarchat_filter_chip(
                    "wiz-mm-team-all",
                    s.t("importMattermostAllTeams"),
                    all_sel,
                    p,
                    move || ext::repreview_import_job(s, jid, None, Some(zm_a.clone())),
                ));
                for tm in &prev.teams {
                    let slug = tm.slug.clone();
                    let sel = signal(cur_team.as_deref() == Some(slug.as_str()));
                    let zm_t = zm_c.clone();
                    let id = format!("wiz-mm-team-{}", slug);
                    let lbl = format!("{} ({})", tm.display_name, tm.channel_count);
                    t_row = t_row.child(oarchat_filter_chip(&id, lbl, sel, p, move || {
                        ext::repreview_import_job(s, jid, Some(slug.clone()), Some(zm_t.clone()));
                    }));
                }
                top_extra = top_extra.child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            s.t("importMattermostTeamLabel"),
                            T::MICRO,
                            SB,
                            P::ink2(),
                        ))
                        .child(t_row),
                );
            } else if prev.source == "zulip" {
                let jid = prev.job_id;
                let tf_c = prev.selected_team.clone();
                let is_flat = prev.zulip_topic_mode == "flat";
                let tf1 = tf_c.clone();
                let tf2 = tf_c;
                let z_row = ui_row(6.0)
                    .flex_wrap()
                    .child(oarchat_filter_chip(
                        "wiz-zulip-re-thread",
                        s.t("importZulipModeThread"),
                        signal(!is_flat),
                        p,
                        move || {
                            s.import_zulip_topic_mode.set("thread".into());
                            ext::repreview_import_job(s, jid, tf1.clone(), Some("thread".into()));
                        },
                    ))
                    .child(oarchat_filter_chip(
                        "wiz-zulip-re-flat",
                        s.t("importZulipModeFlat"),
                        signal(is_flat),
                        p,
                        move || {
                            s.import_zulip_topic_mode.set("flat".into());
                            ext::repreview_import_job(s, jid, tf2.clone(), Some("flat".into()));
                        },
                    ));
                top_extra = top_extra.child(z_row);
            }

            let cur_tab = preview_tab.get();
            let ch_cnt_s = prev.channels.len().to_string();
            let mem_cnt_s = prev.members.len().to_string();
            let tabs = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .child(oarchat_filter_chip(
                    "wiz-tab-channels",
                    s.tr_args("importPreviewTabChannels", &[("count", &ch_cnt_s)]),
                    signal(cur_tab == "channels"),
                    p,
                    move || preview_tab.set("channels".into()),
                ))
                .child(oarchat_filter_chip(
                    "wiz-tab-members",
                    s.tr_args("importPreviewTabMembers", &[("count", &mem_cnt_s)]),
                    signal(cur_tab == "members"),
                    p,
                    move || preview_tab.set("members".into()),
                ))
                .child(oarchat_filter_chip(
                    "wiz-tab-options",
                    s.t("importPreviewTabOptions"),
                    signal(cur_tab == "options"),
                    p,
                    move || preview_tab.set("options".into()),
                ));

            let tab_panel: View = match cur_tab.as_str() {
                "members" => {
                    let lim = visible_mem_limit.get();
                    let total_m = prev.members.len();
                    let mut list = ui_col(6.0).w_full();
                    for m in prev.members.iter().take(lim) {
                        let sid = m.source_id.clone();
                        let act_lbl = match m.action.as_str() {
                            "match" | "match_existing" => s.tr("importMemberMatchExisting"),
                            "departed" => s.tr("importMemberDeparted"),
                            _ => s.tr("importMemberCreatePlaceholder"),
                        };
                        let (fg, bg) = match m.action.as_str() {
                            "match" | "match_existing" => (P::green(), P::green_soft()),
                            "departed" => (P::ink3(), P::subtle()),
                            _ => (P::ink2(), P::subtle()),
                        };
                        let email_s = m.email.clone().unwrap_or_else(|| "-".into());
                        let left = ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(m.display_name.clone(), T::CAPTION, SB, P::ink()))
                            .child(txt(email_s, T::MICRO, P::ink3()));
                        let badge = if m.matched_existing {
                            view()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded(px(R::FULL))
                                .bg(bg)
                                .child(ui_txt(act_lbl, T::MICRO, MED, fg))
                        } else {
                            let bid = format!("wiz-mem-act-{sid}");
                            let btn_v = ui_pressable(&bid, move || {
                                s.import_preview.update(|opt| {
                                    if let Some(p) = opt
                                        && let Some(item) =
                                            p.members.iter_mut().find(|x| x.source_id == sid)
                                    {
                                        item.action = if item.action == "departed" {
                                            "placeholder".into()
                                        } else {
                                            "departed".into()
                                        };
                                    }
                                });
                            })
                            .px(px(if touch { 12.0 } else { 8.0 }))
                            .py(px(if touch { 10.0 } else { 4.0 }))
                            .rounded(px(R::SM))
                            .bg(bg)
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_center()
                            .child(ui_txt(act_lbl, T::MICRO, MED, fg));
                            if touch { btn_v.min_h(px(44.0)) } else { btn_v }
                        };
                        list = list.child(
                            boxed(R::SM, P::surface(), P::line())
                                .w_full()
                                .pad_xy(10.0, 8.0)
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(10.0))
                                .c2(left, badge),
                        );
                    }
                    if total_m > lim {
                        list = list.child(oarchat_button(
                            "wiz-mem-load-more",
                            s.t("auditLoadMore"),
                            V::Soft,
                            p,
                            move || visible_mem_limit.set(lim.saturating_add(80)),
                        ));
                    }
                    view().w_full().child(
                        scroll()
                            .w_full()
                            .max_h(px(210.0))
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(list),
                    )
                }
                "options" => {
                    let dm_on = prev.include_dms;
                    let dm_row = {
                        let l = ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(
                                s.t("importIncludeDmsTitle"),
                                T::CAPTION,
                                SB,
                                P::ink(),
                            ))
                            .child(txt(
                                s.t(if is_owner {
                                    "importIncludeDmsSub"
                                } else {
                                    "importIncludeDmsOwnerOnly"
                                }),
                                T::MICRO,
                                P::ink3(),
                            ));
                        let sw = oarchat_switch_visual("wiz-include-dms-sw", signal(dm_on));
                        let row = ui_pressable("wiz-include-dms-row", move || {
                            if !is_owner {
                                return;
                            }
                            s.import_preview.update(|opt| {
                                if let Some(pr) = opt {
                                    pr.include_dms = !pr.include_dms;
                                    // Synchronize DM channel rows with include_dms switch (#23)
                                    for c in &mut pr.channels {
                                        if c.kind == "direct" {
                                            c.selected = pr.include_dms;
                                            c.action = if pr.include_dms {
                                                "create".into()
                                            } else {
                                                "skip".into()
                                            };
                                        }
                                    }
                                }
                            });
                        })
                        .w_full()
                        .min_h(px(44.0))
                        .pad_xy(12.0, 10.0)
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(14.0))
                        .c2(l, sw);
                        let card = boxed(R::MD, P::subtle(), P::line()).w_full().child(row);
                        if !is_owner { card.opacity(0.62) } else { card }
                    };
                    let silent_box = boxed(R::MD, P::subtle(), P::line())
                        .w_full()
                        .pad_xy(12.0, 10.0)
                        .flex_row()
                        .items_start()
                        .gap(px(10.0))
                        .child(ico(Ic::Shield, 16.0, P::green()))
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    s.t("importOptionSilentTitle"),
                                    T::CAPTION,
                                    SB,
                                    P::ink(),
                                ))
                                .child(txt(s.t("importOptionSilentSub"), T::MICRO, P::ink3())),
                        );
                    ui_col(10.0).w_full().child(dm_row).child(silent_box)
                }
                _ => {
                    let lim = visible_ch_limit.get();
                    let total_c = prev.channels.len();
                    let mut list = ui_col(6.0).w_full();
                    for ch in prev.channels.iter().take(lim) {
                        let sid = ch.source_id.clone();
                        let sid_t = sid.clone();
                        let (mc, fc) = (ch.message_count.to_string(), ch.file_count.to_string());
                        let meta_s = s.tr_args(
                            "importChannelMsgsMeta",
                            &[("messages", &mc), ("files", &fc)],
                        );
                        let chk_bg = if ch.selected {
                            P::brand_surface()
                        } else {
                            P::surface()
                        };
                        let chk_bc = if ch.selected {
                            P::brand_surface()
                        } else {
                            P::line_strong()
                        };
                        let chk_visual = view()
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(4.0))
                            .bg(chk_bg)
                            .border_1()
                            .border_color(chk_bc)
                            .items_center()
                            .justify_center()
                            .child(if ch.selected {
                                ico(Ic::Check, 11.0, P::on_brand())
                            } else {
                                view()
                            });
                        let chk_hit = ui_pressable(&format!("wiz-ch-toggle-{sid}"), move || {
                            s.import_preview.update(|opt| {
                                if let Some(pr) = opt
                                    && let Some(c) =
                                        pr.channels.iter_mut().find(|x| x.source_id == sid_t)
                                {
                                    if c.kind == "direct" && !is_owner {
                                        return;
                                    }
                                    c.selected = !c.selected;
                                    // Restore valid non-skip action when manually re-selecting archived/private/DM channels (#23)
                                    if c.selected && c.action == "skip" {
                                        c.action = if c.conflict_exists {
                                            "merge".into()
                                        } else {
                                            "create".into()
                                        };
                                    } else if !c.selected {
                                        c.action = "skip".into();
                                    }
                                    if c.kind == "direct" {
                                        pr.include_dms = pr
                                            .channels
                                            .iter()
                                            .any(|x| x.kind == "direct" && x.selected);
                                    }
                                }
                            });
                        })
                        .items_center()
                        .justify_center()
                        .child(chk_visual);
                        let chk = if touch {
                            chk_hit.w(px(44.0)).h(px(44.0)).flex_shrink_0()
                        } else {
                            chk_hit.w(px(22.0)).h(px(22.0)).flex_shrink_0()
                        };

                        let mut name_row = ui_row(6.0).flex_wrap().child(ui_txt(
                            format!("#{}", ch.source_name),
                            T::CAPTION,
                            SB,
                            P::ink(),
                        ));
                        if ch.conflict_exists {
                            name_row = name_row.child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(R::FULL))
                                    .bg(P::red_soft())
                                    .child(ui_txt(
                                        s.t("importConflictBadge"),
                                        T::MICRO,
                                        MED,
                                        P::red(),
                                    )),
                            );
                        }
                        let left = ui_row(if touch { 6.0 } else { 10.0 })
                            .flex_1()
                            .min_w(px(0.0))
                            .child(chk)
                            .child(
                                ui_col(2.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(name_row)
                                    .child(txt(meta_s, T::MICRO, P::ink3())),
                            );

                        let right = if ch.conflict_exists {
                            let mk_act = |act: &'static str, lk: &'static str| {
                                let sid_a = sid.clone();
                                let cur = ch.action == act;
                                let bid = format!("wiz-ch-act-{}-{act}", ch.source_id);
                                let chip = ui_pressable(&bid, move || {
                                    s.import_preview.update(|opt| {
                                        if let Some(pr) = opt
                                            && let Some(c) = pr
                                                .channels
                                                .iter_mut()
                                                .find(|x| x.source_id == sid_a)
                                        {
                                            c.action = act.into();
                                            c.selected = act != "skip";
                                        }
                                    });
                                })
                                .px(px(if touch { 12.0 } else { 7.0 }))
                                .py(px(if touch { 10.0 } else { 3.0 }))
                                .rounded(px(R::SM))
                                .bg(if cur {
                                    P::selection_card_bg()
                                } else {
                                    P::subtle()
                                })
                                .border_1()
                                .border_color(if cur {
                                    P::selection_border()
                                } else {
                                    P::line()
                                })
                                .items_center()
                                .justify_center()
                                .child(ui_txt(
                                    s.t(lk),
                                    T::MICRO,
                                    if cur { SB } else { MED },
                                    if cur { P::ink() } else { P::ink2() },
                                ));
                                if touch { chip.min_h(px(44.0)) } else { chip }
                            };
                            let act_row = ui_row(6.0)
                                .flex_wrap()
                                .child(mk_act("merge", "importActionMerge"))
                                .child(mk_act("prefix", "importActionPrefix"))
                                .child(mk_act("skip", "importActionSkip"));
                            if compact {
                                act_row.w_full()
                            } else {
                                act_row.flex_shrink_0()
                            }
                        } else {
                            view().child(txt(s.t("importConflictNew"), T::MICRO, P::ink3()))
                        };

                        let ch_card = if compact && ch.conflict_exists {
                            boxed(R::SM, P::surface(), P::line())
                                .w_full()
                                .pad_xy(10.0, 8.0)
                                .flex_col()
                                .gap(px(8.0))
                                .child(left.w_full())
                                .child(right)
                        } else {
                            boxed(R::SM, P::surface(), P::line())
                                .w_full()
                                .pad_xy(10.0, 8.0)
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .c2(left, right)
                        };
                        list = list.child(ch_card);
                    }
                    if total_c > lim {
                        list = list.child(oarchat_button(
                            "wiz-ch-load-more",
                            s.t("auditLoadMore"),
                            V::Soft,
                            p,
                            move || visible_ch_limit.set(lim.saturating_add(80)),
                        ));
                    }
                    view().w_full().child(
                        scroll()
                            .w_full()
                            .max_h(px(210.0))
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(list),
                    )
                }
            };

            return ui_col(10.0)
                .w_full()
                .child(stats_row)
                .child(top_extra)
                .child(tabs)
                .child(tab_panel);
        }

        // Step 3: Live Execution Progress & Terminal States (completed / failed / canceled) (#28)
        let active_id = s.import_wizard_active_job_id.get();
        let job = active_id.and_then(|jid| {
            s.import_jobs
                .with(|xs| xs.iter().find(|j| j.id == jid).cloned())
        });
        let (status_s, pct, stage_k, ch_n, msg_n, file_n, err_msg) = match job {
            Some(j) => (
                j.status,
                j.progress_pct.clamp(0, 100),
                import_wizard_stage_key(&j.stage),
                j.channels_imported,
                j.messages_imported,
                j.files_imported,
                j.error_message,
            ),
            None => (
                "running".to_string(),
                12,
                "importStageValidating",
                0,
                0,
                0,
                None,
            ),
        };
        let done = status_s == "completed";
        let failed = status_s == "failed";
        let canceled = status_s == "canceled";
        let rolled_back = status_s == "rolled_back";
        let is_terminal = done || failed || canceled || rolled_back;
        let mut trk = view()
            .w_full()
            .h(px(6.0))
            .rounded(px(R::FULL))
            .bg(P::well())
            .overflow_hidden();
        if pct > 0 {
            let frac = (pct as f32 / 100.0).clamp(0.04, 1.0);
            trk = trk.child(
                view()
                    .h_full()
                    .w(relative(frac))
                    .rounded(px(R::FULL))
                    .bg(if done {
                        P::green()
                    } else if failed {
                        P::red()
                    } else {
                        P::brand_surface()
                    }),
            );
        }
        let stat3 = |lk: &'static str, v: u64| {
            boxed(R::SM, P::subtle(), P::line())
                .flex_1()
                .min_w(px(0.0))
                .pad_xy(10.0, 8.0)
                .flex_col()
                .gap(px(2.0))
                .child(txt(s.t(lk), T::MICRO, P::ink3()))
                .child(ui_txt(v.to_string(), T::SUBHEAD, SB, P::ink()).tabular_nums())
        };
        let (st_ic, st_col, st_title_k) = if done {
            (Ic::CheckCircle, P::green(), "importStep3DoneTitle")
        } else if failed {
            (Ic::AlertTriangle, P::red(), "importStatusFailed")
        } else if canceled {
            (Ic::AlertCircle, P::ink3(), "importStatusCanceled")
        } else if rolled_back {
            (Ic::AlertCircle, P::ink3(), "importStatusRolledBack")
        } else {
            (Ic::RefreshCw, P::accent(), "importStep3RunningTitle")
        };
        let mut col3 = ui_col(12.0)
            .w_full()
            .child(ui_row(8.0).child(ico(st_ic, 18.0, st_col)).child(ui_txt(
                s.t(st_title_k),
                T::BODY_DESKTOP,
                SB,
                P::ink(),
            )))
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(txt(s.t(stage_k), T::CAPTION, P::ink2()))
                    .child(ui_txt(format!("{pct}%"), T::CAPTION, SB, P::ink()).tabular_nums()),
            )
            .child(trk)
            .child(
                ui_row(8.0)
                    .w_full()
                    .child(stat3("importReportChannels", ch_n))
                    .child(stat3("importReportMessages", msg_n))
                    .child(stat3("importReportFiles", file_n)),
            );
        if let Some(em) = err_msg.filter(|e| !e.trim().is_empty()) {
            col3 = col3.child(
                boxed(R::MD, P::red_soft(), P::danger_border())
                    .w_full()
                    .pad_xy(12.0, 10.0)
                    .child(txt(em, T::CAPTION, P::red())),
            );
        }
        if !is_terminal {
            col3 = col3.child(txt(s.t("importStep3RunningSub"), T::CAPTION, P::ink3()));
        }
        col3
    });

    let body = ui_col(12.0).w_full().child(stepper).child(step_body);

    let footer = dynamic(move || {
        let step = s.import_wizard_step.get();
        if step == 1 {
            let loading = s.import_wizard_loading.get();
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .justify_end()
                .child(oarchat_ui::oarchat_action_button(
                    "wiz-cancel-btn",
                    None,
                    s.t("cancel"),
                    V::Secondary,
                    p,
                    !loading,
                    false,
                    false,
                    move || {
                        if !s.import_wizard_loading.get_untracked() {
                            s.close_overlay();
                        }
                    },
                ))
        } else if step == 2 {
            let loading = s.import_wizard_loading.get();
            let locked_encrypted = s.import_preview.with(|pr| {
                pr.as_ref()
                    .is_some_and(|x| x.encrypted && x.channels.is_empty())
            });
            let can_start = !loading && !locked_encrypted && s.import_preview.with(Option::is_some);
            let b_back = oarchat_button(
                "wiz-back-btn",
                s.t("importBackBtn"),
                V::Secondary,
                p,
                move || {
                    s.import_wizard_upload_seq
                        .set(s.import_wizard_upload_seq.get_untracked().wrapping_add(1));
                    s.import_wizard_loading.set(false);
                    s.import_wizard_step.set(1);
                },
            );
            let start_var = if locked_encrypted {
                V::Secondary
            } else {
                V::Primary
            };
            let b_start = oarchat_ui::oarchat_action_button(
                "wiz-start-import-btn",
                None,
                s.t(if loading {
                    "importUploadingLabel"
                } else {
                    "importStartBtn"
                }),
                start_var,
                p,
                can_start,
                false,
                false,
                move || {
                    if can_start {
                        ext::start_import_job(s);
                    }
                },
            );
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .justify_end()
                .c2(b_back, b_start)
        } else {
            let active_id = s.import_wizard_active_job_id.get();
            let is_failed_or_canceled = active_id
                .and_then(|jid| {
                    s.import_jobs
                        .with(|xs| xs.iter().find(|j| j.id == jid).map(|j| j.status.clone()))
                })
                .is_some_and(|st| matches!(st.as_str(), "failed" | "canceled"));
            let b_done = oarchat_button(
                "wiz-done-btn",
                s.t("importStep3DoneBtn"),
                V::Primary,
                p,
                move || s.close_overlay(),
            );
            if is_failed_or_canceled {
                let b_back = oarchat_button(
                    "wiz-retry-back-btn",
                    s.t("importBackBtn"),
                    V::Secondary,
                    p,
                    move || s.import_wizard_step.set(1),
                );
                ui_row(8.0).justify_end().c2(b_back, b_done)
            } else {
                ui_row(8.0).justify_end().child(b_done)
            }
        }
    });

    cx.dlg_guarded(
        "dialog-import-wizard",
        "importWizardTitle",
        "importWizardSub",
        move || !s.import_wizard_loading.get(),
        move || s.close_overlay(),
        body,
        footer,
    )
}

fn overlay_upload_quota_blocked(
    s: ClientStore,
    info: crate::state::UploadQuotaBlockState,
    p: ViewportProfile,
) -> View {
    use crate::state::{
        SettingsSection, UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
    };

    let billing_hidden = s.is_mobile_store_billing_hidden_untracked();
    let compact = p.is_compact_shell();
    let limit_lbl = crate::billing_view::format_upload_limit_label(info.limit_bytes as i64);

    let (icon_pair, title_key, sub_key) = match info.primary_reason {
        QReason::WorkspaceFrozen => (
            (Ic::Lock, oarchat_ui::OarChatDialogIconTone::Destructive),
            "uploadQuotaTitleFrozen",
            "uploadQuotaSubFrozen",
        ),
        QReason::WorkspaceStorageExceeded => (
            (
                Ic::AlertTriangle,
                oarchat_ui::OarChatDialogIconTone::Warning,
            ),
            "uploadQuotaTitleStorage",
            "uploadQuotaSubStorage",
        ),
        QReason::SingleFileLimitExceeded => (
            (
                Ic::AlertTriangle,
                oarchat_ui::OarChatDialogIconTone::Warning,
            ),
            "uploadQuotaTitleSingleFile",
            "uploadQuotaSubSingleFile",
        ),
    };

    let mut body_col = ui_col(12.0).w_full();

    // 1. Rejected file summary card (max 3 visible rows + overflow caption)
    if !info.rejected_files.is_empty() {
        let max_shown = 3usize;
        let mut list_col = ui_col(0.0)
            .test_id("upload-quota-rejected-list")
            .w_full()
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .overflow_hidden();

        for (idx, item) in info.rejected_files.iter().take(max_shown).enumerate() {
            if idx > 0 {
                list_col = list_col.child(view().w_full().h(px(1.0)).bg(P::line()));
            }
            let display_name = if item.name.trim().is_empty() {
                s.tr("uploadQuotaUntitledFile")
            } else {
                item.name.clone()
            };
            let file_icon = if crate::attachments::is_video_attachment(&display_name, "") {
                Ic::Video
            } else if crate::attachments::is_raster_image_attachment(&display_name, "") {
                Ic::Image
            } else if matches!(
                crate::attachments::file_extension_lower(&display_name).as_str(),
                "zip" | "tar" | "gz" | "7z" | "rar"
            ) {
                Ic::FileArchive
            } else {
                Ic::FileText
            };
            let size_badge_txt = match item.size_bytes.filter(|&v| v > 0) {
                Some(sz) => oarchat_i18n::formatters::format_bytes(sz),
                None => s.tr_args("uploadQuotaSizeOverLimit", &[("limit", &limit_lbl)]),
            };
            let size_pill = view()
                .flex_shrink_0()
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(R::XS))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .child(
                    ui_txt(size_badge_txt, 11.0, SB, P::red_text())
                        .font_family(oarchat_theme::TideFontFamilies::MONO)
                        .tabular_nums()
                        .line_height(px(14.0)),
                );
            let row = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(9.0))
                .items_center()
                .justify_between()
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(ico(file_icon, 15.0, P::ink2()))
                        .child(
                            ui_txt(display_name, 13.0, MED, P::ink())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate()
                                .line_height(px(18.0)),
                        ),
                )
                .child(size_pill);
            list_col = list_col.child(row);
        }
        if info.rejected_files.len() > max_shown {
            let extra_s = (info.rejected_files.len() - max_shown).to_string();
            list_col = list_col
                .child(view().w_full().h(px(1.0)).bg(P::line()))
                .child(
                    view().w_full().px(px(12.0)).py(px(7.0)).child(
                        ui_txt(
                            s.tr_args("uploadQuotaMoreFiles", &[("count", &extra_s)]),
                            11.0,
                            MED,
                            P::ink3(),
                        )
                        .tabular_nums(),
                    ),
                );
        }
        body_col = body_col.child(list_col);
    }

    // 2. Partial-batch acceptance notice (when other valid files in same drop/pick started)
    if info.accepted_count > 0 {
        let acc_s = info.accepted_count.to_string();
        body_col = body_col.child(oarchat_ui::oarchat_dialog_banner(
            "upload-quota-accepted-banner",
            s.tr_args("uploadQuotaAcceptedNotice", &[("count", &acc_s)]),
            oarchat_ui::OarChatDialogBannerTone::Success,
        ));
    }

    // 3. Clean flat quota metric block (matches Quiet Precision v5.0 billing data cards)
    match info.primary_reason {
        QReason::SingleFileLimitExceeded => {
            let plan_label_opt = if info.self_hosted_unrestricted {
                Some(s.tr("settingsBillingPlanSelfHosted"))
            } else {
                info.plan_tier
                    .as_deref()
                    .and_then(|t| crate::billing_view::billing_plan_label(s, t))
            };
            let mut metric_row = ui_row(12.0)
                .test_id("upload-quota-limit-metrics")
                .w_full()
                .flex_wrap()
                .justify_between()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line());
            if let Some(plan_lbl) = plan_label_opt {
                metric_row = metric_row.child(
                    ui_col(2.0)
                        .min_w(px(0.0))
                        .child(ui_txt(
                            s.t("uploadQuotaCurrentPlanLabel"),
                            11.0,
                            MED,
                            P::ink3(),
                        ))
                        .child(ui_txt(plan_lbl, 13.0, SB, P::ink()).line_height(px(18.0))),
                );
            }
            metric_row = metric_row.child(
                ui_col(2.0)
                    .min_w(px(0.0))
                    .child(ui_txt(s.t("uploadQuotaLimitLabel"), 11.0, MED, P::ink3()))
                    .child(
                        ui_txt(limit_lbl.clone(), 13.0, SB, P::ink())
                            .font_family(oarchat_theme::TideFontFamilies::MONO)
                            .tabular_nums()
                            .line_height(px(18.0)),
                    ),
            );
            body_col = body_col.child(metric_row);
        }
        QReason::WorkspaceStorageExceeded => {
            if let Some(quota_b) = info.storage_quota_bytes.filter(|&v| v > 0) {
                let used_b = info.storage_used_bytes.unwrap_or(0);
                let rem_b = info
                    .remaining_storage_bytes
                    .unwrap_or_else(|| quota_b.saturating_sub(used_b));
                let ratio = (used_b as f32 / quota_b as f32).clamp(0.0, 1.0);
                let bar_fill = if ratio >= 0.95 {
                    P::red()
                } else if ratio >= 0.85 {
                    P::amber()
                } else {
                    P::accent()
                };
                let used_s = crate::billing_view::format_storage_bytes(used_b as i64);
                let quota_s = crate::billing_view::format_storage_bytes(quota_b as i64);
                let rem_s = crate::billing_view::format_storage_bytes(rem_b as i64);
                let summary_s = s.tr_args(
                    "settingsBillingStorageSummary",
                    &[("used", &used_s), ("quota", &quota_s)],
                );
                let top_row = ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(ui_txt(
                        s.t("uploadQuotaStorageUsedLabel"),
                        11.0,
                        MED,
                        P::ink3(),
                    ))
                    .child(
                        ui_txt(summary_s, 12.0, SB, P::ink())
                            .font_family(oarchat_theme::TideFontFamilies::MONO)
                            .tabular_nums(),
                    );
                let bar = view()
                    .w_full()
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::well())
                    .overflow_hidden()
                    .child(
                        view()
                            .h_full()
                            .w(relative(ratio.max(0.03)))
                            .rounded(px(R::FULL))
                            .bg(bar_fill),
                    );
                let mut bottom_row = ui_row(12.0).w_full().flex_wrap().justify_between().child(
                    ui_row(4.0)
                        .items_center()
                        .child(ui_txt(
                            s.t("uploadQuotaRemainingLabel"),
                            11.0,
                            MED,
                            P::ink3(),
                        ))
                        .child(
                            ui_txt(rem_s, 11.0, SB, P::red_text())
                                .font_family(oarchat_theme::TideFontFamilies::MONO)
                                .tabular_nums(),
                        ),
                );
                if let Some(req_b) = info.required_bytes.filter(|&v| v > 0) {
                    let req_s = oarchat_i18n::formatters::format_bytes(req_b);
                    bottom_row = bottom_row.child(
                        ui_row(4.0)
                            .items_center()
                            .child(ui_txt(
                                s.t("uploadQuotaRequiredLabel"),
                                11.0,
                                MED,
                                P::ink3(),
                            ))
                            .child(
                                ui_txt(req_s, 11.0, SB, P::ink2())
                                    .font_family(oarchat_theme::TideFontFamilies::MONO)
                                    .tabular_nums(),
                            ),
                    );
                }
                let storage_card = ui_col(8.0)
                    .test_id("upload-quota-storage-metrics")
                    .w_full()
                    .px(px(12.0))
                    .py(px(11.0))
                    .rounded(px(R::MD))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(top_row)
                    .child(bar)
                    .child(bottom_row);
                body_col = body_col.child(storage_card);
            }
        }
        QReason::WorkspaceFrozen => {}
    }

    // 4. Contextual calm guidance copy (strictly honors mobile store billing boundary)
    let hint_opt: Option<String> = match (info.source, info.primary_reason) {
        (QSource::AvatarPhoto, QReason::SingleFileLimitExceeded) => {
            Some(s.tr_args("uploadQuotaAvatarSourceHint", &[("limit", &limit_lbl)]))
        }
        (QSource::NotebookMarkdown, QReason::SingleFileLimitExceeded) => {
            Some(s.tr_args("uploadQuotaNotebookMdHint", &[("limit", &limit_lbl)]))
        }
        (QSource::ImportArchive, QReason::SingleFileLimitExceeded) => {
            Some(s.tr_args("uploadQuotaImportHint", &[("limit", &limit_lbl)]))
        }
        (_, QReason::WorkspaceFrozen) => None,
        (_, QReason::WorkspaceStorageExceeded) => Some(if billing_hidden {
            s.tr("uploadQuotaStorageCleanHintMobileStore")
        } else {
            s.tr("uploadQuotaStorageCleanHint")
        }),
        (_, QReason::SingleFileLimitExceeded) => Some(if billing_hidden {
            s.tr_args("uploadQuotaMobileStoreHint", &[("limit", &limit_lbl)])
        } else if info.self_hosted_unrestricted {
            s.tr_args("uploadQuotaSelfHostedHint", &[("limit", &limit_lbl)])
        } else if info.can_manage_billing && info.billing_enabled {
            if let Some(up_bytes) = info.next_upgrade_max_file_bytes {
                let up_lbl = crate::billing_view::format_upload_limit_label(up_bytes as i64);
                s.tr_args("uploadQuotaUpgradeHint", &[("limit", &up_lbl)])
            } else {
                // Already on the highest tier: do not tell an admin to contact an admin.
                s.tr_args("uploadQuotaMobileStoreHint", &[("limit", &limit_lbl)])
            }
        } else {
            s.tr("uploadQuotaAdminHint")
        }),
    };
    if let Some(hint_txt) = hint_opt {
        body_col = body_col.child(
            text(hint_txt)
                .test_id("upload-quota-hint")
                .w_full()
                .text_size(px(T::scaled(12.0, p.text_scale)))
                .line_height(px(T::scaled_line_height(18.5, p.text_scale)))
                .text_color(P::ink2()),
        );
    }

    // 5. Footer actions (Single Primary CTA restraint + >= 44pt mobile targets + store boundary)
    let show_billing_cta = !billing_hidden
        && !info.self_hosted_unrestricted
        && info.can_manage_billing
        && info.billing_enabled
        && !matches!(
            info.source,
            QSource::AvatarPhoto | QSource::NotebookMarkdown
        )
        && !(info.source == QSource::ImportArchive
            && info.primary_reason == QReason::SingleFileLimitExceeded)
        && !(info.primary_reason == QReason::SingleFileLimitExceeded
            && info.next_upgrade_max_file_bytes.is_none());
    let show_files_cta =
        !show_billing_cta && info.primary_reason == QReason::WorkspaceStorageExceeded;

    let close_cb = move || s.close_overlay();
    let footer_actions: View = if show_billing_cta {
        let primary_key = if info.primary_reason == QReason::SingleFileLimitExceeded {
            "uploadQuotaActionUpgrade"
        } else {
            "uploadQuotaActionManagePlan"
        };
        let b_dismiss = oarchat_button(
            "upload-quota-dismiss",
            s.t("uploadQuotaActionGotIt"),
            V::Secondary,
            p,
            close_cb,
        );
        let b_billing = oarchat_button(
            "upload-quota-primary-action",
            s.t(primary_key),
            V::Primary,
            p,
            move || {
                s.close_overlay();
                s.open_settings_section_direct(SettingsSection::Billing);
                if s.is_live_connected_untracked() {
                    crate::live_api::fetch_workspace_billing(s);
                }
            },
        );
        if compact {
            ui_col(8.0)
                .w_full()
                .child(b_billing.w_full())
                .child(b_dismiss.w_full())
        } else {
            ui_row(8.0).justify_end().c2(b_dismiss, b_billing)
        }
    } else if show_files_cta {
        let b_dismiss = oarchat_button(
            "upload-quota-dismiss",
            s.t("uploadQuotaActionGotIt"),
            V::Secondary,
            p,
            close_cb,
        );
        let b_files = oarchat_button(
            "upload-quota-primary-action",
            s.t("uploadQuotaActionCleanFiles"),
            V::Primary,
            p,
            move || {
                s.close_overlay();
                s.open_workspace_files(None);
            },
        );
        if compact {
            ui_col(8.0)
                .w_full()
                .child(b_files.w_full())
                .child(b_dismiss.w_full())
        } else {
            ui_row(8.0).justify_end().c2(b_dismiss, b_files)
        }
    } else {
        let b_ok = oarchat_button(
            "upload-quota-dismiss",
            s.t("uploadQuotaActionGotIt"),
            V::Primary,
            p,
            close_cb,
        );
        if compact {
            ui_col(8.0).w_full().child(b_ok.w_full())
        } else {
            ui_row(8.0).justify_end().child(b_ok)
        }
    };

    let sub_el = text(s.t(sub_key))
        .text_size(px(T::scaled(12.0, p.text_scale)))
        .line_height(px(T::scaled_line_height(18.0, p.text_scale)))
        .text_color(P::ink2())
        .into_element();
    let esc_lead = (!compact && !p.is_touch)
        .then(|| oarchat_ui::oarchat_dialog_esc_hint(s.t("close")).into_element());

    oarchat_ui::oarchat_rich_dialog(
        "dialog-upload-quota-blocked",
        Some(icon_pair),
        s.t(title_key),
        Some(sub_el),
        448.0,
        p,
        true,
        close_cb,
        body_col,
        esc_lead,
        footer_actions,
    )
}
