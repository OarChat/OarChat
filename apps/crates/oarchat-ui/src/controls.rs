use crate::color::TideAdaptivePalette as P;
use crate::icons::{TideIcon, tide_icon};
use crate::viewport_profile::ViewportProfile;
use nsh_core::element::input;
use nsh_core::prelude::*;
use oarchat_theme::{TideMotion as M, TideRadius as R, TideTypography as T};

macro_rules! def_enum {
    ($n:ident: $($v:ident),+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $n { $($v),+ }
    };
}
def_enum!(OarChatButtonVariant: Primary, Accent, Secondary, Soft, Ghost, Danger, DangerSoft);

pub fn ui_row(gap: f32) -> View {
    view().flex_row().items_center().gap(px(gap))
}
pub fn ui_col(gap: f32) -> View {
    view().flex_col().gap(px(gap))
}
pub fn ui_divider() -> View {
    view().w_full().h(px(1.0)).bg(P::line())
}
pub fn ui_card(pad: f32, radius: f32) -> View {
    let v = view().p(px(pad)).rounded(px(radius)).bg(P::surface());
    v.border_1().border_color(P::line())
}

pub fn ui_txt(
    content: impl IntoReactive<SharedString>,
    size: f32,
    weight: FontWeight,
    color: AdaptiveColor,
) -> Text {
    text(content)
        .text_size(px(size))
        .line_height(px(T::default_line_height(size)))
        .font_weight(weight)
        .text_color(color)
}

/// Section eyebrow / micro label (`11pt / 15px`, semibold, `+0.7px` optical tracking).
pub fn ui_eyebrow(content: impl IntoReactive<SharedString>, color: AdaptiveColor) -> Text {
    ui_txt(content, T::MICRO, FontWeight::SEMIBOLD, color)
        .line_height(px(T::MICRO_LINE_HEIGHT_PX))
        .letter_spacing(px(T::TRACKING_EYEBROW_PX))
}

/// Heading text with scale-calibrated negative optical tracking (`DISPLAY`/`TITLE_LG`/`TITLE`).
pub fn ui_heading(
    content: impl IntoReactive<SharedString>,
    size: f32,
    color: AdaptiveColor,
) -> Text {
    let t = ui_txt(content, size, FontWeight::SEMIBOLD, color);
    if size >= T::DISPLAY {
        t.letter_spacing(px(T::TRACKING_DISPLAY_PX))
    } else if size >= T::TITLE_LG {
        t.letter_spacing(px(T::TRACKING_TITLE_LG_PX))
    } else if size >= T::TITLE {
        t.letter_spacing(px(T::TRACKING_TITLE_PX))
    } else {
        t
    }
}

pub fn ui_pressable(id: &str, on_press: impl Fn() + 'static) -> View {
    let v = view().role(AccessibilityRole::Button).cursor_pointer();
    let v = v
        .window_drag(false)
        .transition()
        .duration(M::MICRO_MS)
        .ease_out();
    let v = v
        .active(|s| s.opacity(0.84))
        .on_press(move |_: &()| on_press());
    if id.is_empty() { v } else { v.test_id(id) }
}

#[allow(clippy::too_many_arguments)]
pub fn ui_icon_btn(
    id: &str,
    icon: TideIcon,
    icon_sz: f32,
    box_sz: f32,
    radius: f32,
    fg: AdaptiveColor,
    bordered: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let v = ui_pressable(id, on_press).w(px(box_sz)).h(px(box_sz));
    let v = v.rounded(px(radius)).items_center().justify_center();
    let v = v.child(tide_icon(icon, icon_sz, fg));
    if bordered {
        let v = v.bg(P::surface()).border_1().border_color(P::line());
        v.hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
    } else {
        v.hover(|s| s.bg(P::subtle()))
    }
}

