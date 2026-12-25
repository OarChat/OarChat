//! Quiet Precision v5.0 (Tide Slate) Auth Screen — Style B (Pure Ceramic Sanctuary)
//! + B1 Two-Step Progressive Email Registration (6-Digit Email OTP + Confirm Password).

use crate::live_api;
use crate::state::{ActiveOverlay, AuthStage, ClientStore};
use crate::{row_hover_wash, row_press_wash};
use nsh_core::element::input;
use nsh_core::element::{screen, stack};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use nsh_core::{AutoCapitalize, AutoFill, KeyboardType, PointerEvents};
use oarchat_theme::{OpsToastTone, TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant, OarChatDialogBannerTone, OarChatScrollExt, TideAdaptivePalette as P,
    TideIcon, ViewportProfile, google_brand_mark, oarchat_brand_mark, oarchat_button,
    oarchat_dialog_banner, oarchat_input, oarchat_tooltip, tide_icon, ui_col, ui_pressable, ui_row,
    ui_txt,
};

#[derive(Clone, Copy)]
struct AuthCtx {
    st: ClientStore,
    vp: ViewportProfile,
    touch: bool,
    fh: f32,
    fr: f32,
    bsz: f32,
}

struct FieldOpt<'a> {
    id: &'a str,
    val: Signal<String>,
    ph: &'a str,
    kb: KeyboardType,
    af: AutoFill,
    cap: AutoCapitalize,
}

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}
fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}
fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}
fn dot(sz: f32, bg: AdaptiveColor) -> View {
    view().w(px(sz)).h(px(sz)).rounded(px(R::FULL)).bg(bg)
}
fn toast(st: ClientStore, key: &'static str, tone: OpsToastTone) {
    st.show_toast(st.t(key).to_string(), tone);
}

pub(crate) fn clear_auth_error_banner(st: ClientStore) {
    if st.auth_status_banner_is_error.get_untracked() {
        batch(|| {
            st.auth_status_banner.set(None);
            st.auth_status_banner_is_error.set(false);
            st.auth_status_banner_go_signin.set(false);
        });
    }
}

pub(crate) fn set_auth_error_banner(st: ClientStore, msg: impl Into<String>, go_signin: bool) {
    batch(|| {
        st.auth_status_banner.set(Some(msg.into()));
        st.auth_status_banner_is_error.set(true);
        st.auth_status_banner_go_signin.set(go_signin);
    });
}

/// 0 = Empty, 1 = Weak, 2 = Fair, 3 = Strong
pub(crate) fn eval_password_strength(pwd: &str) -> usize {
    if pwd.is_empty() {
        return 0;
    }
    let l = (pwd.chars().count() >= 8) as u8;
    let u = pwd.chars().any(|c| c.is_ascii_uppercase());
    let lo = pwd.chars().any(|c| c.is_ascii_lowercase());
    let ex = pwd.chars().any(|c| !c.is_ascii_alphabetic());
    match l + (u && lo) as u8 + ex as u8 {
        0 | 1 => 1,
        2 => 2,
        _ => 3,
    }
}

/// Returns `true` when the token looks like a high-entropy link / recovery token
/// (e.g. 64-char hex or deep-link URL) rather than a 6-digit email OTP.
pub fn is_long_recovery_link_token(raw: &str) -> bool {
    let t = raw.trim();
    t.contains("://") || t.contains("token=") || t.len() >= 32
}

/// Controls visibility of the bottom "Try demo workspace" floor pill on the auth screen:
/// strictly hidden in Production Release builds (`!is_debug_build`) unless the connected
/// backend explicitly opts into demo mode (`demo_sandbox_mode` or `demo_enabled`).
pub(crate) fn should_show_auth_demo_entry(
    is_debug_build: bool,
    live_mode: bool,
    demo_enabled: bool,
    demo_sandbox_mode: bool,
) -> bool {
    is_debug_build || demo_sandbox_mode || (live_mode && demo_enabled)
}

/// Shared Quiet Precision v5.0 6-digit ceramic OTP grid used across Registration,
/// Forgot Password, and Verify Email flows.
pub(crate) fn email_otp_tiles(
    tile_prefix: &'static str,
    input_id: &'static str,
    code_sig: Signal<String>,
    vp: ViewportProfile,
    disabled: impl IntoReactive<bool> + Copy + 'static,
    on_edit: impl Fn() + 'static,
    on_submit: impl Fn() + 'static,
) -> View {
    let foc = signal(false);
    let touch = vp.is_touch || vp.is_compact_overlay();
    let th = [46.0, 48.0][touch as usize];
    let gap = [7.0, 5.0][(vp.width < 360.0) as usize];
    let rad = [R::MD, 11.0][touch as usize];
    let row = view().w_full().h_full().pointer_events(PointerEvents::None);
    let mut row = row.flex_row().gap(px(gap));
    for idx in 0..6usize {
        let ch = text(move || {
            let c = code_sig.get();
            c.chars()
                .nth(idx)
                .map(|x| x.to_string())
                .unwrap_or_default()
        });
        let ch = ch.font_family(TideFontFamilies::MONO).text_size(px(18.0));
        let ch = ch.font_weight(FontWeight::SEMIBOLD).tabular_nums();
        let ch = ch.text_color(P::ink());
        let bg = move || {
            let has = idx < code_sig.with(|c| c.chars().count());
            [P::surface(), P::subtle()][has as usize]
        };
        let bc = move || {
            let n = code_sig.with(|c| c.chars().count());
            if foc.get() && idx == n.min(5) {
                P::accent()
            } else {
                [P::line_strong(), P::accent_border()][(idx < n) as usize]
            }
        };
        let tid = format!("{tile_prefix}-{idx}");
        let cell = view().test_id(&tid).flex_1().min_w(px(0.0)).h_full();
        let cell = cell.rounded(px(rad)).bg(bg).border_1().border_color(bc);
        row = row.child(cell.items_center().justify_center().child(ch));
    }
    let i = input().test_id(input_id).absolute();
    let i = i.inset_0().size_full().bg(P::transparent());
    let i = i.text_color(P::transparent()).caret(false);
    let i = i.cursor(Cursor::Text).keyboard_type(KeyboardType::Number);
    let i = i.auto_fill(AutoFill::OneTimeCode).auto_correct(false);
    // Allow pasting formatted codes like "123 456" or "123-456" without pre-truncating digit 6.
    let i = i.auto_capitalize(AutoCapitalize::None).max_length(16);
    let i = i.disabled(disabled);
    let i = i.value(move || code_sig.get());
    let i = i.on_focus(move |_: &()| foc.set(true));
    let i = i.on_blur(move |_: &()| foc.set(false));
    let i = i.on_change(move |s: &str| {
        let d: String = s.chars().filter(char::is_ascii_digit).take(6).collect();
        code_sig.set(d);
        on_edit();
    });
    let i = i.on_submit(move |_: &str| on_submit());
    view().relative().w_full().h(px(th)).child(row).child(i)
}

