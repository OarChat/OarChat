//! Reusable Quiet Precision v5.0 (Tide Slate) UI primitives for the Official Ops Console.
//! 100% backed by `oarchat_ui::TideAdaptivePalette` — zero hardcoded colors.

use crate::OpsConsoleState;
use nsh_core::element::input;
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon, ViewportProfile,
    oarchat_action_button, oarchat_button, oarchat_input, oarchat_switch, tide_icon, ui_col,
    ui_eyebrow, ui_heading, ui_pressable, ui_row, ui_txt,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PillTone {
    Neutral,
    Accent,
    Green,
    Amber,
    Red,
    Purple,
}

pub fn txt(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::NORMAL, col)
}

pub fn txt_m(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::MEDIUM, col)
}

pub fn txt_sb(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::SEMIBOLD, col)
}

pub fn mono(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    text(c)
        .font_family(F::MONO)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(col)
        .tabular_nums()
}

pub fn btn(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    var: V,
    cb: impl Fn() + 'static,
) -> View {
    oarchat_button(id, lbl, var, ViewportProfile::default(), cb)
}

pub fn icon_action_btn(
    id: &str,
    icon: TideIcon,
    lbl: impl IntoReactive<SharedString>,
    var: V,
    enabled: bool,
    cb: impl Fn() + 'static,
) -> View {
    oarchat_action_button(
        id,
        Some(icon),
        lbl,
        var,
        ViewportProfile::default(),
        enabled,
        false,
        false,
        cb,
    )
}

pub fn sec_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Secondary, cb)
}

pub fn soft_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Soft, cb)
}

pub fn ghost_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Ghost, cb)
}

pub fn danger_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Danger, cb)
}

pub fn danger_soft_btn(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    cb: impl Fn() + 'static,
) -> View {
    btn(id, lbl, V::DangerSoft, cb)
}

pub fn pri_btn(s: OpsConsoleState, id: &str, lbl: &'static str, cb: impl Fn() + 'static) -> View {
    let busy = s.has_blocking_overlay();
    btn(id, lbl, if busy { V::Secondary } else { V::Primary }, cb)
}

pub fn busy_btn(
    id: &str,
    lbl: &'static str,
    busy_lbl: &'static str,
    var: V,
    busy_sig: Signal<bool>,
    cb: impl Fn() + 'static,
) -> View {
    let id = id.to_string();
    let cb = std::rc::Rc::new(cb);
    view().child(dynamic(move || {
        let busy = busy_sig.get();
        let cb_i = cb.clone();
        oarchat_action_button(
            &id,
            None,
            if busy { busy_lbl } else { lbl },
            var,
            ViewportProfile::default(),
            !busy,
            false,
            false,
            move || cb_i(),
        )
    }))
}

pub fn danger_cancel_btn(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    cb: impl Fn() + 'static,
) -> View {
    let r = element_ref();
    let b = btn(id, lbl, V::Secondary, cb)
        .element_ref(&r)
        .border_2()
        .border_color(P::selection_border())
        .focus(|s| s.border_color(P::accent()));
    effect(move || r.focus());
    b
}

pub fn danger_cancel_btn_busy(
    id: &str,
    lbl: &'static str,
    busy_sig: Signal<bool>,
    cb: impl Fn() + 'static,
) -> View {
    let id = id.to_string();
    let cb = std::rc::Rc::new(cb);
    view().child(dynamic(move || {
        let busy = busy_sig.get();
        let cb_i = cb.clone();
        if busy {
            oarchat_action_button(
                &id,
                None,
                lbl,
                V::Secondary,
                ViewportProfile::default(),
                false,
                false,
                false,
                || {},
            )
        } else {
            danger_cancel_btn(&id, lbl, move || cb_i())
        }
    }))
}