pub fn oarchat_button(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    var: OarChatButtonVariant,
    p: ViewportProfile,
    cb: impl Fn() + 'static,
) -> View {
    use OarChatButtonVariant::*;
    let t = p.is_touch as usize;
    let fsz = T::scaled([T::SUBHEAD, T::BODY_MOBILE][t], p.text_scale);
    let (bg, fg, bc) = match var {
        Primary | Accent => (P::brand_surface(), P::on_brand(), None),
        Secondary => (P::surface(), P::ink(), Some(P::line_strong())),
        Soft => (P::subtle(), P::ink(), Some(P::line())),
        Ghost => (P::transparent(), P::ink2(), None),
        Danger => (P::danger_surface(), P::on_brand(), None),
        DangerSoft => (P::red_soft(), P::red_text(), Some(P::danger_border())),
    };
    let mut v = ui_pressable(id, cb)
        .flex_row()
        .items_center()
        .justify_center()
        .min_h(px(p.control_height()))
        .px(px([12.0, 16.0][t]))
        .rounded(px([R::SM, R::MD][t]))
        .bg(bg);
    if let Some(bc) = bc {
        v = v.border_1().border_color(bc);
    }
    let v = v
        .active(|s| s.opacity(0.90).scale(0.98))
        .focus_visible(|s| s.border_color(P::accent()));
    let v = match var {
        Primary | Accent => v.hover(|s| s.bg(P::brand_surface_deep())),
        Secondary | Ghost => v.hover(|s| s.bg(P::subtle())),
        Soft => v.hover(|s| s.bg(P::well()).border_color(P::line_strong())),
        Danger => v.hover(|s| s.opacity(0.90)),
        DangerSoft => v.hover(|s| s.border_color(P::red()).opacity(0.92)),
    };
    v.child(ui_txt(lbl, fsz, FontWeight::MEDIUM, fg))
}

#[allow(clippy::too_many_arguments)]
pub fn oarchat_action_button(
    id: &str,
    icon: Option<TideIcon>,
    lbl: impl IntoReactive<SharedString>,
    var: OarChatButtonVariant,
    p: ViewportProfile,
    enabled: bool,
    full_width: bool,
    pill: bool,
    cb: impl Fn() + 'static,
) -> View {
    use OarChatButtonVariant::*;
    let t = p.is_touch as usize;
    let fsz = T::scaled([T::SUBHEAD, T::BODY_MOBILE][t], p.text_scale);
    let (bg, fg, bc) = match var {
        Primary | Accent => (P::brand_surface(), P::on_brand(), None),
        Secondary => (P::surface(), P::ink(), Some(P::line_strong())),
        Soft => (P::subtle(), P::ink(), Some(P::line())),
        Ghost => (P::transparent(), P::ink2(), None),
        Danger => (P::danger_surface(), P::on_brand(), None),
        DangerSoft => (P::red_soft(), P::red_text(), Some(P::danger_border())),
    };
    let rad = if pill { R::FULL } else { [R::SM, R::MD][t] };
    let mut v = if enabled {
        ui_pressable(id, cb)
    } else {
        let base = view().role(AccessibilityRole::Button).opacity(0.5);
        if id.is_empty() {
            base
        } else {
            base.test_id(id)
        }
    };
    v = v
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .min_h(px(p.control_height()))
        .px(px([12.0, 16.0][t]))
        .rounded(px(rad))
        .bg(bg);
    if full_width {
        v = v.w_full();
    }
    if let Some(bc) = bc {
        v = v.border_1().border_color(bc);
    }
    if enabled {
        v = v
            .active(|s| s.opacity(0.90).scale(0.98))
            .focus_visible(|s| s.border_color(P::accent()));
        v = match var {
            Primary | Accent => v.hover(|s| s.bg(P::brand_surface_deep())),
            Secondary | Ghost => v.hover(|s| s.bg(P::subtle())),
            Soft => v.hover(|s| s.bg(P::well()).border_color(P::line_strong())),
            Danger => v.hover(|s| s.opacity(0.90)),
            DangerSoft => v.hover(|s| s.border_color(P::red()).opacity(0.92)),
        };
    }
    if let Some(ic) = icon {
        v = v.child(tide_icon(ic, [14.0, 15.0][t], fg));
    }
    v.child(ui_txt(lbl, fsz, FontWeight::MEDIUM, fg).truncate())
}