fn raw_field_with_ime(
    o: FieldOpt<'_>,
    masked: impl IntoReactive<bool>,
    bc: impl IntoReactive<AdaptiveColor>,
    trail: Option<View>,
    ime: Option<(ElementRef, Signal<bool>)>,
    ctx: AuthCtx,
    sub: impl Fn() + 'static,
) -> View {
    let val = o.val;
    let i = input().test_id(o.id).flex_1().min_w(px(0.0)).h_full();
    let i = i.bg(P::transparent()).value(move || val.get());
    let i = i.placeholder(o.ph.to_string()).masked(masked);
    let i = i.keyboard_type(o.kb).auto_fill(o.af).auto_capitalize(o.cap);
    let i = i.auto_correct(false).text_size(px(ctx.bsz));
    let i = i.text_color(P::ink());
    let i = if let Some((iref, composing)) = ime {
        let rk = iref;
        i.element_ref(&iref)
            .on_composition_change(move |c: &Composition| composing.set(c.composing))
            .on_submit(move |_: &str| {
                if !composing.get_untracked() {
                    rk.commit_composition();
                    sub();
                }
            })
    } else {
        i.on_submit(move |_: &str| sub())
    };
    let st = ctx.st;
    let i = i.on_change(move |s: &str| {
        val.set(s.to_string());
        clear_auth_error_banner(st);
    });
    let r = ui_row(8.0).w_full().h(px(ctx.fh)).px(px(13.0));
    let r = r.rounded(px(ctx.fr)).bg(P::surface()).border_1();
    let r = r.border_color(bc).transition();
    let r = r.hover(|s| s.border_color(P::ink4()));
    let mut r = r.focus_within(|s| s.border_color(P::accent())).child(i);
    if let Some(t) = trail {
        r = r.child(t);
    }
    r
}

fn raw_field(
    o: FieldOpt<'_>,
    masked: impl IntoReactive<bool>,
    bc: impl IntoReactive<AdaptiveColor>,
    trail: Option<View>,
    ctx: AuthCtx,
    sub: impl Fn() + 'static,
) -> View {
    raw_field_with_ime(o, masked, bc, trail, None, ctx, sub)
}

fn email_field(ctx: AuthCtx, lbl_k: &'static str, sub: impl Fn() + 'static) -> View {
    let st = ctx.st;
    let val = st.auth_email;
    let i = input()
        .test_id("auth-email-input")
        .flex_1()
        .min_w(px(0.0))
        .h_full();
    let i = i.bg(P::transparent()).value(move || val.get());
    let i = i.placeholder("name@company.com".to_string()).masked(false);
    let i = i
        .keyboard_type(KeyboardType::Email)
        .auto_fill(AutoFill::Email)
        .auto_capitalize(AutoCapitalize::None);
    let i = i.auto_correct(false).text_size(px(ctx.bsz));
    let i = i.text_color(P::ink()).on_submit(move |_: &str| sub());
    let i = i.on_change(move |s: &str| {
        val.set(s.to_string());
        if st.sso_discover_result.with_untracked(Option::is_some) {
            st.sso_discover_result.set(None);
        }
        clear_auth_error_banner(st);
    });
    let r = ui_row(8.0).w_full().h(px(ctx.fh)).px(px(13.0));
    let r = r.rounded(px(ctx.fr)).bg(P::surface()).border_1();
    let r = r
        .border_color(move || {
            if st.auth_status_banner_is_error.get() {
                P::danger_border()
            } else {
                P::line_strong()
            }
        })
        .transition();
    let r = r.hover(|s| s.border_color(P::ink4()));
    let f = r.focus_within(|s| s.border_color(P::accent())).child(i);
    field_group(ctx.st.t(lbl_k), None, f)
}

fn eye_btn(id: &str, st: ClientStore, vis: Signal<bool>, touch: bool) -> View {
    let sz = [28.0, 44.0][touch as usize];
    let tip = oarchat_tooltip(move || {
        SharedString::from(st.tr(["nshAuthShow", "nshAuthHide"][vis.get() as usize]))
    });
    let ic = dynamic(move || {
        let icon = [TideIcon::Eye, TideIcon::EyeOff][vis.get() as usize];
        tide_icon(icon, 15.0, P::ink3())
    });
    let b = ui_pressable(id, move || vis.set(!vis.get()));
    let b = b.w(px(sz)).h(px(sz)).rounded(px(R::XS)).tooltip(tip);
    let b = b.hover(|s| s.bg(P::subtle())).active(|s| s.opacity(0.76));
    b.items_center().justify_center().child(ic)
}

fn main_pwd_field(ctx: AuthCtx, is_new: bool, sub: impl Fn() + 'static) -> View {
    let st = ctx.st;
    let vis = st.auth_show_password;
    let eye = eye_btn("auth-toggle-password-visibility", st, vis, ctx.touch);
    let o = FieldOpt {
        id: "auth-password-input",
        val: st.auth_password,
        ph: st.t("nshAuthPasswordPlaceholder"),
        kb: KeyboardType::Default,
        af: [AutoFill::Password, AutoFill::NewPassword][is_new as usize],
        cap: AutoCapitalize::None,
    };
    let bc = move || {
        if st.auth_status_banner_is_error.get() {
            P::danger_border()
        } else {
            P::line_strong()
        }
    };
    raw_field(o, move || !vis.get(), bc, Some(eye), ctx, sub)
}

fn field_group(lbl: &'static str, right: Option<View>, field: View) -> View {
    let l = tm(lbl, 12.5, P::ink2());
    match right {
        Some(r) => {
            let h = ui_row(8.0).w_full().justify_between().child(l).child(r);
            ui_col(6.0).w_full().child(h).child(field)
        }
        None => ui_col(6.0).w_full().child(l).child(field),
    }
}

/// mode: 0 = SignIn, 1 = RegStep1, 2 = RegStep2
fn primary_cta(ctx: AuthCtx, mode: usize, cb: impl Fn() + 'static) -> View {
    let st = ctx.st;
    let id = [
        "auth-submit-primary",
        "auth-send-register-code",
        "auth-submit-primary",
    ][mode];
    let keys = [
        ["nshAuthPrimarySignIn", "nshAuthConnecting"],
        ["nshAuthSendCodeBtn", "nshAuthSendingCode"],
        ["nshAuthVerifyAndCreate", "nshAuthConnecting"],
    ][mode];
    let busy = move || {
        if mode == 1 {
            st.auth_register_sending_code.get()
        } else {
            st.auth_loading.get()
        }
    };
    let cur = move || [Cursor::Pointer, Cursor::Default][busy() as usize];
    let has_ov = move || st.overlay.get().is_some();
    let b = ui_pressable(id, cb).mt(px(4.0)).cursor(cur).w_full();
    let b = b.h(px(ctx.fh)).rounded(px(ctx.fr)).bg(move || {
        if has_ov() {
            P::subtle()
        } else {
            P::brand_surface()
        }
    });
    let b = b.shadow_xs().hover(move |s| {
        s.bg(if st.overlay.get_untracked().is_some() {
            P::well()
        } else {
            P::brand_surface_deep()
        })
    });
    let b = b.active(|s| s.opacity(0.88)).flex_row().items_center();
    let t = text(move || st.t(keys[busy() as usize]))
        .text_size(px(ctx.bsz))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(move || if has_ov() { P::ink() } else { P::on_brand() });
    let mut b = b.justify_center().gap(px(6.0)).child(t);
    if mode == 1 {
        b = b.child(dynamic(move || {
            tide_icon(
                TideIcon::ArrowRight,
                15.0,
                if has_ov() { P::ink() } else { P::on_brand() },
            )
        }));
    }
    b
}

