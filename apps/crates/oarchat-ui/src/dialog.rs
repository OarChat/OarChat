use std::sync::Arc;

use crate::color::TideAdaptivePalette as P;
use crate::controls::{
    OarChatButtonVariant as V, oarchat_button, ui_col, ui_pressable, ui_row, ui_txt,
};
use crate::icons::{TideIcon, oarchat_brand_mark, tide_icon};
use crate::motion::{enter_dialog, fade_backdrop};
use crate::scroll::OarChatScrollExt;
use crate::sheet_menu::{BottomSheetSpec, SheetHeader, SheetRow, oarchat_bottom_sheet_panel};
use crate::viewport_profile::{FoldGeometry, ViewportProfile};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use oarchat_theme::{TideRadius as R, TideTypography as T};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OarChatDialogIconTone {
    Neutral,
    Accent,
    Warning,
    Destructive,
    BrandMark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OarChatDialogBannerTone {
    Error,
    Success,
    Info,
}

pub fn oarchat_icon_badge(icon: TideIcon, sz: f32) -> View {
    let icon_sz = (sz * 0.5).clamp(14.0, 18.0);
    view()
        .flex_shrink_0()
        .w(px(sz))
        .h(px(sz))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(icon, icon_sz, P::ink2()))
}

pub fn oarchat_dialog_banner(
    id: &str,
    message: impl IntoReactive<SharedString>,
    tone: OarChatDialogBannerTone,
) -> View {
    let (bg, border, fg, icon) = match tone {
        OarChatDialogBannerTone::Error => (
            P::red_soft(),
            P::danger_border(),
            P::red_text(),
            TideIcon::AlertCircle,
        ),
        OarChatDialogBannerTone::Success => (
            P::green_soft(),
            P::green_border(),
            P::green_text(),
            TideIcon::CheckCircle,
        ),
        OarChatDialogBannerTone::Info => (P::subtle(), P::line(), P::ink2(), TideIcon::Info),
    };
    let v = view()
        .w_full()
        .px(px(11.0))
        .py(px(8.0))
        .rounded(px(R::SM))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex_row()
        .items_start()
        .gap(px(8.0));
    let v = if id.is_empty() { v } else { v.test_id(id) };
    let ic = view()
        .flex_shrink_0()
        .pt(px(1.5))
        .child(tide_icon(icon, 15.0, fg));
    let msg = text(message)
        .flex_1()
        .min_w(px(0.0))
        .text_size(px(T::CAPTION))
        .line_height(px(18.0))
        .text_color(fg);
    v.child(ic).child(msg)
}

pub fn oarchat_dialog_field(
    label: impl IntoReactive<SharedString>,
    trailing: Option<AnyElement>,
    child: impl IntoElement,
) -> View {
    let lbl = ui_txt(label, T::CAPTION, FontWeight::SEMIBOLD, P::ink2())
        .line_height(px(17.0))
        .flex_1()
        .min_w(px(0.0))
        .truncate();
    let mut hdr = ui_row(8.0).w_full().justify_between().child(lbl);
    if let Some(tr) = trailing {
        hdr = hdr.child(view().flex_shrink_0().child(tr));
    }
    ui_col(6.0).w_full().child(hdr).child(child)
}