#[allow(clippy::too_many_arguments)]
pub fn ops_confirm_dialog(
    id: &str,
    title: &str,
    msg: &str,
    cancel_lbl: &str,
    confirm_lbl: &str,
    destr: bool,
    busy_sig: Signal<bool>,
    vp: ViewportProfile,
    on_cancel: impl Fn() + 'static,
    on_confirm: impl Fn() + 'static,
) -> View {
    let id_str = id.to_string();
    let cid = format!("{id}-cancel");
    let oid = format!("{id}-confirm");
    let cancel_lbl = cancel_lbl.to_string();
    let confirm_lbl = confirm_lbl.to_string();
    let cancel_rc: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(on_cancel);
    let confirm_rc: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(on_confirm);
    let cancel_scrim = cancel_rc.clone();

    let actions = dynamic(move || {
        let busy = busy_sig.get();
        let c_cb = cancel_rc.clone();
        let o_cb = confirm_rc.clone();
        let cbtn = if busy {
            oarchat_action_button(
                &cid,
                None,
                cancel_lbl.clone(),
                V::Secondary,
                vp,
                false,
                false,
                false,
                || {},
            )
        } else if destr {
            danger_cancel_btn(&cid, cancel_lbl.clone(), move || c_cb())
        } else {
            oarchat_button(&cid, cancel_lbl.clone(), V::Secondary, vp, move || c_cb())
        };
        let ok_var = [V::Primary, V::Danger][destr as usize];
        let ok_lbl = if busy {
            "处理中…".to_string()
        } else {
            confirm_lbl.clone()
        };
        let ok = oarchat_action_button(
            &oid,
            None,
            ok_lbl,
            ok_var,
            vp,
            !busy,
            false,
            false,
            move || {
                o_cb();
            },
        );
        ui_row(8.0)
            .w_full()
            .flex_wrap()
            .justify_end()
            .pt(px(6.0))
            .child(cbtn)
            .child(ok)
    });

    let card = ui_col(12.0)
        .test_id(&id_str)
        .relative()
        .w(px(440.0))
        .max_w(px(440.0))
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(
            ui_txt(title.to_string(), T::TITLE, FontWeight::SEMIBOLD, P::ink())
                .line_height(px(22.0)),
        )
        .child(
            ui_txt(msg.to_string(), T::CAPTION, FontWeight::NORMAL, P::ink2())
                .line_height(px(19.0)),
        )
        .child(actions);

    let scrim = view()
        .test_id(&format!("{id_str}-scrim"))
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| {
            if !busy_sig.get_untracked() {
                cancel_scrim();
            }
        });

    view()
        .absolute()
        .inset_0()
        .size_full()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
}

pub fn inp(id: &str, sig: Signal<String>, ph: &str, masked: bool) -> Input {
    oarchat_input(id, sig, ph, ViewportProfile::default(), masked)
}

pub fn multiline_inp(id: &str, sig: Signal<String>, ph: &str, masked: bool) -> Input {
    input()
        .test_id(id)
        .auto_correct(false)
        .value(move || sig.get())
        .placeholder(ph.to_string())
        .masked(masked)
        .multiline(true)
        .font_family(F::MONO)
        .px(px(12.0))
        .py(px(8.0))
        .min_h(px(74.0))
        .bg(P::surface())
        .rounded(px(R::SM))
        .border_1()
        .border_color(P::line_strong())
        .hover(|s| s.border_color(P::ink4()))
        .focus(|s| s.border_color(P::accent()))
        .text_size(px(T::CAPTION))
        .text_color(P::ink())
        .on_change(move |next: &str| sig.set(next.to_string()))
}

pub fn mono_inp(id: &str, sig: Signal<String>, ph: &str, masked: bool) -> Input {
    inp(id, sig, ph, masked)
        .auto_correct(false)
        .font_family(F::MONO)
        .text_size(px(T::SUBHEAD))
}

pub fn search_bar(id: &str, sig: Signal<String>, ph: &str) -> View {
    search_bar_with_on_change(id, sig, ph, |_| {})
}

pub fn search_bar_with_on_change(
    id: &str,
    sig: Signal<String>,
    ph: &str,
    on_edit: impl Fn(&str) + 'static,
) -> View {
    ui_row(8.0)
        .test_id(&format!("{id}-wrap"))
        .w_full()
        .min_w(px(220.0))
        .max_w(px(360.0))
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .child(tide_icon(TideIcon::Search, 14.0, P::ink3()))
        .child(
            input()
                .test_id(id)
                .auto_correct(false)
                .flex_1()
                .min_w(px(0.0))
                .value(move || sig.get())
                .placeholder(ph.to_string())
                .text_size(px(T::SUBHEAD))
                .text_color(P::ink())
                .bg(P::transparent())
                .on_change(move |next: &str| {
                    sig.set(next.to_string());
                    on_edit(next);
                }),
        )
}