fn step_bars(step: u8) -> View {
    let bar = |bg: AdaptiveColor| view().w(px(18.0)).h(px(3.0)).rounded(px(R::FULL)).bg(bg);
    let s2 = (step == 2) as usize;
    let b1 = bar([P::accent(), P::accent_border()][s2]);
    let b2 = bar([P::well(), P::accent()][s2]);
    let t = tm(["1 / 2", "2 / 2"][s2], 11.5, P::ink3()).tabular_nums();
    ui_row(6.0).child(ui_row(4.0).child(b1).child(b2)).child(t)
}

fn status_banner(st: ClientStore, touch: bool) -> impl IntoElement {
    when(
        move || st.auth_status_banner.get().is_some(),
        move || {
            let is_err = move || st.auth_status_banner_is_error.get();
            let ic = view().flex_shrink_0().pt(px(1.5)).child(dynamic(move || {
                if is_err() {
                    tide_icon(TideIcon::AlertCircle, 15.0, P::red_text())
                } else {
                    tide_icon(TideIcon::Info, 15.0, P::accent())
                }
            }));
            let t = text(move || st.auth_status_banner.get().unwrap_or_default());
            let t = t.text_size(px(T::CAPTION)).line_height(px(18.0));
            let t = t
                .flex_1()
                .min_w(px(0.0))
                .text_color(move || if is_err() { P::red_text() } else { P::accent() });
            let go_signin = when(
                move || {
                    st.auth_status_banner_go_signin.get()
                        && st.auth_stage.get() == AuthStage::Register
                },
                move || {
                    let b = ui_pressable("auth-banner-go-signin", move || {
                        batch(|| {
                            st.auth_status_banner.set(None);
                            st.auth_status_banner_is_error.set(false);
                            st.auth_status_banner_go_signin.set(false);
                            st.auth_register_step.set(1);
                            st.auth_register_code.set(String::new());
                            st.auth_stage.set(AuthStage::SignIn);
                        });
                    });
                    let b = b
                        .flex_shrink_0()
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(R::XS))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line_strong())
                        .hover(|s| s.bg(P::subtle()))
                        .active(|s| s.opacity(0.76))
                        .items_center()
                        .justify_center();
                    let b = if touch { b.min_h(px(44.0)) } else { b };
                    b.child(tsb(st.t("nshAuthGoSignInNow"), T::CAPTION, P::accent()))
                },
            );
            let lead = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(ic)
                .child(t);
            let row = ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(lead)
                .child(go_signin);
            let b = view()
                .test_id("auth-status-banner")
                .mb(px(10.0))
                .w_full()
                .px(px(11.0))
                .py(px(8.0));
            let b = b
                .rounded(px(R::SM))
                .bg(move || {
                    if is_err() {
                        P::red_soft()
                    } else {
                        P::accent_soft()
                    }
                })
                .border_1()
                .border_color(move || {
                    if is_err() {
                        P::danger_border()
                    } else {
                        P::accent_border()
                    }
                });
            b.child(row)
        },
    )
}

fn render_magic_link_landing(
    ctx: AuthCtx,
    preview: oarchat_protocol::models::MagicLinkPreviewDto,
) -> View {
    let st = ctx.st;
    let sz = [36.0, 38.0][ctx.touch as usize];
    let mut hdr = view().w_full().flex_col().items_center();
    if !preview.hide_branding {
        let m = view()
            .test_id("magic-link-oarchat-brand")
            .w(px(sz))
            .h(px(sz))
            .rounded(px(10.0))
            .bg(P::ink())
            .shadow_xs()
            .items_center()
            .justify_center()
            .child(oarchat_brand_mark(20.0, P::on_ink()));
        hdr = hdr.child(m);
    }
    let title = tb(
        st.tr_args(
            "magicLinkLandingTitle",
            &[("workspace", &preview.workspace_name)],
        ),
        22.0,
        P::ink(),
    )
    .mt(px(14.0))
    .line_height(px(28.0))
    .text_center();
    let sub = text(st.tr_args("magicLinkLandingSub", &[("email", &preview.email_hint)]))
        .mt(px(6.0))
        .text_size(px(13.5))
        .line_height(px(20.0))
        .text_center()
        .text_color(P::ink3());
    hdr = hdr.child(title).child(sub);

    let mut ch_chips = ui_row(6.0).w_full().flex_wrap().justify_center();
    for ch in &preview.channel_names {
        ch_chips = ch_chips.child(
            view()
                .px(px(10.0))
                .py(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tm(format!("#{ch}"), 12.5, P::ink2()).line_height(px(18.0))),
        );
    }

    let invalid = preview.expired || preview.consumed || preview.revoked;
    let ws_slug = preview.workspace_slug.clone();
    let action_area = if invalid {
        let slug_resend = ws_slug.clone();
        let resend_input = oarchat_input(
            "auth-magic-link-resend-email",
            st.auth_email,
            st.t("magicLinkResendEmailPlaceholder"),
            ctx.vp,
            false,
        );
        let resend_btn = view().w_full().child(dynamic(move || {
            let slug_inner = slug_resend.clone();
            let var = if st.overlay.get().is_some() {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            };
            oarchat_button(
                "auth-magic-link-resend-btn",
                st.t("magicLinkResendBtn"),
                var,
                ctx.vp,
                move || {
                    let em = st.auth_email.get_untracked();
                    crate::live_api_ext::request_magic_link(st, em, slug_inner.clone());
                },
            )
            .w_full()
        }));
        ui_col(10.0)
            .w_full()
            .child(oarchat_dialog_banner(
                "magic-link-expired-banner",
                st.t("magicLinkExpiredBanner"),
                OarChatDialogBannerTone::Error,
            ))
            .child(resend_input)
            .child(resend_btn)
    } else {
        view().w_full().child(dynamic(move || {
            let var = if st.overlay.get().is_some() {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            };
            oarchat_button(
                "auth-magic-link-redeem-btn",
                st.t("magicLinkEnterBtn"),
                var,
                ctx.vp,
                move || crate::live_api_ext::redeem_magic_link(st),
            )
            .w_full()
        }))
    };

    let back_btn = oarchat_button(
        "auth-magic-link-back-btn",
        st.t("magicLinkBackToLogin"),
        OarChatButtonVariant::Ghost,
        ctx.vp,
        move || {
            batch(|| {
                st.magic_link_preview.set(None);
                st.magic_link_token.set(String::new());
                st.magic_link_busy.set(false);
            });
        },
    )
    .w_full();

    ui_col(16.0)
        .test_id("auth-magic-link-card")
        .w_full()
        .child(hdr)
        .child(
            ui_col(8.0)
                .w_full()
                .items_center()
                .child(tm(st.t("magicLinkChannelsLabel"), 12.0, P::ink3()))
                .child(ch_chips),
        )
        .child(action_area)
        .child(back_btn)
}