pub fn oarchat_dialog_esc_hint(close_label: impl IntoReactive<SharedString>) -> View {
    let keycap = view()
        .px(px(5.5))
        .py(px(2.0))
        .rounded(px(R::XS))
        .bg(P::keycap_bg())
        .border_1()
        .border_color(P::line_strong())
        .child(
            ui_txt("ESC", 10.5, FontWeight::SEMIBOLD, P::ink2())
                .font_family(oarchat_theme::TideFontFamilies::MONO)
                .line_height(px(13.0))
                .letter_spacing(px(0.4))
                .tabular_nums(),
        );
    ui_row(6.0).test_id("dialog-esc-hint").child(keycap).child(
        text(close_label)
            .text_size(px(T::MICRO))
            .line_height(px(T::MICRO_LINE_HEIGHT_PX))
            .text_color(P::ink3()),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn oarchat_rich_dialog(
    id: &str,
    icon: Option<(TideIcon, OarChatDialogIconTone)>,
    title: impl IntoReactive<SharedString>,
    sub: Option<AnyElement>,
    max_w_desktop: f32,
    p: ViewportProfile,
    close_enabled: bool,
    on_close: impl Fn() + Copy + 'static,
    body: impl IntoElement,
    footer_leading: Option<AnyElement>,
    footer_actions: impl IntoElement,
) -> View {
    oarchat_rich_dialog_reactive(
        id,
        icon,
        title,
        sub,
        max_w_desktop,
        p,
        move || close_enabled,
        on_close,
        body,
        footer_leading,
        footer_actions,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn oarchat_rich_dialog_reactive(
    id: &str,
    icon: Option<(TideIcon, OarChatDialogIconTone)>,
    title: impl IntoReactive<SharedString>,
    sub: Option<AnyElement>,
    max_w_desktop: f32,
    p: ViewportProfile,
    close_enabled: impl Fn() -> bool + Copy + 'static,
    on_close: impl Fn() + Copy + 'static,
    body: impl IntoElement,
    footer_leading: Option<AnyElement>,
    footer_actions: impl IntoElement,
) -> View {
    let win_h = untracked(window).height.0;
    let compact = p.is_compact_overlay_with_height(win_h);
    let touch = p.is_touch || compact;
    let has_sub = sub.is_some();
    let ttl_base = ui_txt(
        title,
        T::scaled(T::TITLE, p.text_scale),
        FontWeight::SEMIBOLD,
        P::ink(),
    )
    .line_height(px(T::scaled_line_height(
        T::TITLE_LINE_HEIGHT_PX,
        p.text_scale,
    )))
    .letter_spacing(px(T::TRACKING_TITLE_PX));
    let ttl = if compact {
        ttl_base
    } else {
        ttl_base.truncate()
    };
    let mut title_col = ui_col(4.0).flex_1().min_w(px(0.0)).child(ttl);
    if let Some(sub_el) = sub {
        title_col = title_col.child(sub_el);
    }
    let close_sz = if touch { 44.0 } else { 28.0 };
    let close_rad = if touch { R::MD } else { R::SM };
    let close_ic_sz = if touch { 18.0 } else { 16.0 };
    let close_id = format!("{id}-close");
    let close_btn = view().flex_shrink_0().child(dynamic(move || {
        if close_enabled() {
            ui_pressable(&close_id, move || {
                if close_enabled() {
                    on_close();
                }
            })
            .accessible(true)
            .label("Close")
            .w(px(close_sz))
            .h(px(close_sz))
            .rounded(px(close_rad))
            .hover(|s| s.bg(P::subtle()))
            .active(|s| s.bg(P::well()))
            .items_center()
            .justify_center()
            .child(tide_icon(TideIcon::Close, close_ic_sz, P::ink3()))
        } else {
            view()
                .test_id(&close_id)
                .w(px(close_sz))
                .h(px(close_sz))
                .opacity(0.4)
                .items_center()
                .justify_center()
                .child(tide_icon(TideIcon::Close, close_ic_sz, P::ink4()))
        }
    }));
    let mut hdr_row = view()
        .test_id(&format!("{id}-header"))
        .flex_shrink_0()
        .flex_row()
        .gap(px(12.0))
        .w_full()
        .pl(px(if compact { 16.0 } else { 20.0 }))
        .pr(px(if touch {
            if compact { 8.0 } else { 12.0 }
        } else {
            16.0
        }))
        .pt(px(if compact { 14.0 } else { 17.0 }))
        .pb(px(if compact { 12.0 } else { 15.0 }))
        .border_b_1()
        .border_color(P::line());
    hdr_row = if has_sub {
        hdr_row.items_start()
    } else {
        hdr_row.items_center()
    };
    if let Some((ic, tone)) = icon {
        let mut badge = if tone == OarChatDialogIconTone::BrandMark {
            view()
                .flex_shrink_0()
                .w(px(40.0))
                .h(px(40.0))
                .rounded(px(R::MD))
                .bg(P::ink())
                .border_1()
                .border_color(P::line_strong())
                .items_center()
                .justify_center()
                .child(oarchat_brand_mark(20.0, P::on_ink()))
        } else {
            let (bg, bc, fg) = match tone {
                OarChatDialogIconTone::Neutral => (P::subtle(), P::line(), P::ink()),
                OarChatDialogIconTone::Accent => {
                    (P::accent_soft(), P::accent_border(), P::accent())
                }
                OarChatDialogIconTone::Warning => {
                    (P::amber_soft(), P::amber_border(), P::amber_text())
                }
                OarChatDialogIconTone::Destructive => {
                    (P::red_soft(), P::danger_border(), P::red_text())
                }
                OarChatDialogIconTone::BrandMark => unreachable!(),
            };
            view()
                .flex_shrink_0()
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(R::MD))
                .bg(bg)
                .border_1()
                .border_color(bc)
                .items_center()
                .justify_center()
                .child(tide_icon(ic, 17.0, fg))
        };
        if has_sub {
            badge = badge.mt(px(1.0));
        }
        hdr_row = hdr_row.child(badge);
    }
    let hdr = hdr_row.child(title_col).child(close_btn);

    let body_pad_x = if compact { 16.0 } else { 20.0 };
    let short_landscape = (p.is_touch || p.is_compact_shell()) && win_h > 0.0 && win_h <= 500.0;
    let body_inner = view()
        .w_full()
        .px(px(body_pad_x))
        .pt(px(if compact { 16.0 } else { 18.0 }))
        .pb(px(if compact { 16.0 } else { 20.0 }))
        .child(body);

    let footer = if compact {
        let mut fcol = ui_col(10.0)
            .test_id(&format!("{id}-footer"))
            .flex_shrink_0()
            .w_full()
            .px(px(16.0))
            .pt(px(14.0))
            .pb(px(16.0))
            .bg(P::dialog_footer_bg())
            .border_t_1()
            .border_color(P::line());
        if let Some(lead) = footer_leading {
            fcol = fcol.child(view().w_full().child(lead));
        }
        fcol.child(view().w_full().child(footer_actions))
    } else {
        let mut frow = ui_row(12.0)
            .test_id(&format!("{id}-footer"))
            .flex_shrink_0()
            .w_full()
            .min_h(px(56.0))
            .px(px(20.0))
            .py(px(12.0))
            .bg(P::dialog_footer_bg())
            .border_t_1()
            .border_color(P::line());
        if let Some(lead) = footer_leading {
            frow = frow
                .justify_between()
                .child(view().flex_shrink_0().child(lead))
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(footer_actions),
                );
        } else {
            frow = frow.justify_end().child(
                view()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(footer_actions),
            );
        }
        frow
    };

    let fold_insets = computed(move || {
        let win = window();
        let w = if win.width.0.is_finite() && win.width.0 > 0.0 {
            win.width.0
        } else {
            p.width
        };
        let h = win.height.0;
        let fg = FoldGeometry::resolve(reserved_regions(), w, h);
        let live_p = ViewportProfile { width: w, ..p };
        fg.modal_horizontal_insets(&live_p, if compact { 16.0 } else { 20.0 })
    });

    let card = view()
        .test_id(id)
        .w_full()
        .max_w(move || {
            px(fold_insets
                .get()
                .2
                .map_or(max_w_desktop, |cap| max_w_desktop.min(cap)))
        })
        .max_h(relative(if short_landscape { 1.0 } else { 0.88 }))
        .rounded(px(R::LG))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {});
    let card = if short_landscape {
        card.child(
            scroll()
                .test_id(&format!("{id}-body-scroll"))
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
                        .child(hdr)
                        .child(body_inner)
                        .child(footer),
                ),
        )
    } else {
        let body_scroll = scroll()
            .test_id(&format!("{id}-body-scroll"))
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(body_inner);
        card.child(hdr).child(body_scroll).child(footer)
    };

    let card = enter_dialog(card.relative(), p.reduce_motion);
    let scrim = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        p.reduce_motion,
    );

    view()
        .test_id(&format!("{id}-backdrop"))
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pl(move || px(fold_insets.get().0))
        .pr(move || px(fold_insets.get().1))
        .pt(px(p.chrome.dialog_top_inset(if compact {
            16.0
        } else {
            24.0
        })))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            if kb > 0.0 {
                px(12.0 + kb)
            } else if compact {
                px(16.0 + p.chrome.safe_bottom)
            } else {
                px(24.0 + p.chrome.safe_bottom)
            }
        })
        .on_press(move |_: &()| {
            if close_enabled() {
                on_close();
            }
        })
        .child(scrim)
        .child(card)
}