pub fn perm_when(
    s: OpsConsoleState,
    p: &'static str,
    f: impl Fn() -> View + 'static,
) -> impl IntoElement {
    when(move || s.has_perm(p), f)
}

pub fn status_pill(label: impl IntoReactive<SharedString>, tone: PillTone, with_dot: bool) -> View {
    let (bg, fg, bd) = match tone {
        PillTone::Neutral => (P::subtle(), P::ink2(), P::line()),
        PillTone::Accent => (P::accent_soft(), P::accent(), P::accent_border()),
        PillTone::Green => (P::green_soft(), P::green(), P::green_border()),
        PillTone::Amber => (P::amber_soft(), P::amber_text(), P::amber_border()),
        PillTone::Red => (P::red_soft(), P::red(), P::danger_border()),
        PillTone::Purple => (P::purple_soft(), P::purple(), P::purple_border()),
    };
    let mut row = ui_row(5.0)
        .px(px(8.0))
        .py(px(2.5))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(bd);
    if with_dot {
        row = row.child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(fg));
    }
    row.child(txt_m(label, T::MICRO, fg).tabular_nums())
}

pub fn count_chip(label: impl IntoReactive<SharedString>, tone: PillTone) -> View {
    let (bg, fg, bd) = match tone {
        PillTone::Neutral => (P::subtle(), P::ink3(), P::line()),
        PillTone::Accent => (P::accent_soft(), P::accent(), P::accent_border()),
        PillTone::Green => (P::green_soft(), P::green(), P::green_border()),
        PillTone::Amber => (P::amber_soft(), P::amber_text(), P::amber_border()),
        PillTone::Red => (P::red_soft(), P::red(), P::danger_border()),
        PillTone::Purple => (P::purple_soft(), P::purple(), P::purple_border()),
    };
    view()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(bd)
        .child(
            mono(label, T::MICRO, fg)
                .font_weight(FontWeight::SEMIBOLD)
                .letter_spacing(px(0.3)),
        )
}

/// Centered max-width page shell to prevent ultra-wide form stretching.
pub fn page_shell(title: &str, desc: &str, right_action: Option<View>, content: View) -> View {
    let titles = ui_col(4.0)
        .flex_1()
        .min_w(px(240.0))
        .child(ui_heading(title.to_string(), 20.0, P::ink()).line_height(px(26.0)))
        .child(
            txt(desc.to_string(), T::SUBHEAD, P::ink2()).line_height(px(T::SUBHEAD_LINE_HEIGHT_PX)),
        );
    let mut head = ui_row(16.0)
        .w_full()
        .flex_wrap()
        .justify_between()
        .items_start()
        .child(titles);
    if let Some(act) = right_action {
        head = head.child(act);
    }
    let inner = ui_col(18.0)
        .w_full()
        .max_w(px(1160.0))
        .child(head)
        .child(content);
    view()
        .w_full()
        .flex_col()
        .items_center()
        .px(px(24.0))
        .pt(px(22.0))
        .pb(px(72.0))
        .child(inner)
}

pub fn surface_card() -> View {
    view()
        .flex_col()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
}

pub fn subtle_card(pad: f32, gap: f32) -> View {
    ui_col(gap)
        .p(px(pad))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
}

pub fn card_header(
    icon: TideIcon,
    title: impl IntoReactive<SharedString>,
    right: Option<View>,
) -> View {
    let left = ui_row(7.0)
        .child(tide_icon(icon, 14.5, P::ink2()))
        .child(txt_sb(title, T::SUBHEAD, P::ink()));
    let mut r = ui_row(10.0)
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .justify_between()
        .child(left);
    if let Some(el) = right {
        r = r.child(el);
    }
    r
}

pub fn fieldset_card(title: &str, subtitle: &str, body: View) -> View {
    let hdr = ui_col(2.0)
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .child(txt_sb(title.to_string(), T::SUBHEAD, P::ink()))
        .child(txt(subtitle.to_string(), T::MICRO, P::ink3()));
    surface_card()
        .child(hdr)
        .child(view().p(px(16.0)).child(body))
}