fn oauth_auth_shell(ctx: AuthCtx, step1: bool, form: View) -> View {
    let st = ctx.st;

    let s1 = step1 as usize;
    let title_k = ["nshAuthSignInTitle", "nshAuthRegisterTitle"][s1];
    let sub_k = ["nshAuthCleanSubSignIn", "nshAuthRegStep1Sub"][s1];
    let or_k = ["nshAuthOrEmail", "nshAuthOrEmailRegister"][s1];
    let prompt_k = ["nshAuthNoAccountPrompt", "nshAuthHasAccountPrompt"][s1];
    let link_k = ["nshAuthCreateAccountLink", "nshAuthBackToSignInLink"][s1];
    let dst = [AuthStage::Register, AuthStage::SignIn][s1];

    let sz = [36.0, 38.0][ctx.touch as usize];
    let hdr = view().w_full().child(dynamic(move || {
        let sso_disc = st.sso_discover_result.get();
        let wl_hide_brand = sso_disc
            .as_ref()
            .is_some_and(|d| d.white_label_hide_oarchat_brand);
        let title_text = sso_disc
            .as_ref()
            .and_then(|d| d.white_label_title.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| st.t(title_k).to_string());
        let sub_text = sso_disc
            .as_ref()
            .and_then(|d| d.white_label_subtitle.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| st.t(sub_k).to_string());

        let mut inner = view().w_full().flex_col().items_center();
        if !wl_hide_brand {
            let m = view()
                .test_id("auth-oarchat-brand-mark")
                .w(px(sz))
                .h(px(sz))
                .rounded(px(10.0))
                .bg(P::ink())
                .shadow_xs()
                .items_center()
                .justify_center()
                .child(oarchat_brand_mark(20.0, P::on_ink()));
            inner = inner.child(m);
        }
        let h = tb(title_text, 22.0, P::ink())
            .test_id("auth-white-label-title")
            .mt(px(16.0))
            .line_height(px(28.0))
            .text_center();
        let s = text(sub_text)
            .test_id("auth-white-label-subtitle")
            .mt(px(6.0))
            .text_size(px(13.5))
            .line_height(px(20.0))
            .text_center()
            .text_color(P::ink3());
        inner.child(h).child(s)
    }));

    let busy = move || st.auth_loading.get() || st.auth_register_sending_code.get();
    let cur = move || [Cursor::Pointer, Cursor::Default][busy() as usize];
    let g_cb = move || {
        if !busy() {
            if st.live_mode.get() {
                crate::live_api_ext::start_oauth_login(st, "google".to_string());
            } else {
                toast(st, "nshAuthGoogleOfflineHint", OpsToastTone::Info);
            }
        }
    };
    let g = ui_pressable("auth-oauth-google", g_cb).mt(px(22.0));
    let g = g.cursor(cur).w_full().h(px(ctx.fh)).px(px(16.0));
    let g = g.rounded(px(ctx.fr)).bg(P::surface()).border_1();
    let g = g.border_color(P::line_strong()).shadow_2xs();
    let g = g.hover(|s| s.bg(row_hover_wash()).border_color(P::ink4()));
    let g = g.active(|s| s.opacity(1.0).bg(row_press_wash())).flex_row();
    let g = g.items_center().justify_center().gap(px(10.0));
    let g_lbl = tm(
        move || {
            let oauth_busy = st.auth_loading.get() && st.pending_oauth_pkce.with(Option::is_some);
            st.t(if oauth_busy {
                "nshAuthGoogleConnecting"
            } else {
                "nshAuthGoogleContinue"
            })
        },
        ctx.bsz,
        P::ink(),
    );
    let g = g.child(google_brand_mark(18.0)).child(g_lbl);

    let ln = || view().flex_1().h(px(1.0)).bg(P::line());
    let or_t = text(st.t(or_k)).text_size(px(T::CAPTION));
    let or_t = or_t.text_color(P::ink3());
    let div = ui_row(12.0).my(px(18.0)).w_full();
    let div = div.child(ln()).child(or_t).child(ln());

    let sw_b = ui_pressable("auth-mode-switch", move || {
        batch(|| {
            st.auth_status_banner.set(None);
            st.auth_status_banner_is_error.set(false);
            st.auth_status_banner_go_signin.set(false);
            if dst == AuthStage::Register {
                st.auth_register_step.set(1);
            } else {
                st.auth_register_code.set(String::new());
            }
            st.auth_stage.set(dst);
        });
    });
    let mh = [24.0, 44.0][ctx.touch as usize];
    let sw_b = sw_b.px(px(6.0)).py(px(4.0)).min_h(px(mh));
    let sw_b = sw_b.rounded(px(R::XS)).hover(|s| s.bg(P::subtle()));
    let sw_b = sw_b.active(|s| s.opacity(0.76)).items_center();
    let sw_b = sw_b.justify_center();
    let sw_b = sw_b.child(tsb(st.t(link_k), T::SUBHEAD, P::accent()));
    let sw_p = text(st.t(prompt_k)).text_size(px(T::SUBHEAD));
    let sw_p = sw_p.text_color(P::ink3());
    let sw = ui_row(4.0).mt(px(16.0)).w_full().flex_wrap();
    let sw = sw.justify_center().child(sw_p).child(sw_b);

    let sandbox_card = when(
        move || !step1 && st.demo_sandbox_mode.get(),
        move || {
            let hours = st.demo_reset_interval_hours.get().max(1).to_string();
            let sub = st.tr_args("demoSandboxCardSub", &[("hours", &hours)]);
            let enter_btn = oarchat_button(
                "auth-demo-sandbox-enter",
                st.t("demoSandboxEnterBtn"),
                OarChatButtonVariant::Secondary,
                ctx.vp,
                move || live_api::submit_demo_sandbox_login(st),
            )
            .w_full();
            let title_row = ui_row(8.0)
                .w_full()
                .items_center()
                .child(dot(7.0, P::accent()))
                .child(tsb(st.t("demoSandboxCardTitle"), 14.0, P::ink()).line_height(px(20.0)));
            let desc = text(sub)
                .text_size(px(12.5))
                .line_height(px(18.0))
                .text_color(P::ink2());
            ui_col(10.0)
                .test_id("auth-demo-sandbox-card")
                .mt(px(18.0))
                .w_full()
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::selection_border())
                .child(title_row)
                .child(desc)
                .child(enter_btn)
        },
    );

    let sso_btn = view().w_full().child(dynamic(move || {
        let sso_disc = st.sso_discover_result.get();
        let api_base = st.api_base_url.get();
        if let Some(ref disc) = sso_disc
            && disc.sso_enabled
            && let Some(ref auth_url) = disc.authorize_url
            && is_allowed_sso_launch_url(auth_url, &api_base)
        {
            let proto_lbl = disc
                .protocol
                .as_deref()
                .unwrap_or("SSO")
                .to_ascii_uppercase();
            let u_open = auth_url.clone();
            oarchat_button(
                "auth-sso-continue-btn",
                st.tr_args("authEnterpriseSsoBtn", &[("protocol", &proto_lbl)]),
                OarChatButtonVariant::Secondary,
                ctx.vp,
                move || {
                    let u = u_open.clone();
                    let base = st.api_base_url.get_untracked();
                    if !is_allowed_sso_launch_url(&u, &base) {
                        return;
                    }
                    crate::live_api_ext::start_enterprise_sso_login(st, u);
                },
            )
            .w_full()
            .mt(px(10.0))
        } else if !step1 {
            oarchat_button(
                "auth-sso-check-btn",
                st.t("authEnterpriseSsoCheckBtn"),
                OarChatButtonVariant::Secondary,
                ctx.vp,
                move || {
                    let em = st.auth_email.get_untracked();
                    crate::live_api_ext::discover_enterprise_sso(st, em);
                },
            )
            .w_full()
            .mt(px(10.0))
        } else {
            view()
        }
    }));

    let mut v = view().w_full().flex_col();
    if step1 {
        let sb = view().w_full().mb(px(14.0)).items_center();
        v = v.child(sb.justify_center().child(step_bars(1)));
    }
    let v = v.child(hdr).child(sandbox_card).child(g).child(sso_btn);
    let v = v.child(div).child(form);
    v.child(sw)
}

