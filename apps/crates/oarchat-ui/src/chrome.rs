use crate::color::TideAdaptivePalette as P;
use crate::controls::ui_row;
use nsh_core::desktop::WindowControl;
use nsh_core::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeBrightness {
    Auto,
    DarkOverlay,
}

fn cap_btn(
    id: &str,
    ctrl: WindowControl,
    (sym, sz): (&'static str, f32),
    (fg, hbg, op): (AdaptiveColor, AdaptiveColor, f32),
    cb: impl Fn() + 'static,
) -> View {
    let v = view().test_id(id).window_control(ctrl).cursor_pointer();
    let v = v.window_drag(false).transition().w(px(46.0)).h(px(32.0));
    let v = v.items_center().justify_center().hover(move |s| s.bg(hbg));
    let v = v
        .active(move |s| s.opacity(op))
        .on_press(move |_: &()| cb());
    v.child(
        text(sym)
            .text_size(px(sz))
            .line_height(px(sz))
            .text_color(fg),
    )
}

pub fn windows_caption_buttons(
    b: ChromeBrightness,
    min: impl Fn() + 'static,
    max: impl Fn() + 'static,
    close: impl Fn() + 'static,
) -> View {
    let (fg, hbg) = match b {
        ChromeBrightness::DarkOverlay => (AdaptiveColor::new(white(), white()), P::line_strong()),
        ChromeBrightness::Auto => (P::ink2(), P::well()),
    };
    let row = ui_row(0.0)
        .test_id("windows-caption-buttons")
        .w(px(138.0))
        .h(px(32.0));
    let b1 = cap_btn(
        "win-btn-minimize",
        WindowControl::Minimize,
        ("─", 12.0),
        (fg, hbg, 0.75),
        min,
    );
    let b2 = cap_btn(
        "win-btn-maximize",
        WindowControl::Maximize,
        ("□", 12.0),
        (fg, hbg, 0.75),
        max,
    );
    let b3 = cap_btn(
        "win-btn-close",
        WindowControl::Close,
        ("×", 14.0),
        (fg, P::red(), 0.85),
        close,
    );
    row.child(b1).child(b2).child(b3)
}