pub fn kpi_card(
    id: &str,
    icon: TideIcon,
    label: &str,
    val: String,
    hint: &str,
    tone: Option<PillTone>,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    let val_col = match tone {
        Some(PillTone::Amber) => P::amber_text(),
        Some(PillTone::Red) => P::red(),
        Some(PillTone::Green) => P::green(),
        Some(PillTone::Accent) => P::accent(),
        _ => P::ink(),
    };
    let top = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(ui_eyebrow(label.to_string(), P::ink3()))
        .child(tide_icon(icon, 14.0, P::ink3()));
    let foot = ui_row(6.0)
        .w_full()
        .justify_between()
        .child(txt(hint.to_string(), T::MICRO, P::ink3()))
        .child(if on_press.is_some() {
            tide_icon(TideIcon::ArrowRight, 12.0, P::ink3())
        } else {
            view()
        });
    let base = match on_press {
        Some(cb) => ui_pressable(id, cb).hover(|s| {
            s.bg(P::surface())
                .border_color(P::line_strong())
                .shadow_xs()
        }),
        None => {
            let v = view();
            if id.is_empty() { v } else { v.test_id(id) }
        }
    };
    base.flex_col()
        .gap(px(8.0))
        .flex_1()
        .min_w(px(210.0))
        .p(px(15.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(top)
        .child(
            mono(val, T::DISPLAY, val_col)
                .font_weight(FontWeight::BOLD)
                .line_height(px(T::DISPLAY_LINE_HEIGHT_PX))
                .letter_spacing(px(T::TRACKING_DISPLAY_PX)),
        )
        .child(foot)
}

pub fn subtab_btn(
    id: &str,
    label: &str,
    active: bool,
    badge: Option<(String, PillTone)>,
    on_press: impl Fn() + 'static,
) -> View {
    let mut inner = ui_row(6.0).child(ui_txt(
        label.to_string(),
        T::SUBHEAD,
        if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        },
        if active { P::ink() } else { P::ink2() },
    ));
    if let Some((txt_b, tone)) = badge {
        inner = inner.child(count_chip(txt_b, tone));
    }
    let indicator = view().w_full().h(px(2.0)).rounded(px(2.0)).bg(if active {
        P::accent()
    } else {
        P::transparent()
    });
    ui_pressable(id, on_press)
        .flex_col()
        .gap(px(8.0))
        .px(px(12.0))
        .pt(px(6.0))
        .hover(|s| s.bg(P::subtle()))
        .child(inner)
        .child(indicator)
}

pub fn subtab_bar(tabs: Vec<View>) -> View {
    let mut r = ui_row(4.0).w_full().border_b_1().border_color(P::line());
    for t in tabs {
        r = r.child(t);
    }
    r
}

pub fn seg_control(
    id_prefix: &str,
    options: &[(&'static str, &'static str)],
    active_key: &str,
    on_pick: impl Fn(&'static str) + 'static,
) -> View {
    let cb = std::rc::Rc::new(on_pick);
    let mut track = ui_row(2.0)
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(P::well())
        .border_1()
        .border_color(P::line());
    for &(key, label) in options {
        let is_act = key == active_key;
        let id = format!("{id_prefix}-{key}");
        let cb_i = cb.clone();
        let mut b = ui_pressable(&id, move || cb_i(key))
            .px(px(10.0))
            .py(px(4.5))
            .rounded(px(6.5))
            .child(ui_txt(
                label.to_string(),
                T::CAPTION,
                if is_act {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if is_act { P::ink() } else { P::ink2() },
            ));
        b = if is_act {
            b.bg(P::surface()).shadow_2xs()
        } else {
            b.hover(|s| s.bg(P::subtle()))
        };
        track = track.child(b);
    }
    track
}

pub fn progress_meter(used_lbl: String, cap_lbl: String, frac: f32) -> View {
    let clamped = frac.clamp(0.0, 1.0);
    let fill_col = if clamped >= 0.90 {
        P::red()
    } else if clamped >= 0.75 {
        P::amber()
    } else {
        P::brand_surface()
    };
    let head = ui_row(6.0)
        .w_full()
        .justify_between()
        .child(mono(used_lbl, T::MICRO, P::ink()))
        .child(mono(cap_lbl, T::MICRO, P::ink3()));
    let track = view()
        .w_full()
        .h(px(5.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden()
        .child(
            view()
                .h_full()
                .w(relative(clamped))
                .rounded(px(R::FULL))
                .bg(fill_col),
        );
    ui_col(4.0).w_full().child(head).child(track)
}

pub fn switch_row(id: &str, label: &str, key_hint: &str, desc: &str, sig: Signal<bool>) -> View {
    let mut left = ui_col(2.0).flex_1().min_w(px(180.0)).child(
        ui_row(6.0)
            .flex_wrap()
            .child(txt_m(label.to_string(), T::CAPTION, P::ink()))
            .child(mono(key_hint.to_string(), T::MICRO, P::ink3())),
    );
    if !desc.is_empty() {
        left = left.child(txt(desc.to_string(), T::MICRO, P::ink3()));
    }
    ui_row(12.0)
        .w_full()
        .justify_between()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(left)
        .child(oarchat_switch(id, sig, |_| {}))
}

#[allow(clippy::too_many_arguments)]
pub fn labeled_field(
    label: &str,
    key_hint: &str,
    id: &str,
    sig: Signal<String>,
    ph: &str,
    is_mono: bool,
    is_multiline: bool,
    full_width: bool,
) -> View {
    let mut hdr = ui_row(8.0).w_full().justify_between().child(txt_m(
        label.to_string(),
        T::CAPTION,
        P::ink(),
    ));
    if !key_hint.is_empty() {
        hdr = hdr.child(mono(key_hint.to_string(), T::MICRO, P::ink3()).truncate());
    }
    let input_el = if is_multiline {
        multiline_inp(id, sig, ph, false)
    } else if is_mono {
        mono_inp(id, sig, ph, false)
    } else {
        inp(id, sig, ph, false)
    };
    let mut col = ui_col(5.0).min_w(px(0.0)).child(hdr).child(input_el);
    col = if full_width {
        col.w_full()
    } else {
        col.flex_1().min_w(px(360.0))
    };
    col
}

pub fn secret_field(
    label: &str,
    key_hint: &str,
    id: &str,
    sig: Signal<String>,
    ph: &str,
    is_configured: bool,
    is_multiline: bool,
) -> View {
    let badge = if is_configured {
        status_pill("已加密保存 · 留空不变", PillTone::Green, false)
    } else {
        status_pill("未配置", PillTone::Neutral, false)
    };
    let hdr = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(
            ui_row(6.0)
                .child(txt_m(label.to_string(), T::CAPTION, P::ink()))
                .child(mono(key_hint.to_string(), T::MICRO, P::ink3())),
        )
        .child(badge);
    // On `--target web`, NSH renders `multiline: true` as `<textarea>` which browsers never mask
    // via `type="password"`. Always mount a single-line masked `<input type="password">` so
    // private keys (APNs `.p8`, Waffo RSA PEM) are genuinely masked in the browser; backend
    // normalizers (`normalize_p8_pem` / `decode_pem_or_raw_base64`) accept collapsed single-line
    // PEM pastes seamlessly.
    let ctrl = mono_inp(id, sig, ph, true);
    let mut col = ui_col(5.0).w_full().child(hdr).child(ctrl);
    if is_multiline {
        col = col.child(txt(
            "已启用浏览器密码遮罩 · 支持直接粘贴多行 PEM 或转义 \\n 私钥".to_string(),
            T::MICRO,
            P::ink3(),
        ));
    }
    col
}

pub fn ops_table(cols: &[(&str, f32)]) -> View {
    let base = ui_row(12.0)
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line());
    let hdr = cols.iter().fold(base, |r, &(l, w)| {
        let t = ui_eyebrow(l.to_string(), P::ink3());
        r.child(if w > 0.0 { t.w(px(w)) } else { t.flex_1() })
    });
    surface_card().child(hdr)
}

pub fn ops_tr(id: &str, py_pt: f32, cb: impl Fn() + 'static) -> View {
    ui_pressable(id, cb)
        .w_full()
        .px(px(14.0))
        .py(px(py_pt))
        .hover(|s| s.bg(P::subtle()))
        .active(|s| s.bg(P::well()))
        .flex_row()
        .items_center()
        .gap(px(12.0))
}

pub fn ops_static_tr(py_pt: f32) -> View {
    ui_row(12.0)
        .w_full()
        .px(px(14.0))
        .py(px(py_pt))
        .hover(|s| s.bg(P::subtle()))
}

pub fn ops_empty_state(icon: TideIcon, title: &str, sub: &str) -> View {
    let icon_box = view()
        .w(px(36.0))
        .h(px(36.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(icon, 16.0, P::ink2()));
    ui_col(6.0)
        .w_full()
        .py(px(32.0))
        .px(px(20.0))
        .items_center()
        .child(icon_box)
        .child(txt_sb(title.to_string(), T::SUBHEAD, P::ink()))
        .child(txt(sub.to_string(), T::CAPTION, P::ink3()))
}

pub fn kv_tile(label: &str, val: String, is_mono: bool) -> View {
    let v_el = if is_mono {
        mono(val, T::CAPTION, P::ink()).font_weight(FontWeight::SEMIBOLD)
    } else {
        txt_sb(val, T::CAPTION, P::ink())
    };
    ui_col(4.0)
        .flex_1()
        .min_w(px(195.0))
        .p(px(10.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(ui_eyebrow(label.to_string(), P::ink3()))
        .child(v_el)
}

pub fn danger_zone(title: &str, rows: Vec<View>) -> View {
    let hdr = ui_row(6.0)
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::red_soft())
        .border_b_1()
        .border_color(P::danger_border())
        .child(tide_icon(TideIcon::AlertTriangle, 14.0, P::red()))
        .child(txt_sb(title.to_string(), T::CAPTION, P::red()));
    let mut box_v = view()
        .flex_col()
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::danger_border())
        .overflow_hidden()
        .child(hdr);
    for r in rows {
        box_v = box_v.child(r);
    }
    box_v
}

pub fn danger_zone_row(title: &str, desc: &str, action: View) -> View {
    let left = ui_col(2.0)
        .flex_1()
        .min_w(px(180.0))
        .child(txt_sb(title.to_string(), T::CAPTION, P::ink()))
        .child(txt(desc.to_string(), T::MICRO, P::ink3()));
    ui_row(12.0)
        .w_full()
        .justify_between()
        .px(px(14.0))
        .py(px(12.0))
        .border_b_1()
        .border_color(P::line())
        .child(left)
        .child(action)
}

pub fn fmt_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b >= 1_073_741_824.0 {
        format!("{:.2}\u{00A0}GB", b / 1_073_741_824.0)
    } else if b >= 1_048_576.0 {
        format!("{:.1}\u{00A0}MB", b / 1_048_576.0)
    } else if b >= 1024.0 {
        format!("{:.0}\u{00A0}KB", b / 1024.0)
    } else {
        format!("{bytes}\u{00A0}B")
    }
}

pub fn short_ts(raw: &str) -> String {
    raw.get(..19).unwrap_or(raw).replace('T', " ")
}

pub fn table_truncation_footer(shown: usize, total: usize) -> View {
    ui_row(8.0)
        .test_id("ops-table-truncation-footer")
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
        .justify_between()
        .child(txt(
            format!("当前仅显示前 {shown} 条（共匹配 {total} 条），请使用上方搜索或筛选缩小范围"),
            T::MICRO,
            P::ink3(),
        ))
        .child(mono(format!("{shown} / {total}"), T::MICRO, P::ink2()))
}

pub fn fmt_u64_commas(n: u64) -> String {
    let s = n.to_string();
    let len = s.len();
    if len <= 3 {
        return s;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

pub fn copy_with_toast(
    s: OpsConsoleState,
    payload: String,
    ok_msg: &'static str,
    err_msg: &'static str,
) {
    let epoch = s.current_session_epoch();
    Owner::detached().run(move || {
        spawn(async move {
            let res = set_clipboard_text(payload).await;
            if !s.is_session_epoch(epoch) {
                return;
            }
            match res {
                nsh_core::element::ClipboardWrite::Failed => {
                    s.show_toast(err_msg, OpsToastTone::Error)
                }
                _ => s.show_toast(ok_msg, OpsToastTone::Success),
            }
        });
    });
}