fn otp_tiles(ctx: AuthCtx, on_submit: impl Fn() + 'static) -> View {
    let st = ctx.st;
    email_otp_tiles(
        "auth-otp-tile",
        "auth-register-code-input",
        st.auth_register_code,
        ctx.vp,
        move || st.auth_loading.get(),
        move || clear_auth_error_banner(st),
        on_submit,
    )
}

fn do_sign_in(st: ClientStore) {
    if st.auth_loading.get() {
        return;
    }
    let (em, pw) = (st.auth_email.get(), st.auth_password.get());
    if em.trim().is_empty() {
        set_auth_error_banner(st, st.tr("nshAuthNeedEmail"), false);
    } else if !live_api::is_valid_lookup_email(em.trim()) {
        set_auth_error_banner(st, st.tr("nshAuthNeedValidEmail"), false);
    } else if st.live_mode.get() {
        if pw.is_empty() {
            set_auth_error_banner(st, st.tr("nshAuthNeedPassword"), false);
        } else {
            live_api::submit_live_auth(st, false, em, pw, String::new(), None);
        }
    } else {
        batch(|| {
            st.auth_loading.set(false);
            st.auth_register_sending_code.set(false);
            st.magic_link_busy.set(false);
            st.auth_status_banner.set(None);
            st.auth_status_banner_is_error.set(false);
            st.auth_status_banner_go_signin.set(false);
            st.auth_stage.set(AuthStage::Authenticated);
        });
        toast(st, "nshAuthWelcomeBack", OpsToastTone::Success);
    }
}

fn do_reg_step2(st: ClientStore) {
    if st.auth_loading.get() {
        return;
    }
    let (em, code) = (st.auth_email.get(), st.auth_register_code.get());
    let nm = st.auth_display_name.get();
    let (pw, cfm) = (st.auth_password.get(), st.auth_password_confirm.get());
    let bad_code = code.len() != 6 || !code.bytes().all(|b| b.is_ascii_digit());
    let err = if bad_code {
        Some("nshAuthNeedCode")
    } else if nm.trim().is_empty() {
        Some("nshAuthNeedDisplayName")
    } else if pw.chars().count() < 8 {
        Some("nshAuthPasswordTooShort")
    } else if cfm.is_empty() {
        Some("nshAuthNeedConfirmPassword")
    } else if pw != cfm {
        Some("nshAuthPwdMatchMismatch")
    } else {
        None
    };
    if let Some(k) = err {
        set_auth_error_banner(st, st.tr(k), false);
    } else if st.live_mode.get() {
        live_api::submit_live_auth(st, true, em, pw, nm, Some(code));
    } else {
        batch(|| {
            st.current_user_name.set(nm.trim().to_string());
            st.auth_register_step.set(1);
            st.auth_register_code.set(String::new());
            st.auth_password.set(String::new());
            st.auth_password_confirm.set(String::new());
            st.auth_loading.set(false);
            st.auth_register_sending_code.set(false);
            st.magic_link_busy.set(false);
            st.auth_status_banner.set(None);
            st.auth_status_banner_is_error.set(false);
            st.auth_status_banner_go_signin.set(false);
            st.auth_stage.set(AuthStage::Authenticated);
        });
        live_api::start_register_code_countdown(st, 0);
        toast(st, "nshAuthWelcomeBack", OpsToastTone::Success);
    }
}

fn render_sign_in(ctx: AuthCtx) -> View {
    let st = ctx.st;
    let fg = ui_pressable("auth-forgot-link", move || {
        st.overlay.set(Some(ActiveOverlay::ForgotPassword));
    });
    let fg = fg.px(px(6.0)).py(px([2.0, 6.0][ctx.touch as usize]));
    let fg = if ctx.touch {
        fg.min_h(px(44.0)).items_center().justify_center()
    } else {
        fg
    };
    let fg = fg.rounded(px(R::XS)).hover(|s| s.bg(P::subtle()));
    let fg = fg.active(|s| s.opacity(0.70));
    let fg = fg.child(tm(st.t("nshAuthForgotPassword"), T::CAPTION, P::ink3()));
    let em = email_field(ctx, "nshAuthEmailLabel", move || do_sign_in(st));
    let pw_in = main_pwd_field(ctx, false, move || do_sign_in(st));
    let pw = field_group(st.t("nshAuthPasswordLabel"), Some(fg), pw_in);
    let cta = primary_cta(ctx, 0, move || do_sign_in(st));
    let action_block = ui_col(0.0)
        .w_full()
        .child(status_banner(st, ctx.touch))
        .child(cta);
    let form = ui_col(14.0)
        .w_full()
        .child(em)
        .child(pw)
        .child(action_block);
    oauth_auth_shell(ctx, false, form)
}

fn render_reg_step1(ctx: AuthCtx) -> View {
    let st = ctx.st;
    let send = move || live_api::send_register_email_code(st, st.auth_email.get());
    let em = email_field(ctx, "nshAuthWorkEmail", send);
    let action_block = ui_col(0.0)
        .w_full()
        .child(status_banner(st, ctx.touch))
        .child(primary_cta(ctx, 1, send));
    let form = ui_col(14.0).w_full().child(em).child(action_block);
    oauth_auth_shell(ctx, true, form)
}

