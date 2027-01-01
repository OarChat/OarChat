//! Redesigned Quiet Precision v5.0 (Tide Slate) NSH views for all Official Ops Console routes & overlays.

use crate::api::*;
use crate::config_view;
use crate::kit::*;
use crate::{
    ConfirmClearField, OpsConsoleState, OpsDrawer, OpsRoute, PendingConfirm, PendingSponsor,
    email_delivery_failure_toast, toast_for_storage_gc,
};
use nsh_core::prelude::*;
use oarchat_protocol::ops::OpsAbuseHitItem;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatDialogBannerTone, TideAdaptivePalette as P, TideIcon,
    ViewportProfile, oarchat_action_button, oarchat_brand_mark, oarchat_dialog_banner, tide_icon,
    ui_col, ui_pressable, ui_row,
};
use serde_json::{Value, json};

macro_rules! confirm {
    ($s:expr, $dest:expr, $m:expr, $ep:expr, $pl:expr; $t:expr, $b:expr, $lbl:expr, $ok:expr) => {
        $s.pending_confirm.set(Some(PendingConfirm::new(
            [
                $t.into(),
                $b.into(),
                $lbl.into(),
                $m.into(),
                $ep.into(),
                $ok.into(),
            ],
            $dest,
            $pl,
        )))
    };
    ($s:expr, $dest:expr, $m:expr, $ep:expr, $pl:expr, clear: [$($cf:expr),+ $(,)?]; $t:expr, $b:expr, $lbl:expr, $ok:expr) => {
        $s.pending_confirm.set(Some(PendingConfirm::with_clear(
            [
                $t.into(),
                $b.into(),
                $lbl.into(),
                $m.into(),
                $ep.into(),
                $ok.into(),
            ],
            $dest,
            $pl,
            vec![$($cf),+],
        )))
    };
}

pub fn normalize_totp_code(raw: &str) -> Option<String> {
    let code: String = raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    (code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())).then_some(code)
}

pub fn is_failed_mail_status(status: &str) -> bool {
    matches!(status, "retrying" | "abandoned")
}

pub fn ws_status_badge_spec(raw: &str) -> (&'static str, PillTone) {
    match raw {
        "suspended" => ("已冻结", PillTone::Red),
        "read_only_frozen" => ("只读冻结", PillTone::Red),
        "quota_warn" => ("存储告警", PillTone::Amber),
        _ => ("活跃", PillTone::Green),
    }
}

pub fn storage_lease_badge_spec(raw: &str) -> (&'static str, PillTone) {
    match raw {
        "committed" => ("已提交", PillTone::Green),
        "stale_lease" => ("待回收租约", PillTone::Amber),
        "uploading" => ("上传中", PillTone::Accent),
        "presigned" => ("已预签名", PillTone::Neutral),
        "expired_ticket" => ("票据已过期", PillTone::Red),
        _ => ("未知状态", PillTone::Neutral),
    }
}

pub fn matches_audit_category(cat: &str, action: &str) -> bool {
    match cat {
        "all" => true,
        "security" | "security." => {
            action.starts_with("ratelimit.")
                || action.starts_with("webhook.")
                || action.starts_with("storage.")
                || action.starts_with("admin_operator.")
        }
        prefix => action.starts_with(prefix),
    }
}

pub fn parse_license_duration_days(raw: &str) -> Result<i64, &'static str> {
    let t = raw.trim();
    if t.is_empty() {
        return Err("请输入有效授权天数（1 ~ 3650 之间的正整数）");
    }
    let days = t
        .parse::<i64>()
        .map_err(|_| "有效天数必须为正整数（1 ~ 3650）")?;
    if !(1..=3650).contains(&days) {
        return Err("有效天数必须在 1 ~ 3650 天之间");
    }
    Ok(days)
}

fn to_val(v: impl serde::Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_else(|_| json!({}))
}

fn mut_ok(s: OpsConsoleState, m: &str, ep: &str, b: Value, msg: &str) {
    s.run_mutation(m, ep, b, msg, OpsToastTone::Success);
}

fn mut_info(s: OpsConsoleState, m: &str, ep: &str, b: Value, msg: &str) {
    s.run_mutation(m, ep, b, msg, OpsToastTone::Info);
}

/* ============================================================================
Auth Gate & Forced MFA Enrollment
============================================================================ */
pub fn render_auth_gate(state: OpsConsoleState) -> View {
    let show_dev = move || {
        state
            .bootstrap
            .get()
            .is_some_and(|b| !b.has_operators && b.allow_dev_setup)
    };
    let clear_login_err = move || {
        if state.login_error.with_untracked(Option::is_some) {
            state.login_error.set(None);
        }
    };
    let on_login = move || {
        if state.auth_busy.get_untracked() {
            return;
        }
        let (base, email, pw, totp) = (
            state.base_url.get_untracked(),
            state.login_email.get_untracked(),
            state.login_password.get_untracked(),
            state.login_totp_code.get_untracked(),
        );
        if email.trim().is_empty() {
            state.login_error.set(Some("请输入管理员邮箱".into()));
            return;
        }
        if pw.is_empty() {
            state.login_error.set(Some("请输入管理员密码".into()));
            return;
        }
        let Some((epoch, seq)) = state.begin_auth_request() else {
            return;
        };
        state.login_error.set(None);
        let (setup, name) = (show_dev(), state.bootstrap_name.get_untracked());
        Owner::detached().run(move || {
            spawn(async move {
                let dn = if name.trim().is_empty() {
                    "Official Owner"
                } else {
                    name.trim()
                };
                let (p, b) = if setup {
                    (
                        "/ops/v1/auth/setup-dev",
                        json!({ "email": email, "password": pw, "display_name": dn }),
                    )
                } else {
                    let mut payload = json!({ "email": email, "password": pw });
                    let clean_totp: String = totp
                        .chars()
                        .filter(|c| !c.is_whitespace() && *c != '-')
                        .collect();
                    if !clean_totp.is_empty() {
                        payload["totp_code"] = json!(clean_totp);
                    }
                    ("/ops/v1/auth/login", payload)
                };
                match ops_request_typed::<Value, OperatorSession>(&base, "POST", p, None, Some(&b))
                    .await
                {
                    Ok(sess) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        state.bump_session_epoch();
                        let needs_mfa = sess.mfa_enrollment_required;
                        state.mail_probe_to_input.set(sess.operator.email.clone());
                        let cur = state.route.get_untracked();
                        let cur_allowed =
                            cur == OpsRoute::StaffAdmins || sess.has_perm(cur.read_perm());
                        if !cur_allowed
                            && let Some(first) = OpsRoute::ALL
                                .into_iter()
                                .find(|r| sess.has_perm(r.read_perm()))
                        {
                            state.route.set(first);
                            state.bump_route_epoch();
                            crate::replace_browser_path(&state.route_browser_path(first));
                        }
                        state.login_error.set(None);
                        state.session.set(Some(sess));
                        state.login_password.set(String::new());
                        state.login_totp_code.set(String::new());
                        if needs_mfa {
                            state.show_toast(
                                "生产环境必须先完成 TOTP 双因素认证绑定",
                                OpsToastTone::Warning,
                            );
                        } else {
                            state.show_toast("已登录 OarChat 官方运维台", OpsToastTone::Success);
                            state.refresh_active_route();
                        }
                    }
                    Err(e) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        state.login_error.set(Some(e.message));
                    }
                }
            });
        });
    };

    let brand = ui_row(10.0)
        .pb(px(14.0))
        .border_b_1()
        .border_color(P::line())
        .child(
            view()
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(9.0))
                .bg(P::ink())
                .items_center()
                .justify_center()
                .child(oarchat_brand_mark(20.0, P::on_ink())),
        )
        .child(
            ui_col(1.0)
                .child(txt_sb("OarChat Official Ops Console", T::TITLE, P::ink()))
                .child(txt(
                    "Zero-Content-Peek · CSRF + RBAC + TOTP MFA",
                    T::MICRO,
                    P::ink3(),
                )),
        );

    let login_err_banner = dynamic(move || {
        state.login_error.get().map_or_else(view, |err| {
            view().w_full().pb(px(10.0)).child(oarchat_dialog_banner(
                "ops-login-error-banner",
                err,
                OarChatDialogBannerTone::Error,
            ))
        })
    });
    let card = ui_col(12.0)
        .test_id("ops-auth-card")
        .w(px(420.0))
        .max_w(px(420.0))
        .p(px(24.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_md()
        .child(brand)
        .child(when(show_dev, move || {
            inp(
                "ops-bootstrap-name",
                state.bootstrap_name,
                "管理员显示名称（开发引导）",
                false,
            )
            .on_change(move |v: &str| {
                state.bootstrap_name.set(v.to_string());
                clear_login_err();
            })
        }))
        .child(
            inp(
                "ops-login-email",
                state.login_email,
                "管理员邮箱 (owner@oarchat.com)",
                false,
            )
            .on_change(move |v: &str| {
                state.login_email.set(v.to_string());
                clear_login_err();
            })
            .on_submit(move |_: &str| on_login()),
        )
        .child(
            inp(
                "ops-login-password",
                state.login_password,
                "管理员密码",
                true,
            )
            .on_change(move |v: &str| {
                state.login_password.set(v.to_string());
                clear_login_err();
            })
            .on_submit(move |_: &str| on_login()),
        )
        .child(when(
            move || !show_dev(),
            move || {
                inp(
                    "ops-login-totp",
                    state.login_totp_code,
                    "6 位 TOTP 动态验证码（已启用 MFA 时必填）",
                    false,
                )
                .on_change(move |v: &str| {
                    state.login_totp_code.set(v.to_string());
                    clear_login_err();
                })
                .on_submit(move |_: &str| on_login())
            },
        ))
        .child(ui_col(0.0).w_full().child(login_err_banner).child(busy_btn(
            "btnOpsLogin",
            "安全登录运维台",
            "正在安全登录…",
            V::Primary,
            state.auth_busy,
            on_login,
        )));

    view()
        .size_full()
        .bg(P::canvas())
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(card)
}

fn render_mfa_box(state: OpsConsoleState, standalone: bool) -> View {
    let clear_totp_err = move || {
        if state.totp_error.with_untracked(Option::is_some) {
            state.totp_error.set(None);
        }
    };
    let on_setup = move || {
        if state.auth_busy.get_untracked() {
            return;
        }
        let password = state.totp_setup_password.get_untracked();
        if password.is_empty() {
            state
                .totp_error
                .set(Some("请先输入当前管理员密码以验证身份".into()));
            return;
        }
        let Some((epoch, seq)) = state.begin_auth_request() else {
            return;
        };
        state.totp_error.set(None);
        Owner::detached().run(move || {
            spawn(async move {
                match state
                    .req_json(
                        "POST",
                        "/ops/v1/auth/totp/setup",
                        json!({ "password": password }),
                    )
                    .await
                {
                    Ok(v) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        if let Some(sec) = v.get("secret_base32").and_then(Value::as_str) {
                            state.totp_setup_secret.set(Some(sec.into()));
                        }
                        if let Some(uri) = v.get("otpauth_uri").and_then(Value::as_str) {
                            state.totp_setup_uri.set(Some(uri.into()));
                        }
                        state.totp_error.set(None);
                        state.show_toast(
                            "已生成 TOTP 密钥，请在验证器中添加并输入 6 位验证码完成绑定",
                            OpsToastTone::Info,
                        );
                    }
                    Err(e) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        if OpsConsoleState::is_session_expired_error(&e) {
                            state.report_err(e);
                        } else {
                            state.totp_error.set(Some(e.message));
                        }
                    }
                }
            });
        });
    };
    let on_enable = move || {
        if state.auth_busy.get_untracked() {
            return;
        }
        let password = state.totp_setup_password.get_untracked();
        if password.is_empty() {
            state.totp_error.set(Some("请输入当前管理员密码".into()));
            return;
        }
        let Some(code) = normalize_totp_code(&state.totp_verify_code.get_untracked()) else {
            state
                .totp_error
                .set(Some("请输入 6 位数字 TOTP 动态验证码".into()));
            return;
        };
        let Some((epoch, seq)) = state.begin_auth_request() else {
            return;
        };
        state.totp_error.set(None);
        Owner::detached().run(move || {
            spawn(async move {
                match state
                    .req_json(
                        "POST",
                        "/ops/v1/auth/totp/enable",
                        json!({ "password": password, "code": code }),
                    )
                    .await
                {
                    Ok(val) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        if let Some(new_csrf) = val.get("csrf_token").and_then(Value::as_str)
                            && let Some(mut sess) = state.session.get_untracked()
                        {
                            sess.csrf_token = new_csrf.to_string();
                            sess.operator.mfa_enabled = true;
                            sess.mfa_enrollment_required = false;
                            state.session.set(Some(sess));
                        }
                        state.totp_error.set(None);
                        state.totp_setup_password.set(String::new());
                        state.totp_verify_code.set(String::new());
                        state.totp_setup_secret.set(None);
                        state.totp_setup_uri.set(None);
                        state.show_toast("TOTP 双因素认证已启用", OpsToastTone::Success);
                        state.refresh_session();
                    }
                    Err(e) => {
                        if !state.finish_auth_request(epoch, seq) {
                            return;
                        }
                        if OpsConsoleState::is_session_expired_error(&e) {
                            state.report_err(e);
                        } else {
                            state.totp_error.set(Some(e.message));
                        }
                    }
                }
            });
        });
    };

    let body = dynamic(move || {
        let sess = state.session.get();
        let enabled = sess.as_ref().is_some_and(|x| x.operator.mfa_enabled);
        if enabled {
            let op = sess.as_ref().map(|s| &s.operator);
            let email = op.map_or("-", |o| o.email.as_str());
            let name = op.map_or("-", |o| o.display_name.as_str());
            let role = op.map_or("OPS", |o| o.role.as_str()).to_ascii_uppercase();
            let ip = op.and_then(|o| o.last_login_ip.as_deref()).unwrap_or("-");
            let perms_n = sess.as_ref().map_or(0, |s| s.permissions.len());
            return ui_col(12.0)
                .child(
                    ui_row(10.0)
                        .w_full()
                        .justify_between()
                        .flex_wrap()
                        .child(
                            ui_col(2.0)
                                .child(txt_sb("管理员双因素认证 (TOTP MFA)", T::TITLE, P::ink()))
                                .child(txt(
                                    "当前管理员账号受 RFC 6238 TOTP 动态验证码保护。",
                                    T::CAPTION,
                                    P::ink2(),
                                )),
                        )
                        .child(status_pill("TOTP MFA 已启用", PillTone::Green, true)),
                )
                .child(
                    ui_row(10.0)
                        .w_full()
                        .flex_wrap()
                        .child(kv_tile("当前管理员", format!("{name} ({email})"), false))
                        .child(kv_tile(
                            "RBAC 角色与权限",
                            format!("{role} · {perms_n} 项权限"),
                            true,
                        ))
                        .child(kv_tile("最近登录来源 IP", ip.to_string(), true)),
                );
        }
        let pw_inp = inp(
            "ops-totp-setup-password",
            state.totp_setup_password,
            "确认当前管理员密码",
            true,
        )
        .on_change(move |v: &str| {
            state.totp_setup_password.set(v.to_string());
            clear_totp_err();
        });
        let setup_btn = busy_btn(
            "btnSetupTotp",
            "生成 TOTP 绑定密钥",
            "生成中…",
            V::Secondary,
            state.auth_busy,
            on_setup,
        );
        let secret_box = match (state.totp_setup_secret.get(), state.totp_setup_uri.get()) {
            (Some(sec), Some(uri)) => {
                let sc = sec.clone();
                let enable_var = if standalone && !state.has_blocking_overlay() {
                    V::Primary
                } else {
                    V::Secondary
                };
                ui_col(8.0)
                    .p(px(12.0))
                    .rounded(px(R::SM))
                    .bg(P::code_surface())
                    .border_1()
                    .border_color(P::line())
                    .child(mono(format!("Base32 Secret: {sec}"), T::MICRO, P::ink()))
                    .child(mono(format!("OTPAuth URI: {uri}"), T::MICRO, P::ink2()))
                    .child(
                        ui_row(8.0)
                            .flex_wrap()
                            .child(sec_btn(
                                "btnCopyTotpSecret",
                                "复制 Base32 密钥",
                                move || {
                                    copy_with_toast(
                                        state,
                                        sc.clone(),
                                        "TOTP 密钥已复制",
                                        "剪贴板写入失败",
                                    );
                                },
                            ))
                            .child(
                                inp(
                                    "ops-totp-verify-code",
                                    state.totp_verify_code,
                                    "输入 6 位验证码",
                                    false,
                                )
                                .on_change(move |v: &str| {
                                    state.totp_verify_code.set(v.to_string());
                                    clear_totp_err();
                                })
                                .on_submit(move |_: &str| on_enable()),
                            )
                            .child(busy_btn(
                                "btnEnableTotp",
                                "验证并启用 TOTP",
                                "验证中…",
                                enable_var,
                                state.auth_busy,
                                on_enable,
                            )),
                    )
            }
            _ => view(),
        };
        let totp_err_slot = dynamic(move || {
            state.totp_error.get().map_or_else(view, |err| {
                oarchat_dialog_banner("ops-totp-error-banner", err, OarChatDialogBannerTone::Error)
            })
        });
        ui_col(12.0)
            .child(
                ui_row(8.0)
                    .justify_between()
                    .child(txt_sb("管理员双因素认证 (TOTP MFA)", T::TITLE, P::ink()))
                    .child(status_pill("未绑定 MFA", PillTone::Amber, true)),
            )
            .child(txt(
                "请先确认管理员密码并使用 1Password / Authenticator 绑定 TOTP 密钥。",
                T::CAPTION,
                P::ink2(),
            ))
            .child(ui_row(8.0).flex_wrap().child(pw_inp).child(setup_btn))
            .child(secret_box)
            .child(totp_err_slot)
    });

    surface_card()
        .w_full()
        .max_w(px(760.0))
        .p(px(18.0))
        .child(body)
}

pub fn render_mfa_enrollment_gate(state: OpsConsoleState) -> View {
    page_shell(
        "强制启用 TOTP 双因素认证",
        "生产环境下所有官方运维账号必须先绑定 TOTP MFA 后，方可访问业务配置与租户管理接口。",
        None,
        render_mfa_box(state, true),
    )
}

pub fn render_no_permission_view() -> View {
    page_shell(
        "无访问权限",
        "当前运维账号角色未授予任何可访问视图权限，请联系平台 Owner。",
        None,
        ops_empty_state(
            TideIcon::Lock,
            "暂无可访问的运维视图",
            "请确认账号 RBAC 角色配置。",
        ),
    )
}

/* ============================================================================
1. Overview — Actionable Operations Cockpit
============================================================================ */
fn health_cell(
    id: &str,
    name: &str,
    detail: String,
    badge: &str,
    tone: PillTone,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    let left = ui_col(2.0)
        .flex_1()
        .min_w(px(120.0))
        .child(txt_sb(name.to_string(), T::CAPTION, P::ink()))
        .child(mono(detail, T::MICRO, P::ink3()));
    let base = match on_press {
        Some(cb) => {
            ui_pressable(id, cb).hover(|s| s.bg(P::surface()).border_color(P::line_strong()))
        }
        None => view().test_id(id),
    };
    base.flex_1()
        .min_w(px(230.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(left)
        .child(status_pill(badge.to_string(), tone, true))
}

fn attention_row(
    id: &str,
    icon: TideIcon,
    tone: PillTone,
    title: String,
    sub: String,
    act_lbl: &str,
    on_press: Option<Box<dyn Fn()>>,
) -> View {
    let (ibg, ifg) = match tone {
        PillTone::Red => (P::red_soft(), P::red()),
        PillTone::Amber => (P::amber_soft(), P::amber_text()),
        _ => (P::green_soft(), P::green()),
    };
    let icon_tile = view()
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(7.0))
        .bg(ibg)
        .items_center()
        .justify_center()
        .child(tide_icon(icon, 13.5, ifg));
    let left = ui_row(10.0)
        .flex_1()
        .min_w(px(160.0))
        .child(icon_tile)
        .child(
            ui_col(1.0)
                .flex_1()
                .min_w(px(120.0))
                .child(txt_sb(title, T::CAPTION, P::ink()))
                .child(txt(sub, T::MICRO, P::ink3())),
        );
    let can_act = on_press.is_some();
    let base = match on_press {
        Some(cb) => ui_pressable(id, cb).hover(|s| s.bg(P::subtle())),
        None => view().test_id(id),
    };
    let row = base
        .w_full()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .px(px(14.0))
        .py(px(11.0))
        .border_b_1()
        .border_color(P::line())
        .child(left);
    if can_act {
        row.child(
            view()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(7.0))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(txt_m(act_lbl.to_string(), T::MICRO, P::ink2())),
        )
    } else {
        row.child(txt("只读", T::MICRO, P::ink3()))
    }
}