pub fn oarchat_switch_visual(id: &str, checked: Signal<bool>) -> View {
    let tbg = move || [P::well(), P::brand_surface()][checked.get() as usize];
    let dur = move || M::duration(M::CONTROL_MS, reduce_motion());
    let th = view()
        .w(px(20.0))
        .h(px(20.0))
        .ml(px(2.0))
        .rounded(px(R::FULL))
        .bg(P::surface())
        .shadow_2xs()
        .translate_x(move || px([0.0, 18.0][checked.get() as usize]))
        .transition_transform()
        .duration(dur)
        .ease_bezier(
            M::EASE_OUT_CUBIC[0],
            M::EASE_OUT_CUBIC[1],
            M::EASE_OUT_CUBIC[2],
            M::EASE_OUT_CUBIC[3],
        );
    let tr = ui_row(0.0).w(px(42.0)).h(px(24.0)).rounded(px(R::FULL));
    let tr = tr
        .bg(tbg)
        .transition_colors()
        .duration(dur)
        .ease_out()
        .child(th);
    let w = ui_row(0.0).test_id(id).justify_center();
    w.min_w(px(44.0)).min_h(px(44.0)).child(tr)
}

pub fn oarchat_switch(id: &str, checked: Signal<bool>, cb: impl Fn(bool) + 'static) -> View {
    let v = oarchat_switch_visual(id, checked).role(AccessibilityRole::Switch);
    let v = v.cursor_pointer().transition().hover(|s| s.opacity(0.90));
    v.active(|s| s.opacity(0.82)).on_press(move |_: &()| {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        nsh_core::prelude::haptic(nsh_core::Haptic::Selection);
        let next = !checked.get();
        checked.set(next);
        cb(next);
    })
}

pub fn oarchat_filter_chip(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    sel: Signal<bool>,
    p: ViewportProfile,
    cb: impl Fn() + 'static,
) -> View {
    let sz = T::scaled(T::CAPTION, p.text_scale);
    let v = ui_pressable(id, cb)
        .flex_row()
        .items_center()
        .justify_center();
    let v = v.min_h(px([28.0, 44.0][p.is_touch as usize])).px(px(12.0));
    let v = v.rounded(px(R::FULL)).border_1();
    let v = v.bg(move || [P::subtle(), P::selection_card_bg()][sel.get() as usize]);
    let v = v.border_color(move || [P::line(), P::selection_border()][sel.get() as usize]);
    let v = v.active(|s| s.opacity(0.88).scale(0.97));
    let v = v.hover(move |s| {
        let s = s.bg(move || [P::well(), P::selection_card_bg()][sel.get() as usize]);
        s.border_color(move || [P::line_strong(), P::selection_border()][sel.get() as usize])
    });
    let t = text(lbl)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::MEDIUM);
    v.child(t.text_color(move || [P::ink2(), P::accent()][sel.get() as usize]))
}

pub fn oarchat_badge(lbl: impl IntoReactive<SharedString>, accent: bool) -> View {
    let (bg, fg) = if accent {
        (P::brand_surface(), P::on_brand())
    } else {
        (P::accent_soft(), P::accent())
    };
    let v = view().px(px(7.0)).py(px(2.0)).rounded(px(R::FULL)).bg(bg);
    v.child(ui_txt(lbl, T::CAPTION, FontWeight::SEMIBOLD, fg).tabular_nums())
}

pub fn oarchat_tooltip(lbl: impl IntoReactive<SharedString>) -> View {
    let v = view()
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(R::SM))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_sm();
    let t = ui_txt(lbl, 11.0, FontWeight::MEDIUM, P::ink());
    v.child(t)
}

pub trait TextSignal: Copy + 'static {
    fn get_text(self) -> String;
    fn set_text(self, value: String);
}
macro_rules! impl_ts {
    ($($t:ty),+) => { $(impl TextSignal for $t {
        fn get_text(self) -> String { self.get() }
        fn set_text(self, v: String) { self.set(v); }
    })+ };
}
impl_ts!(Signal<String>, nsh_core::element::LinkedSignal<String>);