fn render_reg_step2(ctx: AuthCtx) -> View {
    let st = ctx.st;
    let send = move || live_api::send_register_email_code(st, st.auth_email.get());
    let sbar = move |i: u8| {
        view().flex_1().h(px(2.5)).rounded(px(R::FULL)).bg(move || {
            match (eval_password_strength(&st.auth_password.get()), i) {
                (1, 0) => P::red(),
                (2, 0 | 1) => P::amber_text(),
                (3, _) => P::green(),
                _ => P::well(),
            }
        })
    };

    let back = ui_pressable("auth-register-back", move || {
        st.pop_mobile_screen(move || {
            batch(|| {
                st.auth_status_banner.set(None);
                st.auth_status_banner_is_error.set(false);
                st.auth_status_banner_go_signin.set(false);
                st.auth_register_step.set(1);
            });
        });
    });
    let bh = [28.0, 44.0][ctx.touch as usize];
    let back = back.ml(px(-6.0)).px(px(6.0)).min_h(px(bh));
    let back = back.rounded(px(R::XS)).hover(|s| s.bg(P::subtle()));
    let back = back.active(|s| s.opacity(0.76)).flex_row();
    let back = back.items_center().gap(px(4.0));
    let back = back.child(tide_icon(TideIcon::ArrowLeft, 14.0, P::ink2()));
    let back = back.child(tm(st.t("nshAuthChangeEmail"), 12.5, P::ink2()));

    let cool = move || st.auth_register_cooldown_secs.get() > 0;
    let rcur = move || {
        let b = cool() || st.auth_register_sending_code.get();
        [Cursor::Pointer, Cursor::Default][b as usize]
    };
    let rbtn = ui_pressable("auth-resend-register-code", move || {
        if !cool() {
            send();
        }
    });
    let rh = [24.0, 44.0][ctx.touch as usize];
    let rbtn = rbtn.cursor(rcur).px(px(6.0)).min_h(px(rh));
    let rbtn = rbtn.rounded(px(R::XS)).items_center().justify_center();
    let rbtn =
        rbtn.hover(move |s| s.bg(move || [P::accent_soft(), P::transparent()][cool() as usize]));
    let rt = tm(
        move || {
            let s = st.auth_register_cooldown_secs.get();
            if s > 0 {
                st.tr_args("nshAuthResendCountdown", &[("seconds", &s.to_string())])
            } else {
                st.tr("nshAuthResendCode")
            }
        },
        T::CAPTION,
        P::accent(),
    );
    let rt = rt.tabular_nums();
    let rbtn = rbtn.child(rt.text_color(move || [P::accent(), P::ink3()][cool() as usize]));

    let em_t = tsb(move || st.auth_email.get(), 12.5, P::ink()).truncate();
    let em_l = ui_row(8.0).flex_1().min_w(px(0.0));
    let em_l = em_l.child(dot(7.0, P::green_dot())).child(em_t);
    let pill = ui_row(8.0).mt(px(14.0)).w_full().px(px(12.0)).py(px(8.0));
    let pill = pill.rounded(px(R::MD)).bg(P::subtle()).border_1();
    let pill = pill.border_color(P::line()).justify_between();
    let pill = pill.child(em_l).child(rbtn);

    let name_ref = element_ref();
    let name_composing = signal(false);
    let submit_step2 = move || {
        name_ref.commit_composition();
        name_composing.set(false);
        do_reg_step2(st);
    };

    let full = move || st.auth_register_code.get().len() == 6;
    let ck = ["nshAuthEmailCodeHint", "nshAuthEmailCodeFilled"];
    let ch_t = tm(move || st.t(ck[full() as usize]), 11.5, P::ink3());
    let ch_h = view().child(ch_t.text_color(move || [P::ink3(), P::green()][full() as usize]));
    let tiles = otp_tiles(ctx, submit_step2);
    let otp = field_group(st.t("nshAuthEmailCodeLabel"), Some(ch_h), tiles);

    let no = FieldOpt {
        id: "auth-display-name",
        val: st.auth_display_name,
        ph: st.t("nshAuthNamePlaceholder"),
        kb: KeyboardType::Default,
        af: AutoFill::Name,
        cap: AutoCapitalize::Words,
    };
    let nm_in = raw_field_with_ime(
        no,
        false,
        P::line_strong(),
        None,
        Some((name_ref, name_composing)),
        ctx,
        submit_step2,
    );
    let nm = field_group(st.t("nshAuthNameLabel"), None, nm_in);

    let sk = [
        "nshAuthPwdMinHint",
        "nshAuthPwdStrengthWeak",
        "nshAuthPwdStrengthFair",
        "nshAuthPwdStrengthStrong",
    ];
    let ph = tm(
        move || st.t(sk[eval_password_strength(&st.auth_password.get())]),
        11.5,
        P::ink3(),
    );
    let bars = view().w_full().flex_row().gap(px(4.0));
    let bars = bars.child(sbar(0)).child(sbar(1)).child(sbar(2));
    let pw_in = main_pwd_field(ctx, true, submit_step2);
    let pw_lbl = st.t("nshAuthSetPasswordLabel");
    let pw = field_group(pw_lbl, Some(view().child(ph)), pw_in).child(bars);

    let cs = move || {
        let (a, b) = (st.auth_password.get(), st.auth_password_confirm.get());
        [0, [2, 1][(a == b) as usize]][(!b.is_empty()) as usize]
    };
    let mk = ["nshAuthPwdMatchOk", "nshAuthPwdMatchMismatch"];
    let cf_t = tm(
        move || if cs() == 0 { "" } else { st.t(mk[cs() - 1]) },
        11.5,
        P::ink3(),
    );
    let cf_h = view().child(cf_t.text_color(move || [P::ink3(), P::green(), P::red()][cs()]));
    let vis2 = st.auth_show_password_confirm;
    let eye2 = eye_btn(
        "auth-toggle-password-confirm-visibility",
        st,
        vis2,
        ctx.touch,
    );
    let co = FieldOpt {
        id: "auth-password-confirm-input",
        val: st.auth_password_confirm,
        ph: st.t("nshAuthConfirmPasswordPlaceholder"),
        kb: KeyboardType::Default,
        af: AutoFill::NewPassword,
        cap: AutoCapitalize::None,
    };
    let cbc = move || [P::line_strong(), P::green(), P::red()][cs()];
    let cf_in = raw_field(co, move || !vis2.get(), cbc, Some(eye2), ctx, submit_step2);
    let cf = field_group(st.t("nshAuthConfirmPasswordLabel"), Some(cf_h), cf_in);

    let cta = primary_cta(ctx, 2, submit_step2);
    let action_block = ui_col(0.0)
        .w_full()
        .child(status_banner(st, ctx.touch))
        .child(cta);
    let form = ui_col(13.0).mt(px(14.0)).w_full().child(otp).child(nm);
    let form = form.child(pw).child(cf).child(action_block);

    let top = ui_row(0.0).w_full().mb(px(12.0)).justify_between();
    let top = top.child(back).child(step_bars(2));
    let tsz = [20.0, 21.0][ctx.touch as usize];
    let t = tb(st.t("nshAuthRegStep2Title"), tsz, P::ink()).line_height(px(27.0));
    let s = text(st.t("nshAuthRegStep2Sub")).mt(px(4.0));
    let s = s
        .text_size(px(13.0))
        .line_height(px(19.0))
        .text_color(P::ink3());
    let v = view().w_full().flex_col().child(top).child(t);
    let v = v.child(s).child(pill);
    v.child(form)
}