pub fn render_overview(state: OpsConsoleState) -> View {
    let drain_action = dynamic(move || {
        if !state.has_perm("drain") && !state.has_perm("cfg_trust") {
            return view();
        }
        let busy = state.mutation_busy.get();
        if state.live_drain_mode.get() {
            icon_action_btn(
                "btnToggleDrain",
                TideIcon::Sliders,
                "维护广播设置",
                V::Secondary,
                !busy,
                move || {
                    if state.has_perm("cfg_read") {
                        state.navigate_config_domain("release");
                    } else {
                        state.set_maintenance_drain_mode(false);
                    }
                },
            )
        } else {
            icon_action_btn(
                "btnToggleDrain",
                TideIcon::AlertTriangle,
                "开启维护排空",
                V::Secondary,
                !busy,
                move || {
                    state.open_drain_modal();
                },
            )
        }
    });

    let body = dynamic(move || {
        let ov = state.overview.get().unwrap_or_default();
        let cs = &ov.config_summary;
        let mail_backlog = ov.mail_outbox.pending + ov.mail_outbox.retrying;
        let mail_failed = ov.mail_outbox.retrying + ov.mail_outbox.abandoned;
        let pend_susp = state
            .suspend_approvals
            .with(|v| v.iter().filter(|a| a.status == "pending").count());
        let pend_rec = state
            .recovery_approvals
            .with(|v| v.iter().filter(|a| a.status == "pending").count());

        let can_cfg = state.has_perm("cfg_read");
        let can_ws = state.has_perm("ws_read");
        let can_user = state.has_perm("user_read");
        let can_mail = state.has_perm("mail_read");
        let can_sec = state.has_perm("security_read");
        let can_staff = state.has_perm("audit_read") || state.has_perm("staff_read");

        // Row 1: Core Live Telemetry (Actionable KPIs gated by target route read permission)
        let r1 = ui_row(12.0)
            .w_full()
            .flex_wrap()
            .child(kpi_card(
                "kpi-ws",
                TideIcon::Compass,
                "活跃 WebSocket 连接",
                ov.ws_connections_active.to_string(),
                "实时在线长连接",
                None,
                Some(Box::new(move || state.refresh_with_feedback())),
            ))
            .child(kpi_card(
                "kpi-msg",
                TideIcon::Chat,
                "24h 消息吞吐",
                ov.messages_24h.to_string(),
                "全平台聚合 · 零正文窥探",
                None,
                can_cfg.then(|| {
                    Box::new(move || {
                        state.navigate_config_domain("messaging");
                    }) as Box<dyn Fn()>
                }),
            ))
            .child(kpi_card(
                "kpi-tenants",
                TideIcon::Building,
                "租户工作区",
                ov.workspaces.total.to_string(),
                &format!(
                    "付费 {} · 冻结 {}",
                    ov.workspaces.paid, ov.workspaces.suspended
                ),
                (ov.workspaces.suspended > 0).then_some(PillTone::Amber),
                can_ws
                    .then(|| Box::new(move || state.navigate(OpsRoute::Tenants)) as Box<dyn Fn()>),
            ))
            .child(kpi_card(
                "kpi-users",
                TideIcon::Users,
                "注册用户总数",
                ov.users.total.to_string(),
                &format!(
                    "重置锁定 {} · 停用 {}",
                    ov.users.reset_blocked, ov.users.deactivated
                ),
                None,
                can_user.then(|| {
                    Box::new(move || state.navigate(OpsRoute::UsersRecovery)) as Box<dyn Fn()>
                }),
            ));

        // Row 2: Operational Queues & Storage
        let r2 = ui_row(12.0)
            .w_full()
            .flex_wrap()
            .child(kpi_card(
                "kpi-mail",
                TideIcon::Mail,
                "邮件队列积压",
                mail_backlog.to_string(),
                &format!(
                    "重试 {} · 24h 已发 {}",
                    ov.mail_outbox.retrying, ov.mail_outbox.sent_24h
                ),
                (mail_backlog > 0).then_some(PillTone::Amber),
                can_mail.then(|| {
                    Box::new(move || state.navigate(OpsRoute::MailOutbox)) as Box<dyn Fn()>
                }),
            ))
            .child(kpi_card(
                "kpi-storage",
                TideIcon::Folder,
                "对象存储总占用",
                fmt_bytes(ov.storage.total_bytes),
                &format!(
                    "{} · 已提交 {} 文件",
                    ov.storage.active_backend, ov.storage.committed_files
                ),
                None,
                can_sec.then(|| {
                    Box::new(move || {
                        state.security_tab.set("storage".into());
                        state.navigate(OpsRoute::SecurityOps);
                    }) as Box<dyn Fn()>
                }),
            ))
            .child(kpi_card(
                "kpi-leases",
                TideIcon::Shield,
                "待回收孤儿租约",
                ov.storage.stale_leases.to_string(),
                &format!("异常风控命中 {}", ov.abuse_hits_count),
                (ov.storage.stale_leases > 0 || ov.abuse_hits_count > 0).then_some(PillTone::Red),
                can_sec.then(|| {
                    let tab = if ov.abuse_hits_count > 0 {
                        "abuse"
                    } else {
                        "storage"
                    };
                    Box::new(move || {
                        state.security_tab.set(tab.into());
                        state.navigate(OpsRoute::SecurityOps);
                    }) as Box<dyn Fn()>
                }),
            ))
            .child(kpi_card(
                "kpi-ops",
                TideIcon::FileText,
                "活跃官方运维员",
                ov.operators_active.to_string(),
                &format!("配置版本 r{} · KID {}", cs.revision_max, cs.active_jwt_kid),
                None,
                can_staff.then(|| {
                    Box::new(move || state.navigate(OpsRoute::StaffAdmins)) as Box<dyn Fn()>
                }),
            ));

        // Subsystem Health Matrix (powered by real OpsConfigSummary fields)
        let bucket_lbl = if cs.storage_bucket.is_empty() {
            ov.storage.active_target.clone()
        } else {
            cs.storage_bucket.clone()
        };
        let bill_env = if cs.billing_environment.is_empty() {
            "test"
        } else {
            cs.billing_environment.as_str()
        };
        let cfg_jump = |dom: &'static str| -> Option<Box<dyn Fn()>> {
            can_cfg.then(|| {
                Box::new(move || {
                    state.navigate_config_domain(dom);
                }) as Box<dyn Fn()>
            })
        };
        let health_grid = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .p(px(12.0))
            .child(health_cell(
                "health-mail",
                "邮件投递",
                format!("{} · {}", cs.mail_transport, cs.mail_from),
                if cs.mail_ready { "就绪" } else { "未配置" },
                if cs.mail_ready {
                    PillTone::Green
                } else {
                    PillTone::Amber
                },
                cfg_jump("mail"),
            ))
            .child(health_cell(
                "health-storage",
                "对象存储",
                format!(
                    "{} · {}",
                    ov.storage.active_backend.to_ascii_uppercase(),
                    bucket_lbl
                ),
                "已连接",
                PillTone::Green,
                cfg_jump("storage"),
            ))
            .child(health_cell(
                "health-billing",
                "账单订阅",
                format!("Waffo {}", bill_env.to_ascii_uppercase()),
                if cs.billing_enabled {
                    "已开启"
                } else {
                    "未开启"
                },
                if cs.billing_enabled {
                    PillTone::Green
                } else {
                    PillTone::Neutral
                },
                cfg_jump("billing"),
            ))
            .child(health_cell(
                "health-oauth",
                "第三方登录",
                if cs.google_enabled {
                    "Google OAuth 2.0".into()
                } else {
                    "仅密码认证".into()
                },
                if cs.google_enabled {
                    "已启用"
                } else {
                    "未启用"
                },
                if cs.google_enabled {
                    PillTone::Green
                } else {
                    PillTone::Neutral
                },
                cfg_jump("oauth"),
            ))
            .child(health_cell(
                "health-push",
                "推送通知",
                match (cs.apns_ready, cs.fcm_ready) {
                    (true, true) => "APNs + FCM".into(),
                    (true, false) => format!(
                        "APNs {}",
                        if cs.apns_env.is_empty() {
                            "auto"
                        } else {
                            cs.apns_env.as_str()
                        }
                    ),
                    (false, true) => {
                        if cs.fcm_project_id.is_empty() {
                            "Google FCM".into()
                        } else {
                            format!("FCM · {}", cs.fcm_project_id)
                        }
                    }
                    (false, false) => "中继 / Web".into(),
                },
                if cs.apns_ready || cs.fcm_ready {
                    "直连就绪"
                } else {
                    "中继 / Web"
                },
                if cs.apns_ready || cs.fcm_ready {
                    PillTone::Green
                } else {
                    PillTone::Accent
                },
                cfg_jump("push"),
            ))
            .child(health_cell(
                "health-auth",
                "认证与注册",
                format!("JWT {}", cs.active_jwt_kid),
                if cs.public_registration {
                    "开放注册"
                } else {
                    "仅邀请"
                },
                if cs.public_registration {
                    PillTone::Green
                } else {
                    PillTone::Amber
                },
                cfg_jump("auth"),
            ));

        let health_card = surface_card()
            .flex_1()
            .min_w(px(460.0))
            .child(card_header(
                TideIcon::Sliders,
                "核心子系统运行状态",
                can_cfg.then(|| {
                    ghost_btn("btnHealthGotoCfg", "前往配置中心 →", move || {
                        state.navigate(OpsRoute::Config);
                    })
                }),
            ))
            .child(health_grid);

        // Attention Inbox (Dynamic operational triage, drilldowns gated by read permission)
        let mut att_items: Vec<View> = Vec::new();
        if pend_susp > 0 {
            att_items.push(attention_row(
                "att-susp",
                TideIcon::Building,
                PillTone::Amber,
                format!("{pend_susp} 项工作区冻结待四眼审批"),
                "需第二名具备 ws 权限的管理员复核后生效".into(),
                "立即处理",
                can_ws.then(|| {
                    Box::new(move || {
                        state.tenants_tab.set("approvals".into());
                        state.navigate(OpsRoute::Tenants);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        if pend_rec > 0 {
            att_items.push(attention_row(
                "att-rec",
                TideIcon::Users,
                PillTone::Amber,
                format!("{pend_rec} 项用户邮箱换绑救援待审批"),
                "批准后通过邮件直投一次性救援链接".into(),
                "前往审批",
                can_user.then(|| {
                    Box::new(move || {
                        state.users_tab.set("approvals".into());
                        state.navigate(OpsRoute::UsersRecovery);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        if mail_failed > 0 {
            att_items.push(attention_row(
                "att-mail",
                TideIcon::Mail,
                PillTone::Red,
                format!("{mail_failed} 封邮件投递异常"),
                format!(
                    "重试中 {} · 已放弃 {}",
                    ov.mail_outbox.retrying, ov.mail_outbox.abandoned
                ),
                "查看队列",
                can_mail.then(|| {
                    Box::new(move || {
                        state.mail_filter.set("failed".into());
                        state.navigate(OpsRoute::MailOutbox);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        if ov.storage.stale_leases > 0 {
            att_items.push(attention_row(
                "att-leases",
                TideIcon::Folder,
                PillTone::Amber,
                format!("{} 个待回收存储孤儿租约", ov.storage.stale_leases),
                "可执行存储 GC 清理过期未提交对象".into(),
                "去执行 GC",
                can_sec.then(|| {
                    Box::new(move || {
                        state.security_tab.set("storage".into());
                        state.lease_filter.set("stale_lease".into());
                        state.navigate(OpsRoute::SecurityOps);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        if ov.abuse_hits_count > 0 {
            att_items.push(attention_row(
                "att-abuse",
                TideIcon::Shield,
                PillTone::Red,
                format!("{} 个来源触发高频 429 风控", ov.abuse_hits_count),
                "建议排查异常流量并按需加入 IP 黑名单".into(),
                "前往封禁",
                can_sec.then(|| {
                    Box::new(move || {
                        state.security_tab.set("abuse".into());
                        state.navigate(OpsRoute::SecurityOps);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        let in_lic_grace = state
            .license_panel
            .with(|p| p.as_ref().is_some_and(|l| l.active.in_grace_period));
        if in_lic_grace {
            att_items.push(attention_row(
                "att-license-grace",
                TideIcon::KeyRound,
                PillTone::Amber,
                "商业授权已进入宽限期".into(),
                "请尽快续约并安装新 .oar-license，避免到期后商业特性自动回退".into(),
                "续约授权",
                can_cfg.then(|| {
                    Box::new(move || {
                        state.license_tab.set("active".into());
                        state.navigate(OpsRoute::License);
                    }) as Box<dyn Fn()>
                }),
            ));
        }
        let att_count = att_items.len();
        let mut att_card = surface_card().flex_1().min_w(px(340.0)).child(card_header(
            TideIcon::AlertTriangle,
            "待关注事项",
            Some(if att_count > 0 {
                status_pill(format!("{att_count} 项待处理"), PillTone::Amber, false)
            } else {
                status_pill("全部正常", PillTone::Green, false)
            }),
        ));
        if att_items.is_empty() {
            att_card = att_card.child(ops_empty_state(
                TideIcon::CheckCircle,
                "所有运维队列与风控状态平稳",
                "当前无待复核四眼审批、无失败邮件积压、无异常 429 命中与待回收孤儿租约。",
            ));
        } else {
            for item in att_items {
                att_card = att_card.child(item);
            }
        }

        let mid = ui_row(14.0)
            .w_full()
            .flex_wrap()
            .items_stretch()
            .child(health_card)
            .child(att_card);

        // Recent Audit Activity preview (when audit_read permitted & loaded)
        let recent_logs: Vec<OpsAuditLogItem> = state
            .audit_logs
            .with(|l| l.iter().take(4).cloned().collect());
        let audit_preview = if !recent_logs.is_empty() {
            let thead = ui_row(12.0)
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .child(txt_sb("动作 / 工单", T::MICRO, P::ink2()).w(px(230.0)))
                .child(txt_sb("操作员 / IP", T::MICRO, P::ink2()).w(px(165.0)))
                .child(txt_sb("目标 / 变更说明", T::MICRO, P::ink2()).flex_1())
                .child(txt_sb("时间", T::MICRO, P::ink2()).w(px(160.0)));
            let mut tbl = surface_card()
                .child(card_header(
                    TideIcon::Clock,
                    "最近运维变更与审计记录",
                    Some(ghost_btn(
                        "btnOvAllAudit",
                        "查看全部审计日志 →",
                        move || {
                            state.staff_tab.set("audit".into());
                            state.navigate(OpsRoute::StaffAdmins);
                        },
                    )),
                ))
                .child(thead);
            for e in &recent_logs {
                tbl = tbl.child(render_audit_row(state, e));
            }
            tbl
        } else {
            view()
        };

        ui_col(16.0)
            .child(r1)
            .child(r2)
            .child(mid)
            .child(audit_preview)
    });

    page_shell(
        "概览遥测",
        "实时监控全平台连接、吞吐、租户规模与核心子系统健康状态。点击任意指标或子系统卡片可一键下钻。",
        Some(view().child(drain_action)),
        view().child(body),
    )
}

/* ============================================================================
2. Dynamic Config Center (delegated to config_view.rs)
============================================================================ */
pub fn render_config(state: OpsConsoleState) -> View {
    config_view::render_config(state)
}

/* ============================================================================
3. Mail Outbox — Summary Strip + Filters + Scannable Table
============================================================================ */
fn mail_kind_label(kind: &str) -> &str {
    match kind {
        "verify" => "邮箱验证",
        "password_reset" => "密码重置",
        "recovery_link" => "账户救援",
        "workspace_invite" => "工作区邀请",
        "probe" => "通道探测",
        other => other,
    }
}

pub fn render_mail_outbox(state: OpsConsoleState) -> View {
    let top_actions = dynamic(move || {
        let failed_n = state.mail_outbox.with(|items| {
            items
                .iter()
                .filter(|i| is_failed_mail_status(&i.status))
                .count()
        });
        let mut r = ui_row(8.0);
        if state.has_perm("cfg_read") {
            r = r.child(sec_btn(
                "btnMailCfgShortcut",
                "邮件通道设置",
                move || {
                    state.navigate_config_domain("mail");
                },
            ));
        }
        if state.has_perm("mail_retry") {
            let busy = state.mutation_busy.get();
            let var = if failed_n > 0 && !state.has_blocking_overlay() {
                V::Primary
            } else {
                V::Soft
            };
            r = r.child(icon_action_btn(
                "btnRetryAllMail",
                TideIcon::RotateCcw,
                format!("重试全部异常任务 ({failed_n})"),
                var,
                failed_n > 0 && !busy,
                move || {
                    if failed_n == 0 || state.mutation_busy.get_untracked() {
                        return;
                    }
                    mut_info(
                        state,
                        "POST",
                        "/ops/v1/mail-outbox/retry-all",
                        json!({}),
                        "已触发失败邮件队列全量重试",
                    )
                },
            ));
        }
        r
    });

    let kpis = dynamic(move || {
        let items = state.mail_outbox.get();
        let c_sent = items.iter().filter(|i| i.status == "sent").count();
        let c_pend = items.iter().filter(|i| i.status == "pending").count();
        let c_retry = items.iter().filter(|i| i.status == "retrying").count();
        let c_aband = items.iter().filter(|i| i.status == "abandoned").count();

        ui_row(12.0)
            .w_full()
            .flex_wrap()
            .child(kpi_card(
                "",
                TideIcon::CheckCircle,
                "已送达记录",
                c_sent.to_string(),
                "投递成功",
                None,
                None,
            ))
            .child(kpi_card(
                "",
                TideIcon::Clock,
                "待投递队列",
                c_pend.to_string(),
                "等待 Worker 消费",
                None,
                None,
            ))
            .child(kpi_card(
                "",
                TideIcon::RotateCcw,
                "退避重试中",
                c_retry.to_string(),
                "支持立即手工重试",
                (c_retry > 0).then_some(PillTone::Amber),
                None,
            ))
            .child(kpi_card(
                "",
                TideIcon::AlertTriangle,
                "投递已放弃",
                c_aband.to_string(),
                "超过最大重试次数",
                (c_aband > 0).then_some(PillTone::Red),
                None,
            ))
    });

    // Keep search_bar OUTSIDE search-dependent `dynamic` so typing never destroys focus or CJK IME.
    let filter_seg = dynamic(move || {
        let filter = state.mail_filter.get();
        seg_control(
            "mail-filter",
            &[
                ("all", "全部"),
                ("failed", "异常"),
                ("pending", "待发送"),
                ("sent", "已送达"),
            ],
            &filter,
            move |k| state.mail_filter.set(k.to_string()),
        )
    });
    let toolbar = ui_row(10.0)
        .w_full()
        .flex_wrap()
        .justify_between()
        .child(search_bar(
            "ops-mail-search",
            state.mail_search_query,
            "按收件人邮箱或任务类型过滤…",
        ))
        .child(filter_seg);

    let table_v = dynamic(move || {
        let items = state.mail_outbox.get();
        let filter = state.mail_filter.get();
        let q = state.mail_search_query.get().trim().to_lowercase();
        let matched: Vec<OpsMailOutboxItem> = items
            .into_iter()
            .filter(|i| match filter.as_str() {
                "failed" => i.status == "retrying" || i.status == "abandoned",
                "pending" => i.status == "pending",
                "sent" => i.status == "sent",
                _ => true,
            })
            .filter(|i| {
                q.is_empty()
                    || i.recipient.to_lowercase().contains(&q)
                    || i.kind.to_lowercase().contains(&q)
            })
            .collect();
        let total = matched.len();
        let filtered: Vec<OpsMailOutboxItem> = matched.into_iter().take(50).collect();
        let shown = filtered.len();

        let can_retry = state.has_perm("mail_retry");
        let mut tbl = ops_table(&[
            ("收件人", 0.0),
            ("邮件类型", 130.0),
            ("状态", 100.0),
            ("尝试", 64.0),
            ("创建时间", 160.0),
            ("操作", 120.0),
        ]);
        if filtered.is_empty() {
            tbl = tbl.child(ops_empty_state(
                TideIcon::Mail,
                "没有匹配的邮件投递记录",
                "尝试清空搜索关键词或切换状态筛选标签。",
            ));
        } else {
            for item in filtered {
                let (st_lbl, st_tone) = match item.status.as_str() {
                    "sent" => ("已送达", PillTone::Green),
                    "pending" => ("待发送", PillTone::Accent),
                    "retrying" => ("重试中", PillTone::Amber),
                    "abandoned" => ("已放弃", PillTone::Red),
                    other => (other, PillTone::Neutral),
                };
                let mut recip_col = ui_col(2.0).flex_1().min_w(px(160.0)).child(
                    mono(item.recipient.clone(), T::CAPTION, P::ink())
                        .font_weight(FontWeight::MEDIUM),
                );
                if let Some(ref err) = item.last_error {
                    recip_col = recip_col.child(mono(err.clone(), T::MICRO, P::red()));
                }
                let kind_col = ui_col(1.0)
                    .w(px(130.0))
                    .child(txt_m(
                        mail_kind_label(&item.kind).to_string(),
                        T::CAPTION,
                        P::ink(),
                    ))
                    .child(mono(item.kind.clone(), T::MICRO, P::ink3()));
                let id_r = item.id.clone();
                let act = if item.status == "sent" {
                    view().child(txt("已完成", T::MICRO, P::ink3()))
                } else if can_retry {
                    sec_btn(
                        &format!("btn-retry-mail-{}", item.id),
                        "重试",
                        move || {
                            mut_info(
                                state,
                                "POST",
                                &format!("/ops/v1/mail-outbox/{id_r}/retry"),
                                json!({}),
                                "已重新入队该邮件任务",
                            )
                        },
                    )
                } else {
                    view().child(txt("只读（无重试权）", T::MICRO, P::ink3()))
                };
                tbl = tbl.child(
                    ops_static_tr(10.0)
                        .child(recip_col)
                        .child(kind_col)
                        .child(view().w(px(100.0)).items_start().child(status_pill(
                            st_lbl.to_string(),
                            st_tone,
                            true,
                        )))
                        .child(
                            mono(format!("{} 次", item.attempts), T::MICRO, P::ink2()).w(px(64.0)),
                        )
                        .child(mono(short_ts(&item.created_at), T::MICRO, P::ink3()).w(px(160.0)))
                        .child(view().w(px(120.0)).items_start().child(act)),
                );
            }
            if total > shown {
                tbl = tbl.child(table_truncation_footer(shown, total));
            }
        }
        tbl
    });

    page_shell(
        "邮件投递队列",
        "实时查看 mail_outbox 投递状态、错误详情，并支持单条与全量异常任务重试。",
        Some(view().child(top_actions)),
        ui_col(14.0).child(kpis).child(toolbar).child(table_v),
    )
}

/* ============================================================================
4. Tenants / Workspaces — Zero Duplicate Form, Search + Meters + 3-Tab Drawer
============================================================================ */
fn lifecycle_badge(raw: &str) -> View {
    match raw {
        "sponsored" => status_pill("公益赞助", PillTone::Green, false),
        "trialing" => status_pill("14d 试用", PillTone::Accent, false),
        "grace_period" => status_pill("宽限 7d", PillTone::Amber, false),
        "read_only_frozen" => status_pill("只读冻结", PillTone::Red, false),
        _ => status_pill("正常生效", PillTone::Neutral, false),
    }
}

fn ws_status_badge(raw: &str) -> View {
    let (lbl, tone) = ws_status_badge_spec(raw);
    status_pill(lbl, tone, true)
}

fn open_tenant_drawer(state: OpsConsoleState, ws: OpsWorkspaceItem) {
    let div_s = |v: Option<i64>, d: i64| v.map(|b| (b / d).max(1).to_string()).unwrap_or_default();
    state.target_plan_tier.set(ws.plan_tier.clone());
    state.target_seat_limit.set(
        ws.seat_limit_override
            .map(|s| s.to_string())
            .unwrap_or_default(),
    );
    state
        .target_quota_gb
        .set(div_s(ws.storage_quota_bytes_override, 1_073_741_824));
    state
        .target_max_upload_mb
        .set(div_s(ws.max_upload_bytes_override, 1_048_576));
    state.action_ticket_id.set(String::new());
    state.action_reason.set("官方运维工单核验操作".into());
    state.tenant_drawer_tab.set("overview".into());
    state
        .active_drawer
        .set(Some(OpsDrawer::Tenant(Box::new(ws))));
}

fn render_tenant_row(state: OpsConsoleState, ws: &OpsWorkspaceItem) -> View {
    let wd = ws.clone();
    let seat_str = ws.seat_limit.map_or_else(
        || format!("{} 成员", ws.active_members),
        |l| format!("{} / {l} 成员", ws.active_members),
    );
    let frac = if ws.storage_quota_bytes > 0 {
        let f = (ws.storage_bytes as f32 / ws.storage_quota_bytes as f32).clamp(0.0, 1.0);
        if ws.storage_bytes > 0 {
            f.max(0.03)
        } else {
            0.0
        }
    } else {
        0.0
    };
    let r = ops_tr(&format!("ops-tenant-row-{}", ws.id), 11.0, move || {
        open_tenant_drawer(state, wd.clone());
    });
    let nc = ui_col(1.0)
        .flex_1()
        .min_w(px(150.0))
        .child(txt_m(ws.name.clone(), T::CAPTION, P::ink()))
        .child(mono(ws.slug.clone(), T::MICRO, P::ink3()));
    let plan_col = ui_col(1.0)
        .w(px(110.0))
        .child(
            mono(ws.plan_tier.to_ascii_uppercase(), T::MICRO, P::ink())
                .font_weight(FontWeight::SEMIBOLD),
        )
        .child(mono(seat_str, T::MICRO, P::ink3()));
    let storage_col = view().w(px(165.0)).child(progress_meter(
        fmt_bytes(ws.storage_bytes),
        format!("/ {}", fmt_bytes(ws.storage_quota_bytes)),
        frac,
    ));
    r.child(nc)
        .child(txt(ws.owner_email.clone(), T::MICRO, P::ink2()).w(px(180.0)))
        .child(plan_col)
        .child(storage_col)
        .child(
            view()
                .w(px(96.0))
                .items_start()
                .child(lifecycle_badge(&ws.lifecycle_status)),
        )
        .child(
            view()
                .w(px(84.0))
                .items_start()
                .child(ws_status_badge(&ws.status)),
        )
}

pub fn render_tenants(state: OpsConsoleState) -> View {
    let tabs = dynamic(move || {
        let total_ws = state.workspaces.with(Vec::len);
        let pend_n = state
            .suspend_approvals
            .with(|v| v.iter().filter(|a| a.status == "pending").count());
        let active_tab = state.tenants_tab.get();

        subtab_bar(vec![
            subtab_btn(
                "tab-tenants-all",
                "全部工作区",
                active_tab == "all",
                Some((total_ws.to_string(), PillTone::Neutral)),
                move || {
                    state.tenants_tab.set("all".into());
                },
            ),
            subtab_btn(
                "tab-tenants-approvals",
                "冻结四眼审批队列",
                active_tab == "approvals",
                Some((
                    pend_n.to_string(),
                    if pend_n > 0 {
                        PillTone::Amber
                    } else {
                        PillTone::Neutral
                    },
                )),
                move || state.tenants_tab.set("approvals".into()),
            ),
        ])
    });

    // Only depends on `tenants_tab`, keeping `search_bar` mounted across every keystroke!
    let pane = dynamic(move || {
        if state.tenants_tab.get() == "approvals" {
            return view().child(dynamic(move || {
                let approvals = state.suspend_approvals.get();
                let total = approvals.len();
                let mut box_v = surface_card().child(card_header(
                    TideIcon::Shield,
                    format!("租户工作区冻结四眼审批队列 ({total})"),
                    None,
                ));
                if approvals.is_empty() {
                    box_v = box_v.child(ops_empty_state(
                        TideIcon::CheckCircle,
                        "当前无工作区冻结四眼审批记录",
                        "当开启四眼审批护栏后，高危工作区冻结请求会在此等待第二名管理员批准。",
                    ));
                } else {
                    let can_decide = state.has_perm("ws");
                    let visible: Vec<OpsSuspendApprovalItem> =
                        approvals.into_iter().take(25).collect();
                    let shown = visible.len();
                    for a in visible {
                        let (aid, rid) = (a.id.clone(), a.id.clone());
                        let ws_label = if a.workspace_name.is_empty() {
                            a.workspace_id.clone()
                        } else {
                            format!("{} ({})", a.workspace_name, a.workspace_slug)
                        };
                        let desc = format!(
                            "{ws_label} · 工单 [{}] · 申请人 {} · 原因: {} · 状态: {}",
                            a.ticket_id, a.requested_by_email, a.reason, a.status
                        );
                        let acts = if can_decide && a.status == "pending" {
                            ui_row(6.0)
                                .child(danger_btn(&format!("btn-approve-suspend-{aid}"), "批准并冻结", move || {
                                    confirm!(state, true, "POST", format!("/ops/v1/workspaces/suspend-approvals/{aid}/approve"), json!({});
                                        "确认四眼批准工作区冻结", "批准后将立即冻结目标工作区并断开其全部活跃连接与邀请链接。", "确认批准冻结", "四眼审批已通过，工作区已冻结");
                                }))
                                .child(sec_btn(&format!("btn-reject-suspend-{rid}"), "驳回", move || {
                                    confirm!(state, false, "POST", format!("/ops/v1/workspaces/suspend-approvals/{rid}/reject"), json!({});
                                        "确认驳回工作区冻结申请", "驳回后该冻结申请将失效，目标工作区保持正常状态。", "确认驳回", "已驳回工作区冻结申请");
                                }))
                        } else {
                            status_pill(
                                a.status.clone(),
                                if a.status == "pending" {
                                    PillTone::Amber
                                } else {
                                    PillTone::Neutral
                                },
                                false,
                            )
                        };
                        box_v = box_v.child(
                            ops_static_tr(11.0)
                                .justify_between()
                                .child(mono(desc, T::MICRO, P::ink()).flex_1())
                                .child(acts),
                        );
                    }
                    if total > shown {
                        box_v = box_v.child(table_truncation_footer(shown, total));
                    }
                }
                box_v
            }));
        }

        let pending_callout = dynamic(move || {
            let pend_n = state
                .suspend_approvals
                .with(|v| v.iter().filter(|a| a.status == "pending").count());
            if pend_n > 0 {
                ui_row(10.0)
                    .w_full()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(R::MD))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .child(
                        ui_row(8.0)
                            .child(tide_icon(TideIcon::AlertTriangle, 14.5, P::amber_text()))
                            .child(txt_m(
                                format!("当前有 {pend_n} 项租户工作区冻结申请正在等待四眼审批复核"),
                                T::CAPTION,
                                P::amber_text(),
                            )),
                    )
                    .child(sec_btn(
                        "btnJumpSuspendApprovals",
                        "前往复核",
                        move || {
                            state.tenants_tab.set("approvals".into());
                        },
                    ))
            } else {
                view()
            }
        });

        let plan_seg = dynamic(move || {
            let plan_f = state.tenants_plan_filter.get();
            seg_control(
                "tenants-plan",
                &[
                    ("all", "全部套餐"),
                    ("free", "Free"),
                    ("team", "Team"),
                    ("business", "Business"),
                ],
                &plan_f,
                move |k| state.tenants_plan_filter.set(k.to_string()),
            )
        });
        let lc_seg = dynamic(move || {
            let lc_f = state.tenants_lifecycle_filter.get();
            seg_control(
                "tenants-lifecycle",
                &[
                    ("all", "全部周期"),
                    ("active", "正常生效"),
                    ("trialing", "14d 试用"),
                    ("sponsored", "公益赞助"),
                    ("grace_period", "宽限 7d"),
                    ("read_only_frozen", "只读冻结"),
                ],
                &lc_f,
                move |k| state.tenants_lifecycle_filter.set(k.to_string()),
            )
        });
        let toolbar = ui_col(8.0)
            .w_full()
            .child(
                ui_row(10.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(search_bar(
                        "ops-tenants-search",
                        state.tenants_search_query,
                        "按工作区名称、Slug 或所有者邮箱搜索…",
                    ))
                    .child(plan_seg),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(txt("生命周期筛选", T::MICRO, P::ink3()))
                    .child(lc_seg),
            );

        let table_v = dynamic(move || {
            let all_ws = state.workspaces.get();
            let plan_f = state.tenants_plan_filter.get();
            let lc_f = state.tenants_lifecycle_filter.get();
            let q = state.tenants_search_query.get().trim().to_lowercase();
            let matched: Vec<&OpsWorkspaceItem> = all_ws
                .iter()
                .filter(|w| plan_f == "all" || w.plan_tier == plan_f)
                .filter(|w| {
                    let ls = if w.lifecycle_status.is_empty() {
                        "active"
                    } else {
                        w.lifecycle_status.as_str()
                    };
                    lc_f == "all" || ls == lc_f
                })
                .filter(|w| {
                    q.is_empty()
                        || [
                            w.name.as_str(),
                            w.slug.as_str(),
                            w.owner_email.as_str(),
                            w.id.as_str(),
                        ]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&q))
                })
                .collect();
            let total = matched.len();
            let filtered: Vec<&OpsWorkspaceItem> = matched.into_iter().take(50).collect();
            let shown = filtered.len();

            let mut tbl = ops_table(&[
                ("工作区 / Slug", 0.0),
                ("所有者", 180.0),
                ("套餐 / 成员", 110.0),
                ("存储用量与配额", 165.0),
                ("生命周期", 96.0),
                ("状态", 84.0),
            ]);
            if filtered.is_empty() {
                tbl = tbl.child(ops_empty_state(
                    TideIcon::Building,
                    "没有匹配的工作区",
                    "尝试清空搜索关键词或切换套餐筛选条件。",
                ));
            } else {
                for ws in filtered {
                    tbl = tbl.child(render_tenant_row(state, ws));
                }
                if total > shown {
                    tbl = tbl.child(table_truncation_footer(shown, total));
                }
            }
            tbl
        });

        ui_col(14.0)
            .child(pending_callout)
            .child(toolbar)
            .child(table_v)
    });

    page_shell(
        "租户工作区",
        "管理全平台工作区配额、套餐、生命周期与公益赞助标记（严格遵守零正文窥探，点击任意行打开工作区检视抽屉）。",
        None,
        ui_col(14.0).child(tabs).child(pane),
    )
}

fn is_valid_uuid_str(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        })
}

fn opt_pos<N: std::str::FromStr + PartialOrd + Default>(
    s: OpsConsoleState,
    lbl: &str,
    sig: Signal<String>,
) -> Result<Option<Option<N>>, ()> {
    let raw = sig.get();
    let t = raw.trim();
    if t.is_empty() {
        return Ok(None);
    }
    let Ok(v) = t.parse::<N>() else {
        s.show_toast(format!("{lbl} 必须为有效正整数"), OpsToastTone::Error);
        return Err(());
    };
    if v > N::default() {
        Ok(Some(Some(v)))
    } else {
        s.show_toast(format!("{lbl} 必须大于 0"), OpsToastTone::Error);
        Err(())
    }
}

fn require_ws_uuid(state: OpsConsoleState, explicit_id: &str) -> Option<String> {
    if !state.has_perm("ws") {
        state.show_toast("当前角色缺少 ws 写权限", OpsToastTone::Error);
        return None;
    }
    let id = explicit_id.trim().to_string();
    is_valid_uuid_str(&id).then_some(id).or_else(|| {
        state.show_toast("请输入或选择合法的工作区 UUID", OpsToastTone::Warning);
        None
    })
}

fn submit_workspace_quota_update(
    state: OpsConsoleState,
    ws_id: &str,
    reset: bool,
    on_ok: Option<Box<dyn FnOnce()>>,
) -> bool {
    let Some(ws_id) = require_ws_uuid(state, ws_id) else {
        return false;
    };
    let (seat_limit, storage_quota_gb, max_upload_mb) = if reset {
        (Some(None), Some(None), Some(None))
    } else {
        let (Ok(a), Ok(b), Ok(c)) = (
            opt_pos::<i32>(state, "席位上限覆盖", state.target_seat_limit),
            opt_pos::<i64>(state, "存储配额覆盖 (GB)", state.target_quota_gb),
            opt_pos::<i64>(state, "单文件上限覆盖 (MB)", state.target_max_upload_mb),
        ) else {
            return false;
        };
        (a, b, c)
    };
    let req = OpsUpdateWorkspaceQuotaRequest {
        plan_tier: state.target_plan_tier.get().trim().to_string(),
        seat_limit,
        storage_quota_gb,
        max_upload_mb,
        ticket_id: state.action_ticket_id.get(),
        reason: state.action_reason.get(),
    };
    let msg = if reset {
        "已清空覆盖值并恢复套餐默认配额"
    } else {
        "租户工作区套餐与配额已更新"
    };
    state.mutate_on_ok(
        "PUT",
        &format!("/ops/v1/workspaces/{ws_id}/quota"),
        to_val(&req),
        msg,
        OpsToastTone::Success,
        Vec::new(),
        on_ok,
    );
    true
}

pub(crate) fn execute_confirmed_workspace_quota_reset(state: OpsConsoleState, ws_id: &str) {
    let id_chk = ws_id.to_string();
    let started = submit_workspace_quota_update(
        state,
        ws_id,
        true,
        Some(Box::new(move || {
            state.pending_confirm.set(None);
            if matches!(
                state.active_drawer.get_untracked(),
                Some(OpsDrawer::Tenant(ref cur)) if cur.id == id_chk
            ) {
                state.active_drawer.set(None);
            }
        })),
    );
    if !started {
        state.pending_confirm.set(None);
    }
}

fn queue_workspace_suspend(state: OpsConsoleState, ws_id: &str, suspend: bool) {
    let Some(ws_id) = require_ws_uuid(state, ws_id) else {
        return;
    };
    let val = to_val(OpsSuspendActionRequest {
        ticket_id: state.action_ticket_id.get(),
        reason: state.action_reason.get(),
    });
    if suspend {
        confirm!(state, true, "POST", format!("/ops/v1/workspaces/{ws_id}/suspend"), val;
            "确认冻结租户工作区", format!("冻结后工作区 {ws_id} 内所有成员将立即断开连接（若开启四眼审批，将先进入审批队列待第二名管理员批准）。"), "确认冻结", "工作区已冻结");
    } else {
        mut_ok(
            state,
            "POST",
            &format!("/ops/v1/workspaces/{ws_id}/unsuspend"),
            val,
            "工作区已解冻恢复",
        );
    }
}

/* ============================================================================
5. Users & Account Recovery — Clean Terminology + Filters + Safe Drawer
============================================================================ */
fn open_user_drawer(state: OpsConsoleState, u: OpsUserItem) {
    state.recovery_new_email.set(String::new());
    state.action_ticket_id.set(String::new());
    state.action_reason.set("官方运维工单核验操作".into());
    state.active_drawer.set(Some(OpsDrawer::User(u)));
}

fn render_user_row(state: OpsConsoleState, u: &OpsUserItem) -> View {
    let ud = u.clone();
    let (st_lbl, st_tone) = if u.deactivated_at.is_some() {
        ("已停用", PillTone::Red)
    } else if u.email_reset_blocked {
        ("重置锁定", PillTone::Amber)
    } else {
        ("正常", PillTone::Green)
    };
    let r = ops_tr(&format!("ops-user-row-{}", u.id), 10.0, move || {
        open_user_drawer(state, ud.clone());
    });
    let verify_tag = if u.email_verified {
        txt("✓ 已验证", T::MICRO, P::green())
    } else {
        txt("未验证", T::MICRO, P::ink3())
    };
    let name_col = ui_col(1.0)
        .flex_1()
        .min_w(px(180.0))
        .child(
            ui_row(6.0)
                .child(txt_m(u.display_name.clone(), T::CAPTION, P::ink()))
                .child(verify_tag),
        )
        .child(mono(u.email.clone(), T::MICRO, P::ink3()));
    r.child(name_col)
        .child(view().w(px(120.0)).items_start().child(status_pill(
            u.auth_kind.clone(),
            PillTone::Neutral,
            false,
        )))
        .child(mono(format!("{} 个", u.workspace_count), T::MICRO, P::ink2()).w(px(90.0)))
        .child(
            mono(
                u.created_at.get(..10).unwrap_or(&u.created_at).to_string(),
                T::MICRO,
                P::ink3(),
            )
            .w(px(110.0)),
        )
        .child(
            view()
                .w(px(100.0))
                .items_start()
                .child(status_pill(st_lbl, st_tone, true)),
        )
}

pub fn render_users_recovery(state: OpsConsoleState) -> View {
    let filtered = computed(move || {
        let q = state.user_search_query.with(|s| s.trim().to_lowercase());
        let st_f = state.users_status_filter.get();
        std::sync::Arc::new(state.users.with(|all| {
            all.iter()
                .filter(|u| match st_f.as_str() {
                    "active" => u.deactivated_at.is_none() && !u.email_reset_blocked,
                    "locked" => u.email_reset_blocked && u.deactivated_at.is_none(),
                    "deactivated" => u.deactivated_at.is_some(),
                    _ => true,
                })
                .filter(|u| {
                    q.is_empty()
                        || [u.email.as_str(), u.display_name.as_str(), u.id.as_str()]
                            .iter()
                            .any(|x| x.to_lowercase().contains(&q))
                })
                .cloned()
                .collect::<Vec<_>>()
        }))
    });

    let tabs = dynamic(move || {
        let total_u = state.users.with(Vec::len);
        let pend_n = state
            .recovery_approvals
            .with(|v| v.iter().filter(|a| a.status == "pending").count());
        let active_tab = state.users_tab.get();

        subtab_bar(vec![
            subtab_btn(
                "tab-users-all",
                "全部用户",
                active_tab == "all",
                Some((total_u.to_string(), PillTone::Neutral)),
                move || {
                    state.users_tab.set("all".into());
                },
            ),
            subtab_btn(
                "tab-users-approvals",
                "邮箱换绑四眼审批",
                active_tab == "approvals",
                Some((
                    pend_n.to_string(),
                    if pend_n > 0 {
                        PillTone::Amber
                    } else {
                        PillTone::Neutral
                    },
                )),
                move || state.users_tab.set("approvals".into()),
            ),
        ])
    });

    // Outer dynamic depends ONLY on `users_tab`, keeping `ops-user-search` mounted across keystrokes!
    let pane = dynamic(move || {
        if state.users_tab.get() == "approvals" {
            return view().child(dynamic(move || {
                let approvals = state.recovery_approvals.get();
                let total = approvals.len();
                let mut box_v = surface_card().child(card_header(
                    TideIcon::Mail,
                    format!("邮箱换绑救援四眼审批队列 ({total})"),
                    None,
                ));
                if approvals.is_empty() {
                    box_v = box_v.child(ops_empty_state(
                        TideIcon::CheckCircle,
                        "当前无邮箱换绑四眼审批记录",
                        "涉及修改用户主邮箱的账户救援请求会自动进入此队列，由第二名管理员复核批准发信。",
                    ));
                } else {
                    let can_decide = state.has_perm("user");
                    let visible: Vec<OpsRecoveryApprovalItem> =
                        approvals.into_iter().take(25).collect();
                    let shown = visible.len();
                    for a in visible {
                        let (aid, rid) = (a.id.clone(), a.id.clone());
                        let desc = format!(
                            "{} -> {} · 工单 [{}] · 申请人 {} · 状态: {}",
                            a.current_email,
                            a.new_email.as_deref().unwrap_or("-"),
                            a.ticket_id,
                            a.requested_by_email,
                            a.status
                        );
                        let cur_email = a.current_email.clone();
                        let new_email = a.new_email.clone().unwrap_or_else(|| "-".into());
                        let ticket = a.ticket_id.clone();
                        let acts = if can_decide && a.status == "pending" {
                            ui_row(6.0)
                                .child(danger_soft_btn(&format!("btn-approve-rec-{aid}"), "批准并投递邮件", move || {
                                    let approve_body = format!(
                                        "将把目标用户主邮箱从 {cur_email} 换绑为 {new_email}（工单 [{ticket}]），并通过官方邮件直接投递一次性救援链接（后台不回显明文令牌）。此操作属于高危账户接管变更，请再次核对工单与新旧邮箱。"
                                    );
                                    confirm!(state, true, "POST", format!("/ops/v1/users/recovery-approvals/{aid}/approve"), json!({});
                                        "确认四眼批准换绑救援", approve_body, "确认批准并换绑", "四眼审批已通过并已发送救援邮件");
                                }))
                                .child(sec_btn(&format!("btn-reject-rec-{rid}"), "驳回", move || {
                                    confirm!(state, false, "POST", format!("/ops/v1/users/recovery-approvals/{rid}/reject"), json!({});
                                        "确认驳回换绑救援申请", "驳回后该申请将失效且不会修改用户邮箱。", "确认驳回", "已驳回换绑救援申请");
                                }))
                        } else {
                            status_pill(
                                a.status.clone(),
                                if a.status == "pending" {
                                    PillTone::Amber
                                } else {
                                    PillTone::Neutral
                                },
                                false,
                            )
                        };
                        box_v = box_v.child(
                            ops_static_tr(11.0)
                                .justify_between()
                                .child(mono(desc, T::MICRO, P::ink()).flex_1())
                                .child(acts),
                        );
                    }
                    if total > shown {
                        box_v = box_v.child(table_truncation_footer(shown, total));
                    }
                }
                box_v
            }));
        }

        let pending_callout = dynamic(move || {
            let pend_n = state
                .recovery_approvals
                .with(|v| v.iter().filter(|a| a.status == "pending").count());
            if pend_n > 0 {
                ui_row(10.0)
                    .w_full()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(R::MD))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .child(
                        ui_row(8.0)
                            .child(tide_icon(TideIcon::AlertTriangle, 14.5, P::amber_text()))
                            .child(txt_m(
                                format!(
                                    "当前有 {pend_n} 项用户换绑邮箱救援申请正在等待四眼审批复核"
                                ),
                                T::CAPTION,
                                P::amber_text(),
                            )),
                    )
                    .child(sec_btn(
                        "btnJumpRecoveryApprovals",
                        "前往复核",
                        move || {
                            state.users_tab.set("approvals".into());
                        },
                    ))
            } else {
                view()
            }
        });

        let status_seg = dynamic(move || {
            let st_f = state.users_status_filter.get();
            seg_control(
                "users-status",
                &[
                    ("all", "全部"),
                    ("active", "正常"),
                    ("locked", "重置锁定"),
                    ("deactivated", "已停用"),
                ],
                &st_f,
                move |k| {
                    state.users_status_filter.set(k.to_string());
                    state.schedule_users_search(0, false);
                },
            )
        });

        let search_btn = dynamic(move || {
            let searching = state.users_searching.get();
            icon_action_btn(
                "btnSearchUsersServer",
                TideIcon::Search,
                if searching {
                    "检索中…"
                } else {
                    "服务端检索"
                },
                V::Secondary,
                !searching,
                move || state.schedule_users_search(0, true),
            )
        });

        let toolbar = ui_row(10.0)
            .w_full()
            .flex_wrap()
            .justify_between()
            .child(
                ui_row(8.0)
                    .flex_wrap()
                    .child(search_bar_with_on_change(
                        "ops-user-search",
                        state.user_search_query,
                        "按邮箱、显示名或 UUID 检索全库用户…",
                        move |_| state.schedule_users_search(250, false),
                    ))
                    .child(search_btn),
            )
            .child(status_seg);

        let table_v = dynamic(move || {
            let users = filtered.get();
            let t = ops_table(&[
                ("用户与邮箱", 0.0),
                ("登录认证", 120.0),
                ("所属工作区", 90.0),
                ("注册日期", 110.0),
                ("账号状态", 100.0),
            ]);
            if users.is_empty() {
                t.child(ops_empty_state(
                    TideIcon::Users,
                    "未找到匹配的用户",
                    "尝试清空搜索词、点击「服务端检索」全库查询或切换账号状态筛选。",
                ))
            } else if users.len() > 25 {
                let (n, uk, ur) = (users.len(), users.clone(), users);
                let vl = list(n, move |pos: Position| {
                    let rows = ur.clone();
                    dynamic(move || {
                        rows.get(pos.index())
                            .map_or_else(view, |u| render_user_row(state, u))
                    })
                })
                .key_at(move |i: usize| uk.get(i).map_or_else(|| i.to_string(), |u| u.id.clone()))
                .estimated_item_size(px(48.0))
                .bounces(false)
                .w_full()
                .h(px(480.0));
                t.child(vl)
            } else {
                users
                    .iter()
                    .fold(t, |acc, u| acc.child(render_user_row(state, u)))
            }
        });

        ui_col(14.0)
            .child(pending_callout)
            .child(toolbar)
            .child(table_v)
    });

    page_shell(
        "用户与账户救援",
        "检索全局注册用户、强制吊销设备会话或触发账户救援邮件（令牌强制邮件直投，后台绝不回显明文；换绑新邮箱强制四眼审批）。",
        None,
        ui_col(14.0).child(tabs).child(pane),
    )
}

fn issue_recovery_for_user(state: OpsConsoleState, user_id: String) {
    if state.mutation_busy.get_untracked() {
        return;
    }
    let (ticket, reason) = (
        state.action_ticket_id.get_untracked().trim().to_string(),
        state.action_reason.get_untracked().trim().to_string(),
    );
    if ticket.is_empty() || reason.is_empty() {
        state.show_toast(
            "签发账户救援邮件必须填写工单号与核验说明",
            OpsToastTone::Warning,
        );
        return;
    }
    let Some((epoch, seq)) = state.begin_mutation() else {
        return;
    };
    let new_email =
        Some(state.recovery_new_email.get_untracked().trim().to_string()).filter(|s| !s.is_empty());
    let body = to_val(OpsIssueRecoveryRequest {
        new_email,
        send_email: true,
        ticket_id: ticket,
        reason,
    });
    let path = format!("/ops/v1/users/{user_id}/recovery-token");
    Owner::detached().run(move || {
        spawn(async move {
            match state.req_json("POST", &path, body).await {
                Ok(val) => {
                    if !state.finish_mutation(epoch, seq) {
                        return;
                    }
                    state.recovery_new_email.set(String::new());
                    if matches!(
                        state.active_drawer.get_untracked(),
                        Some(OpsDrawer::User(ref cur)) if cur.id == user_id
                    ) {
                        state.active_drawer.set(None);
                    }
                    if val.get("requires_approval").and_then(Value::as_bool) == Some(true)
                        || val.get("status").and_then(Value::as_str) == Some("pending")
                    {
                        state.show_toast(
                            "邮箱换绑救援申请已提交，等待第二名管理员复核批准",
                            OpsToastTone::Warning,
                        );
                    } else if let Some(fail) = email_delivery_failure_toast(&val) {
                        state.show_toast(fail.text, fail.tone);
                    } else {
                        state.show_toast(
                            "一次性账户救援邮件已进入投递队列（令牌不经后台回显）",
                            OpsToastTone::Success,
                        );
                    }
                    state.refresh_active_route();
                }
                Err(e) => {
                    if !state.finish_mutation(epoch, seq) {
                        return;
                    }
                    state.report_err(e);
                }
            }
        });
    });
}

/* ============================================================================
6. Security & Storage GC — Split into 3 Clean Sub-Tabs (No Mashup!)
============================================================================ */
fn render_abuse_table(state: OpsConsoleState, hits: Vec<OpsAbuseHitItem>) -> View {
    let total = hits.len();
    let mut card = surface_card().child(card_header(
        TideIcon::Shield,
        format!("高频 429 风控命中 ({total})"),
        None,
    ));
    if hits.is_empty() {
        return card.child(ops_empty_state(
            TideIcon::CheckCircle,
            "当前无异常限流命中",
            "登录、邀请与发消息接口均处于正常请求速率范围内。",
        ));
    }
    let visible: Vec<OpsAbuseHitItem> = hits.into_iter().take(20).collect();
    let shown = visible.len();
    for h in visible {
        let sc = if h.scope.is_empty() {
            "rate_limit".into()
        } else {
            h.scope
        };
        let sbj = if h.subject.is_empty() {
            h.blockable_ip.clone().unwrap_or_else(|| "unknown".into())
        } else {
            h.subject
        };
        let act = match h.blockable_ip.filter(|_| state.has_perm("security")) {
            Some(ip) => danger_soft_btn(&format!("btn-block-hit-{ip}"), "封禁 IP", move || {
                let pl = to_val(OpsBlockIpRequest {
                    ip: ip.clone(),
                    reason: "风控高频触发封禁".into(),
                });
                confirm!(state, true, "POST", "/ops/v1/security/block-ip", pl;
                    "确认封禁异常来源 IP", format!("将永久拦截来自 {ip} 的所有 API 与 WebSocket 访问。"), "确认封禁", "已封禁命中 IP");
            }),
            None => view(),
        };
        card = card.child(
            ops_static_tr(10.0)
                .justify_between()
                .child(
                    mono(
                        format!("{sc} · {sbj} · {} hits", h.hits_429),
                        T::CAPTION,
                        P::ink(),
                    )
                    .flex_1(),
                )
                .child(act),
        );
    }
    if total > shown {
        card = card.child(table_truncation_footer(shown, total));
    }
    card
}

fn render_webhooks_table(state: OpsConsoleState, hooks: Vec<Value>) -> View {
    let total = hooks.len();
    let mut card = surface_card().child(card_header(
        TideIcon::Webhook,
        format!("活跃 Incoming Webhooks ({total})"),
        None,
    ));
    if hooks.is_empty() {
        return card.child(ops_empty_state(
            TideIcon::Webhook,
            "当前无活跃 Webhook",
            "工作区配置第三方 Incoming Webhook 后将在此展示，支持安全事件时应急吊销。",
        ));
    }
    let visible: Vec<Value> = hooks.into_iter().take(25).collect();
    let shown = visible.len();
    for wh in visible {
        let g = |k, d| wh.get(k).and_then(Value::as_str).unwrap_or(d);
        let (wid, lbl) = (
            g("id", "").to_string(),
            format!(
                "{} · {} / #{}",
                g("name", "Webhook"),
                g("workspace_name", "-"),
                g("channel_name", "-")
            ),
        );
        let rid = wid.clone();
        let act = if state.has_perm("security") {
            danger_soft_btn(&format!("btn-revoke-wh-{wid}"), "紧急吊销", move || {
                confirm!(state, true, "POST", format!("/ops/v1/webhooks/{rid}/revoke"), json!({});
                    "确认紧急吊销 Webhook", format!("吊销 Webhook {rid} 后所有推送将立即 401 失效。"), "确认吊销", "已紧急吊销该 Webhook");
            })
        } else {
            view()
        };
        card = card.child(
            ops_static_tr(10.0)
                .justify_between()
                .child(txt_m(lbl, T::CAPTION, P::ink()).flex_1())
                .child(act),
        );
    }
    if total > shown {
        card = card.child(table_truncation_footer(shown, total));
    }
    card
}

pub fn render_security_ops(state: OpsConsoleState) -> View {
    let gc_cta = dynamic(move || {
        if !state.has_perm("security") || state.security_tab.get() != "storage" {
            return view();
        }
        let busy = state.mutation_busy.get();
        let stale_n = state.security.with(|s| {
            s.as_ref().map_or(0, |x| {
                x.storage_leases
                    .iter()
                    .filter(|l| l.get("state").and_then(Value::as_str) == Some("stale_lease"))
                    .count()
            })
        });
        let lbl = if busy {
            "正在执行 GC…".to_string()
        } else if stale_n > 0 {
            format!("执行存储租约 GC ({stale_n})")
        } else {
            "执行存储租约 GC".to_string()
        };
        let var = if state.has_blocking_overlay() {
            V::Secondary
        } else {
            V::Primary
        };
        icon_action_btn(
            "btnRunGc",
            TideIcon::RotateCcw,
            lbl,
            var,
            !busy,
            move || {
                state.queue_storage_gc_confirm();
            },
        )
    });

    let body = dynamic(move || {
        let sec = state.security.get().unwrap_or_default();
        let abuse_n = sec.abuse_hits.len();
        let hook_n = sec.active_webhooks.len();
        let stale_n = sec
            .storage_leases
            .iter()
            .filter(|l| l.get("state").and_then(Value::as_str) == Some("stale_lease"))
            .count();
        let active_tab = state.security_tab.get();

        let tabs = subtab_bar(vec![
            subtab_btn(
                "tab-sec-abuse",
                "风控与 IP 封禁",
                active_tab == "abuse",
                Some((
                    abuse_n.to_string(),
                    if abuse_n > 0 {
                        PillTone::Red
                    } else {
                        PillTone::Neutral
                    },
                )),
                move || state.security_tab.set("abuse".into()),
            ),
            subtab_btn(
                "tab-sec-webhooks",
                "活跃 Webhooks",
                active_tab == "webhooks",
                Some((hook_n.to_string(), PillTone::Neutral)),
                move || state.security_tab.set("webhooks".into()),
            ),
            subtab_btn(
                "tab-sec-storage",
                "存储租约与 GC",
                active_tab == "storage",
                Some((
                    if stale_n > 0 {
                        stale_n
                    } else {
                        sec.storage_leases.len()
                    }
                    .to_string(),
                    if stale_n > 0 {
                        PillTone::Amber
                    } else {
                        PillTone::Neutral
                    },
                )),
                move || state.security_tab.set("storage".into()),
            ),
        ]);

        let pane = match active_tab.as_str() {
            "webhooks" => render_webhooks_table(state, sec.active_webhooks),
            "storage" => {
                let lf = state.lease_filter.get();
                let toolbar =
                    ui_row(10.0)
                        .w_full()
                        .flex_wrap()
                        .justify_between()
                        .child(seg_control(
                            "lease-filter",
                            &[
                                ("all", "全部租约"),
                                ("stale_lease", "待回收孤儿租约"),
                                ("uploading", "上传中"),
                                ("presigned", "已预签名"),
                                ("expired_ticket", "票据已过期"),
                                ("committed", "已提交"),
                            ],
                            &lf,
                            move |k| state.lease_filter.set(k.to_string()),
                        ));
                let matched: Vec<Value> = sec
                    .storage_leases
                    .into_iter()
                    .filter(|l| {
                        let st = l.get("state").and_then(Value::as_str).unwrap_or("unknown");
                        lf == "all" || st == lf
                    })
                    .collect();
                let total = matched.len();
                let filtered: Vec<Value> = matched.into_iter().take(40).collect();
                let shown = filtered.len();
                let mut tbl = ops_table(&[
                    ("所属工作区", 0.0),
                    ("MIME 类型", 220.0),
                    ("文件大小", 110.0),
                    ("租约状态", 120.0),
                ]);
                if filtered.is_empty() {
                    tbl = tbl.child(ops_empty_state(
                        TideIcon::CheckCircle,
                        "当前筛选条件下无存储租约记录",
                        if lf == "stale_lease" {
                            "没有过期未提交的孤儿上传租约，存储桶保持整洁。"
                        } else {
                            "暂无上传租约记录。"
                        },
                    ));
                } else {
                    for l in filtered {
                        let ws = l
                            .get("workspace_name")
                            .and_then(Value::as_str)
                            .unwrap_or("-");
                        let mime = l.get("mime").and_then(Value::as_str).unwrap_or("-");
                        let sz = l.get("size").and_then(Value::as_i64).unwrap_or(0);
                        let st = l.get("state").and_then(Value::as_str).unwrap_or("unknown");
                        let (lbl, tone) = storage_lease_badge_spec(st);
                        let pill = status_pill(lbl, tone, true);
                        tbl = tbl.child(
                            ops_static_tr(9.0)
                                .child(txt_m(ws.to_string(), T::CAPTION, P::ink()).flex_1())
                                .child(mono(mime.to_string(), T::MICRO, P::ink2()).w(px(220.0)))
                                .child(mono(fmt_bytes(sz), T::MICRO, P::ink()).w(px(110.0)))
                                .child(view().w(px(120.0)).items_start().child(pill)),
                        );
                    }
                    if total > shown {
                        tbl = tbl.child(table_truncation_footer(shown, total));
                    }
                }
                ui_col(12.0).child(toolbar).child(tbl)
            }
            _ => {
                let manual_card = if state.has_perm("security") {
                    let blk_btn = danger_soft_btn(
                        "btnBlockIp",
                        "加入全局黑名单",
                        move || {
                            let ip = state.block_ip_input.get_untracked().trim().to_string();
                            if ip.is_empty() {
                                return state
                                    .show_toast("请输入合法 IP 或 CIDR", OpsToastTone::Warning);
                            }
                            let raw_reason = state.block_ip_reason_input.get_untracked();
                            let reason = if raw_reason.trim().is_empty() {
                                "运维后台手动风控封禁".to_string()
                            } else {
                                raw_reason.trim().to_string()
                            };
                            let pl = to_val(OpsBlockIpRequest {
                                ip: ip.clone(),
                                reason,
                            });
                            confirm!(state, true, "POST", "/ops/v1/security/block-ip", pl, clear: [ConfirmClearField::BlockIp];
                            "确认封禁目标 IP / CIDR", format!("将永久拦截来自 {ip} 的所有 API 与 WebSocket 访问。"), "确认封禁", "已将目标 IP 加入全局黑名单");
                        },
                    );
                    surface_card()
                        .w_full()
                        .max_w(px(760.0))
                        .p(px(16.0))
                        .gap(px(10.0))
                        .child(txt_sb("手动封禁 IP / CIDR", T::SUBHEAD, P::ink()))
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .flex_wrap()
                                .child(
                                    mono_inp(
                                        "ops-block-ip",
                                        state.block_ip_input,
                                        "203.0.113.42 或 198.51.100.0/24",
                                        false,
                                    )
                                    .flex_1()
                                    .min_w(px(220.0)),
                                )
                                .child(
                                    inp(
                                        "ops-block-ip-reason",
                                        state.block_ip_reason_input,
                                        "封禁原因（可选，默认：运维后台手动风控封禁）",
                                        false,
                                    )
                                    .flex_1()
                                    .min_w(px(220.0)),
                                )
                                .child(blk_btn),
                        )
                } else {
                    view()
                };
                ui_col(14.0)
                    .child(manual_card)
                    .child(render_abuse_table(state, sec.abuse_hits))
            }
        };

        ui_col(14.0).child(tabs).child(pane)
    });

    page_shell(
        "安全风控与存储 GC",
        "按风控封禁、Webhook 应急吊销与对象存储租约回收分栏管理，保持单一聚焦、避免误操作。",
        Some(view().child(gc_cta)),
        view().child(body),
    )
}

pub fn run_gc_request(state: OpsConsoleState) {
    let Some((epoch, seq)) = state.begin_mutation() else {
        return;
    };
    Owner::detached().run(move || {
        spawn(async move {
            match state
                .req_json("POST", "/ops/v1/storage/gc", json!({}))
                .await
                .and_then(|v| {
                    serde_json::from_value::<StorageGcOutcome>(v).map_err(|e| OpsApiError {
                        status: 500,
                        code: "decode_error".into(),
                        message: e.to_string(),
                    })
                }) {
                Ok(out) => {
                    if !state.finish_mutation(epoch, seq) {
                        return;
                    }
                    let msg = toast_for_storage_gc(&out);
                    state.show_toast(msg.text, msg.tone);
                    state.refresh_active_route();
                }
                Err(e) => {
                    if !state.finish_mutation(epoch, seq) {
                        return;
                    }
                    state.report_err(e);
                }
            }
        });
    });
}

/* ============================================================================
7. Commercial License & ID-Only Push Relay — Tabs + Progress Meter + Matrix
============================================================================ */
fn cap_tile(label: &str, category: &str, active: bool) -> View {
    let mark_box = view()
        .w(px(18.0))
        .h(px(18.0))
        .rounded(px(5.0))
        .bg(if active { P::accent_soft() } else { P::well() })
        .items_center()
        .justify_center()
        .child(txt_sb(
            if active { "✓" } else { "·" },
            T::MICRO,
            if active { P::accent() } else { P::ink3() },
        ));
    ui_row(8.0)
        .flex_1()
        .min_w(px(300.0))
        .items_start()
        .p(px(11.0))
        .rounded(px(R::SM))
        .bg(if active { P::surface() } else { P::subtle() })
        .border_1()
        .border_color(if active {
            P::accent_border()
        } else {
            P::line()
        })
        .child(mark_box)
        .child(
            ui_col(1.0)
                .child(txt_m(
                    label.to_string(),
                    T::CAPTION,
                    if active { P::ink() } else { P::ink3() },
                ))
                .child(txt(category.to_string(), T::MICRO, P::ink3())),
        )
}

pub fn fmt_limit_num(limit: u64) -> String {
    format!("{} 次/月", fmt_u64_commas(limit))
}

pub fn render_license(state: OpsConsoleState) -> View {
    let issue_btn = dynamic(move || {
        let can_issue = state.has_perm("cfg_trust")
            && state
                .license_panel
                .with(|p| p.as_ref().is_some_and(|x| x.can_issue));
        if can_issue {
            icon_action_btn(
                "btnOpenIssueLicense",
                TideIcon::Plus,
                "签发 .oar-license",
                V::Secondary,
                true,
                move || {
                    state.issue_license_modal_open.set(true);
                },
            )
        } else {
            view()
        }
    });

    let body = dynamic(move || {
        let Some(panel) = state.license_panel.get() else {
            return ops_empty_state(
                TideIcon::KeyRound,
                "正在加载商业授权状态",
                "正在验证本地 Ed25519 授权与推送中继配额…",
            );
        };
        let active_tab = state.license_tab.get();
        let tabs = subtab_bar(vec![
            subtab_btn(
                "tab-lic-active",
                "当前实例状态",
                active_tab == "active",
                None,
                move || {
                    state.license_tab.set("active".into());
                },
            ),
            subtab_btn(
                "tab-lic-issued",
                "官方签发记录",
                active_tab == "issued",
                Some((panel.issued_licenses.len().to_string(), PillTone::Neutral)),
                move || state.license_tab.set("issued".into()),
            ),
            subtab_btn(
                "tab-lic-revoked",
                "JTI 吊销黑名单",
                active_tab == "revoked",
                Some((panel.revoked_jtis.len().to_string(), PillTone::Neutral)),
                move || state.license_tab.set("revoked".into()),
            ),
        ]);

        let can_trust = state.has_perm("cfg_trust");
        if active_tab == "issued" {
            let mut tbl = ops_table(&[
                ("级别 / 客户", 0.0),
                ("JTI / 订单", 190.0),
                ("有效期", 110.0),
                ("状态", 90.0),
                ("操作", 175.0),
            ]);
            if panel.issued_licenses.is_empty() {
                tbl = tbl.child(ops_empty_state(
                    TideIcon::KeyRound,
                    "暂无官方签发记录",
                    "配置官方签名私钥后可签发自托管 .oar-license 商业授权。",
                ));
            } else {
                for item in &panel.issued_licenses {
                    let blob_copy = item.license_blob.clone();
                    let jti_rev = item.jti.clone();
                    let revoked = item.revoked_at.is_some();
                    let exp = item
                        .expires_at
                        .get(..10)
                        .unwrap_or(&item.expires_at)
                        .to_string();
                    let short_jti = item.jti.get(..12).unwrap_or(&item.jti).to_string();
                    let mut acts = ui_row(6.0).w(px(175.0));
                    if !blob_copy.is_empty() {
                        acts = acts.child(sec_btn(
                            &format!("btnCopyLic-{short_jti}"),
                            "复制密钥",
                            move || {
                                copy_with_toast(
                                    state,
                                    blob_copy.clone(),
                                    "已复制 .oar-license 密钥",
                                    "复制失败",
                                );
                            },
                        ));
                    }
                    if can_trust && !revoked {
                        acts = acts.child(danger_soft_btn(
                            &format!("btnRevokeLic-{short_jti}"),
                            "吊销",
                            move || {
                                state.license_revoke_reason_input.set(String::new());
                                state.license_revoke_ticket_id.set(String::new());
                                state.pending_revoke_jti.set(Some(jti_rev.clone()));
                            },
                        ));
                    }
                    tbl = tbl.child(
                        ops_static_tr(10.0)
                            .child(
                                ui_col(1.0)
                                    .flex_1()
                                    .child(txt_m(
                                        format!("{} · {}", item.tier, item.customer_name),
                                        T::CAPTION,
                                        P::ink(),
                                    ))
                                    .child(txt(item.customer_email.clone(), T::MICRO, P::ink3())),
                            )
                            .child(
                                mono(
                                    format!(
                                        "{short_jti}… {}",
                                        item.order_id.as_deref().unwrap_or("")
                                    ),
                                    T::MICRO,
                                    P::ink2(),
                                )
                                .w(px(190.0)),
                            )
                            .child(mono(exp, T::MICRO, P::ink2()).w(px(110.0)))
                            .child(view().w(px(90.0)).items_start().child(status_pill(
                                if revoked { "已吊销" } else { "有效" },
                                if revoked {
                                    PillTone::Red
                                } else {
                                    PillTone::Green
                                },
                                true,
                            )))
                            .child(acts),
                    );
                }
            }
            return ui_col(14.0).child(tabs).child(tbl);
        }

        if active_tab == "revoked" {
            let mut tbl = ops_table(&[
                ("吊销 JTI", 260.0),
                ("原因", 0.0),
                ("推送中继同步状态", 190.0),
            ]);
            if panel.revoked_jtis.is_empty() {
                tbl = tbl.child(ops_empty_state(
                    TideIcon::CheckCircle,
                    "当前无 JTI 吊销记录",
                    "因退款、拒付或密钥泄漏吊销的授权会同步至推送中继黑名单。",
                ));
            } else {
                for r in &panel.revoked_jtis {
                    let sync_lbl = r
                        .synced_to_relay_at
                        .as_deref()
                        .map(|s| format!("已同步 {}", s.get(..16).unwrap_or(s)))
                        .unwrap_or_else(|| "仅本地黑名单".into());
                    tbl = tbl.child(
                        ops_static_tr(9.0)
                            .child(mono(r.jti.clone(), T::MICRO, P::red()).w(px(260.0)))
                            .child(txt(r.reason.clone(), T::CAPTION, P::ink()).flex_1())
                            .child(mono(sync_lbl, T::MICRO, P::ink3()).w(px(190.0))),
                    );
                }
            }
            return ui_col(14.0).child(tabs).child(tbl);
        }

        // Active Instance License Tab
        let act = panel.active.clone();
        let tier_label = match act.effective_tier.as_str() {
            "self_hosted_business" => "Self-Hosted Business",
            "push_relay_addon" => "官方手机推送中继扩容包 (500k/月)",
            "self_hosted_pro" => "Self-Hosted Pro",
            _ => "Community (AGPLv3 开源免费)",
        };
        let verify_error = act
            .verify_error
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let pill = if verify_error.is_some() {
            status_pill("授权验签异常 · Community", PillTone::Red, true)
        } else {
            match act.status.as_str() {
                "valid" => status_pill("商业授权有效", PillTone::Green, true),
                "grace_period" => status_pill("14 天宽限期中", PillTone::Amber, true),
                "expired_fallback_community" => {
                    status_pill("已过期 · 平滑回退 Community", PillTone::Neutral, false)
                }
                _ => status_pill("Community (AGPLv3)", PillTone::Neutral, true),
            }
        };
        let expiry_str = act
            .expires_at
            .as_deref()
            .map(|s| s.get(..10).unwrap_or(s).to_string())
            .unwrap_or_else(|| "永久有效".into());
        let expiry_hint = if act.in_grace_period {
            format!(
                "宽限截止 {}",
                act.grace_ends_at
                    .as_deref()
                    .map(|s| s.get(..10).unwrap_or(s))
                    .unwrap_or("-")
            )
        } else if let Some(days) = act.days_until_expiry {
            format!("剩余 {days} 天 · 宽限期 {} 天", act.grace_days)
        } else {
            "永不锁定或删除工作区数据".into()
        };
        let cust = act
            .customer_name
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "AGPLv3 Self-Hosted".into());
        let inst = act.instance_id.as_deref().unwrap_or("*");

        let hero_head = ui_row(12.0)
            .w_full()
            .flex_wrap()
            .justify_between()
            .items_start()
            .child(
                ui_col(4.0)
                    .child(
                        ui_row(8.0)
                            .flex_wrap()
                            .child(txt_sb(tier_label, 17.0, P::ink()))
                            .child(pill)
                            .child(if act.air_gapped {
                                status_pill("纯内网气隙离线", PillTone::Accent, false)
                            } else {
                                view()
                            }),
                    )
                    .child(
                        ui_row(6.0)
                            .flex_wrap()
                            .child(txt("客户：", T::CAPTION, P::ink3()))
                            .child(txt_m(cust, T::CAPTION, P::ink()))
                            .child(txt("· 实例标识：", T::CAPTION, P::ink3()))
                            .child(mono(inst.to_string(), T::CAPTION, P::ink2()))
                            .child(txt("· 推送中继月额度：", T::CAPTION, P::ink3()))
                            .child(mono(
                                fmt_limit_num(act.capabilities.push_relay_monthly_limit),
                                T::CAPTION,
                                P::ink(),
                            )),
                    ),
            )
            .child(
                ui_col(2.0)
                    .items_end()
                    .child(txt("授权有效期", T::MICRO, P::ink3()))
                    .child(mono(expiry_str, 15.0, P::ink()).font_weight(FontWeight::SEMIBOLD))
                    .child(txt(expiry_hint, T::MICRO, P::ink3())),
            );

        // Push Relay Meter & Notice — unify bar denominator and displayed quota cap
        let used_c = panel
            .latest_relay_notice
            .as_ref()
            .map_or(0u64, |n| n.used_count.max(0) as u64);
        let cap_u64 = if act.capabilities.push_relay_monthly_limit > 0 {
            act.capabilities.push_relay_monthly_limit
        } else {
            panel
                .latest_relay_notice
                .as_ref()
                .map_or(1, |n| n.limit_count.max(1) as u64)
        };
        let frac = (used_c as f32 / cap_u64 as f32).clamp(0.0, 1.0);
        let mut relay_card = subtle_card(14.0, 8.0)
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(txt_sb(
                        "官方 ID-Only 推送中继与免费社区推送状态",
                        T::CAPTION,
                        P::ink(),
                    ))
                    .child(ghost_btn(
                        "btnLicGotoPush",
                        "配置推送模式 →",
                        move || {
                            state.navigate_config_domain("push");
                        },
                    )),
            )
            .child(progress_meter(
                format!("已用 {} 次", fmt_u64_commas(used_c)),
                format!("上限 {}", fmt_limit_num(cap_u64)),
                frac,
            ))
            .child(mono(
                format!(
                    "派发模式：{} · 中继地址：{} · 实例 ID：{}",
                    panel.push_delivery_mode,
                    if panel.push_relay_url.is_empty() {
                        "未配置"
                    } else {
                        &panel.push_relay_url
                    },
                    if panel.push_relay_instance_id.is_empty() {
                        "未配置"
                    } else {
                        &panel.push_relay_instance_id
                    }
                ),
                T::MICRO,
                P::ink3(),
            ));
        if let Some(ref notice) = panel.latest_relay_notice {
            let warn_txt = format!(
                "本月 ({}) 官方 ID-Only 推送中继免费额度已达上限（{} / {} 次），重置时间：{}。成员登录、实时聊天、浏览器 VAPID Web Push 与 Android UnifiedPush（ntfy）均不受任何影响。",
                notice.year_month,
                notice.used_count,
                notice.limit_count,
                notice.reset_at.as_deref().unwrap_or("下个 UTC 自然月 1 日"),
            );
            relay_card = relay_card.child(
                view()
                    .p(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .child(txt(warn_txt, T::CAPTION, P::amber_text()).line_height(px(19.0))),
            );
        }

        // 3-Column Capability Matrix
        let caps = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .child(cap_tile(
                "官方 ID-Only 推送中继 50 万/月",
                "移动推送",
                act.capabilities.push_relay_monthly_limit >= 500_000,
            ))
            .child(cap_tile(
                "单频道 Magic Link 外部访客",
                "协作扩展",
                act.capabilities.magic_link_single_channel,
            ))
            .child(cap_tile(
                "多频道外部访客协作",
                "协作扩展",
                act.capabilities.magic_link_multi_channel,
            ))
            .child(cap_tile(
                "ee/ 官方一键企业集成",
                "协作扩展",
                act.capabilities.ee_integrations,
            ))
            .child(cap_tile(
                "SAML 2.0 / OIDC SSO + SCIM",
                "企业身份",
                act.capabilities.sso_scim,
            ))
            .child(cap_tile(
                "离职一键全令牌熔断",
                "安全治理",
                act.capabilities.offboarding_kill_switch,
            ))
            .child(cap_tile(
                "SIEM 审计流导出",
                "安全治理",
                act.capabilities.siem_audit_export,
            ))
            .child(cap_tile(
                "自定义白标登录页",
                "品牌定制",
                act.capabilities.white_label_login,
            ))
            .child(cap_tile(
                "纯内网气隙离线授权",
                "离线部署",
                act.capabilities.air_gapped_offline,
            ));

        let mut hero = surface_card().p(px(18.0)).gap(px(14.0)).child(hero_head);
        if let Some(verr) = verify_error {
            hero = hero.child(
                ui_row(8.0)
                    .test_id("ops-license-verify-error")
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(R::SM))
                    .bg(P::red_soft())
                    .border_1()
                    .border_color(P::danger_border())
                    .child(tide_icon(TideIcon::AlertTriangle, 14.5, P::red()))
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .child(txt_sb(
                                "商业授权验签失败（已自动平滑回退至 Community）",
                                T::CAPTION,
                                P::red(),
                            ))
                            .child(mono(verr.to_string(), T::MICRO, P::red())),
                    ),
            );
        }
        hero = hero.child(relay_card).child(
            ui_col(8.0)
                .child(txt_sb("当前实例授权能力矩阵", T::CAPTION, P::ink2()))
                .child(caps),
        );
        if let Some(ref jti) = act.jti {
            hero = hero.child(mono(
                format!(
                    "JTI: {jti} · 邮箱: {} · 安装人: {}",
                    act.customer_email.as_deref().unwrap_or("-"),
                    act.installed_by_email.as_deref().unwrap_or("-")
                ),
                T::MICRO,
                P::ink3(),
            ));
        }

        // Offline Install Card (Remove button shown ONLY when a DB license is installed!)
        let install_card = if can_trust {
            let on_install = move || {
                if state.mutation_busy.get_untracked() {
                    return;
                }
                let blob = state
                    .license_install_blob_input
                    .get_untracked()
                    .trim()
                    .to_string();
                if blob.is_empty() {
                    return state
                        .show_toast("请先粘贴 .oar-license 授权文本", OpsToastTone::Warning);
                }
                state.mutate(
                    "POST",
                    "/ops/v1/license",
                    to_val(OpsInstallLicenseRequest {
                        license_blob: blob,
                        ticket_id: "OPS-LICENSE".into(),
                        reason: "运维后台导入 .oar-license 商业授权".into(),
                    }),
                    "离线商业授权已通过 Ed25519 验签并激活",
                    OpsToastTone::Success,
                    vec![state.license_install_blob_input],
                );
            };
            let on_remove = move || {
                confirm!(state, true, "DELETE", "/ops/v1/license", json!({});
                    "确认移除已安装的 .oar-license？",
                    "移除后实例将平滑回退至 AGPLv3 Community，绝不会锁定或删除任何频道、消息、附件与数据导出能力。",
                    "确认移除",
                    "已移除商业授权并平滑回退至 AGPLv3 Community");
            };
            let mut action_row =
                ui_row(10.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .child(dynamic(move || {
                        let busy = state.mutation_busy.get();
                        let var = if state.has_blocking_overlay() {
                            V::Secondary
                        } else {
                            V::Primary
                        };
                        oarchat_action_button(
                            "btnInstallLicense",
                            None,
                            if busy {
                                "验签激活中…"
                            } else {
                                "离线验签并激活授权"
                            },
                            var,
                            ViewportProfile::default(),
                            !busy,
                            false,
                            false,
                            on_install,
                        )
                    }));
            if act.source == "db" {
                action_row = action_row.child(danger_soft_btn(
                    "btnRemoveLicense",
                    "移除后台安装的授权",
                    on_remove,
                ));
            }
            surface_card()
                .w_full()
                .max_w(px(820.0))
                .p(px(18.0))
                .gap(px(12.0))
                .child(txt_sb("导入或更新 .oar-license 商业授权（100% 本地离线验签）", T::SUBHEAD, P::ink()))
                .child(txt(
                    "支持粘贴完整 OARLIC1.<payload>.<signature> 字符串；纯内网气隙环境亦可通过环境变量 OARCHAT_LICENSE_FILE 挂载。",
                    T::CAPTION,
                    P::ink2(),
                ))
                .child(multiline_inp("ops-license-blob-input", state.license_install_blob_input, "OARLIC1....", false))
                .child(action_row)
        } else {
            view()
        };

        ui_col(14.0).child(tabs).child(hero).child(install_card)
    });

    page_shell(
        "离线商业授权与 ID-Only 推送中继",
        "管理 AGPLv3 免费 1,500 条/月与可选官方 ID-Only 推送中继扩容包（.oar-license 本地离线验签、14 天宽限平滑回退与 JTI 吊销同步）。",
        Some(view().child(issue_btn)),
        view().child(body),
    )
}

/* ============================================================================
8. Staff Admins & Immutable Audit Logs — 3 Sub-Tabs + Search + Modal Create
============================================================================ */
fn render_operator_row(state: OpsConsoleState, op: &OperatorInfo) -> View {
    let deact = op.deactivated_at.is_some();
    let is_self = state
        .session
        .with(|s| s.as_ref().is_some_and(|x| x.operator.id == op.id));
    let can_staff = state.has_perm("staff");

    let info = ui_col(1.0)
        .flex_1()
        .min_w(px(200.0))
        .child(
            ui_row(6.0)
                .child(txt_m(
                    format!("{} ({})", op.display_name, op.email),
                    T::CAPTION,
                    P::ink(),
                ))
                .child(if is_self {
                    status_pill("当前登录", PillTone::Accent, false)
                } else {
                    view()
                }),
        )
        .child(mono(
            format!(
                "角色: {} · 最近登录 IP: {}",
                op.role,
                op.last_login_ip.as_deref().unwrap_or("-")
            ),
            T::MICRO,
            P::ink3(),
        ));

    let role_ctrl = if can_staff && !is_self {
        let id_r = op.id.clone();
        let em_r = op.email.clone();
        let cur_role = op.role.clone();
        seg_control(
            &format!("op-role-{}", op.id),
            &[
                ("owner", "OWNER"),
                ("sre", "SRE"),
                ("support", "SUPPORT"),
                ("auditor", "AUDITOR"),
            ],
            &op.role,
            move |nr| {
                if nr == cur_role {
                    return;
                }
                let pl = to_val(OpsPatchOperatorRequest {
                    role: Some(nr.into()),
                    deactivated: None,
                });
                confirm!(state, true, "PATCH", format!("/ops/v1/operators/{id_r}"), pl;
                    format!("确认变更运维员角色为 {}", nr.to_ascii_uppercase()),
                    format!("将修改 {em_r} 的 RBAC 角色为 {}。", nr.to_ascii_uppercase()),
                    "确认变更", "运维员角色已通过 PATCH 更新");
            },
        )
    } else {
        status_pill(op.role.to_ascii_uppercase(), PillTone::Accent, false)
    };

    let mfa_pill = if op.mfa_enabled {
        status_pill("TOTP 已绑定", PillTone::Green, true)
    } else {
        status_pill("待绑定 MFA", PillTone::Amber, true)
    };

    let status_act = if is_self {
        view().child(txt("自我保护", T::MICRO, P::ink3()))
    } else if can_staff {
        let (idd, emd) = (op.id.clone(), op.email.clone());
        let tid = format!("btn-op-toggle-{}", op.id);
        let on_tog = move || {
            let bv = to_val(OpsPatchOperatorRequest {
                role: None,
                deactivated: Some(!deact),
            });
            let ep = format!("/ops/v1/operators/{idd}");
            if deact {
                mut_info(state, "PATCH", &ep, bv, "运维员账号已重新启用");
            } else {
                confirm!(state, true, "PATCH", ep, bv;
                    "确认停用官方运维员", format!("停用后 {emd} 将立即失去 Ops Console 登录与审计权限。"), "确认停用", "运维员账号已停用");
            }
        };
        if deact {
            sec_btn(&tid, "重新启用", on_tog)
        } else {
            danger_soft_btn(&tid, "停用", on_tog)
        }
    } else {
        status_pill(
            if deact { "已停用" } else { "正常" },
            if deact {
                PillTone::Red
            } else {
                PillTone::Green
            },
            true,
        )
    };

    ops_static_tr(10.0)
        .test_id(&format!("ops-operator-row-{}", op.id))
        .justify_between()
        .flex_wrap()
        .child(info)
        .child(
            ui_row(10.0)
                .flex_wrap()
                .child(role_ctrl)
                .child(mfa_pill)
                .child(status_act),
        )
}

fn render_audit_row(state: OpsConsoleState, e: &OpsAuditLogItem) -> View {
    let item = e.clone();
    let ts = short_ts(&e.created_at);
    let r = ops_tr("", 10.0, move || {
        state
            .active_drawer
            .set(Some(OpsDrawer::AuditItem(Box::new(item.clone()))));
    });
    let act_col = ui_col(1.0).w(px(230.0)).child(
        mono(
            format!("{} [{}]", e.action, e.ticket_id),
            T::MICRO,
            P::accent(),
        )
        .font_weight(FontWeight::MEDIUM),
    );
    let op_col = ui_col(1.0)
        .w(px(165.0))
        .child(txt(e.operator_email.clone(), T::MICRO, P::ink2()))
        .child(mono(
            e.peer_ip.clone().unwrap_or_else(|| "-".into()),
            10.5,
            P::ink3(),
        ));
    r.child(act_col)
        .child(op_col)
        .child(
            txt(
                format!("{} — {}", e.target_id, e.reason),
                T::MICRO,
                P::ink(),
            )
            .flex_1(),
        )
        .child(mono(ts, T::MICRO, P::ink3()).w(px(160.0)))
}

pub(crate) fn create_operator_button_variant(state: OpsConsoleState) -> V {
    if state.has_blocking_overlay() {
        V::Secondary
    } else {
        V::Primary
    }
}

pub fn render_staff_admins(state: OpsConsoleState) -> View {
    let add_op_btn = dynamic(move || {
        if state.has_perm("staff") && state.staff_tab.get() == "team" {
            let var = create_operator_button_variant(state);
            icon_action_btn(
                "btnOpenCreateOperator",
                TideIcon::UserPlus,
                "新增运维员",
                var,
                true,
                move || {
                    state.create_operator_modal_open.set(true);
                },
            )
        } else {
            view()
        }
    });

    let resolve_staff_tab = move || -> &'static str {
        let has_audit = state.has_perm("audit_read");
        let has_staff = state.has_perm("staff_read");
        match state.staff_tab.get().as_str() {
            "audit" if has_audit => "audit",
            "team" if has_staff => "team",
            "mfa" => "mfa",
            _ if has_audit => "audit",
            _ if has_staff => "team",
            _ => "mfa",
        }
    };

    let tabs = dynamic(move || {
        let logs_n = state.audit_logs.with(Vec::len);
        let ops_n = state.operators.with(Vec::len);
        let has_audit = state.has_perm("audit_read");
        let has_staff = state.has_perm("staff_read");
        let active_tab = resolve_staff_tab();

        let mut tab_items = Vec::new();
        if has_audit {
            tab_items.push(subtab_btn(
                "tab-staff-audit",
                "不可变审计日志",
                active_tab == "audit",
                Some((logs_n.to_string(), PillTone::Neutral)),
                move || state.staff_tab.set("audit".into()),
            ));
        }
        if has_staff {
            tab_items.push(subtab_btn(
                "tab-staff-team",
                "运维团队与 RBAC",
                active_tab == "team",
                Some((ops_n.to_string(), PillTone::Neutral)),
                move || state.staff_tab.set("team".into()),
            ));
        }
        tab_items.push(subtab_btn(
            "tab-staff-mfa",
            "我的安全与 MFA",
            active_tab == "mfa",
            None,
            move || {
                state.staff_tab.set("mfa".into());
            },
        ));
        subtab_bar(tab_items)
    });

    // Outer dynamic depends ONLY on `active_tab`, keeping `ops-audit-search` mounted across keystrokes!
    let pane = dynamic(move || match resolve_staff_tab() {
        "team" => view().child(dynamic(move || {
            let ops = state.operators.get();
            let mut card = surface_card().child(card_header(
                TideIcon::Users,
                format!("官方运维团队 ({} 人)", ops.len()),
                None,
            ));
            if ops.is_empty() {
                card = card.child(ops_empty_state(
                    TideIcon::Users,
                    "暂无运维人员记录",
                    "点击右上角「新增运维员」创建团队账号。",
                ));
            } else {
                for op in &ops {
                    card = card.child(render_operator_row(state, op));
                }
            }
            card
        })),
        "mfa" => render_mfa_box(state, false),
        _ => {
            let cat_seg = dynamic(move || {
                let cat = state.audit_category_filter.get();
                seg_control(
                    "audit-cat",
                    &[
                        ("all", "全部"),
                        ("config.", "配置变更"),
                        ("workspace.", "租户治理"),
                        ("user.", "用户救援"),
                        ("security", "安全风控"),
                    ],
                    &cat,
                    move |k| state.audit_category_filter.set(k.to_string()),
                )
            });
            let toolbar = ui_row(10.0)
                .w_full()
                .flex_wrap()
                .justify_between()
                .child(search_bar(
                    "ops-audit-search",
                    state.audit_search_query,
                    "按动作、工单号、操作员或变更说明检索…",
                ))
                .child(cat_seg);
            let audit_sort: Signal<Option<nsh_base::DataTableSort>> = signal(None);
            let table_v = dynamic(move || {
                let logs = state.audit_logs.get();
                let cat = state.audit_category_filter.get();
                let q = state.audit_search_query.get().trim().to_lowercase();
                let cur_sort = audit_sort.get();
                let mut matched: Vec<OpsAuditLogItem> = logs
                    .iter()
                    .filter(|e| matches_audit_category(&cat, &e.action))
                    .filter(|e| {
                        q.is_empty()
                            || [
                                e.action.as_str(),
                                e.ticket_id.as_str(),
                                e.operator_email.as_str(),
                                e.target_id.as_str(),
                                e.reason.as_str(),
                            ]
                            .iter()
                            .any(|s| s.to_lowercase().contains(&q))
                    })
                    .cloned()
                    .collect();
                if let Some(ref s) = cur_sort {
                    let desc = matches!(s.direction, nsh_base::DataTableSortDirection::Descending);
                    matched.sort_by(|a, b| {
                        let ord = match s.key.as_str() {
                            "action" => a.action.cmp(&b.action),
                            "operator" => a.operator_email.cmp(&b.operator_email),
                            _ => a.created_at.cmp(&b.created_at),
                        };
                        if desc { ord.reverse() } else { ord }
                    });
                }
                if matched.is_empty() {
                    return ops_table(&[
                        ("动作 / 工单", 240.0),
                        ("操作员 / IP", 180.0),
                        ("目标 / 变更说明", 0.0),
                        ("时间", 160.0),
                    ])
                    .child(ops_empty_state(
                        TideIcon::FileText,
                        "暂无匹配的审计日志",
                        "尝试清空检索关键词或切换动作分类。",
                    ));
                }

                let row_count = matched.len();
                let rows_data = nsh_base::DataTableRows::new(row_count)
                    .texts(
                        "action",
                        matched
                            .iter()
                            .map(|e| format!("{} [{}]", e.action, e.ticket_id)),
                    )
                    .texts(
                        "operator",
                        matched.iter().map(|e| {
                            format!(
                                "{} · {}",
                                e.operator_email,
                                e.peer_ip.as_deref().unwrap_or("-")
                            )
                        }),
                    )
                    .texts(
                        "detail",
                        matched
                            .iter()
                            .map(|e| format!("{} — {}", e.target_id, e.reason)),
                    )
                    .texts("time", matched.iter().map(|e| short_ts(&e.created_at)));

                let action_renderer =
                    nsh_core::element::Renderer::new(move |cell: &nsh_base::DataTableCell| {
                        let txt_str = cell.text.as_str();
                        let (fg, bg, bc) = if txt_str.starts_with("workspace.")
                            || txt_str.starts_with("ratelimit.")
                            || txt_str.starts_with("storage.")
                        {
                            (P::amber_text(), P::amber_soft(), P::amber_border())
                        } else if txt_str.starts_with("user.")
                            || txt_str.starts_with("admin_operator.")
                        {
                            (P::red_text(), P::red_soft(), P::danger_border())
                        } else {
                            (P::accent(), P::accent_soft(), P::accent_border())
                        };
                        view()
                            .w_full()
                            .h_full()
                            .px(px(10.0))
                            .flex_row()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                view()
                                    .max_w_full()
                                    .px(px(7.0))
                                    .py(px(2.5))
                                    .rounded(px(R::XS))
                                    .bg(bg)
                                    .border_1()
                                    .border_color(bc)
                                    .overflow_hidden()
                                    .child(
                                        mono(cell.text.clone(), T::MICRO, fg)
                                            .font_weight(FontWeight::MEDIUM)
                                            .truncate(),
                                    ),
                            )
                    });

                let mut col_action = nsh_base::DataTableColumn::default();
                col_action.key = SharedString::from("action");
                col_action.title = Some(SharedString::from("动作 / 工单"));
                col_action.width = Some(px(250.0));
                col_action.min_width = Some(px(180.0));
                col_action.sortable = true;
                col_action.render_cell = Some(action_renderer);

                let mut col_op = nsh_base::DataTableColumn::default();
                col_op.key = SharedString::from("operator");
                col_op.title = Some(SharedString::from("操作员 / IP"));
                col_op.width = Some(px(200.0));
                col_op.min_width = Some(px(140.0));
                col_op.sortable = true;

                let mut col_detail = nsh_base::DataTableColumn::default();
                col_detail.key = SharedString::from("detail");
                col_detail.title = Some(SharedString::from("目标 / 变更说明"));
                col_detail.width = Some(px(260.0));
                col_detail.min_width = Some(px(180.0));
                col_detail.grow = Some(1.0);

                let mut col_time = nsh_base::DataTableColumn::default();
                col_time.key = SharedString::from("time");
                col_time.title = Some(SharedString::from("时间"));
                col_time.width = Some(px(160.0));
                col_time.min_width = Some(px(130.0));
                col_time.sortable = true;

                let ps = |r: nsh_core::element::StyleRefinement| {
                    Some(nsh_base::text_view::PartStyle::from(
                        nsh_core::element::Style::from(r),
                    ))
                };
                let sr = nsh_core::element::StyleRefinement::default;
                let mut dt_styles = nsh_base::DataTableStyles::default();
                dt_styles.root = ps(sr()
                    .bg(P::surface())
                    .rounded(px(R::MD))
                    .border_1()
                    .border_color(P::line()));
                dt_styles.header = ps(sr().bg(P::paper2()).border_b_1().border_color(P::line()));
                dt_styles.header_cell = ps(sr()
                    .px(px(10.0))
                    .text_size(px(T::MICRO))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(P::ink3()));
                dt_styles.row = ps(sr().bg(P::surface()).border_b_1().border_color(P::line()));
                dt_styles.row_odd = ps(sr().bg(P::subtle()));
                dt_styles.row_hover = ps(sr().bg(P::accent_soft()));
                dt_styles.row_selected = ps(sr().bg(P::accent_soft()));
                dt_styles.cell = ps(sr()
                    .px(px(10.0))
                    .text_size(px(T::MICRO))
                    .text_color(P::ink()));

                let items_rc = std::rc::Rc::new(matched);
                let items_press = items_rc.clone();
                let items_act = items_rc;
                let table_h = (36.0 + (row_count.clamp(1, 12) as f32) * 42.0).clamp(150.0, 540.0);

                view().w_full().child(
                    nsh_base::data_table()
                        .test_id("ops-audit-data-table")
                        .w_full()
                        .h(px(table_h))
                        .columns(vec![col_action, col_op, col_detail, col_time])
                        .data(rows_data)
                        .row_height(px(42.0))
                        .header_height(Some(px(36.0)))
                        .font_size(px(T::MICRO))
                        .stripe(true)
                        .bounces(false)
                        .column_selectable(false)
                        .movable_columns(false)
                        .sort(cur_sort)
                        .styles(dt_styles)
                        .on_sort_change(move |next: &Option<nsh_base::DataTableSort>| {
                            audit_sort.set(next.clone());
                        })
                        .on_row_press(move |ev: &nsh_base::DataTablePress| {
                            if let Some(item) = items_press.get(ev.row as usize) {
                                state
                                    .active_drawer
                                    .set(Some(OpsDrawer::AuditItem(Box::new(item.clone()))));
                            }
                        })
                        .on_row_activate(move |row: &u32| {
                            if let Some(item) = items_act.get(*row as usize) {
                                state
                                    .active_drawer
                                    .set(Some(OpsDrawer::AuditItem(Box::new(item.clone()))));
                            }
                        }),
                )
            });
            ui_col(12.0).child(toolbar).child(table_v)
        }
    });

    let (title, desc) = if !state.has_perm("audit_read") && !state.has_perm("staff_read") {
        (
            "我的安全与 MFA",
            "查看当前运维员账号信息与管理个人 TOTP 双因素认证。",
        )
    } else {
        (
            "运维人员与不可变审计",
            "检视全量带工单号与变更 Diff 的不可变审计日志，管理内部 RBAC 运维人员账号与个人 TOTP 双因素认证。",
        )
    };
    page_shell(
        title,
        desc,
        Some(view().child(add_op_btn)),
        ui_col(14.0).child(tabs).child(pane),
    )
}

/* ============================================================================
Command Palette (⌘K) — Categorized Routes, Config Domains & Quick Commands
============================================================================ */
pub fn render_cmd_palette(state: OpsConsoleState) -> View {
    let list_v = dynamic(move || {
        let q = state.cmd_query.get().trim().to_lowercase();
        let mut list = ui_col(4.0);
        let mut route_rows = Vec::new();
        for route in OpsRoute::ALL {
            if !state.has_perm(route.read_perm()) {
                continue;
            }
            let lbl = format!("{} ({})", route.label(), route.path());
            if q.is_empty() || lbl.to_lowercase().contains(&q) {
                route_rows.push(
                    ui_pressable("", move || {
                        state.cmd_palette_open.set(false);
                        state.navigate(route);
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(P::accent_soft()))
                    .child(txt_m(route.label(), T::CAPTION, P::ink()))
                    .child(mono(route.path(), T::MICRO, P::ink3())),
                );
            }
        }
        if !route_rows.is_empty() {
            list = list.child(view().px(px(10.0)).pt(px(4.0)).child(txt_sb(
                "跳转视图",
                T::MICRO,
                P::ink3(),
            )));
            for r in route_rows {
                list = list.child(r);
            }
        }
        if state.has_perm("cfg_read") {
            let mut dom_rows = Vec::new();
            let featured = ["mail", "storage", "billing", "release"];
            for &(k, _) in &CONFIG_DOMAINS {
                let m = config_domain_meta(k);
                let show = if q.is_empty() {
                    featured.contains(&k)
                } else {
                    k.contains(&q)
                        || m.title.to_lowercase().contains(&q)
                        || m.desc.to_lowercase().contains(&q)
                };
                if show {
                    dom_rows.push(
                        ui_pressable(&format!("ops-cmd-cfg-{k}"), move || {
                            state.cmd_palette_open.set(false);
                            state.navigate_config_domain(k);
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::accent_soft()))
                        .child(txt_m(format!("配置域 · {}", m.title), T::CAPTION, P::ink()))
                        .child(mono(
                            format!("/config/{k}"),
                            T::MICRO,
                            P::ink3(),
                        )),
                    );
                }
            }
            if !dom_rows.is_empty() {
                list = list.child(view().px(px(10.0)).pt(px(6.0)).child(txt_sb(
                    if q.is_empty() {
                        "常用配置域"
                    } else {
                        "动态配置域"
                    },
                    T::MICRO,
                    P::ink3(),
                )));
                for r in dom_rows {
                    list = list.child(r);
                }
            }
        }
        if !q.is_empty() && state.has_perm("ws_read") {
            let ws_matches: Vec<OpsWorkspaceItem> = state.workspaces.with(|v| {
                v.iter()
                    .filter(|w| {
                        w.name.to_lowercase().contains(&q)
                            || w.slug.to_lowercase().contains(&q)
                            || w.owner_email.to_lowercase().contains(&q)
                    })
                    .take(3)
                    .cloned()
                    .collect()
            });
            if !ws_matches.is_empty() {
                list = list.child(view().px(px(10.0)).pt(px(6.0)).child(txt_sb(
                    "工作区直达",
                    T::MICRO,
                    P::ink3(),
                )));
                for ws in ws_matches {
                    let ws_cl = ws.clone();
                    list = list.child(
                        ui_pressable(&format!("cmd-ws-{}", ws.id), move || {
                            state.cmd_palette_open.set(false);
                            state.navigate(OpsRoute::Tenants);
                            open_tenant_drawer(state, ws_cl.clone());
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::accent_soft()))
                        .child(txt_m(ws.name, T::CAPTION, P::ink()))
                        .child(mono(ws.slug, T::MICRO, P::ink3())),
                    );
                }
            }
        }
        if !q.is_empty() && state.has_perm("user_read") {
            let u_matches: Vec<OpsUserItem> = state.users.with(|v| {
                v.iter()
                    .filter(|u| {
                        u.display_name.to_lowercase().contains(&q)
                            || u.email.to_lowercase().contains(&q)
                    })
                    .take(3)
                    .cloned()
                    .collect()
            });
            if !u_matches.is_empty() {
                list = list.child(view().px(px(10.0)).pt(px(6.0)).child(txt_sb(
                    "用户直达",
                    T::MICRO,
                    P::ink3(),
                )));
                for u in u_matches {
                    let u_cl = u.clone();
                    list = list.child(
                        ui_pressable(&format!("cmd-user-{}", u.id), move || {
                            state.cmd_palette_open.set(false);
                            state.navigate(OpsRoute::UsersRecovery);
                            open_user_drawer(state, u_cl.clone());
                        })
                        .w_full()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::accent_soft()))
                        .child(txt_m(u.display_name, T::CAPTION, P::ink()))
                        .child(mono(u.email, T::MICRO, P::ink3())),
                    );
                }
            }
        }
        let acts: [(&str, &str, Option<&str>); 5] = [
            ("refresh", "刷新当前运维视图数据", None),
            ("gc", "立即运行存储孤儿租约 GC", Some("security")),
            ("drain", "切换全站维护排空广播开关", Some("drain")),
            ("mail", "立即探测邮件通道连通性", Some("cfg")),
            ("theme", "切换深色 / 浅色外观", None),
        ];
        let mut act_rows = Vec::new();
        for (aid, lbl, perm) in acts {
            let permitted = match perm {
                Some("drain") => state.has_perm("drain") || state.has_perm("cfg_trust"),
                Some(p) => state.has_perm(p),
                None => true,
            };
            if !permitted
                || (!q.is_empty() && !lbl.to_lowercase().contains(&q) && !aid.contains(&q))
            {
                continue;
            }
            act_rows.push(
                ui_pressable(&format!("ops-cmd-act-{aid}"), move || {
                    state.cmd_palette_open.set(false);
                    match aid {
                        "refresh" => state.refresh_with_feedback(),
                        "gc" => state.queue_storage_gc_confirm(),
                        "drain" => {
                            if state.live_drain_mode.get_untracked() {
                                state.queue_close_maintenance_confirm();
                            } else {
                                state.open_drain_modal();
                            }
                        }
                        "mail" => state.run_mail_probe(),
                        "theme" => state.toggle_theme(),
                        _ => {}
                    }
                })
                .w_full()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(R::SM))
                .bg(P::accent_soft())
                .hover(|s| s.opacity(0.86))
                .child(txt_m(lbl.to_string(), T::CAPTION, P::accent()))
                .child(mono(aid, T::MICRO, P::accent())),
            );
        }
        if !act_rows.is_empty() {
            list = list.child(view().px(px(10.0)).pt(px(6.0)).child(txt_sb(
                "快捷运维命令",
                T::MICRO,
                P::ink3(),
            )));
            for r in act_rows {
                list = list.child(r);
            }
        }
        list
    });

    let scrim = view()
        .test_id("ops-cmd-palette-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| state.cmd_palette_open.set(false));

    let foot = ui_row(8.0)
        .w_full()
        .justify_between()
        .pt(px(8.0))
        .border_t_1()
        .border_color(P::line())
        .child(mono("ESC 关闭 · 点击即执行", T::MICRO, P::ink3()))
        .child(txt("Zero-Content-Peek · 审计留痕", T::MICRO, P::ink3()));

    let card = ui_col(10.0)
        .relative()
        .w(px(560.0))
        .max_w(px(560.0))
        .p(px(16.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .child(inp(
            "ops-cmd-input",
            state.cmd_query,
            "⌘K 搜索运维视图、11 域配置、工作区或快捷命令…",
            false,
        ))
        .child(scroll().max_h(px(380.0)).bounces(false).child(list_v))
        .child(foot);

    view()
        .test_id("ops-cmd-palette-overlay")
        .absolute()
        .inset_0()
        .items_center()
        .justify_start()
        .pt(px(84.0))
        .child(scrim)
        .child(card)
}

pub(crate) fn drawer_primary_cta_variant(state: OpsConsoleState) -> V {
    if state.has_modal_above_drawer() {
        V::Secondary
    } else {
        V::Primary
    }
}

/* ============================================================================
Slide-Over Inspector Drawers (3-Tab Tenant, Safe User, Structured Audit, Revisions)
============================================================================ */
fn render_tenant_drawer(state: OpsConsoleState, ws: OpsWorkspaceItem) -> View {
    view().child(dynamic(move || {
        let tab = state.tenant_drawer_tab.get();
        let (ws_id, ws_name, susp, is_sponsored) = (
            ws.id.clone(),
            ws.name.clone(),
            ws.status == "suspended",
            ws.lifecycle_status == "sponsored",
        );

        let tabs = subtab_bar(vec![
            subtab_btn("dr-ws-tab-overview", "概览与用量", tab == "overview", None, move || {
                state.tenant_drawer_tab.set("overview".into());
            }),
            subtab_btn("dr-ws-tab-quota", "套餐与配额", tab == "quota", None, move || {
                state.tenant_drawer_tab.set("quota".into());
            }),
            subtab_btn("dr-ws-tab-gov", "治理与高危操作", tab == "gov", None, move || {
                state.tenant_drawer_tab.set("gov".into());
            }),
        ]);

        let content = match tab.as_str() {
            "quota" => {
                let cur_plan = state.target_plan_tier.get();
                let plan_picker = ui_col(6.0)
                    .w_full()
                    .child(txt_m("套餐等级", T::CAPTION, P::ink()))
                    .child(seg_control(
                        "drawer-ws-plan",
                        &[("free", "Free"), ("team", "Team"), ("business", "Business"), ("enterprise", "Enterprise")],
                        &cur_plan,
                        move |k| state.target_plan_tier.set(k.to_string()),
                    ));
                let q_ws_id = ws_id.clone();
                let btns = perm_when(state, "ws", move || {
                    let save_id = q_ws_id.clone();
                    let reset_id = q_ws_id.clone();
                    ui_row(8.0)
                        .flex_wrap()
                        .pt(px(6.0))
                        .child(dynamic(move || {
                            let save_id_i = save_id.clone();
                            let busy = state.mutation_busy.get();
                            let save_var = drawer_primary_cta_variant(state);
                            oarchat_action_button(
                                "drawerBtnSaveQuota",
                                None,
                                if busy {
                                    "保存中…"
                                } else {
                                    "保存套餐与配额 (PUT)"
                                },
                                save_var,
                                ViewportProfile::default(),
                                !busy,
                                false,
                                false,
                                move || {
                                    let id_chk = save_id_i.clone();
                                    submit_workspace_quota_update(
                                        state,
                                        &save_id_i,
                                        false,
                                        Some(Box::new(move || {
                                            if matches!(
                                                state.active_drawer.get_untracked(),
                                                Some(OpsDrawer::Tenant(ref cur)) if cur.id == id_chk
                                            ) {
                                                state.active_drawer.set(None);
                                            }
                                        })),
                                    );
                                },
                            )
                        }))
                        .child(busy_btn(
                            "drawerBtnResetQuota",
                            "恢复套餐默认",
                            "恢复中…",
                            V::Secondary,
                            state.mutation_busy,
                            move || {
                                let Some(valid_id) = require_ws_uuid(state, &reset_id) else {
                                    return;
                                };
                                state.pending_confirm.set(Some(PendingConfirm::custom(
                                    "确认恢复套餐默认配额？",
                                    format!(
                                        "将清空工作区 {valid_id} 的全部自定义席位、存储与单文件覆盖值并立即恢复为当前套餐默认配额，可能立即触发超额只读或席位限制。"
                                    ),
                                    "确认恢复默认",
                                    true,
                                    crate::PendingConfirmAction::ResetWorkspaceQuota {
                                        ws_id: valid_id,
                                    },
                                )));
                            },
                        ))
                });
                ui_col(12.0)
                    .child(plan_picker)
                    .child(labeled_field("席位上限覆盖（留空保持原覆盖）", "seat_limit", "drawer-ws-seats", state.target_seat_limit, "留空不修改", true, false, true))
                    .child(labeled_field("基础存储覆盖 GB（不含扩容包）", "storage_quota_gb", "drawer-ws-quota-gb", state.target_quota_gb, "留空不修改", true, false, true))
                    .child(labeled_field("单文件大小上限覆盖 MB", "max_upload_mb", "drawer-ws-max-upload-mb", state.target_max_upload_mb, "留空不修改", true, false, true))
                    .child(labeled_field("关联工单号", "ticket_id", "drawer-ws-ticket", state.action_ticket_id, "OPS-TICKET", true, false, true))
                    .child(labeled_field("操作原因", "reason", "drawer-ws-reason", state.action_reason, "原因说明", false, false, true))
                    .child(btns)
            }
            "gov" => {
                if !state.has_perm("ws") {
                    ops_empty_state(TideIcon::Lock, "只读权限", "当前角色缺少 ws 写权限，无法执行治理操作。")
                } else {
                    let (rid, sid, sname, susp_id) =
                        (ws_id.clone(), ws_id.clone(), ws_name.clone(), ws_id.clone());
                    let sponsor_card = surface_card().p(px(14.0)).child(
                        ui_row(12.0)
                            .w_full()
                            .justify_between()
                            .child(
                                ui_col(2.0)
                                    .flex_1()
                                    .child(txt_sb("公益赞助云资格 (Sponsored Cloud)", T::CAPTION, P::ink()))
                                    .child(txt("为开源、教育或公益组织永久授予 Cloud Team 级配额与官方推送。", T::MICRO, P::ink3())),
                            )
                            .child(sec_btn(
                                "drawerBtnToggleSponsor",
                                if is_sponsored { "取消公益赞助云" } else { "设为公益赞助云" },
                                move || {
                                    state.active_drawer.set(None);
                                    state.sponsor_reason_input.set(String::new());
                                    state.sponsor_ticket_id.set(String::new());
                                    state.pending_sponsor.set(Some(PendingSponsor {
                                        ws_id: sid.clone(),
                                        ws_name: sname.clone(),
                                        target_sponsored: !is_sponsored,
                                    }));
                                },
                            )),
                    );
                    let gov_audit = surface_card()
                        .p(px(14.0))
                        .gap(px(10.0))
                        .child(txt_sb("治理操作工单与原因（写入审计日志）", T::CAPTION, P::ink()))
                        .child(labeled_field(
                            "关联工单号",
                            "ticket_id",
                            "drawer-ws-gov-ticket",
                            state.action_ticket_id,
                            "OPS-WS-GOV",
                            true,
                            false,
                            true,
                        ))
                        .child(labeled_field(
                            "操作原因",
                            "reason",
                            "drawer-ws-gov-reason",
                            state.action_reason,
                            "说明吊销 Webhook 或冻结工作区原因",
                            false,
                            false,
                            true,
                        ));
                    let dz = danger_zone(
                        "高危治理操作 (Danger Zone)",
                        vec![
                            danger_zone_row(
                                "吊销工作区全部 Webhooks",
                                &format!("立即使该工作区下全部 {} 个 Incoming Webhooks 失效。", ws.active_webhooks),
                                danger_soft_btn("drawerBtnRevokeWsHooks", "全部吊销", move || {
                                    state.active_drawer.set(None);
                                    let pl = json!({ "ticket_id": state.action_ticket_id.get_untracked(), "reason": state.action_reason.get_untracked() });
                                    confirm!(state, true, "POST", format!("/ops/v1/workspaces/{rid}/revoke-webhooks"), pl;
                                        "确认吊销工作区全部 Webhooks", format!("将立即吊销工作区 {rid} 下所有 Webhook。"), "确认吊销", "已吊销工作区全部 Webhooks");
                                }),
                            ),
                            danger_zone_row(
                                if susp { "解冻恢复工作区" } else { "冻结工作区" },
                                if susp {
                                    "恢复成员访问权限与实时连接。"
                                } else {
                                    "断开全部活跃连接与邀请链接（若开启四眼审批将先进入审批队列）。"
                                },
                                btn(
                                    "drawerBtnToggleSuspend",
                                    if susp { "解冻工作区" } else { "冻结工作区" },
                                    if susp { V::Secondary } else { V::Danger },
                                    move || {
                                        state.active_drawer.set(None);
                                        queue_workspace_suspend(state, &susp_id, !susp);
                                    },
                                ),
                            ),
                        ],
                    );
                    ui_col(14.0).child(sponsor_card).child(gov_audit).child(dz)
                }
            }
            _ => {
                let frac = if ws.storage_quota_bytes > 0 {
                    (ws.storage_bytes as f32 / ws.storage_quota_bytes as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let quick_sponsor = perm_when(state, "ws", {
                    let sid = ws_id.clone();
                    let sname = ws_name.clone();
                    move || {
                        let (sid_i, sname_i) = (sid.clone(), sname.clone());
                        sec_btn(
                            "drawerBtnToggleSponsor",
                            if is_sponsored { "取消公益赞助云" } else { "设为公益赞助云" },
                            move || {
                                state.active_drawer.set(None);
                                state.sponsor_reason_input.set(String::new());
                                state.sponsor_ticket_id.set(String::new());
                                state.pending_sponsor.set(Some(PendingSponsor {
                                    ws_id: sid_i.clone(),
                                    ws_name: sname_i.clone(),
                                    target_sponsored: !is_sponsored,
                                }));
                            },
                        )
                    }
                });
                let mut col = ui_col(12.0)
                    .child(
                        ui_row(8.0)
                            .flex_wrap()
                            .justify_between()
                            .child(
                                ui_row(6.0)
                                    .child(ws_status_badge(&ws.status))
                                    .child(lifecycle_badge(&ws.lifecycle_status))
                                    .child(status_pill(ws.plan_tier.to_ascii_uppercase(), PillTone::Neutral, false)),
                            )
                            .child(quick_sponsor),
                    )
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .flex_wrap()
                            .child(kv_tile("所有者邮箱", ws.owner_email.clone(), false))
                            .child(kv_tile(
                                "成员 / 席位上限",
                                ws.seat_limit.map_or_else(|| ws.active_members.to_string(), |l| format!("{} / {l}", ws.active_members)),
                                true,
                            ))
                            .child(kv_tile("30 日消息吞吐", ws.msg_30d.to_string(), true))
                            .child(kv_tile("活跃 Webhooks", format!("{} 个", ws.active_webhooks), true))
                            .child(kv_tile("单文件上限", fmt_bytes(ws.max_upload_bytes), true))
                            .child(kv_tile("创建时间", short_ts(&ws.created_at), true)),
                    )
                    .child(subtle_card(12.0, 6.0).child(progress_meter(
                        format!("存储占用：{} (扩容包 +{})", fmt_bytes(ws.storage_bytes), ws.extra_storage_packs),
                        format!("配额 {}", fmt_bytes(ws.storage_quota_bytes)),
                        frac,
                    )))
                    .child(kv_tile("工作区 UUID", ws.id.clone(), true));
                if let Some(ref rsn) = ws.sponsored_reason {
                    col = col.child(subtle_card(12.0, 2.0).child(txt_sb("公益赞助审核备注", T::MICRO, P::green())).child(txt(rsn.clone(), T::CAPTION, P::ink())));
                }
                col
            }
        };

        ui_col(14.0).child(tabs).child(content)
    }))
}

fn render_user_drawer(state: OpsConsoleState, u: OpsUserItem) -> View {
    let (uid, deact) = (u.id.clone(), u.deactivated_at.is_some());
    let summary = ui_row(10.0)
        .w_full()
        .flex_wrap()
        .child(kv_tile("认证方式", u.auth_kind.clone(), true))
        .child(kv_tile(
            "所属工作区",
            format!("{} 个", u.workspace_count),
            true,
        ))
        .child(kv_tile(
            "邮箱验证状态",
            if u.email_verified {
                "已验证"
            } else {
                "未验证"
            }
            .into(),
            false,
        ))
        .child(kv_tile(
            "重置锁定状态",
            if u.email_reset_blocked {
                "已锁定"
            } else {
                "正常"
            }
            .into(),
            false,
        ));

    let recovery_card = perm_when(state, "user", {
        let u1 = uid.clone();
        move || {
            let u1_i = u1.clone();
            surface_card()
                .p(px(14.0))
                .gap(px(10.0))
                .child(txt_sb("发起账户救援（一次性邮件直投）", T::SUBHEAD, P::ink()))
                .child(txt(
                    "救援令牌直接进入邮件队列投递给用户，后台绝不展示明文链接。若填写新邮箱将自动进入四眼复核审批队列。",
                    T::MICRO,
                    P::ink3(),
                ))
                .child(labeled_field("客服核验工单号（必填）", "ticket_id", "drawer-user-ticket", state.action_ticket_id, "SUPPORT-2026-001", true, false, true))
                .child(labeled_field("核验说明（必填）", "reason", "drawer-user-reason", state.action_reason, "已核验身份并批准账户救援", false, false, true))
                .child(labeled_field("可选：换绑新邮箱（填写后触发四眼审批）", "new_email", "drawer-user-new-email", state.recovery_new_email, "留空则向原邮箱发信", true, false, true))
                .child(ui_row(8.0).child(dynamic(move || {
                    let u1_c = u1_i.clone();
                    let busy = state.mutation_busy.get();
                    let rec_var = drawer_primary_cta_variant(state);
                    oarchat_action_button(
                        "drawerBtnIssueRecovery",
                        None,
                        if busy { "发送中…" } else { "发送账户救援邮件" },
                        rec_var,
                        ViewportProfile::default(),
                        !busy,
                        false,
                        false,
                        move || {
                            issue_recovery_for_user(state, u1_c.clone());
                        },
                    )
                })))
        }
    });

    let danger_card = perm_when(state, "user", {
        let (u2, u3) = (uid.clone(), uid.clone());
        move || {
            let (u2_i, u3_i) = (u2.clone(), u3.clone());
            danger_zone(
                "账号安全干预 (Danger Zone)",
                vec![
                    danger_zone_row(
                        "吊销全部设备登录会话",
                        "立即撤销该用户在桌面、移动与 Web 端的所有登录态。",
                        danger_soft_btn("drawerBtnRevokeSessions", "吊销会话", move || {
                            state.active_drawer.set(None);
                            confirm!(state, true, "POST", format!("/ops/v1/users/{u2_i}/revoke-sessions"), json!({});
                                "确认强制吊销全部设备会话", "该用户的所有桌面、移动与 Web 登录态将被立即撤销并强制重新认证。", "确认吊销", "已强制吊销该用户全部设备会话");
                        }),
                    ),
                    danger_zone_row(
                        if deact {
                            "重新启用用户账号"
                        } else {
                            "停用用户账号"
                        },
                        if deact {
                            "恢复账号正常登录权限。"
                        } else {
                            "强制下线并阻止登录任何工作区，直到重新启用。"
                        },
                        btn(
                            "drawerBtnToggleDeact",
                            if deact {
                                "重新启用账号"
                            } else {
                                "停用账号"
                            },
                            if deact { V::Secondary } else { V::Danger },
                            move || {
                                let bv = to_val(OpsUserDeactivationRequest {
                                    deactivated: !deact,
                                    ticket_id: state.action_ticket_id.get(),
                                    reason: state.action_reason.get(),
                                });
                                let ep = format!("/ops/v1/users/{u3_i}/deactivation");
                                state.active_drawer.set(None);
                                if deact {
                                    mut_info(state, "POST", &ep, bv, "用户账号已重新启用");
                                } else {
                                    confirm!(state, true, "POST", ep, bv;
                                        "确认停用用户账号", "停用后该用户将被强制下线且无法登录任何工作区，直到管理员重新启用。", "确认停用", "用户账号已停用");
                                }
                            },
                        ),
                    ),
                ],
            )
        }
    });

    ui_col(14.0)
        .child(summary)
        .child(kv_tile("用户 UUID", u.id, true))
        .child(recovery_card)
        .child(danger_card)
}

fn fmt_diff_val(v: &Value) -> String {
    match v {
        Value::Null => "(空)".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            if s.is_empty() {
                "(空)".into()
            } else {
                s.clone()
            }
        }
        other => other.to_string(),
    }
}

fn extract_audit_diffs(diff: &Value) -> Vec<(String, Option<String>, String)> {
    let mut rows = Vec::new();
    let Some(obj) = diff.as_object() else {
        return rows;
    };
    if let (Some(before), Some(after)) = (
        obj.get("before").and_then(Value::as_object),
        obj.get("after").and_then(Value::as_object),
    ) {
        let mut keys: Vec<&String> = before.keys().chain(after.keys()).collect();
        keys.sort();
        keys.dedup();
        for k in keys {
            let bv = before.get(k);
            let av = after.get(k);
            if bv != av {
                rows.push((
                    k.clone(),
                    bv.map(fmt_diff_val),
                    av.map_or_else(|| "(已移除)".into(), fmt_diff_val),
                ));
            }
        }
        if let Some(secs) = obj.get("rotated_secrets").and_then(Value::as_array) {
            for s in secs {
                if let Some(sk) = s.as_str() {
                    rows.push((
                        format!("secret.{sk}"),
                        Some("••••••••".into()),
                        "已轮换 (新密文)".into(),
                    ));
                }
            }
        }
        return rows;
    }
    for (k, v) in obj {
        if let Some(arr) = v.as_array()
            && arr.len() == 2
        {
            rows.push((
                k.clone(),
                Some(fmt_diff_val(&arr[0])),
                fmt_diff_val(&arr[1]),
            ));
        } else if let Some(m) = v.as_object()
            && (m.contains_key("before") || m.contains_key("after"))
        {
            rows.push((
                k.clone(),
                m.get("before").map(fmt_diff_val),
                m.get("after").map_or_else(|| "(空)".into(), fmt_diff_val),
            ));
        } else {
            rows.push((k.clone(), None, fmt_diff_val(v)));
        }
    }
    rows
}

fn render_audit_drawer(state: OpsConsoleState, e: OpsAuditLogItem) -> View {
    let raw = serde_json::to_string_pretty(&e).unwrap_or_default();
    let raw_copy = raw.clone();
    let ip_ts_tile = ui_col(3.0)
        .flex_1()
        .min_w(px(195.0))
        .p(px(10.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(txt("来源 IP / 时间", T::MICRO, P::ink3()))
        .child(
            mono(
                e.peer_ip.as_deref().unwrap_or("-").to_string(),
                T::CAPTION,
                P::ink(),
            )
            .font_weight(FontWeight::SEMIBOLD),
        )
        .child(mono(short_ts(&e.created_at), T::MICRO, P::ink3()));

    let meta = ui_row(10.0)
        .w_full()
        .flex_wrap()
        .child(kv_tile("操作员", e.operator_email.clone(), true))
        .child(kv_tile("关联工单", e.ticket_id.clone(), true))
        .child(kv_tile("目标对象", e.target_id.clone(), true))
        .child(ip_ts_tile);

    let diff_rows = extract_audit_diffs(&e.diff);
    let diff_section = if diff_rows.is_empty() {
        view()
    } else {
        let mut box_v = ui_col(6.0).w_full();
        for (k, old_opt, new_val) in diff_rows {
            let mut vals = ui_row(6.0).min_w(px(0.0)).flex_shrink(1.0).flex_wrap();
            if let Some(ov) = old_opt {
                vals = vals
                    .child(
                        view()
                            .min_w(px(0.0))
                            .max_w(px(210.0))
                            .overflow_hidden()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(P::diff_del_bg())
                            .child(mono(ov, 11.0, P::diff_del_text()).truncate()),
                    )
                    .child(txt("→", T::MICRO, P::ink3()));
            }
            vals = vals.child(
                view()
                    .min_w(px(0.0))
                    .max_w(px(210.0))
                    .overflow_hidden()
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(5.0))
                    .bg(P::diff_add_bg())
                    .child(mono(new_val, 11.0, P::diff_add_text()).truncate()),
            );
            box_v = box_v.child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        mono(k, T::MICRO, P::ink())
                            .font_weight(FontWeight::MEDIUM)
                            .min_w(px(0.0))
                            .max_w(px(200.0))
                            .truncate(),
                    )
                    .child(vals),
            );
        }
        ui_col(8.0)
            .test_id("ops-audit-structured-diff")
            .w_full()
            .child(txt_sb("结构化变更对比 (Diff)", T::CAPTION, P::ink2()))
            .child(box_v)
    };

    let code_box = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(R::SM))
        .bg(P::code_surface())
        .border_1()
        .border_color(P::line())
        .child(mono(raw, T::CAPTION, P::ink()));

    ui_col(12.0)
        .child(meta)
        .child(kv_tile("操作原因说明", e.reason, false))
        .child(diff_section)
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(txt_sb("原始不可变审计 JSON", T::CAPTION, P::ink2()))
                .child(sec_btn("btnCopyDrawerJson", "复制 JSON", move || {
                    copy_with_toast(
                        state,
                        raw_copy.clone(),
                        "审计 JSON 已复制到剪贴板",
                        "剪贴板写入被拒绝，请手动复制",
                    );
                })),
        )
        .child(code_box)
}

pub fn render_ops_drawer(state: OpsConsoleState) -> View {
    view()
        .test_id("ops-drawer-overlay")
        .absolute()
        .inset_0()
        .child(dynamic(move || {
            let Some(drawer) = state.active_drawer.get() else {
                return view();
            };
            let (title, sub, body): (String, String, View) = match drawer {
                OpsDrawer::Tenant(ws) => (
                    ws.name.clone(),
                    format!("{} · {}", ws.slug, ws.owner_email),
                    render_tenant_drawer(state, *ws),
                ),
                OpsDrawer::User(u) => (
                    u.display_name.clone(),
                    u.email.clone(),
                    render_user_drawer(state, u),
                ),
                OpsDrawer::AuditItem(e) => (
                    "不可变审计日志详情".into(),
                    format!("{} · #{}", e.action, e.id),
                    render_audit_drawer(state, *e),
                ),
                OpsDrawer::ConfigRevisions(dom) => {
                    let m = config_domain_meta(&dom);
                    (
                        format!("版本历史与回滚 · {}", m.title),
                        format!("domain: {dom}"),
                        config_view::render_revisions_drawer(state, dom),
                    )
                }
            };

            let scrim = view()
                .test_id("ops-drawer-scrim")
                .absolute()
                .inset_0()
                .bg(P::backdrop())
                .on_press(move |_: &()| {
                    if !state.mutation_busy.get_untracked() {
                        state.active_drawer.set(None);
                    }
                });

            let hdr = ui_row(10.0)
                .w_full()
                .px(px(18.0))
                .py(px(14.0))
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    ui_col(1.0)
                        .flex_1()
                        .min_w(px(180.0))
                        .child(txt_sb(title, T::TITLE, P::ink()))
                        .child(mono(sub, T::MICRO, P::ink3())),
                )
                .child(busy_btn(
                    "btnCloseDrawer",
                    "关闭",
                    "关闭",
                    V::Ghost,
                    state.mutation_busy,
                    move || {
                        if !state.mutation_busy.get_untracked() {
                            state.active_drawer.set(None);
                        }
                    },
                ));

            let panel = view()
                .relative()
                .w(px(540.0))
                .max_w(px(540.0))
                .h_full()
                .bg(P::surface())
                .border_l_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .flex_col()
                .child(hdr)
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .bounces(false)
                        .smooth_wheel(true)
                        .wheel_line_height(px(28.0))
                        .p(px(18.0))
                        .child(body),
                );

            view()
                .size_full()
                .flex_row()
                .justify_end()
                .child(scrim)
                .child(panel)
        }))
}

/* ============================================================================
Centered Modals: Create Operator & Issue License
============================================================================ */
pub fn render_create_operator_modal(state: OpsConsoleState) -> View {
    let form_err: Signal<Option<String>> = signal(None);
    effect(move || {
        let _ = state.new_operator_email.get();
        let _ = state.new_operator_name.get();
        let _ = state.new_operator_password.get();
        if form_err.with_untracked(Option::is_some) {
            form_err.set(None);
        }
    });
    let on_close = move || {
        if !state.mutation_busy.get_untracked() {
            form_err.set(None);
            state.create_operator_modal_open.set(false);
        }
    };
    let on_create = move || {
        if state.mutation_busy.get_untracked() {
            return;
        }
        let req = OpsCreateOperatorRequest {
            email: state.new_operator_email.get_untracked().trim().to_string(),
            display_name: state.new_operator_name.get_untracked().trim().to_string(),
            password: state.new_operator_password.get_untracked(),
            role: state.new_operator_role.get_untracked().trim().to_string(),
        };
        if req.email.is_empty() || req.display_name.is_empty() || req.password.len() < 8 {
            form_err.set(Some("请填写邮箱、姓名和至少 8 位初始密码".into()));
            return;
        }
        form_err.set(None);
        state.mutate_on_ok(
            "POST",
            "/ops/v1/operators",
            to_val(&req),
            "已创建新运维员账号",
            OpsToastTone::Success,
            vec![
                state.new_operator_email,
                state.new_operator_name,
                state.new_operator_password,
            ],
            Some(Box::new(move || {
                state.create_operator_modal_open.set(false);
            })),
        );
    };
    let err_slot = dynamic(move || {
        form_err.get().map_or_else(view, |msg| {
            view().w_full().pb(px(6.0)).child(oarchat_dialog_banner(
                "ops-create-operator-error-banner",
                msg,
                OarChatDialogBannerTone::Error,
            ))
        })
    });
    let role_picker = dynamic(move || {
        let cur = state.new_operator_role.get();
        ui_col(5.0)
            .w_full()
            .child(txt_m("RBAC 角色", T::CAPTION, P::ink()))
            .child(seg_control(
                "new-op-role",
                &[
                    ("sre", "SRE"),
                    ("support", "Support"),
                    ("auditor", "Auditor"),
                    ("owner", "Owner"),
                ],
                &cur,
                move |k| state.new_operator_role.set(k.to_string()),
            ))
    });
    let card = ui_col(12.0)
        .test_id("ops-create-operator-dialog")
        .relative()
        .w(px(460.0))
        .max_w(px(460.0))
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(txt_sb("新增官方运维员", T::TITLE, P::ink()))
        .child(txt(
            "新运维员首次在生产环境登录时，将被强制引导完成 TOTP 双因素认证绑定。",
            T::CAPTION,
            P::ink2(),
        ))
        .child(labeled_field(
            "管理员邮箱",
            "email",
            "ops-new-op-email",
            state.new_operator_email,
            "sre@oarchat.com",
            true,
            false,
            true,
        ))
        .child(labeled_field(
            "显示名称",
            "display_name",
            "ops-new-op-name",
            state.new_operator_name,
            "SRE Engineer",
            false,
            false,
            true,
        ))
        .child(
            ui_col(5.0)
                .w_full()
                .child(txt_m("初始密码（至少 8 位）", T::CAPTION, P::ink()))
                .child(
                    inp(
                        "ops-new-op-password",
                        state.new_operator_password,
                        "输入至少 8 位初始密码…",
                        true,
                    )
                    .on_change(move |v: &str| {
                        state.new_operator_password.set(v.to_string());
                        if form_err.with_untracked(Option::is_some) {
                            form_err.set(None);
                        }
                    }),
                ),
        )
        .child(role_picker)
        .child(
            ui_col(0.0).w_full().child(err_slot).child(
                ui_row(8.0)
                    .w_full()
                    .justify_end()
                    .pt(px(6.0))
                    .child(busy_btn(
                        "btnCancelCreateOperator",
                        "取消",
                        "取消",
                        V::Secondary,
                        state.mutation_busy,
                        on_close,
                    ))
                    .child(busy_btn(
                        "btnCreateOperator",
                        "创建运维员账号",
                        "创建中…",
                        V::Primary,
                        state.mutation_busy,
                        on_create,
                    )),
            ),
        );
    let scrim = view()
        .test_id("ops-create-operator-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| on_close());
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
}

pub fn render_issue_license_modal(state: OpsConsoleState) -> View {
    let form_err: Signal<Option<String>> = signal(None);
    effect(move || {
        let _ = state.license_issue_customer_name.get();
        let _ = state.license_issue_customer_email.get();
        let _ = state.license_issue_days.get();
        if form_err.with_untracked(Option::is_some) {
            form_err.set(None);
        }
    });
    let on_close = move || {
        if !state.mutation_busy.get_untracked() {
            form_err.set(None);
            state.issue_license_modal_open.set(false);
        }
    };
    let on_issue = move || {
        if state.mutation_busy.get_untracked() {
            return;
        }
        if !state.has_perm("cfg_trust") {
            form_err.set(Some("当前角色缺少 cfg_trust 权限".into()));
            return;
        }
        let name = state
            .license_issue_customer_name
            .get_untracked()
            .trim()
            .to_string();
        let email = state
            .license_issue_customer_email
            .get_untracked()
            .trim()
            .to_string();
        if name.is_empty() || email.is_empty() {
            form_err.set(Some("请填写客户名称与客户邮箱".into()));
            return;
        }
        let days = match parse_license_duration_days(&state.license_issue_days.get_untracked()) {
            Ok(d) => d,
            Err(msg) => {
                form_err.set(Some(msg.into()));
                return;
            }
        };
        form_err.set(None);
        let req = OpsIssueLicenseRequest {
            tier: state.license_issue_tier.get_untracked().trim().to_string(),
            instance_id: state
                .license_issue_instance_id
                .get_untracked()
                .trim()
                .to_string(),
            customer_name: name,
            customer_email: email,
            duration_days: Some(days),
            grace_days: Some(14),
            air_gapped: state.license_issue_air_gapped.get_untracked(),
            order_id: None,
            ticket_id: "OPS-LICENSE".into(),
            reason: "官方管理员签发 .oar-license".into(),
        };
        state.mutate_on_ok(
            "POST",
            "/ops/v1/license/issue",
            to_val(&req),
            "已签发新的 Ed25519 .oar-license 商业授权",
            OpsToastTone::Success,
            vec![
                state.license_issue_customer_name,
                state.license_issue_customer_email,
                state.license_issue_instance_id,
            ],
            Some(Box::new(move || {
                state.issue_license_modal_open.set(false);
            })),
        );
    };
    let tier_picker = dynamic(move || {
        let cur = state.license_issue_tier.get();
        ui_col(5.0)
            .w_full()
            .child(txt_m("授权等级", T::CAPTION, P::ink()))
            .child(seg_control(
                "ops-lic-tier",
                &[
                    ("push_relay_addon", "推送中继包"),
                    ("self_hosted_pro", "Pro"),
                    ("self_hosted_business", "Business"),
                ],
                &cur,
                move |k| state.license_issue_tier.set(k.to_string()),
            ))
    });
    let card = ui_col(12.0)
        .test_id("ops-issue-license-dialog")
        .relative()
        .w(px(480.0))
        .max_w(px(480.0))
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(txt_sb(
            "官方侧：签发新的 .oar-license (Ed25519)",
            T::TITLE,
            P::ink(),
        ))
        .child(tier_picker)
        .child(labeled_field(
            "客户 / 团队名称",
            "customer_name",
            "ops-lic-cname",
            state.license_issue_customer_name,
            "Acme Corp",
            false,
            false,
            true,
        ))
        .child(labeled_field(
            "客户邮箱",
            "customer_email",
            "ops-lic-cemail",
            state.license_issue_customer_email,
            "ops@acme.dev",
            true,
            false,
            true,
        ))
        .child(labeled_field(
            "绑定实例 ID（* 表示不限）",
            "instance_id",
            "ops-lic-inst",
            state.license_issue_instance_id,
            "*",
            true,
            false,
            true,
        ))
        .child(labeled_field(
            "有效天数（默认 365）",
            "duration_days",
            "ops-lic-days",
            state.license_issue_days,
            "365",
            true,
            false,
            true,
        ))
        .child(switch_row(
            "ops-lic-airgapped",
            "允许纯内网气隙离线模式",
            "air_gapped",
            "允许无外网环境纯离线运行",
            state.license_issue_air_gapped,
        ))
        .child(
            ui_col(0.0)
                .w_full()
                .child(dynamic(move || {
                    form_err.get().map_or_else(view, |msg| {
                        view().w_full().pb(px(6.0)).child(oarchat_dialog_banner(
                            "ops-issue-license-error-banner",
                            msg,
                            OarChatDialogBannerTone::Error,
                        ))
                    })
                }))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_end()
                        .pt(px(6.0))
                        .child(busy_btn(
                            "btnCancelIssueLicense",
                            "取消",
                            "取消",
                            V::Secondary,
                            state.mutation_busy,
                            on_close,
                        ))
                        .child(busy_btn(
                            "btnIssueLicense",
                            "签发 .oar-license",
                            "签发中…",
                            V::Primary,
                            state.mutation_busy,
                            on_issue,
                        )),
                ),
        );
    let scrim = view()
        .test_id("ops-issue-license-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| on_close());
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
}

pub fn render_drain_modal(state: OpsConsoleState) -> View {
    if !state.drain_modal_open.get() {
        return view();
    }
    let on_close = move || {
        if !state.mutation_busy.get_untracked() {
            state.drain_modal_open.set(false);
        }
    };
    let on_confirm = move || {
        if !state.mutation_busy.get_untracked() {
            state.set_maintenance_drain_mode(true);
        }
    };
    let card = ui_col(12.0)
        .test_id("ops-drain-modal")
        .relative()
        .w(px(480.0))
        .max_w(px(480.0))
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(
            ui_row(8.0)
                .child(tide_icon(TideIcon::AlertTriangle, 18.0, P::amber_text()))
                .child(txt_sb("开启全站维护排空广播", T::TITLE, P::ink())),
        )
        .child(txt(
            "开启后将向全部在线客户端推送顶部维护横幅通知，并逐步排空非核心后台任务。此变更将写入不可变审计日志并立即生效。",
            T::CAPTION,
            P::ink2(),
        ))
        .child(labeled_field(
            "维护广播文案",
            "maintenance_banner",
            "ops-drain-modal-banner",
            state.drain_modal_banner_input,
            "系统即将进行例行维护升级，请提前保存工作。",
            false,
            false,
            true,
        ))
        .child(
            ui_row(8.0)
                .w_full()
                .justify_end()
                .pt(px(6.0))
                .child(danger_cancel_btn_busy(
                    "btnCancelDrainModal",
                    "取消",
                    state.mutation_busy,
                    on_close,
                ))
                .child(busy_btn(
                    "btnConfirmDrainModal",
                    "确认开启维护排空",
                    "提交中…",
                    V::Danger,
                    state.mutation_busy,
                    on_confirm,
                )),
        );
    let scrim = view()
        .test_id("ops-drain-modal-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .on_press(move |_: &()| on_close());
    view()
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(16.0))
        .child(scrim)
        .child(card)
}

pub fn hydrate_domains(s: OpsConsoleState, cfg: &OpsAllConfigsResponse) {
    config_view::hydrate_domains(s, cfg);
}