#[derive(Debug, Clone)]
pub struct ContextMenuAction {
    pub id: String,
    pub label: String,
    pub danger: bool,
    pub divider_before: bool,
}

impl ContextMenuAction {
    fn mk(id: impl Into<String>, label: impl Into<String>, d: bool) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            danger: d,
            divider_before: d,
        }
    }
    pub fn standard(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::mk(id, label, false)
    }
    pub fn destructive(id: impl Into<String>, label: impl Into<String>) -> Self {
        Self::mk(id, label, true)
    }
}

type DialogCloseCfg = (std::rc::Rc<dyn Fn() -> bool>, std::rc::Rc<dyn Fn()>);

#[allow(clippy::too_many_arguments)]
fn oarchat_dialog_inner(
    id: &str,
    title: &str,
    sub: Option<&str>,
    p: ViewportProfile,
    close_cfg: Option<DialogCloseCfg>,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> View {
    let win_h = untracked(window).height.0;
    let compact = p.is_compact_overlay_with_height(win_h);
    let touch = p.is_touch || compact;
    let ttl = ui_txt(
        title.to_string(),
        T::scaled(T::TITLE, p.text_scale),
        FontWeight::SEMIBOLD,
        P::ink(),
    )
    .line_height(px(T::scaled_line_height(
        T::TITLE_LINE_HEIGHT_PX,
        p.text_scale,
    )))
    .letter_spacing(px(T::TRACKING_TITLE_PX));
    let mut title_col = ui_col(4.0).flex_1().min_w(px(0.0)).child(ttl);
    if let Some(s) = sub {
        let st = text(s.to_string())
            .text_size(px(T::scaled(T::CAPTION, p.text_scale)))
            .line_height(px(T::scaled_line_height(
                T::CAPTION_LINE_HEIGHT_PX,
                p.text_scale,
            )));
        title_col = title_col.child(st.text_color(P::ink3()));
    }
    let hdr = if let Some((ref can_close, ref on_close)) = close_cfg {
        let close_sz = if touch { 44.0 } else { 28.0 };
        let close_rad = if touch { R::MD } else { R::SM };
        let close_ic_sz = if touch { 18.0 } else { 16.0 };
        let close_id = format!("{id}-close");
        let can_c = std::rc::Rc::clone(can_close);
        let on_c = std::rc::Rc::clone(on_close);
        let close_btn = view().flex_shrink_0().child(dynamic(move || {
            if can_c() {
                let can_press_c = std::rc::Rc::clone(&can_c);
                let on_press_c = std::rc::Rc::clone(&on_c);
                ui_pressable(&close_id, move || {
                    if can_press_c() {
                        on_press_c();
                    }
                })
                .accessible(true)
                .label("Close")
                .w(px(close_sz))
                .h(px(close_sz))
                .rounded(px(close_rad))
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.bg(P::well()))
                .items_center()
                .justify_center()
                .child(tide_icon(TideIcon::Close, close_ic_sz, P::ink3()))
            } else {
                view()
                    .test_id(&close_id)
                    .w(px(close_sz))
                    .h(px(close_sz))
                    .opacity(0.4)
                    .items_center()
                    .justify_center()
                    .child(tide_icon(TideIcon::Close, close_ic_sz, P::ink4()))
            }
        }));
        let row = view()
            .flex_shrink_0()
            .flex_row()
            .gap(px(8.0))
            .w_full()
            .child(title_col)
            .child(close_btn);
        if sub.is_some() {
            row.items_start()
        } else {
            row.items_center()
        }
    } else {
        view().flex_shrink_0().w_full().child(title_col)
    };
    let short_landscape = (p.is_touch || p.is_compact_shell()) && win_h > 0.0 && win_h <= 500.0;
    let mw = [480.0, 360.0][compact as usize];
    let fold_insets = computed(move || {
        let win = window();
        let w = if win.width.0.is_finite() && win.width.0 > 0.0 {
            win.width.0
        } else {
            p.width
        };
        let h = win.height.0;
        let fg = FoldGeometry::resolve(reserved_regions(), w, h);
        let live_p = ViewportProfile { width: w, ..p };
        fg.modal_horizontal_insets(&live_p, 16.0)
    });
    let foot = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .flex_shrink_0()
        .justify_end()
        .child(footer);
    let c = view()
        .test_id(id)
        .w_full()
        .max_w(move || px(fold_insets.get().2.map_or(mw, |cap| mw.min(cap))))
        .max_h(relative(1.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .overflow_hidden()
        .flex_col()
        .on_press(|_: &()| {});
    let c = if short_landscape {
        c.child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(
                    ui_col(16.0)
                        .w_full()
                        .p(px(20.0))
                        .child(hdr)
                        .child(view().w_full().child(body))
                        .child(foot),
                ),
        )
    } else {
        let body_scroll = scroll()
            .w_full()
            .flex_shrink(1.0)
            .min_h(px(0.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(view().w_full().child(body));
        c.gap(px(16.0))
            .p(px(20.0))
            .child(hdr)
            .child(body_scroll)
            .child(foot)
    };
    let c = enter_dialog(c.relative(), p.reduce_motion);
    let scrim = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        p.reduce_motion,
    );
    let mut bd = view()
        .test_id(&format!("{id}-backdrop"))
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .pl(move || px(fold_insets.get().0))
        .pr(move || px(fold_insets.get().1))
        .pt(px(p.chrome.dialog_top_inset(16.0)))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            if kb > 0.0 {
                px(12.0 + kb)
            } else {
                px(16.0 + p.chrome.safe_bottom)
            }
        });
    if let Some((can_close, on_close)) = close_cfg {
        bd = bd.on_press(move |_: &()| {
            if can_close() {
                on_close();
            }
        });
    }
    bd.child(scrim).child(c)
}