pub fn auth_screen(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let vf = store.viewport_flags_memo.get_untracked();
    let desk = !vf.is_compact_shell;
    let touch = vf.is_touch || !desk;
    let (t, d) = (touch as usize, desk as usize);
    let ctx = AuthCtx {
        st: store,
        vp,
        touch,
        fh: [44.0, 48.0][t],
        fr: [R::MD, 12.0][t],
        bsz: [T::BODY_DESKTOP, T::BODY_MOBILE][t],
    };

    let mk_floor = move || {
        when(
            move || {
                should_show_auth_demo_entry(
                    cfg!(debug_assertions),
                    store.live_mode.get(),
                    store.demo_enabled.get(),
                    store.demo_sandbox_mode.get(),
                )
            },
            move || {
                let demo = move || {
                    if !store.auth_loading.get() {
                        if store.demo_sandbox_mode.get() {
                            live_api::submit_demo_sandbox_login(store);
                        } else if store.live_mode.get() && store.demo_enabled.get() {
                            let (e, p) =
                                ("demo@oarchat.com".to_string(), "oarchat-demo".to_string());
                            store.auth_email.set(e.clone());
                            store.auth_password.set(p.clone());
                            live_api::submit_live_auth(store, false, e, p, String::new(), None);
                        } else if store.live_mode.get() {
                            store.enter_local_demo();
                            toast(store, "nshAuthEnteredDemo", OpsToastTone::Success);
                        } else {
                            batch(|| {
                                store.auth_loading.set(false);
                                store.auth_register_sending_code.set(false);
                                store.magic_link_busy.set(false);
                                store.auth_stage.set(AuthStage::Authenticated);
                            });
                            toast(store, "nshAuthEnteredDemo", OpsToastTone::Success);
                        }
                    }
                };
                let show_dev_badge = move || {
                    cfg!(debug_assertions)
                        && !store.demo_sandbox_mode.get()
                        && !(store.live_mode.get() && store.demo_enabled.get())
                };
                let dev_tag = when(show_dev_badge, move || {
                    view()
                        .test_id("auth-dev-demo-badge")
                        .px(px(5.5))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(P::well())
                        .child(
                            text(store.t("nshAuthDevBadge"))
                                .font_family(TideFontFamilies::MONO)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::ink2()),
                        )
                });
                let pill = ui_pressable("auth-enter-demo-btn", demo)
                    .pl(px(if touch { 10.0 } else { 8.0 }))
                    .pr(px(if touch { 14.0 } else { 12.0 }))
                    .py(px(if touch { 8.0 } else { 6.0 }))
                    .min_h(px([30.0, 44.0][t]))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|s| s.bg(P::surface()).border_color(P::line_strong()))
                    .active(|s| s.opacity(0.80))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(dev_tag)
                    .child(tm(store.t("nshAuthFloorDemoClean"), T::CAPTION, P::ink2()))
                    .child(tide_icon(TideIcon::ArrowUpRight, 12.0, P::ink3()));
                view()
                    .mt(px([18.0, 20.0][d]))
                    .w_full()
                    .max_w(px(416.0))
                    .items_center()
                    .justify_center()
                    .child(pill)
            },
        )
    };

    let mk_wash = move || {
        let glow = view().w(px([420.0, 900.0][d])).h(px([240.0, 540.0][d]));
        let glow = glow.rounded(px(R::FULL)).bg_radial();
        let glow = glow
            .gradient_from(P::accent_soft())
            .gradient_to(P::transparent());
        let glow = glow.opacity([0.45, 0.55][d]);
        let wash = view().absolute().top(px([-120.0, -240.0][d]));
        let wash = wash.left_0().right_0().items_center();
        wash.pointer_events(PointerEvents::None).child(glow)
    };
    let root = view().test_id("auth-screen").relative().size_full();
    let root = root.overflow_hidden().bg([P::surface(), P::canvas()][d]);

    let has_magic = computed(move || store.magic_link_preview.with(Option::is_some));
    if desk {
        let auth_body = dynamic(move || {
            if has_magic.get() {
                view()
                    .w_full()
                    .child(dynamic(move || {
                        store
                            .magic_link_preview
                            .get()
                            .map_or_else(view, |preview| render_magic_link_landing(ctx, preview))
                    }))
                    .key("auth-magic-link")
            } else if store.auth_stage.get() != AuthStage::Register {
                render_sign_in(ctx).key("auth-sign-in")
            } else if store.auth_register_step.get() == 2 {
                render_reg_step2(ctx).key("auth-reg-2")
            } else {
                render_reg_step1(ctx).key("auth-reg-1")
            }
        });
        let card = view().test_id("auth-stage-card").w_full().max_w(px(416.0));
        let card = card.px(px(34.0)).pt(px(30.0)).pb(px(28.0));
        let card = card.rounded(px(18.0)).bg(P::surface()).border_1();
        let card = card.border_color(P::line()).shadow_md().flex_col();
        let stg = view().w_full().max_w(px(416.0)).flex_col().items_center();
        let stg = stg.child(card.child(auth_body)).child(mk_floor());
        let drag = when(
            move || !store.viewport_flags_memo.get().is_touch,
            move || {
                view()
                    .test_id("auth-window-drag-strip")
                    .absolute()
                    .top(px(0.0))
                    .left_0()
                    .right_0()
                    .h(move || px(store.viewport_chrome_memo.get().titlebar_height.max(32.0)))
                    .window_drag(true)
            },
        );
        let inn = view()
            .w_full()
            .min_h(relative(1.0))
            .pl(move || {
                px(24.0
                    + if store.viewport_flags_memo.get().is_touch {
                        store.viewport_chrome_memo.get().safe_left
                    } else {
                        0.0
                    })
            })
            .pr(move || {
                px(24.0
                    + if store.viewport_flags_memo.get().is_touch {
                        store.viewport_chrome_memo.get().safe_right
                    } else {
                        0.0
                    })
            })
            .pt(move || {
                px(44.0
                    + if store.viewport_flags_memo.get().is_touch {
                        store.viewport_chrome_memo.get().safe_top
                    } else {
                        0.0
                    })
            })
            .pb(move || {
                px(32.0
                    + if store.viewport_flags_memo.get().is_touch {
                        keyboard_height()
                            .0
                            .max(0.0)
                            .max(store.viewport_chrome_memo.get().safe_bottom)
                    } else {
                        0.0
                    })
            })
            .items_center();
        let sc = scroll()
            .test_id("auth-scroll")
            .size_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
            .child(inn.justify_center().child(stg));
        root.child(mk_wash()).child(sc).child(drag)
    } else {
        let pad = [24.0, 16.0][(vp.width < 360.0) as usize];
        let routes = computed(move || {
            if store.auth_stage.get() == AuthStage::Register && store.auth_register_step.get() == 2
            {
                vec![0u8, 1u8]
            } else {
                vec![0u8]
            }
        });
        let anim = move || {
            if store.reduce_motion_memo.get() {
                nsh_core::ScreenAnimation::None
            } else {
                nsh_core::ScreenAnimation::Default
            }
        };
        let can_pop = move || store.overlay.with(Option::is_none);
        let nav = stack().size_full().child(each(
            move || routes.get(),
            |step| *step,
            move |step, _| {
                let step = step.get_untracked();
                let page_body = if step == 0 {
                    view().w_full().child(dynamic(move || {
                        if has_magic.get() {
                            view()
                                .w_full()
                                .child(dynamic(move || {
                                    store.magic_link_preview.get().map_or_else(view, |preview| {
                                        render_magic_link_landing(ctx, preview)
                                    })
                                }))
                                .key("auth-magic-link")
                        } else if store.auth_stage.get() == AuthStage::Register {
                            render_reg_step1(ctx).key("auth-reg-1")
                        } else {
                            render_sign_in(ctx).key("auth-sign-in")
                        }
                    }))
                } else {
                    render_reg_step2(ctx).key("auth-reg-2")
                };
                let stg = view().test_id("auth-stage-card").w_full().max_w(px(420.0));
                let stg = stg.flex_col().child(page_body).child(mk_floor());
                let inn = view()
                    .w_full()
                    .pl(move || px(pad + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(pad + store.viewport_chrome_memo.get().safe_right))
                    .pt(move || px(62.0 + store.viewport_chrome_memo.get().full_bleed_top_inset()))
                    .pb(move || {
                        let kb = keyboard_height().0.max(0.0);
                        let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                        px(if kb > 0.0 { 16.0 } else { 28.0 + sb })
                    })
                    .items_center();
                let sc = scroll()
                    .test_id("auth-scroll")
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .child(inn.child(stg));
                let page_wrap = view()
                    .relative()
                    .size_full()
                    .pb(move || px(keyboard_height().0.max(0.0)))
                    .overflow_hidden()
                    .bg(P::surface())
                    .flex_col()
                    .child(mk_wash())
                    .child(sc);
                let mut pg = screen()
                    .header_visible(false)
                    .animation(anim)
                    .child(page_wrap);
                if step == 1 {
                    pg = pg
                        .pop_on_swipe(can_pop)
                        .pop_on_back(can_pop)
                        .on_dismiss(move |_: &()| {
                            batch(|| {
                                store.auth_status_banner.set(None);
                                store.auth_status_banner_is_error.set(false);
                                store.auth_status_banner_go_signin.set(false);
                                store.auth_register_step.set(1);
                            });
                        });
                }
                pg
            },
        ));
        let compact_drag = when(
            move || {
                !store.viewport_flags_memo.get().is_touch
                    && store.viewport_chrome_memo.get().titlebar_height > 0.0
            },
            move || {
                view()
                    .test_id("auth-window-drag-strip")
                    .absolute()
                    .top(px(0.0))
                    .left_0()
                    .right_0()
                    .h(move || px(store.viewport_chrome_memo.get().titlebar_height.max(32.0)))
                    .window_drag(true)
            },
        );
        root.child(nav).child(compact_drag)
    }
}