pub fn oarchat_input(
    id: &str,
    val: impl TextSignal,
    ph: &str,
    p: ViewportProfile,
    m: bool,
) -> Input {
    let v = input().test_id(id).value(move || val.get_text());
    let v = v.placeholder(ph.to_string()).masked(m).px(px(12.0));
    let v = if m { v.auto_correct(false) } else { v };
    let v = v.min_h(px(p.control_height())).bg(P::surface());
    let v = v
        .rounded(px([R::SM, R::MD][p.is_touch as usize]))
        .border_1();
    let v = v.border_color(P::line_strong()).transition();
    let v = v
        .hover(|s| s.border_color(P::ink4()))
        .focus(|s| s.border_color(P::accent()));
    let v = v.text_size(px(p.ui_body_size())).text_color(P::ink());
    v.on_change(move |next: &str| val.set_text(next.to_string()))
}

/// Multiline auto-wrapping Quiet Precision text field (`multiline(true)`).
///
/// Use for descriptions, notes, replies, and multi-sentence bodies so long text
/// wraps vertically instead of horizontally clipping characters.
pub fn oarchat_textarea(
    id: &str,
    val: impl TextSignal,
    ph: &str,
    p: ViewportProfile,
    min_h: f32,
    max_h: f32,
) -> Input {
    let body_sz = p.ui_body_size();
    let line_h = (body_sz * 1.48).round().max(20.0);
    input()
        .test_id(id)
        .multiline(true)
        .value(move || val.get_text())
        .placeholder(ph.to_string())
        .px(px(12.0))
        .py(px(9.0))
        .min_h(px(min_h.max(p.control_height())))
        .max_h(px(max_h.max(min_h)))
        .bg(P::surface())
        .rounded(px([R::SM, R::MD][p.is_touch as usize]))
        .border_1()
        .border_color(P::line_strong())
        .transition()
        .hover(|s| s.border_color(P::ink4()))
        .focus(|s| s.border_color(P::accent()))
        .text_size(px(body_sz))
        .line_height(px(line_h))
        .text_color(P::ink())
        .on_change(move |next: &str| val.set_text(next.to_string()))
}

/// Single-border Quiet Precision search input with leading search icon and optional
/// clear button (zero nested "box-in-box" borders).
pub fn oarchat_search_input(
    id: &str,
    clear_id: Option<&str>,
    val: impl TextSignal,
    ph: &str,
    p: ViewportProfile,
) -> View {
    let focused = signal(false);
    let h = p.control_height();
    let radius = [R::SM, R::MD][p.is_touch as usize];
    let icon_sz = if p.is_touch { 15.0 } else { 13.5 };
    let mut row = ui_row(6.0)
        .w_full()
        .min_h(px(h))
        .px(px(if p.is_touch { 10.0 } else { 9.0 }))
        .rounded(px(radius))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if focused.get() {
                P::accent()
            } else {
                P::line_strong()
            }
        })
        .transition()
        .hover(|s| s.border_color(P::ink4()))
        .items_center()
        .child(tide_icon(TideIcon::Search, icon_sz, P::ink3()))
        .child(
            input()
                .test_id(id)
                .flex_1()
                .min_w(px(0.0))
                .py(px(4.0))
                .bg(P::transparent())
                .text_size(px(p.ui_body_size()))
                .text_color(P::ink())
                .value(move || val.get_text())
                .placeholder(ph.to_string())
                .on_focus(move |_: &()| focused.set(true))
                .on_blur(move |_: &()| focused.set(false))
                .on_change(move |next: &str| val.set_text(next.to_string())),
        );
    if let Some(cid) = clear_id {
        let cid_s = cid.to_string();
        row = row.child(when(
            move || !val.get_text().is_empty(),
            move || {
                ui_icon_btn(
                    &cid_s,
                    TideIcon::Close,
                    11.5,
                    if p.is_touch { 28.0 } else { 22.0 },
                    R::FULL,
                    P::ink4(),
                    false,
                    move || val.set_text(String::new()),
                )
            },
        ));
    }
    row
}