pub fn oarchat_dialog(
    id: &str,
    title: &str,
    sub: Option<&str>,
    p: ViewportProfile,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> View {
    oarchat_dialog_inner(id, title, sub, p, None, body, footer)
}

#[allow(clippy::too_many_arguments)]
pub fn oarchat_dialog_dismissible(
    id: &str,
    title: &str,
    sub: Option<&str>,
    p: ViewportProfile,
    close_enabled: impl Fn() -> bool + 'static,
    on_close: impl Fn() + 'static,
    body: impl IntoElement,
    footer: impl IntoElement,
) -> View {
    oarchat_dialog_inner(
        id,
        title,
        sub,
        p,
        Some((std::rc::Rc::new(close_enabled), std::rc::Rc::new(on_close))),
        body,
        footer,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn oarchat_confirm_dialog(
    id: &str,
    title: &str,
    msg: &str,
    cancel_lbl: &str,
    confirm_lbl: &str,
    destr: bool,
    p: ViewportProfile,
    on_cancel: impl Fn() + 'static,
    on_confirm: impl Fn() + 'static,
) -> View {
    let body = text(msg.to_string())
        .text_size(px(p.ui_body_size()))
        .line_height(px(T::scaled_line_height(
            [
                T::BODY_DESKTOP_LINE_HEIGHT_PX,
                T::BODY_MOBILE_LINE_HEIGHT_PX,
            ][p.is_touch as usize],
            p.text_scale,
        )))
        .text_color(P::ink2());
    let (cid, oid) = (format!("{id}-cancel"), format!("{id}-confirm"));
    let cancel_rc: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(on_cancel);
    let cancel_btn_cb = std::rc::Rc::clone(&cancel_rc);
    let mut cbtn = oarchat_button(&cid, cancel_lbl.to_string(), V::Secondary, p, move || {
        cancel_btn_cb();
    });
    if destr {
        let r = element_ref();
        let b = cbtn
            .element_ref(&r)
            .border_2()
            .border_color(P::selection_border());
        cbtn = b.focus(|s| s.border_color(P::accent()));
        effect(move || r.focus());
    }
    let ok = oarchat_button(
        &oid,
        confirm_lbl.to_string(),
        [V::Primary, V::Danger][destr as usize],
        p,
        move || {
            if destr && (p.is_touch || cfg!(any(target_os = "ios", target_os = "android"))) {
                nsh_core::prelude::haptic(nsh_core::Haptic::Notification(
                    nsh_core::HapticNotification::Warning,
                ));
            }
            on_confirm();
        },
    );
    let stack_actions = p.is_compact_overlay() && (p.width <= 360.0 || p.text_scale > 1.1);
    let footer = if stack_actions {
        ui_col(8.0).w_full().child(ok.w_full()).child(cbtn.w_full())
    } else {
        ui_row(8.0)
            .w_full()
            .flex_wrap()
            .justify_end()
            .child(cbtn)
            .child(ok)
    };
    oarchat_dialog_inner(
        id,
        title,
        None,
        p,
        Some((std::rc::Rc::new(|| true), cancel_rc)),
        body,
        footer,
    )
}

pub fn oarchat_modal_sheet(
    id: &str,
    title: &str,
    actions: &[ContextMenuAction],
    cancel_lbl: &str,
    p: ViewportProfile,
    on_sel: impl Fn(String) + Clone + 'static,
    on_cancel: impl Fn() + 'static,
) -> View {
    let mut spec = BottomSheetSpec::new(id).header(SheetHeader::title_only(
        title,
        None,
        Some(format!("{id}-cancel")),
        cancel_lbl,
    ));
    let mut cur_group: Vec<SheetRow> = Vec::new();
    for a in actions {
        if (a.divider_before || a.danger) && !cur_group.is_empty() {
            spec = spec.group(std::mem::take(&mut cur_group));
        }
        let (aid, cb, rid) = (
            a.id.clone(),
            on_sel.clone(),
            format!("{id}-action-{}", a.id),
        );
        let row = SheetRow {
            id: rid,
            icon: None,
            icon_color: None,
            indent_px: 0.0,
            badge_tone: None,
            label: a.label.clone(),
            subtitle: None,
            trailing: None,
            selected: false,
            danger: a.danger,
            muted: false,
            disabled: false,
            on_press: Box::new(move || cb(aid.clone())),
        };
        cur_group.push(row);
    }
    if !cur_group.is_empty() {
        spec = spec.group(cur_group);
    }
    let safe = (
        p.chrome.safe_left,
        p.chrome.safe_right,
        p.chrome.safe_bottom,
    );
    oarchat_bottom_sheet_panel(spec, p, move || safe, Arc::new(on_cancel))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::viewport_profile::WindowChromeInsets;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[test]
    fn confirm_dialog_title_wraps_without_truncation_at_320px_130_percent_scale() {
        const LONG_TITLE: &str =
            "Permanently delete this entire workspace and all archived channel history?";

        struct ConfirmDialogProbe;
        impl Component for ConfirmDialogProbe {
            type Props = ();
            type Event = NoEvent;
            fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                let p = ViewportProfile {
                    width: 320.0,
                    is_touch: true,
                    text_scale: 1.3,
                    reduce_motion: true,
                    chrome: WindowChromeInsets::linux_ssd(),
                };
                oarchat_confirm_dialog(
                    "delete-workspace-confirm",
                    LONG_TITLE,
                    "This action cannot be undone.",
                    "Cancel",
                    "Delete",
                    true,
                    p,
                    || {},
                    || {},
                )
            }
        }

        let mut cfg = EngineConfig::new(windowed_root::<ConfirmDialogProbe>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start ConfirmDialogProbe");
        let sel = format!("text:{LONG_TITLE}");
        app.wait_for(&sel).expect("confirm dialog title mounted");
        app.settle();

        let layout = app
            .screen()
            .layout(&sel)
            .expect("query title layout")
            .expect("confirm dialog title layout");
        let single_line_h = T::scaled(T::TITLE, 1.3) * 1.4;
        assert!(
            layout.bounds.size.height.0 > single_line_h,
            "long destructive confirmation title must wrap across multiple lines at 320px @ 130% scale instead of truncating (height={}, single_line_h={single_line_h})",
            layout.bounds.size.height.0
        );
    }

    #[test]
    fn dismissible_dialog_close_button_reactively_locks_and_blocks_clicks() {
        struct ReactiveCloseGuardProbe;
        impl Component for ReactiveCloseGuardProbe {
            type Props = ();
            type Event = NoEvent;
            fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                let open = signal(true);
                let locked = signal(false);
                let p = ViewportProfile::default();
                view()
                    .relative()
                    .size_full()
                    .child(when(
                        move || open.get(),
                        move || {
                            oarchat_dialog_dismissible(
                                "guarded-dlg",
                                "Guarded Dialog",
                                None,
                                p,
                                move || !locked.get(),
                                move || open.set(false),
                                text("dialog-body"),
                                text("dialog-footer"),
                            )
                        },
                    ))
                    .child(
                        view().absolute().top(px(0.0)).left(px(0.0)).child(
                            ui_pressable("toggle-lock", move || {
                                locked.set(!locked.get_untracked());
                            })
                            .h(px(24.0))
                            .child(text("toggle-lock")),
                        ),
                    )
            }
        }

        let mut cfg = EngineConfig::new(windowed_root::<ReactiveCloseGuardProbe>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start ReactiveCloseGuardProbe");
        app.wait_for("id:guarded-dlg").expect("dialog mounted");

        // Flip locked -> true AFTER mount; X close button must reactively disable and refuse clicks.
        app.press("id:toggle-lock").expect("enable close lock");
        app.settle();
        let _ = app.press("id:guarded-dlg-close");
        app.settle();
        assert!(
            app.screen().layout("id:guarded-dlg").expect("q").is_some(),
            "locked dialog X button must not dismiss dialog when can_close flips false after mount"
        );

        // Unlock -> clicking X now dismisses the dialog.
        app.press("id:toggle-lock").expect("disable close lock");
        app.settle();
        app.press("id:guarded-dlg-close")
            .expect("unlocked X button closes dialog");
        app.wait_for_gone("id:guarded-dlg", std::time::Duration::from_secs(2))
            .expect("dialog dismissed once unlocked");
    }

    #[test]
    fn confirm_dialog_footer_stacks_within_320px_at_130_percent_and_rich_dialog_guards_close() {
        struct StackedConfirmProbe;
        impl Component for StackedConfirmProbe {
            type Props = ();
            type Event = NoEvent;
            fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                let p = ViewportProfile {
                    width: 320.0,
                    is_touch: true,
                    text_scale: 1.3,
                    reduce_motion: true,
                    chrome: WindowChromeInsets::linux_ssd(),
                };
                oarchat_confirm_dialog(
                    "narrow-confirm",
                    "Confirm destructive action",
                    "This removes all messages.",
                    "Keep workspace data",
                    "Permanently delete",
                    true,
                    p,
                    || {},
                    || {},
                )
            }
        }
        let mut cfg = EngineConfig::new(windowed_root::<StackedConfirmProbe>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start StackedConfirmProbe");
        app.wait_for("id:narrow-confirm-cancel")
            .expect("cancel button rendered");
        app.settle();
        let c = app
            .screen()
            .layout("id:narrow-confirm-cancel")
            .expect("q")
            .expect("cancel layout")
            .bounds;
        let ok = app
            .screen()
            .layout("id:narrow-confirm-confirm")
            .expect("q")
            .expect("confirm layout")
            .bounds;
        assert!(
            c.origin.x.0 + c.size.width.0 <= 320.5 && ok.origin.x.0 + ok.size.width.0 <= 320.5,
            "confirm dialog buttons must fit inside 320px at 130% scale: cancel={c:?}, confirm={ok:?}"
        );
        assert!(
            c.size.height.0 >= 44.0 && ok.size.height.0 >= 44.0,
            "touch confirm buttons must stay >= 44pt tall"
        );

        // Verify oarchat_rich_dialog_reactive X close button respects reactive lock
        struct RichDialogCloseProbe;
        impl Component for RichDialogCloseProbe {
            type Props = ();
            type Event = NoEvent;
            fn view(_: (), _: Scope<NoEvent>) -> impl IntoElement {
                let open = signal(true);
                let locked = signal(false);
                let p = ViewportProfile::default();
                view()
                    .relative()
                    .size_full()
                    .child(when(
                        move || open.get(),
                        move || {
                            oarchat_rich_dialog_reactive(
                                "rich-guard",
                                None,
                                "Rich Guarded",
                                None,
                                480.0,
                                p,
                                move || !locked.get(),
                                move || open.set(false),
                                text("rich-body"),
                                None,
                                text("rich-footer"),
                            )
                        },
                    ))
                    .child(
                        view().absolute().top(px(0.0)).left(px(0.0)).child(
                            ui_pressable("rich-toggle-lock", move || {
                                locked.set(!locked.get_untracked());
                            })
                            .h(px(24.0))
                            .child(text("toggle")),
                        ),
                    )
            }
        }
        let mut rcfg = EngineConfig::new(windowed_root::<RichDialogCloseProbe>());
        rcfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut rapp = Headless::start(rcfg).expect("start RichDialogCloseProbe");
        rapp.wait_for("id:rich-guard").expect("rich dialog mounted");
        rapp.press("id:rich-toggle-lock").expect("lock rich dialog");
        rapp.settle();
        let _ = rapp.press("id:rich-guard-close");
        rapp.settle();
        assert!(
            rapp.screen().layout("id:rich-guard").expect("q").is_some(),
            "locked rich dialog X button must not dismiss"
        );
        rapp.press("id:rich-toggle-lock")
            .expect("unlock rich dialog");
        rapp.settle();
        rapp.press("id:rich-guard-close")
            .expect("unlocked rich dialog X closes");
        rapp.wait_for_gone("id:rich-guard", std::time::Duration::from_secs(2))
            .expect("rich dialog dismissed once unlocked");
    }
}