pub(crate) fn is_safe_sso_launch_url(raw: &str) -> bool {
    let u = raw.trim();
    if u.is_empty() || !oarchat_markdown::is_safe_link_url(u) {
        return false;
    }
    let Some((scheme, host, _port)) = crate::live_api_ext::parse_scheme_host_port(u) else {
        return false;
    };
    match scheme.as_str() {
        "https" => {
            host == "127.0.0.1"
                || host == "localhost"
                || !crate::live_api_ext::is_private_or_loopback_host(&host)
        }
        "http" => host == "127.0.0.1" || host == "localhost",
        _ => false,
    }
}

pub(crate) fn is_allowed_sso_launch_url(raw: &str, api_base_url: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && (is_safe_sso_launch_url(trimmed)
            || crate::live_api_ext::is_allowed_external_url(trimmed, api_base_url))
}

#[cfg(test)]
mod sso_url_tests {
    use super::{is_allowed_sso_launch_url, is_safe_sso_launch_url};

    #[test]
    fn allows_https_and_dev_loopback_and_rejects_unsafe_schemes() {
        assert!(is_safe_sso_launch_url(
            "https://chat.acme.eu/v1/auth/sso/acme/saml/login"
        ));
        assert!(is_safe_sso_launch_url("http://127.0.0.1:8080/v1/auth/sso"));
        assert!(is_safe_sso_launch_url("http://localhost:3000/v1/auth/sso"));
        assert!(is_safe_sso_launch_url("https://127.0.0.1:8443/v1/auth/sso"));
        assert!(is_safe_sso_launch_url("https://localhost:8443/v1/auth/sso"));
        assert!(!is_safe_sso_launch_url("javascript:alert(1)"));
        assert!(!is_safe_sso_launch_url("file:///etc/passwd"));
        assert!(!is_safe_sso_launch_url("http://evil.example.com/sso"));
        assert!(!is_safe_sso_launch_url("http://localhost.evil.com/sso"));
        // F-0a510c2c0d: reject URL userinfo spoofing loopback prefix and private/non-canonical hosts
        assert!(!is_safe_sso_launch_url(
            "http://127.0.0.1:8080@evil.example/sso"
        ));
        assert!(!is_safe_sso_launch_url(
            "http://localhost:3000@evil.example/sso"
        ));
        assert!(!is_safe_sso_launch_url(
            "https://user:pass@chat.acme.eu/sso"
        ));
        assert!(!is_safe_sso_launch_url("https://0177.0.0.1/sso"));
        assert!(!is_safe_sso_launch_url("https://169.254.169.254/sso"));
        assert!(!is_safe_sso_launch_url("https://"));
        assert!(!is_safe_sso_launch_url(""));

        // Self-hosted private/LAN/.internal/.local origins are permitted ONLY when matching api_base_url.
        assert!(is_allowed_sso_launch_url(
            "https://chat.internal/v1/auth/sso/acme/oidc/login",
            "https://chat.internal"
        ));
        assert!(is_allowed_sso_launch_url(
            "https://192.168.10.25:8443/v1/auth/sso/acme/saml/login",
            "https://192.168.10.25:8443"
        ));
        assert!(is_allowed_sso_launch_url(
            "https://oarchat.local/v1/auth/sso/acme/oidc/login",
            "https://oarchat.local"
        ));
        assert!(is_allowed_sso_launch_url(
            "https://localhost:8443/v1/auth/sso/acme/oidc/login",
            "https://api.oarchat.com"
        ));
        assert!(!is_allowed_sso_launch_url(
            "https://chat.internal/v1/auth/sso/acme/oidc/login",
            "https://api.oarchat.com"
        ));
        assert!(!is_allowed_sso_launch_url(
            "https://192.168.10.25/v1/auth/sso/acme/saml/login",
            "https://api.oarchat.com"
        ));
        assert!(!is_allowed_sso_launch_url(
            "https://169.254.169.254/latest/meta-data/",
            "https://chat.internal"
        ));
    }
}
