use crate::color::{TideAdaptivePalette as P, adaptive as ad};
use crate::controls::{ui_pressable, ui_txt};
use crate::icons::{TideIcon as I, tide_icon};
use crate::motion::enter_toast;
use crate::viewport_profile::ViewportProfile;
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastSpec as S, OpsToastTone as T};

fn is_multi(msg: &str, mob: bool, sc: f32) -> bool {
    let lim = if mob {
        [19, 14][(sc > 1.15) as usize]
    } else {
        26
    };
    msg.contains('\n') || msg.chars().count() > lim
}

fn tone_vis(tone: T) -> (I, AdaptiveColor) {
    match tone {
        T::Success => (
            I::CheckCircle,
            ad(S::ICON_SUCCESS_LIGHT, S::ICON_SUCCESS_DARK),
        ),
        T::Info => (I::Info, ad(S::ICON_INFO, S::ICON_INFO)),
        T::Warning => (I::AlertTriangle, ad(S::ICON_WARNING, S::ICON_WARNING)),
        T::Error => (I::AlertCircle, ad(S::ICON_ERROR, S::ICON_ERROR)),
    }
}

fn build_toast(
    id: &str,
    msg: String,
    tone: T,
    p: ViewportProfile,
    fml: bool,
    dis: Option<Box<dyn Fn()>>,
) -> View {
    let mob = p.is_compact_shell() || p.is_touch;
    let (ml, err) = (
        fml || is_multi(&msg, mob, p.text_scale),
        matches!(tone, T::Error),
    );
    let cls = err && dis.is_some();
    let rad = [S::CAPSULE_RADIUS_PX, S::CARD_RADIUS_PX][(ml || err) as usize];
    let mw = if mob {
        (p.width - 40.0).clamp(120.0, 360.0)
    } else {
        400.0
    };
    let vp = if mob && cls { 0.0 } else { 9.0 };
    let fsz = [13.0, 13.5][mob as usize] * p.text_scale.clamp(1.0, 1.3);
    let (ic, ic_col) = tone_vis(tone);
    let ic_pt = if ml {
        [1.5, 11.5][(vp == 0.0) as usize]
    } else {
        0.0
    };

    let c = view().test_id(id).min_w(px(120.0)).max_w(px(mw));
    let c = c.min_h(px([40.0, 44.0][mob as usize])).rounded(px(rad));
    let c = c.pl(px([12.0, 14.0][mob as usize])).py(px(vp));
    let c = c.pr(px(if cls { [10.0, 4.0][mob as usize] } else { 16.0 }));
    let c = c.bg(ad(
        [S::LIGHT_BG, S::LIGHT_BG_MOBILE][mob as usize],
        S::DARK_BG,
    ));
    let c = c
        .border_1()
        .border_color(ad(S::LIGHT_BORDER, S::DARK_BORDER))
        .shadow_lg();
    let c = c.flex_row().justify_center().gap(px(8.0));
    let c = if ml {
        c.items_start()
    } else {
        c.items_center()
    };
    let lbl = ui_txt(msg, fsz, FontWeight::MEDIUM, ad(S::LIGHT_FG, S::DARK_FG));
    let lbl = lbl.line_height(px((fsz * 1.4).round()));
    let tw = view().flex_shrink(1.0).min_w(px(0.0));
    let tw = tw.py(px([0.0, 10.0][(vp == 0.0) as usize])).child(lbl);
    let iw = view()
        .flex_shrink_0()
        .pt(px(ic_pt))
        .child(tide_icon(ic, 16.0, ic_col));
    let c = c.child(iw).child(tw);

    let Some(cb) = dis.filter(|_| cls) else {
        return c.pointer_events(PointerEvents::None);
    };
    let rc = std::rc::Rc::new(cb);
    let (rc1, rc2, hbg) = (rc.clone(), rc, ad(S::CLOSE_HOVER_BG, S::CLOSE_HOVER_BG));
    let xic = tide_icon(
        I::Close,
        [13.0, 15.0][mob as usize],
        ad(S::LIGHT_CLOSE_FG, S::DARK_CLOSE_FG),
    );
    let dot = view()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(99.0))
        .bg(P::transparent());
    let dot = dot
        .hover(move |s| s.bg(hbg))
        .items_center()
        .justify_center()
        .child(xic);
    let xbtn = ui_pressable("tide-toast-close", move || rc2()).flex_shrink_0();
    let xbtn = xbtn
        .w(px([22.0, 40.0][mob as usize]))
        .h(px([22.0, 44.0][mob as usize]));
    let xbtn = xbtn.items_center().justify_center().child(dot);
    let c = c
        .role(AccessibilityRole::Button)
        .cursor_pointer()
        .transition();
    c.active(|s| s.opacity(0.90))
        .on_press(move |_: &()| rc1())
        .child(xbtn)
}

pub fn tide_toast_view(id: &str, msg: &str, tone: T, ml: bool) -> View {
    build_toast(
        id,
        msg.to_string(),
        tone,
        ViewportProfile::default(),
        ml,
        None,
    )
}

pub fn tide_toast_reactive(id: &str, cur: Signal<Option<(String, T)>>) -> View {
    tide_toast_reactive_for_viewport(id, cur, ViewportProfile::default())
}

pub fn tide_toast_reactive_for_viewport(
    id: &str,
    cur: Signal<Option<(String, T)>>,
    p: ViewportProfile,
) -> View {
    let id = id.to_string();
    view()
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let Some((m, t)) = cur.get() else {
                return view();
            };
            let toast = build_toast(&id, m, t, p, false, Some(Box::new(move || cur.set(None))));
            enter_toast(toast, p.reduce_motion)
        }))
}
