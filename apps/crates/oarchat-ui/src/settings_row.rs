use crate::color::TideAdaptivePalette as P;
use crate::controls::{ui_col, ui_pressable, ui_row, ui_txt};
use crate::icons::{TideIcon, tide_icon};
use crate::viewport_profile::ViewportProfile;
use nsh_core::prelude::*;
use oarchat_theme::{TideRadius as R, TideTypography as T};

pub fn settings_section(title: &str, p: ViewportProfile, body: impl IntoElement) -> View {
    let c = ui_col(0.0).w_full().rounded(px(R::LG)).overflow_hidden();
    let c = c
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(body);
    let h = ui_txt(
        title.to_string(),
        T::scaled(T::MICRO, p.text_scale),
        FontWeight::SEMIBOLD,
        P::ink3(),
    )
    .line_height(px(T::scaled_line_height(
        T::MICRO_LINE_HEIGHT_PX,
        p.text_scale,
    )))
    .letter_spacing(px(T::TRACKING_EYEBROW_PX));
    ui_col(8.0).w_full().child(h).child(c)
}

pub fn settings_row(
    id: &str,
    title: &str,
    sub: Option<&str>,
    val: Option<&str>,
    p: ViewportProfile,
    cb: impl Fn() + 'static,
) -> View {
    let mut l = ui_col(4.0).flex_1().child(ui_txt(
        title.to_string(),
        p.ui_body_size(),
        FontWeight::MEDIUM,
        P::ink(),
    ));
    if let Some(s) = sub {
        l = l.child(
            text(s.to_string())
                .text_size(px(T::scaled(T::CAPTION, p.text_scale)))
                .line_height(px(T::scaled_line_height(
                    T::CAPTION_LINE_HEIGHT_PX,
                    p.text_scale,
                )))
                .text_color(P::ink3()),
        );
    }
    let mut r = ui_row(6.0);
    if let Some(v) = val {
        r = r.child(
            text(v.to_string())
                .text_size(px(T::scaled(T::SUBHEAD, p.text_scale)))
                .line_height(px(T::scaled_line_height(
                    T::SUBHEAD_LINE_HEIGHT_PX,
                    p.text_scale,
                )))
                .text_color(P::ink3())
                .tabular_nums(),
        );
    }
    r = r.child(tide_icon(TideIcon::ChevronRight, 15.0, P::ink3()));
    let v = ui_pressable(id, cb)
        .w_full()
        .min_h(px([44.0, 48.0][p.is_touch as usize]));
    let v = v
        .px(px(16.0))
        .py(px(10.0))
        .hover(|s| s.bg(P::subtle()))
        .active(|s| s.bg(P::well()));
    v.flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(l)
        .child(r)
}
