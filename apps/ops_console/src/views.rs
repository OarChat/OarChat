//! Concrete NSH views for all 7 Official Web Admin Console routes + overlays.

use crate::api::*;
use crate::{
    OpsConsoleState, OpsDrawer, OpsRoute, PendingConfirm, PendingSponsor,
    format_soft_deleted_purge_days, parse_soft_deleted_purge_days, toast_for_storage_gc,
};
use nsh_core::prelude::*;
use oarchat_protocol::ops::OpsAbuseHitItem;
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, ViewportProfile, oarchat_badge,
    oarchat_button, oarchat_input, ui_col, ui_pressable, ui_row, ui_txt,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}
macro_rules! col { ($g:expr; $($c:expr),+ $(,)?) => {{ let v = ui_col($g); $(let v = v.child($c);)+ v }}; }
macro_rules! row { ($g:expr; $($c:expr),+ $(,)?) => {{ let v = ui_row($g); $(let v = v.child($c);)+ v }}; }
macro_rules! wrap { ($g:expr; $($c:expr),+ $(,)?) => {{ let v = ui_row($g).flex_wrap(); $(let v = v.child($c);)+ v }}; }
macro_rules! flds { ($g:expr; $(($l:expr, $id:expr, $s:expr, $ph:expr)),+ $(,)?) => { wrap!($g; $(fld($l, $id, $s, $ph)),+) }; }
macro_rules! confirm {
    ($s:expr, $dest:expr, $m:expr, $ep:expr, $pl:expr; $t:expr, $b:expr, $lbl:expr, $ok:expr) => {
        $s.pending_confirm.set(Some(PendingConfirm(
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
}

fn to_val(v: impl serde::Serialize) -> Value {
    serde_json::to_value(v).unwrap_or_else(|_| json!({}))
}
fn txt(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::NORMAL, col)
}
fn txt_m(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::MEDIUM, col)
}
fn txt_sb(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    ui_txt(c, sz, FontWeight::SEMIBOLD, col)
}
fn mono(c: impl IntoReactive<SharedString>, sz: f32, col: AdaptiveColor) -> Text {
    st!(text(c); font_family(F::MONO), text_size(px(sz)), text_color(col))
}
fn btn(id: &str, lbl: impl IntoReactive<SharedString>, var: V, cb: impl Fn() + 'static) -> View {
    oarchat_button(id, lbl, var, ViewportProfile::default(), cb)
}
fn sec_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Secondary, cb)
}
fn danger_btn(id: &str, lbl: impl IntoReactive<SharedString>, cb: impl Fn() + 'static) -> View {
    btn(id, lbl, V::Danger, cb)
}
fn pri_btn(s: OpsConsoleState, id: &str, lbl: &'static str, cb: impl Fn() + 'static) -> View {
    let busy = s.active_drawer.get().is_some()
        || s.pending_confirm.get().is_some_and(|c| !c.1)
        || s.pending_sponsor.get().is_some()
        || s.pending_revoke_jti.get().is_some();
    btn(id, lbl, if busy { V::Secondary } else { V::Primary }, cb)
}
fn inp(id: &str, sig: Signal<String>, ph: &str, masked: bool) -> Input {
    oarchat_input(id, sig, ph, ViewportProfile::default(), masked)
}
fn perm_when(
    s: OpsConsoleState,
    p: &'static str,
    f: impl Fn() -> View + 'static,
) -> impl IntoElement {
    when(move || s.has_perm(p), f)
}
fn section_header(title: &str, sub: &str) -> View {
    st!(col!(4.0; txt_sb(title.to_string(), T::TITLE_LG, P::ink()), txt(sub.to_string(), T::CAPTION, P::ink2()));
        pb(px(12.0)), border_b_1, border_color(P::line()))
}
fn ops_page(title: &str, sub: &str, gap: f32) -> View {
    st!(ui_col(gap); p(px(20.0)), child(section_header(title, sub)))
}
fn subtle_box(pad: f32, gap: f32) -> View {
    st!(ui_col(gap); p(px(pad)), rounded(px(R::MD)), bg(P::subtle()), border_1, border_color(P::line()))
}
fn kpi_card(lbl: &str, val: String, hint: &str) -> View {
    st!(subtle_box(14.0, 4.0); flex_1, min_w(px(170.0)), child(txt(lbl.to_string(), T::CAPTION, P::ink2())),
        child(mono(val, 22.0, P::ink()).font_weight(FontWeight::BOLD)), child(txt(hint.to_string(), T::MICRO, P::ink3())))
}
fn fmt_bytes(bytes: i64) -> String {
    let b = bytes.max(0) as f64;
    if b >= 1073741824.0 {
        format!("{:.2} GB", b / 1073741824.0)
    } else if b >= 1048576.0 {
        format!("{:.1} MB", b / 1048576.0)
    } else if b >= 1024.0 {
        format!("{:.0} KB", b / 1024.0)
    } else {
        format!("{bytes} B")
    }
}
fn fld(lbl: &str, id: &str, sig: Signal<String>, ph: &str) -> View {
    st!(col!(4.0; txt_m(lbl.to_string(), T::CAPTION, P::ink2()), inp(id, sig, ph, false)); flex_1, min_w(px(220.0)))
}
fn sec_fld(lbl: &str, id: &str, sig: Signal<String>, ph: &str) -> View {
    st!(col!(4.0; txt_m(lbl.to_string(), T::CAPTION, P::ink2()), inp(id, sig, ph, true)); flex_1, min_w(px(220.0)))
}
fn toggle_row(lbl: &str, id: &str, sig: Signal<bool>) -> View {
    let b = sec_btn(
        id,
        move || SharedString::from(if sig.get() { "已启用" } else { "已关闭" }),
        move || sig.set(!sig.get()),
    );
    st!(row!(8.0; txt(lbl.to_string(), T::CAPTION, P::ink()), b);
        justify_between, p(px(10.0)), rounded(px(R::SM)), bg(P::subtle()), border_1, border_color(P::line()))
}
fn ops_table(cols: &[(&str, f32)]) -> View {
    let base = st!(ui_row(10.0); px(px(12.0)), py(px(8.0)), bg(P::subtle()), border_b_1, border_color(P::line()));
    let hdr = cols.iter().fold(base, |r, &(l, w)| {
        let t = txt_sb(l.to_string(), T::MICRO, P::ink2());
        r.child(if w > 0.0 { t.w(px(w)) } else { t.flex_1() })
    });
    st!(view(); flex_col, rounded(px(R::MD)), border_1, border_color(P::line()), overflow_hidden, child(hdr))
}
fn mut_ok(s: OpsConsoleState, m: &str, ep: &str, b: Value, msg: &str) {
    s.run_mutation(m, ep, b, msg, OpsToastTone::Success);
}
fn mut_info(s: OpsConsoleState, m: &str, ep: &str, b: Value, msg: &str) {
    s.run_mutation(m, ep, b, msg, OpsToastTone::Info);
}
fn ops_tr(id: &str, py: f32, cb: impl Fn() + 'static) -> View {
    st!(ui_pressable(id, cb); px(px(12.0)), py(px(py)), border_b_1, border_color(P::line()),
        hover(|s| s.bg(P::subtle())), active(|s| s.bg(P::well())), flex_row, items_center, gap(px(10.0)))
}
fn ops_empty(msg: &str) -> View {
    view()
        .p(px(16.0))
        .child(txt(msg.to_string(), T::CAPTION, P::ink3()))
}
fn copy_with_toast(
    s: OpsConsoleState,
    payload: String,
    ok_msg: &'static str,
    err_msg: &'static str,
) {
    spawn(async move {
        match set_clipboard_text(payload).await {
            nsh_core::element::ClipboardWrite::Failed => s.show_toast(err_msg, OpsToastTone::Error),
            _ => s.show_toast(ok_msg, OpsToastTone::Success),
        }
    });
}
fn req_int<N: std::str::FromStr + PartialOrd + std::fmt::Display + Copy>(
    lbl: &str,
    raw: &str,
    min: N,
) -> Result<N, String> {
    let v = raw
        .trim()
        .parse::<N>()
        .map_err(|_| format!("{lbl} 必须为有效整数"))?;
    (v >= min)
        .then_some(v)
        .ok_or_else(|| format!("{lbl} 不能小于 {min}"))
}

type StrFn = fn(OpsConsoleState) -> Signal<String>;
type BoolFn = fn(OpsConsoleState) -> Signal<bool>;
type SStr = &'static str;

#[derive(Clone, Copy)]
enum CfgOp {
    Str(SStr, bool, StrFn),
    Bool(SStr, BoolFn),
    I64(SStr, i64, SStr, StrFn),
    U64(SStr, u64, SStr, StrFn),
    Plan(SStr, SStr, SStr, StrFn),
    Purge(SStr, StrFn),
    Probe(StrFn),
    Sec(SStr, StrFn),
}
type CfgSpec = (SStr, SStr, SStr, CfgOp);

macro_rules! cfg_op {
    (str($f:ident, $id:literal, $l:literal, $ph:literal, $k:literal, $ne:literal)) => {
        ($id, $l, $ph, CfgOp::Str($k, $ne, |s| s.$f))
    };
    (bool($f:ident, $id:literal, $l:literal, $k:literal)) => {
        ($id, $l, "", CfgOp::Bool($k, |s| s.$f))
    };
    (int(i64, $f:ident, $id:literal, $l:literal, $ph:literal, $k:literal, $m:literal, $e:literal)) => {
        ($id, $l, $ph, CfgOp::I64($k, $m, $e, |s| s.$f))
    };
    (int(u64, $f:ident, $id:literal, $l:literal, $ph:literal, $k:literal, $m:literal, $e:literal)) => {
        ($id, $l, $ph, CfgOp::U64($k, $m, $e, |s| s.$f))
    };
    (plan($f:ident, $id:literal, $l:literal, $ph:literal, $p:literal, $t:literal, $e:literal)) => {
        ($id, $l, $ph, CfgOp::Plan($p, $t, $e, |s| s.$f))
    };
    (purge($f:ident, $id:literal, $l:literal, $ph:literal, $k:literal)) => {
        ($id, $l, $ph, CfgOp::Purge($k, |s| s.$f))
    };
    (probe_to($f:ident, $id:literal, $l:literal, $ph:literal)) => {
        ($id, $l, $ph, CfgOp::Probe(|s| s.$f))
    };
    (secret($f:ident, $id:literal, $l:literal, $ph:literal, $k:literal)) => {
        ($id, $l, $ph, CfgOp::Sec($k, |s| s.$f))
    };
}

macro_rules! cfg_domains {
    ($( $dom:literal => [ $( $kind:ident ( $($arg:tt)* ) ),+ $(,)? ] );+ $(;)?) => {
        const ALL_CFG: &[(&str, &[CfgSpec])] = &[ $( ($dom, &[ $( cfg_op!($kind($($arg)*)) ),+ ]) ),+ ];
    };
}

fn cfg_specs(dom: &str) -> &'static [CfgSpec] {
    ALL_CFG
        .iter()
        .find(|(k, _)| *k == dom)
        .or_else(|| ALL_CFG.last())
        .map_or(&[], |(_, v)| *v)
}
fn set_s(f: StrFn, s: OpsConsoleState, v: Option<impl ToString>) {
    if let Some(x) = v {
        f(s).set(x.to_string());
    }
}

pub(crate) fn hydrate_domains(s: OpsConsoleState, cfg: &OpsAllConfigsResponse) {
    s.reset_config_defaults();
    for &(dom, specs) in ALL_CFG {
        let Some(d) = cfg.domains.get(dom) else {
            continue;
        };
        let p = &d.config_public;
        for &(_, _, _, op) in specs {
            match op {
                CfgOp::Str(k, ne, f) => set_s(
                    f,
                    s,
                    st!(p.get(k); and_then(Value::as_str), filter(|v| !ne || !v.is_empty())),
                ),
                CfgOp::Bool(k, f) => p
                    .get(k)
                    .and_then(Value::as_bool)
                    .into_iter()
                    .for_each(|v| f(s).set(v)),
                CfgOp::I64(k, _, _, f) => set_s(f, s, p.get(k).and_then(Value::as_i64)),
                CfgOp::U64(k, _, _, f) => set_s(f, s, p.get(k).and_then(Value::as_u64)),
                CfgOp::Plan(ptr, _, _, f) => set_s(f, s, p.pointer(ptr).and_then(Value::as_i64)),
                CfgOp::Purge(k, f) => set_s(
                    f,
                    s,
                    p.get(k)
                        .and_then(Value::as_u64)
                        .map(|v| format_soft_deleted_purge_days(Some(v as u32))),
                ),
                _ => {}
            }
        }
    }
}

fn render_domain_fields(s: OpsConsoleState, dom: &str) -> View {
    cfg_specs(dom)
        .iter()
        .fold(ui_row(10.0).flex_wrap(), |r, &(id, l, ph, op)| {
            r.child(match op {
                CfgOp::Bool(_, f) => toggle_row(l, id, f(s)).w_full(),
                CfgOp::Sec(_, f) => sec_fld(l, id, f(s), ph).w_full(),
                CfgOp::Str(_, true, f) | CfgOp::Probe(f) => fld(l, id, f(s), ph).w_full(),
                CfgOp::Str(_, _, f) | CfgOp::Purge(_, f) => fld(l, id, f(s), ph),
                CfgOp::I64(_, _, _, f) | CfgOp::U64(_, _, _, f) | CfgOp::Plan(_, _, _, f) => {
                    fld(l, id, f(s), ph)
                }
            })
        })
}

fn patch_domain(
    s: OpsConsoleState,
    dom: &str,
    obj: &mut Map<String, Value>,
    sec: &mut BTreeMap<String, Value>,
) -> Result<Option<Signal<String>>, String> {
    let mut clr = None;
    for &(_, _, _, op) in cfg_specs(dom) {
        match op {
            CfgOp::Str(k, _, f) => drop(obj.insert(k.into(), json!(f(s).get().trim()))),
            CfgOp::Bool(k, f) => drop(obj.insert(k.into(), json!(f(s).get()))),
            CfgOp::I64(k, m, e, f) => {
                drop(obj.insert(k.into(), json!(req_int::<i64>(e, &f(s).get(), m)?)))
            }
            CfgOp::U64(k, m, e, f) => {
                drop(obj.insert(k.into(), json!(req_int::<u64>(e, &f(s).get(), m)?)))
            }
            CfgOp::Purge(k, f) => drop(obj.insert(
                k.into(),
                json!(parse_soft_deleted_purge_days(&f(s).get()).map_err(str::to_string)?),
            )),
            CfgOp::Plan(_, t, e, f) => {
                let v = req_int::<i64>(e, &f(s).get(), 1)?;
                obj.entry(t)
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .map(|m| m.insert("storage_gb".into(), json!(v)));
            }
            CfgOp::Sec(k, f) => {
                let v = f(s).get().trim().to_string();
                if !v.is_empty() {
                    sec.insert(k.into(), Value::String(v));
                    clr = Some(f(s));
                }
            }
            CfgOp::Probe(_) => {}
        }
    }
    Ok(clr)
}

cfg_domains! {
    "mail" => [
        str(mail_transport_input, "cfg-mail-transport", "投递通道 (transport: resend | webhook | log)", "log", "transport", false),
        str(unsaved_mail_from, "cfg-mail-from", "发件人地址 (mail_from)", "OarChat <noreply@oarchat.com>", "mail_from", false),
        str(mail_resend_url_input, "cfg-mail-resend", "Resend API URL (resend_api_url)", "https://api.resend.com/emails", "resend_api_url", false),
        int(i64, mail_verify_ttl_input, "cfg-mail-verify-ttl", "验证链接有效期（小时 verify_ttl_hours）", "24", "verify_ttl_hours", 1, "验证链接有效期 (verify_ttl_hours)"),
        probe_to(mail_probe_to_input, "cfg-mail-probe-to", "连通性探测测试收件人 (to)", "owner@oarchat.com"),
        secret(secret_resend_api_key, "cfg-secret-resend", "Resend API Key（密文写入 resend_api_key，留空保持不变）", "re_...", "resend_api_key"),
    ];
    "auth" => [
        bool(auth_public_reg, "cfg-auth-public-reg", "允许公开自助注册 (public_registration)", "public_registration"),
        int(i64, auth_access_ttl_mins, "cfg-auth-ttl", "Access Token TTL（分钟 access_token_ttl_minutes）", "15", "access_token_ttl_minutes", 1, "Access Token TTL"),
        int(u64, auth_min_password, "cfg-auth-min-pw", "最短密码长度 (min_password_chars)", "8", "min_password_chars", 6, "最短密码长度"),
    ];
    "oauth" => [
        bool(oauth_google_enabled, "cfg-oauth-google-en", "启用 Google OAuth (google_enabled)", "google_enabled"),
        str(oauth_google_client_id, "cfg-oauth-google-id", "Google Client ID (google_client_id)", "xxx.apps.googleusercontent.com", "google_client_id", false),
        secret(secret_google_client_secret, "cfg-oauth-google-secret", "Google Client Secret (密文写入 google_client_secret，留空保持不变)", "GOCSPX-...", "google_client_secret"),
    ];
    "push" => [
        str(push_delivery_mode, "cfg-push-delivery-mode", "派发模式 (delivery_mode: direct | relay)", "direct", "delivery_mode", false),
        str(push_relay_url, "cfg-push-relay-url", "官方 ID-Only 推送中继 URL (relay_url)", "https://push.oarchat.com", "relay_url", false),
        str(push_relay_instance_id, "cfg-push-relay-inst", "自托管实例标识 (relay_instance_id)", "inst-eu-01", "relay_instance_id", false),
        secret(secret_push_relay_auth_secret, "cfg-secret-push-relay", "推送中继认证密钥（密文写入 relay_auth_secret，留空保持不变）", "relay-secret-...", "relay_auth_secret"),
        bool(push_vapid_enabled, "cfg-push-vapid-en", "启用免费浏览器 VAPID Web Push (vapid_enabled)", "vapid_enabled"),
        str(push_vapid_subject, "cfg-push-vapid-subj", "VAPID Subject (vapid_subject: mailto:... | https://...)", "mailto:admin@oarchat.com", "vapid_subject", false),
        bool(push_unifiedpush_enabled, "cfg-push-up-en", "启用免费 Android UnifiedPush / ntfy (unifiedpush_enabled)", "unifiedpush_enabled"),
        bool(push_apns_enabled, "cfg-push-en", "启用直连 APNs 推送 (apns_enabled)", "apns_enabled"),
        str(push_apns_env, "cfg-push-env", "APNs 环境 (auto | production | sandbox)", "auto", "apns_env", false),
        str(push_bundle_id, "cfg-push-bundle", "APNs Bundle ID (apns_bundle_id)", "com.oarchat.app", "apns_bundle_id", false),
        str(push_team_id, "cfg-push-team", "Apple Team ID (apns_team_id)", "TEAMID1234", "apns_team_id", false),
        str(push_apns_key_id, "cfg-push-key-id", "APNs Key ID (apns_key_id)", "KEYID12345", "apns_key_id", false),
        secret(secret_apns_p8_key, "cfg-secret-apns", "APNs .p8 私钥（密文写入 apns_p8_key，留空保持不变）", "-----BEGIN PRIVATE KEY-----", "apns_p8_key"),
    ];
    "storage" => [
        str(storage_backend, "cfg-storage-backend", "存储后端 (local | r2 | s3)", "local", "backend", false),
        str(storage_endpoint, "cfg-storage-endpoint", "S3/COS Endpoint (endpoint)", "https://<account>.r2.cloudflarestorage.com", "endpoint", false),
        str(storage_access_key_id, "cfg-storage-access-key", "Access Key ID (access_key_id)", "AKIA...", "access_key_id", false),
        str(storage_bucket, "cfg-storage-bucket", "存储桶 (bucket)", "oarchat-media", "bucket", false),
        str(storage_region, "cfg-storage-region", "区域 (region)", "auto", "region", false),
        int(i64, storage_max_file_mb, "cfg-storage-maxmb", "单文件上限 MB (max_file_size_mb)", "512", "max_file_size_mb", 1, "单文件上限 MB"),
        secret(secret_s3_secret_access_key, "cfg-secret-s3", "S3/COS Secret Key（密文写入 s3_secret_access_key，留空保持不变）", "SK...", "s3_secret_access_key"),
    ];
    "messaging" => [
        int(u64, messaging_max_chars, "cfg-msg-maxchars", "单条消息最大字符数 (max_message_chars)", "10000", "max_message_chars", 1, "单条消息最大字符数"),
        int(u64, messaging_max_attachments, "cfg-msg-maxatt", "单条消息最大附件数 (max_attachments_per_msg)", "10", "max_attachments_per_msg", 1, "单条消息最大附件数"),
        int(i64, messaging_presence_ttl, "cfg-msg-presence", "在线状态 TTL 秒 (presence_ttl_secs)", "90", "presence_ttl_secs", 1, "在线状态 TTL 秒"),
    ];
    "plans" => [
        bool(plans_self_hosted_unrestricted, "cfg-plans-self-hosted-unrestricted", "自托管 AGPLv3 永久免费无限制模式 (self_hosted_unrestricted)", "self_hosted_unrestricted"),
        bool(plans_cloud_trial_enforced, "cfg-plans-trial-enforced", "启用旧版 14 天试用 + 只读冻结（默认关闭，改用永久 Cloud Free 5 GB）", "cloud_trial_enforced"),
        int(i64, plans_trial_days, "cfg-plans-trial-days", "试用天数 (trial_days)", "14", "trial_days", 1, "试用天数"),
        int(i64, plans_trial_storage_gb, "cfg-plans-trial-gb", "试用期存储 GB (trial_storage_gb)", "10", "trial_storage_gb", 1, "试用期存储 GB"),
        int(i64, plans_trial_invite_daily_limit, "cfg-plans-trial-inv-limit", "试用期单日外发邀请邮件上限 (trial_invite_daily_limit)", "20", "trial_invite_daily_limit", 1, "试用期单日邀请邮件上限"),
        int(i64, plans_grace_period_days, "cfg-plans-grace-days", "续费失败可写宽限天数 (grace_period_days)", "7", "grace_period_days", 1, "续费失败宽限天数"),
        plan(plans_free_gb, "cfg-plans-free-gb", "Cloud Free 默认存储 GB (free.storage_gb)", "5", "/free/storage_gb", "free", "Free 默认存储 GB"),
        plan(plans_team_gb, "cfg-plans-team-gb", "Cloud Team 默认存储 GB (team.storage_gb)", "100", "/team/storage_gb", "team", "Team 默认存储 GB"),
        plan(plans_business_gb, "cfg-plans-biz-gb", "Cloud Business 默认存储 GB (business.storage_gb)", "500", "/business/storage_gb", "business", "Business 默认存储 GB"),
    ];
    "billing" => [
        bool(billing_enabled, "cfg-billing-en", "启用 Waffo 账单订阅 (enabled)", "enabled"),
        str(billing_env, "cfg-billing-env", "账单环境 (test | prod)", "test", "environment", false),
        str(billing_merchant_id, "cfg-billing-merchant", "Waffo Merchant ID (merchant_id)", "MER_...", "merchant_id", false),
        str(billing_store_id, "cfg-billing-store", "Waffo Store ID (store_id)", "STO_...", "store_id", false),
        str(billing_currency, "cfg-billing-curr", "结算币种 (currency)", "USD", "currency", false),
        int(i64, billing_founding_cap, "cfg-billing-founding-cap", "创始锁价席位上限 (founding_lock_cap)", "100", "founding_lock_cap", 0, "创始锁价席位上限"),
        str(billing_team_monthly_pid, "cfg-billing-team-m", "Cloud Team 月付 Product ID ($29/月)", "PROD_TEAM_M", "team_monthly_product_id", false),
        str(billing_team_yearly_pid, "cfg-billing-team-y", "Cloud Team 年付 Product ID ($288/年)", "PROD_TEAM_Y", "team_yearly_product_id", false),
        str(billing_founding_coupon_id, "cfg-billing-founding-c", "创始锁价月付 Coupon ID ($19/月)", "COUPON_FOUNDING_M", "founding_coupon_id", false),
        str(billing_team_founding_yearly_pid, "cfg-billing-founding-y-pid", "创始锁价年付独立 Product ID ($199/年，可选)", "PROD_FOUNDING_Y", "team_founding_yearly_product_id", false),
        str(billing_founding_yearly_coupon_id, "cfg-billing-founding-y-c", "创始锁价年付 Coupon ID ($199/年，可选)", "COUPON_FOUNDING_Y", "founding_yearly_coupon_id", false),
        str(billing_biz_monthly_pid, "cfg-billing-biz-m", "Cloud Business 月付 Product ID ($99/月)", "PROD_BIZ_M", "business_monthly_product_id", false),
        str(billing_biz_yearly_pid, "cfg-billing-biz-y", "Cloud Business 年付 Product ID ($948/年)", "PROD_BIZ_Y", "business_yearly_product_id", false),
        str(billing_storage_100gb_pid, "cfg-billing-st-100m", "+100 GB 存储月付 Product ID ($5/月)", "PROD_ST_100M", "storage_pack_100gb_product_id", false),
        str(billing_storage_100gb_yearly_pid, "cfg-billing-st-100y", "+100 GB 存储年付 Product ID ($50/年)", "PROD_ST_100Y", "storage_pack_100gb_yearly_product_id", false),
        str(billing_storage_500gb_pid, "cfg-billing-st-500m", "+500 GB 存储月付 Product ID ($20/月)", "PROD_ST_500M", "storage_pack_500gb_monthly_product_id", false),
        str(billing_push_relay_monthly_pid, "cfg-billing-relay-m", "自托管推送中继包月付 Product ID ($9/月)", "PROD_RELAY_M", "push_relay_monthly_product_id", false),
        str(billing_push_relay_yearly_pid, "cfg-billing-relay-y", "自托管推送中继包年付 Product ID ($90/年)", "PROD_RELAY_Y", "push_relay_yearly_product_id", false),
        str(billing_sh_pro_monthly_pid, "cfg-billing-sh-pro-m", "旧版自托管 Pro 月付 Product ID（兼容）", "PROD_SH_PRO_M", "self_hosted_pro_monthly_product_id", false),
        str(billing_sh_pro_yearly_pid, "cfg-billing-sh-pro-y", "旧版自托管 Pro 年付 Product ID（兼容）", "PROD_SH_PRO_Y", "self_hosted_pro_yearly_product_id", false),
        str(billing_sh_biz_yearly_pid, "cfg-billing-sh-biz-y", "企业定制授权年付 Product ID（兼容）", "PROD_SH_BIZ_Y", "self_hosted_business_yearly_product_id", false),
        str(billing_checkout_success_url, "cfg-billing-success-url", "支付成功跳转地址 (checkout_success_url，可选 https://)", "https://oarchat.com/billing/success", "checkout_success_url", true),
        str(billing_webhook_public_key, "cfg-billing-webhook-pk", "Waffo Webhook 验签公钥 (webhook_public_key，生产模式必填 LIVE 公钥)", "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A... 或 -----BEGIN PUBLIC KEY-----", "webhook_public_key", true),
        secret(secret_waffo_private_key, "cfg-secret-waffo", "Waffo 私钥（密文写入 waffo_private_key，留空保持不变）", "-----BEGIN PRIVATE KEY-----", "waffo_private_key"),
    ];
    "ratelimit" => [
        int(u64, ratelimit_msg_rpm, "cfg-rl-msg", "单用户发消息/分钟 (msg_per_user_min)", "30", "msg_per_user_min", 1, "单用户发消息/分钟"),
        int(u64, ratelimit_login_rpm, "cfg-rl-login", "单 IP 登录/分钟 (login_per_ip_min)", "10", "login_per_ip_min", 1, "单 IP 登录/分钟"),
        int(u64, ratelimit_upload_rpm, "cfg-rl-upload", "单用户上传/分钟 (upload_per_user_min)", "20", "upload_per_user_min", 1, "单用户上传/分钟"),
    ];
    "release" => [
        str(release_min_version, "cfg-rel-min", "最低客户端协议版本 (min_client_protocol)", "1.0.0", "min_client_protocol", false),
        str(release_macos_latest, "cfg-rel-macos", "macOS 最新版本 (macos_latest)", "1.4.2", "macos_latest", false),
        str(release_win_latest, "cfg-rel-win", "Windows 最新版本 (win_latest)", "1.4.2", "win_latest", false),
        str(release_app_base_url, "cfg-rel-url", "客户端基础 URL (app_base_url)", "https://oarchat.com", "app_base_url", false),
        bool(maintenance_active, "cfg-rel-drain", "维护排空广播开关 (drain_mode)", "drain_mode"),
        str(maintenance_banner_input, "cfg-rel-banner", "全站维护横幅文案 (maintenance_banner)", "系统维护升级中…", "maintenance_banner", true),
    ];
    "ops_self" => [
        purge(purge_days_input, "cfg-purge-days", "软删消息自动清理天数 (默认 30，0 = 永不自动清理)", "30", "soft_deleted_purge_days"),
        int(i64, ops_audit_retention_input, "cfg-audit-days", "审计日志保留天数 (audit_retention_days)", "365", "audit_retention_days", 1, "审计日志保留天数"),
        int(u64, ops_slow_ack_ms_input, "cfg-slow-ack", "慢确认告警阈值 ms (slow_ack_threshold_ms)", "500", "slow_ack_threshold_ms", 1, "慢确认告警阈值 ms"),
        int(i64, ops_session_ttl_input, "cfg-sess-ttl", "运维会话有效期小时 (admin_session_ttl_hours)", "4", "admin_session_ttl_hours", 1, "运维会话有效期小时"),
        bool(ops_require_four_eyes_on_suspend, "cfg-ops-four-eyes", "工作区冻结强制四眼审批 (require_four_eyes_on_suspend)", "require_four_eyes_on_suspend"),
    ];
}

pub fn render_auth_gate(state: OpsConsoleState) -> View {
    let show_dev = move || {
        state
            .bootstrap
            .get()
            .is_some_and(|b| !b.has_operators && b.allow_dev_setup)
    };
    let on_login = move || {
        let (base, email, pw, totp) = (
            state.base_url.get(),
            state.login_email.get(),
            state.login_password.get(),
            state.login_totp_code.get(),
        );
        let (setup, name) = (show_dev(), state.bootstrap_name.get());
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
                if !totp.trim().is_empty() {
                    payload["totp_code"] = json!(totp.trim());
                }
                ("/ops/v1/auth/login", payload)
            };
            match ops_request_typed::<Value, OperatorSession>(&base, "POST", p, None, Some(&b))
                .await
            {
                Ok(sess) => {
                    let needs_mfa = sess.mfa_enrollment_required;
                    state.mail_probe_to_input.set(sess.operator.email.clone());
                    if let Some(first) = OpsRoute::ALL
                        .into_iter()
                        .find(|r| sess.has_perm(r.read_perm()))
                        && !sess.has_perm(state.route.get().read_perm())
                    {
                        state.route.set(first);
                    }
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
                Err(e) => state.show_toast(e.message, OpsToastTone::Error),
            }
        });
    };
    let card = col!(14.0;
        section_header("OarChat Official Ops Console", "内部平台运维台 · Zero-Content-Peek · CSRF + RBAC + TOTP MFA"),
        when(show_dev, move || inp("ops-bootstrap-name", state.bootstrap_name, "管理员显示名称（开发引导）", false)),
        inp("ops-login-email", state.login_email, "管理员邮箱 (owner@oarchat.com)", false),
        inp("ops-login-password", state.login_password, "管理员密码", true),
        when(move || !show_dev(), move || inp("ops-login-totp", state.login_totp_code, "6 位 TOTP 动态验证码（已启用 MFA 时必填）", false)),
        btn("btnOpsLogin", "安全登录运维台", V::Primary, on_login));
    let card = st!(card; test_id("ops-auth-card"), w(px(420.0)), p(px(24.0)), rounded(px(R::LG)), bg(P::surface()), border_1, border_color(P::line()));
    st!(view(); size_full, bg(P::canvas()), items_center, justify_center, p(px(24.0)), child(card))
}

fn render_mfa_box(state: OpsConsoleState, standalone: bool) -> View {
    let on_setup = move || {
        let password = state.totp_setup_password.get();
        if password.is_empty() {
            return state.show_toast("请先输入当前管理员密码以验证身份", OpsToastTone::Warning);
        }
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
                    if let Some(sec) = v.get("secret_base32").and_then(Value::as_str) {
                        state.totp_setup_secret.set(Some(sec.into()));
                    }
                    if let Some(uri) = v.get("otpauth_uri").and_then(Value::as_str) {
                        state.totp_setup_uri.set(Some(uri.into()));
                    }
                    state.show_toast(
                        "已生成 TOTP 密钥，请在验证器中添加并输入 6 位验证码完成绑定",
                        OpsToastTone::Info,
                    );
                }
                Err(e) => state.report_err(e),
            }
        });
    };
    let on_enable = move || {
        let password = state.totp_setup_password.get();
        if password.is_empty() {
            return state.show_toast("请输入当前管理员密码", OpsToastTone::Warning);
        }
        let code = state.totp_verify_code.get().trim().to_string();
        if code.len() != 6 {
            return state.show_toast("请输入 6 位 TOTP 动态验证码", OpsToastTone::Warning);
        }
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
                    if let Some(new_csrf) = val.get("csrf_token").and_then(Value::as_str)
                        && let Some(mut sess) = state.session.get_untracked()
                    {
                        sess.csrf_token = new_csrf.to_string();
                        sess.operator.mfa_enabled = true;
                        sess.mfa_enrollment_required = false;
                        state.session.set(Some(sess));
                    }
                    state.totp_setup_password.set(String::new());
                    state.totp_verify_code.set(String::new());
                    state.totp_setup_secret.set(None);
                    state.totp_setup_uri.set(None);
                    state.show_toast("TOTP 双因素认证已启用", OpsToastTone::Success);
                    state.refresh_session();
                }
                Err(e) => state.report_err(e),
            }
        });
    };
    let enabled = move || {
        state
            .session
            .with(|s| s.as_ref().is_some_and(|x| x.operator.mfa_enabled))
    };
    let body = dynamic(move || {
        if enabled() {
            return row!(8.0; oarchat_badge("TOTP MFA 已启用", false), txt("当前管理员账号受 RFC 6238 TOTP 双因素认证保护。", T::CAPTION, P::ink2()));
        }
        let pw_inp = inp(
            "ops-totp-setup-password",
            state.totp_setup_password,
            "确认当前管理员密码",
            true,
        );
        let setup_btn = sec_btn("btnSetupTotp", "生成 TOTP 绑定密钥", on_setup);
        let secret_box = match (state.totp_setup_secret.get(), state.totp_setup_uri.get()) {
            (Some(sec), Some(uri)) => {
                let sc = sec.clone();
                let enable_var = if standalone { V::Primary } else { V::Secondary };
                col!(8.0;
                    mono(format!("Base32 Secret: {sec}"), T::MICRO, P::ink()),
                    mono(format!("OTPAuth URI: {uri}"), T::MICRO, P::ink2()),
                    row!(8.0;
                        sec_btn("btnCopyTotpSecret", "复制 Base32 密钥", move || {
                            copy_with_toast(state, sc.clone(), "TOTP 密钥已复制", "剪贴板写入失败");
                        }),
                        inp("ops-totp-verify-code", state.totp_verify_code, "输入 6 位验证码", false),
                        btn("btnEnableTotp", "验证并启用 TOTP", enable_var, on_enable)))
            }
            _ => view(),
        };
        col!(10.0;
            row!(8.0; oarchat_badge("未绑定 MFA", true), txt("请先确认管理员密码并使用 1Password / Authenticator 绑定 TOTP 密钥。", T::CAPTION, P::ink2())),
            row!(8.0; pw_inp, setup_btn),
            secret_box)
    });
    st!(subtle_box(14.0, 10.0); child(txt_sb("管理员双因素认证 (TOTP MFA)", T::SUBHEAD, P::ink())), child(body))
}

pub fn render_mfa_enrollment_gate(state: OpsConsoleState) -> View {
    ops_page(
        "强制启用 TOTP 双因素认证",
        "生产环境下所有官方运维账号必须先绑定 TOTP MFA 后，方可访问业务配置与租户管理接口",
        14.0,
    )
    .child(render_mfa_box(state, true))
}

pub fn render_overview(state: OpsConsoleState) -> View {
    ops_page("概览遥测 (Overview)", "实时在线 WebSocket、24h 消息吞吐、租户/用户状态、存储租约与动态配置摘要", 16.0).child(dynamic(move || {
        let ov = state.overview.get().unwrap_or_default();
        let r1 = wrap!(12.0;
            kpi_card("活跃 WebSocket 连接", ov.ws_connections_active.to_string(), "实时长连数"),
            kpi_card("24h 消息吞吐", ov.messages_24h.to_string(), "全平台聚合（零正文窥探）"),
            kpi_card("租户工作区", ov.workspaces.total.to_string(), &format!("付费 {} · 冻结 {}", ov.workspaces.paid, ov.workspaces.suspended)),
            kpi_card("注册用户总数", ov.users.total.to_string(), &format!("重置锁定 {} · 停用 {}", ov.users.reset_blocked, ov.users.deactivated)));
        let r2 = wrap!(12.0;
            kpi_card("邮件队列积压", ov.mail_outbox.pending.to_string(), &format!("重试 {} · 24h 已发 {}", ov.mail_outbox.retrying, ov.mail_outbox.sent_24h)),
            kpi_card("对象存储总占用", fmt_bytes(ov.storage.total_bytes), &format!("{} · 已提交 {} 文件", ov.storage.active_backend, ov.storage.committed_files)),
            kpi_card("待回收孤儿租约", ov.storage.stale_leases.to_string(), &format!("异常风控命中 {}", ov.abuse_hits_count)),
            kpi_card("活跃官方运维员", ov.operators_active.to_string(), &format!("JWT KID: {}", ov.config_summary.active_jwt_kid)));
        let cs = &ov.config_summary;
        let sum = format!("配置版本 r{} · 邮件: {} ({}) · 维护排空: {}", cs.revision_max, cs.mail_transport,
            if cs.mail_ready { "就绪" } else { "未配置" }, if cs.drain_mode { "已开启" } else { "正常服务" });
        let drain_btn = if state.has_perm("drain") {
            let lbl = move || SharedString::from(if state.maintenance_active.get() { "关闭维护广播" } else { "开启维护排空" });
            sec_btn("btnToggleDrain", lbl, move || state.set_maintenance_drain_mode(!state.maintenance_active.get()))
        } else { view() };
        let bar = st!(row!(8.0; txt(sum, T::CAPTION, P::ink2()), drain_btn); p(px(12.0)), rounded(px(R::MD)), bg(P::subtle()), border_1, border_color(P::line()), justify_between);
        col!(12.0; r1, r2, bar)
    }))
}

pub fn render_no_permission_view() -> View {
    ops_page(
        "无访问权限",
        "当前运维账号角色未授予任何可访问视图权限，请联系平台 Owner。",
        12.0,
    )
}

pub fn render_config(state: OpsConsoleState) -> View {
    if !state.has_perm("cfg_read") {
        return ops_page(
            "11 域加密动态配置中心",
            "当前运维账号缺少配置读取权限 (cfg_read)，已阻止访问。",
            12.0,
        );
    }
    let tabs = CONFIG_DOMAINS.iter().fold(ui_row(6.0).flex_wrap(), |r, &(k, _)| {
        let act = move || (state.active_config_domain.get() == k) as usize;
        let t = st!(text(k.to_string()); font_family(F::MONO), text_size(px(T::CAPTION)), text_color(move || [P::ink(), P::accent()][act()]));
        r.child(st!(ui_pressable(&format!("ops-cfg-tab-{k}"), move || state.select_config_domain(k));
            px(px(10.0)), py(px(6.0)), rounded(px(R::SM)), border_1, border_color(move || [P::line(), P::accent_border()][act()]),
            bg(move || [P::subtle(), P::accent_soft()][act()]), hover(move |s| s.bg(move || [P::well(), P::accent_soft()][act()])), child(t)))
    });
    let panel = dynamic(move || {
        let dom = state.active_config_domain.get();
        let lbl = CONFIG_DOMAINS
            .iter()
            .find_map(|&(k, l)| (k == dom).then_some(l))
            .unwrap_or("配置域");
        let (ds, db) = (dom.clone(), dom.clone());
        let ver = dynamic(move || {
            let v = state.configs.with(
                |c| st!(c.as_ref(); and_then(|x| x.domains.get(&db)), map_or(0, |d| d.version)),
            );
            oarchat_badge(format!("v{v}"), false)
        });
        let top =
            row!(8.0; txt_sb(format!("当前配置域：{dom} — {lbl}"), T::SUBHEAD, P::ink()), ver)
                .justify_between();
        let meta = flds!(10.0;
            ("工单号 (ticket_id)", "cfg-ticket-id", state.config_ticket_id, "OPS-WEB"),
            ("变更原因 (reason)", "cfg-change-note", state.config_change_note, "说明本次动态配置变更原因"));
        let btns = perm_when(state, "cfg", move || {
            let di = ds.clone();
            let save = dynamic(move || {
                let d = di.clone();
                let on_s = move || save_cfg(state, &d);
                pri_btn(state, "btnSaveConfig", "保存并热生效 (PUT)", on_s)
            });
            let rot = sec_btn("btnRotateJwt", "轮换 JWT 签名密钥", move || {
                let pl =
                    json!({ "ticket_id": state.config_ticket_id.get(), "reason": "定期密钥轮换" });
                confirm!(state, false, "POST", "/ops/v1/config/auth/rotate-jwt", pl;
                    "确认轮换 JWT 签名密钥", "将签发新 KID 并将旧密钥移入宽限期，现有用户会话保持平滑过渡。", "确认轮换", "JWT 密钥已轮换生效");
            });
            wrap!(8.0; save,
                sec_btn("btnProbeMail", "测试邮件连通性", move || state.run_mail_probe()),
                sec_btn("btnTestPush", "探测 APNs 凭据", move || state.run_push_probe()),
                sec_btn("btnProbeStorage", "探测对象存储", move || state.run_storage_probe()),
                sec_btn("btnProbeBilling", "探测计费通道", move || state.run_billing_probe()), rot)
        });
        st!(subtle_box(16.0, 12.0); child(top), child(render_domain_fields(state, &dom)), child(meta), child(btns))
    });
    let mut page = st!(ops_page("11 域加密动态配置中心", "与 backend/src/dynamic_config.rs 逐字段对齐 · 乐观锁 expected_version · 细粒度探测隔离", 14.0); child(tabs), child(panel));
    for sig in [
        state.mail_probe_result,
        state.push_probe_result,
        state.storage_probe_result,
        state.billing_probe_result,
    ] {
        let r = move || txt(sig.get().unwrap_or_default(), T::CAPTION, P::accent());
        page = page.child(when(move || sig.get().is_some(), r));
    }
    page
}

fn save_cfg(state: OpsConsoleState, domain: &str) {
    if !state.has_perm("cfg") {
        return state.show_toast("当前角色缺少 cfg 写权限", OpsToastTone::Error);
    }
    let snap = state
        .configs
        .get()
        .and_then(|c| c.domains.get(domain).cloned());
    let expected_version = snap.as_ref().map(|d| d.version);
    let mut merged =
        st!(snap; map(|d| d.config_public), filter(Value::is_object), unwrap_or_else(|| json!({})));
    let mut secrets = BTreeMap::new();
    let Ok(clr) = patch_domain(state, domain, merged.as_object_mut().unwrap(), &mut secrets)
        .map_err(|m| state.show_toast(m, OpsToastTone::Error))
    else {
        return;
    };
    let req = OpsUpdateDomainConfigRequest {
        expected_version,
        config_public: merged,
        secrets,
        ticket_id: state.config_ticket_id.get(),
        reason: state.config_change_note.get(),
    };
    let msg = format!("配置域 {domain} 已通过乐观锁校验并热生效");
    state.mutate(
        "PUT",
        &format!("/ops/v1/config/{domain}"),
        to_val(&req),
        &msg,
        OpsToastTone::Success,
        clr,
    );
}

fn render_mail_row(state: OpsConsoleState, item: &OpsMailOutboxItem) -> View {
    let id_r = item.id.clone();
    let err_s = item
        .last_error
        .as_deref()
        .map(|e| format!(" · {e}"))
        .unwrap_or_default();
    let info = col!(2.0; txt_m(format!("{} · {}", item.kind, item.recipient), T::CAPTION, P::ink()),
        txt(format!("状态: {} · 尝试 {} 次{err_s}", item.status, item.attempts), T::MICRO, P::ink3()));
    let mut r = st!(ui_row(8.0); p(px(10.0)), rounded(px(R::SM)), bg(P::subtle()), border_1, border_color(P::line()), justify_between, child(info));
    if item.status != "sent" && state.has_perm("mail_retry") {
        let on_retry = move || {
            mut_info(
                state,
                "POST",
                &format!("/ops/v1/mail-outbox/{id_r}/retry"),
                json!({}),
                "已重新入队该邮件任务",
            )
        };
        r = r.child(sec_btn(
            &format!("btn-retry-mail-{}", item.id),
            "重试",
            on_retry,
        ));
    }
    r
}

pub fn render_mail_outbox(state: OpsConsoleState) -> View {
    let on_all = move || {
        mut_info(
            state,
            "POST",
            "/ops/v1/mail-outbox/retry-all",
            json!({}),
            "已触发失败邮件队列全量重试",
        )
    };
    let top_btn = perm_when(state, "mail_retry", move || {
        ui_row(8.0).child(dynamic(move || {
            pri_btn(state, "btnRetryAllMail", "重试全部失败任务", on_all)
        }))
    });
    let list_v = dynamic(move || {
        state.mail_outbox.with(|items| {
            if items.is_empty() {
                ops_empty("当前没有待处理或历史邮件队列记录。")
            } else {
                items
                    .iter()
                    .take(40)
                    .fold(ui_col(6.0), |l, it| l.child(render_mail_row(state, it)))
            }
        })
    });
    st!(ops_page("邮件投递队列 (Mail Outbox)", "展示真实 mail_outbox 队列状态，支持单条与全量重试", 14.0); child(top_btn), child(list_v))
}

fn lifecycle_badge(raw: &str) -> View {
    let (label, bg, fg, border) = match raw {
        "sponsored" => ("公益赞助", P::green_soft(), P::green(), P::green_border()),
        "trialing" => (
            "14d 试用",
            P::accent_soft(),
            P::accent(),
            P::accent_border(),
        ),
        "grace_period" => (
            "宽限 7d",
            P::amber_soft(),
            P::amber_text(),
            P::amber_border(),
        ),
        "read_only_frozen" => ("只读冻结", P::red_soft(), P::red(), P::danger_border()),
        _ => ("正常生效", P::subtle(), P::ink2(), P::line()),
    };
    view()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(
            ui_txt(label, T::MICRO, FontWeight::MEDIUM, fg)
                .line_height(px(14.0))
                .tabular_nums(),
        )
}

fn render_tenant_row(state: OpsConsoleState, ws: &OpsWorkspaceItem) -> View {
    let wd = ws.clone();
    let seat = ws.seat_limit.map_or_else(
        || format!("{} · {}", ws.plan_tier, ws.active_members),
        |l| format!("{} · {}/{l}", ws.plan_tier, ws.active_members),
    );
    let r = ops_tr(&format!("ops-tenant-row-{}", ws.id), 10.0, move || {
        let div_s =
            |v: Option<i64>, d: i64| v.map(|b| (b / d).max(1).to_string()).unwrap_or_default();
        state.target_workspace_id.set(wd.id.clone());
        state.target_plan_tier.set(wd.plan_tier.clone());
        state.target_seat_limit.set(
            wd.seat_limit_override
                .map(|s| s.to_string())
                .unwrap_or_default(),
        );
        state
            .target_quota_gb
            .set(div_s(wd.storage_quota_bytes_override, 1073741824));
        state
            .target_max_upload_mb
            .set(div_s(wd.max_upload_bytes_override, 1048576));
        state
            .active_drawer
            .set(Some(OpsDrawer::Tenant(Box::new(wd.clone()))));
    });
    let nc = col!(0.0; txt_m(ws.name.clone(), T::CAPTION, P::ink()), mono(ws.slug.clone(), T::MICRO, P::ink3())).flex_1();
    st!(r; child(nc), child(txt(ws.owner_email.clone(), T::MICRO, P::ink2()).w(px(160.0))),
        child(mono(seat, T::MICRO, P::ink2()).w(px(105.0))), child(mono(fmt_bytes(ws.storage_bytes), T::MICRO, P::ink2()).w(px(95.0))),
        child(view().w(px(96.0)).items_start().child(lifecycle_badge(&ws.lifecycle_status))),
        child(view().w(px(80.0)).child(oarchat_badge(ws.status.clone(), ws.status == "suspended"))))
}

pub fn render_tenants(state: OpsConsoleState) -> View {
    let tbl = dynamic(move || {
        state.workspaces.with(|items| {
            let t = ops_table(&[
                ("工作区 / Slug", 0.0),
                ("所有者", 160.0),
                ("套餐 / 成员", 105.0),
                ("存储占用", 95.0),
                ("生命周期", 96.0),
                ("状态", 80.0),
            ]);
            if items.is_empty() {
                t.child(ops_empty("暂无工作区记录"))
            } else {
                items
                    .iter()
                    .take(50)
                    .fold(t, |acc, ws| acc.child(render_tenant_row(state, ws)))
            }
        })
    });
    let flds = flds!(8.0;
        ("工作区 UUID", "ops-ws-id", state.target_workspace_id, "点击上方表格行自动填充"),
        ("套餐 (free | team | business | enterprise)", "ops-ws-plan", state.target_plan_tier, "team"),
        ("席位上限覆盖（留空不修改）", "ops-ws-seats", state.target_seat_limit, "留空保持原覆盖"),
        ("基础存储覆盖 GB（不含扩容包，留空不修改）", "ops-ws-quota-gb", state.target_quota_gb, "留空保持原覆盖"),
        ("单文件上限覆盖 MB（留空不修改）", "ops-ws-max-upload-mb", state.target_max_upload_mb, "留空保持原覆盖"));
    let btns = perm_when(state, "ws", move || {
        wrap!(8.0;
            dynamic(move || pri_btn(state, "btnUpdateQuota", "保存套餐与配额 (PUT)", move || { let _ = submit_workspace_quota_update(state, false); })),
            sec_btn("btnResetQuotaOverrides", "清空覆盖恢复套餐默认", move || { let _ = submit_workspace_quota_update(state, true); }),
            danger_btn("btnSuspendWs", "冻结工作区", move || queue_workspace_suspend(state, true)))
    });
    let form = st!(subtle_box(14.0, 10.0); child(txt_sb("快速配额调整 (PUT /ops/v1/workspaces/{id}/quota)", T::SUBHEAD, P::ink())), child(flds), child(btns));
    let approvals_v = dynamic(move || {
        let items = state.suspend_approvals.get();
        let mut box_v = subtle_box(12.0, 8.0).child(txt_sb(
            format!("租户工作区冻结四眼审批队列 ({})", items.len()),
            T::SUBHEAD,
            P::ink(),
        ));
        if items.is_empty() {
            return box_v.child(txt("当前无工作区冻结四眼审批记录", T::CAPTION, P::ink3()));
        }
        let can_decide = state.has_perm("ws");
        for a in items.into_iter().take(20) {
            let aid = a.id.clone();
            let rid = a.id.clone();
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
                row!(6.0;
                danger_btn(&format!("btn-approve-suspend-{aid}"), "批准并冻结", move || {
                    confirm!(state, true, "POST", format!("/ops/v1/workspaces/suspend-approvals/{aid}/approve"), json!({});
                        "确认四眼批准工作区冻结", "批准后将立即冻结目标工作区并断开其全部活跃连接与邀请链接。", "确认批准冻结", "四眼审批已通过，工作区已冻结");
                }),
                sec_btn(&format!("btn-reject-suspend-{rid}"), "驳回", move || {
                    confirm!(state, false, "POST", format!("/ops/v1/workspaces/suspend-approvals/{rid}/reject"), json!({});
                        "确认驳回工作区冻结申请", "驳回后该冻结申请将失效，目标工作区保持正常状态。", "确认驳回", "已驳回工作区冻结申请");
                }))
            } else {
                oarchat_badge(a.status.clone(), a.status == "pending")
            };
            box_v = box_v.child(st!(row!(8.0; mono(desc, T::MICRO, P::ink()).flex_1(), acts); justify_between, py(px(4.0))));
        }
        box_v
    });
    st!(ops_page("租户工作区 (Zero-Content-Peek)", "展示全部真实工作区元数据与配额（绝不读取私聊或频道正文），点击行打开操作抽屉", 14.0); child(tbl), child(approvals_v), child(form))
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
fn require_ws_uuid(state: OpsConsoleState) -> Option<String> {
    if !state.has_perm("ws") {
        state.show_toast("当前角色缺少 ws 写权限", OpsToastTone::Error);
        return None;
    }
    let id = state.target_workspace_id.get().trim().to_string();
    is_valid_uuid_str(&id).then_some(id).or_else(|| {
        state.show_toast("请输入或选择合法的工作区 UUID", OpsToastTone::Warning);
        None
    })
}

fn submit_workspace_quota_update(state: OpsConsoleState, reset: bool) -> bool {
    let Some(ws_id) = require_ws_uuid(state) else {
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
    mut_ok(
        state,
        "PUT",
        &format!("/ops/v1/workspaces/{ws_id}/quota"),
        to_val(&req),
        msg,
    );
    true
}

fn queue_workspace_suspend(state: OpsConsoleState, suspend: bool) {
    let Some(ws_id) = require_ws_uuid(state) else {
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

fn render_user_row(state: OpsConsoleState, u: &OpsUserItem) -> View {
    let ud = u.clone();
    let st = if u.deactivated_at.is_some() {
        "已停用"
    } else if u.email_reset_blocked {
        "重置锁定"
    } else {
        "正常"
    };
    let r = ops_tr(&format!("ops-user-row-{}", u.id), 10.0, move || {
        state.target_user_id.set(ud.id.clone());
        state.recovery_new_email.set(String::new());
        state.active_drawer.set(Some(OpsDrawer::User(ud.clone())));
    });
    st!(r; child(txt_m(u.email.clone(), T::CAPTION, P::ink()).flex_1()), child(txt(u.display_name.clone(), T::CAPTION, P::ink2()).w(px(140.0))),
        child(mono(format!("{} · {} ws", u.auth_kind, u.workspace_count), T::MICRO, P::ink3()).w(px(130.0))),
        child(view().w(px(90.0)).child(oarchat_badge(st, u.deactivated_at.is_some() || u.email_reset_blocked))))
}

pub fn render_users_recovery(state: OpsConsoleState) -> View {
    let filtered = computed(move || {
        let q = state.user_search_query.with(|s| s.trim().to_lowercase());
        std::sync::Arc::new(state.users.with(|all| {
            all.iter()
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
    let list_v = dynamic(move || {
        let users = filtered.get();
        let t = ops_table(&[
            ("邮箱", 0.0),
            ("显示名", 140.0),
            ("认证 / 工作区", 130.0),
            ("状态", 90.0),
        ]);
        if users.is_empty() {
            t.child(ops_empty("未找到匹配的用户"))
        } else if users.len() > 20 {
            let (n, uk, ur) = (users.len(), users.clone(), users);
            let vl = list(n, move |pos: Position| {
                let rows = ur.clone();
                dynamic(move || {
                    rows.get(pos.index())
                        .map_or_else(view, |u| render_user_row(state, u))
                })
            });
            t.child(st!(vl; key_at(move |i: usize| uk.get(i).map_or_else(|| i.to_string(), |u| u.id.clone())), estimated_item_size(px(44.0)), bounces(false), w_full, h(px(460.0))))
        } else {
            users
                .iter()
                .fold(t, |acc, u| acc.child(render_user_row(state, u)))
        }
    });
    let approvals_v = dynamic(move || {
        let items = state.recovery_approvals.get();
        let mut box_v = subtle_box(12.0, 8.0).child(txt_sb(
            format!("邮箱换绑救援四眼审批队列 ({})", items.len()),
            T::SUBHEAD,
            P::ink(),
        ));
        if items.is_empty() {
            return box_v.child(txt("当前无邮箱换绑四眼审批记录", T::CAPTION, P::ink3()));
        }
        let can_decide = state.has_perm("user");
        for a in items.into_iter().take(20) {
            let aid = a.id.clone();
            let rid = a.id.clone();
            let desc = format!(
                "{} -> {} · 工单 [{}] · 申请人 {} · 状态: {}",
                a.current_email,
                a.new_email.as_deref().unwrap_or("-"),
                a.ticket_id,
                a.requested_by_email,
                a.status
            );
            let acts = if can_decide && a.status == "pending" {
                row!(6.0;
                sec_btn(&format!("btn-approve-rec-{aid}"), "批准并投递邮件", move || {
                    confirm!(state, false, "POST", format!("/ops/v1/users/recovery-approvals/{aid}/approve"), json!({});
                        "确认四眼批准换绑救援", "批准后将换绑目标用户邮箱并通过官方邮件直接投递一次性救援链接（后台不回显明文令牌）。", "确认批准", "四眼审批已通过并入队发信");
                }),
                danger_btn(&format!("btn-reject-rec-{rid}"), "驳回", move || {
                    confirm!(state, true, "POST", format!("/ops/v1/users/recovery-approvals/{rid}/reject"), json!({});
                        "确认驳回换绑救援申请", "驳回后该申请将失效且不会修改用户邮箱。", "确认驳回", "已驳回换绑救援申请");
                }))
            } else {
                oarchat_badge(a.status.clone(), a.status == "pending")
            };
            box_v = box_v.child(st!(row!(8.0; mono(desc, T::MICRO, P::ink()).flex_1(), acts); justify_between, py(px(4.0))));
        }
        box_v
    });
    st!(ops_page("全局用户与 0032 账户救援", "按邮箱或姓名检索用户列表；救援令牌强制邮件直投（绝不回显明文链接），换绑新邮箱需第二人四眼审批", 14.0);
        child(inp("ops-user-search", state.user_search_query, "按邮箱、显示名或 UUID 过滤用户…", false)), child(list_v), child(approvals_v))
}

fn issue_recovery_for_user(state: OpsConsoleState, user_id: String) -> bool {
    let (ticket, reason) = (
        state.action_ticket_id.get().trim().to_string(),
        state.action_reason.get().trim().to_string(),
    );
    if ticket.is_empty() || reason.is_empty() {
        state.show_toast(
            "签发 0032 救援令牌必须填写工单号与核验说明",
            OpsToastTone::Warning,
        );
        return false;
    }
    let new_email =
        Some(state.recovery_new_email.get().trim().to_string()).filter(|s| !s.is_empty());
    let body = to_val(OpsIssueRecoveryRequest {
        new_email,
        send_email: true,
        ticket_id: ticket,
        reason,
    });
    let path = format!("/ops/v1/users/{user_id}/recovery-token");
    spawn(async move {
        match state.req_json("POST", &path, body).await {
            Ok(val) => {
                state.recovery_new_email.set(String::new());
                if val.get("requires_approval").and_then(Value::as_bool) == Some(true)
                    || val.get("status").and_then(Value::as_str) == Some("pending")
                {
                    state.show_toast(
                        "邮箱换绑救援申请已提交，等待第二名管理员复核批准",
                        OpsToastTone::Warning,
                    );
                } else {
                    state.show_toast(
                        "一次性 0032 账户救援邮件已进入投递队列（令牌不经后台回显）",
                        OpsToastTone::Success,
                    );
                }
                state.refresh_active_route();
            }
            Err(e) => state.report_err(e),
        }
    });
    true
}

fn render_abuse_box(state: OpsConsoleState, hits: Vec<OpsAbuseHitItem>) -> View {
    let hdr = txt_sb(
        format!("高频风控命中 (abuse_hits: {})", hits.len()),
        T::SUBHEAD,
        P::ink(),
    );
    let mut b = subtle_box(12.0, 6.0).child(hdr);
    if hits.is_empty() {
        return b.child(txt("当前无异常限流命中", T::CAPTION, P::ink3()));
    }
    for h in hits.into_iter().take(15) {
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
            Some(ip) => danger_btn(&format!("btn-block-hit-{ip}"), "封禁 IP", move || {
                let pl = to_val(OpsBlockIpRequest {
                    ip: ip.clone(),
                    reason: "风控高频触发封禁".into(),
                });
                confirm!(state, true, "POST", "/ops/v1/security/block-ip", pl;
                    "确认封禁异常来源 IP", format!("将永久拦截来自 {ip} 的所有 API 与 WebSocket 访问。"), "确认封禁", "已封禁命中 IP");
            }),
            None => view(),
        };
        b = b.child(st!(row!(8.0; mono(format!("{sc} · {sbj} · {} hits", h.hits_429), T::CAPTION, P::ink()), act); justify_between, py(px(4.0))));
    }
    b
}

fn render_hooks_box(state: OpsConsoleState, hooks: Vec<Value>) -> View {
    let hdr = txt_sb(
        format!("活跃 Incoming Webhooks ({})", hooks.len()),
        T::SUBHEAD,
        P::ink(),
    );
    let mut b = subtle_box(12.0, 6.0).child(hdr);
    if hooks.is_empty() {
        return b.child(txt("当前无活跃 Webhook", T::CAPTION, P::ink3()));
    }
    for wh in hooks.into_iter().take(15) {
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
            danger_btn(&format!("btn-revoke-wh-{wid}"), "紧急吊销", move || {
                confirm!(state, true, "POST", format!("/ops/v1/webhooks/{rid}/revoke"), json!({});
                    "确认紧急吊销 Webhook", format!("吊销 Webhook {rid} 后所有推送将立即 401 失效。"), "确认吊销", "已紧急吊销该 Webhook");
            })
        } else {
            view()
        };
        b = b.child(
            st!(row!(8.0; txt(lbl, T::CAPTION, P::ink()), act); justify_between, py(px(4.0))),
        );
    }
    b
}

pub fn render_security_ops(state: OpsConsoleState) -> View {
    let btns = perm_when(state, "security", move || {
        let blk = danger_btn("btnBlockIp", "加入全局黑名单", move || {
            let ip = state.block_ip_input.get().trim().to_string();
            if ip.is_empty() {
                return state.show_toast("请输入合法 IP 或 CIDR", OpsToastTone::Warning);
            }
            let pl = to_val(OpsBlockIpRequest {
                ip: ip.clone(),
                reason: state.action_reason.get(),
            });
            state.block_ip_input.set(String::new());
            confirm!(state, true, "POST", "/ops/v1/security/block-ip", pl;
                "确认封禁目标 IP / CIDR", format!("将永久拦截来自 {ip} 的所有 API 与 WebSocket 访问。"), "确认封禁", "已将目标 IP 加入全局黑名单");
        });
        wrap!(8.0; blk, dynamic(move || pri_btn(state, "btnRunGc", "执行存储租约 GC", move || run_gc_request(state))))
    });
    let top = st!(view(); flex_row, flex_wrap, items_end, gap(px(8.0)),
        child(fld("封禁 IP / CIDR", "ops-block-ip", state.block_ip_input, "203.0.113.42 或 198.51.100.0/24")), child(btns));
    let body = dynamic(move || {
        let sec = state.security.get().unwrap_or_default();
        let l_hdr = txt_sb(
            format!(
                "最近存储租约与上传状态 (storage_leases: {})",
                sec.storage_leases.len()
            ),
            T::SUBHEAD,
            P::ink(),
        );
        let leases = sec.storage_leases.into_iter().take(15).fold(subtle_box(12.0, 6.0).child(l_hdr), |b, l| {
            let ws = l.get("workspace_name").and_then(Value::as_str).unwrap_or("-");
            let mime = l.get("mime").and_then(Value::as_str).unwrap_or("-");
            let sz = l.get("size").and_then(Value::as_i64).unwrap_or(0);
            let st = l.get("state").and_then(Value::as_str).unwrap_or("committed");
            b.child(st!(row!(8.0; mono(format!("{ws} · {mime} · {}", fmt_bytes(sz)), T::MICRO, P::ink2()), oarchat_badge(st.to_string(), st == "stale_lease")); justify_between, py(px(3.0))))
        });
        col!(12.0; render_abuse_box(state, sec.abuse_hits), render_hooks_box(state, sec.active_webhooks), leases)
    });
    st!(ops_page("安全风控、Webhook 应急吊销与存储租约 GC", "实时展示 abuse_hits、活跃 Webhook 与孤儿上传租约；支持一键封禁 IP 与执行存储 GC", 14.0); child(top), child(body))
}

pub fn run_gc_request(state: OpsConsoleState) {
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
                let msg = toast_for_storage_gc(&out);
                state.show_toast(msg.text, msg.tone);
                state.refresh_active_route();
            }
            Err(e) => state.report_err(e),
        }
    });
}

fn render_operator_row(state: OpsConsoleState, op: &OperatorInfo) -> View {
    let deact = op.deactivated_at.is_some();
    let nr = match op.role.as_str() {
        "owner" => "sre",
        "sre" => "support",
        "support" => "auditor",
        _ => "owner",
    };
    let mut acts = ui_row(6.0).child(oarchat_badge(op.role.to_ascii_uppercase(), deact));
    if state.has_perm("staff") {
        let (idr, emr) = (op.id.clone(), op.email.clone());
        let (idd, emd) = (op.id.clone(), op.email.clone());
        let on_role = move || {
            let pl = to_val(OpsPatchOperatorRequest {
                role: Some(nr.into()),
                deactivated: None,
            });
            confirm!(state, true, "PATCH", format!("/ops/v1/operators/{idr}"), pl;
                format!("确认变更运维员角色为 {nr}"), format!("将修改 {emr} 的 RBAC 角色为 {nr}。"), "确认变更", "运维员角色已通过 PATCH 更新");
        };
        let on_tog = move || {
            let (bv, ep) = (
                to_val(OpsPatchOperatorRequest {
                    role: None,
                    deactivated: Some(!deact),
                }),
                format!("/ops/v1/operators/{idd}"),
            );
            if deact {
                mut_info(state, "PATCH", &ep, bv, "运维员账号已重新启用");
            } else {
                confirm!(state, true, "PATCH", ep, bv;
                    "确认停用官方运维员", format!("停用后 {emd} 将立即失去 Ops Console 登录与审计权限。"), "确认停用", "运维员账号已停用");
            }
        };
        let (rid, tid) = (
            format!("btn-op-role-{}", op.id),
            format!("btn-op-toggle-{}", op.id),
        );
        let (tl, tv) = if deact {
            ("重新启用", V::Secondary)
        } else {
            ("停用", V::Danger)
        };
        acts = st!(acts; child(sec_btn(&rid, format!("切换为 {nr}"), on_role)), child(btn(&tid, tl, tv, on_tog)));
    }
    let info = col!(2.0; txt_m(format!("{} ({})", op.display_name, op.email), T::CAPTION, P::ink()),
        mono(format!("角色: {} · 最近登录 IP: {}", op.role, op.last_login_ip.as_deref().unwrap_or("-")), T::MICRO, P::ink3()));
    st!(row!(8.0; info, acts); test_id(&format!("ops-operator-row-{}", op.id)), px(px(12.0)), py(px(10.0)), border_b_1, border_color(P::line()), justify_between)
}

fn render_audit_row(state: OpsConsoleState, e: &OpsAuditLogItem) -> View {
    let p = serde_json::to_string_pretty(e).unwrap_or_default();
    let ts = e
        .created_at
        .get(..19)
        .unwrap_or(&e.created_at)
        .replace('T', " ");
    let r = ops_tr("", 9.0, move || {
        state
            .active_drawer
            .set(Some(OpsDrawer::AuditJson(p.clone())))
    });
    st!(r; child(mono(format!("{} [{}]", e.action, e.ticket_id), T::MICRO, P::accent()).w(px(200.0))),
        child(txt(e.operator_email.clone(), T::MICRO, P::ink2()).w(px(160.0))),
        child(txt(format!("{} — {}", e.target_id, e.reason), T::MICRO, P::ink()).flex_1()),
        child(mono(ts, T::MICRO, P::ink3()).w(px(150.0))))
}

fn license_status_pill(status: &str, tier: &str, air_gapped: bool) -> View {
    let (label, bg, fg, bd) = match status {
        "valid" => match tier {
            "self_hosted_business" => (
                "Business 商业授权有效",
                P::green_soft(),
                P::green(),
                P::line(),
            ),
            "push_relay_addon" => (
                "官方推送中继扩容包有效",
                P::green_soft(),
                P::green(),
                P::line(),
            ),
            _ => ("Pro 商业授权有效", P::green_soft(), P::green(), P::line()),
        },
        "grace_period" => (
            "14 天宽限期中",
            P::amber_soft(),
            P::amber_text(),
            P::amber_border(),
        ),
        "expired_fallback_community" => (
            "已过期 · 平滑回退 Community",
            P::subtle(),
            P::ink2(),
            P::line_strong(),
        ),
        _ => ("Community (AGPLv3)", P::subtle(), P::ink2(), P::line()),
    };
    let main_pill = st!(view(); px(px(10.0)), py(px(4.0)), rounded(px(R::FULL)), bg(bg), border_1, border_color(bd),
        child(txt_sb(label.to_string(), T::MICRO, fg)));
    if air_gapped {
        let ag = st!(view(); px(px(10.0)), py(px(4.0)), rounded(px(R::FULL)), bg(P::accent_soft()), border_1, border_color(P::accent_border()),
            child(txt_sb("纯内网气隙离线 (Air-Gapped)".to_string(), T::MICRO, P::accent())));
        row!(6.0; main_pill, ag)
    } else {
        main_pill
    }
}

fn cap_chip(label: &str, active: bool) -> View {
    let (bg, fg, bd, mark) = if active {
        (P::surface(), P::ink(), P::selection_border(), "✓")
    } else {
        (P::subtle(), P::ink3(), P::line(), "·")
    };
    st!(row!(6.0; txt_sb(mark.to_string(), T::MICRO, if active { P::accent() } else { P::ink3() }), txt_m(label.to_string(), T::MICRO, fg));
        px(px(10.0)), py(px(6.0)), rounded(px(R::SM)), bg(bg), border_1, border_color(bd))
}

fn fmt_limit_num(limit: u64) -> String {
    if limit >= 500_000 {
        "500,000 次/月".into()
    } else if limit == 1_500 {
        "1,500 次/月".into()
    } else {
        format!("{limit} 次/月")
    }
}

pub fn render_license(state: OpsConsoleState) -> View {
    let body = dynamic(move || {
        let Some(panel) = state.license_panel.get() else {
            return ops_empty("正在加载离线商业授权状态与官方推送中继配额…");
        };
        let act = panel.active.clone();
        let tier_label = match act.effective_tier.as_str() {
            "self_hosted_business" => "Self-Hosted Business",
            "push_relay_addon" => "官方手机推送中继扩容包（500k/月）",
            "self_hosted_pro" => "Self-Hosted Pro",
            _ => "Community (AGPLv3)",
        };
        let source_label = match act.source.as_str() {
            "env_file" => "环境变量文件 (OARCHAT_LICENSE_FILE)",
            "env_key" => "环境变量密钥 (OARCHAT_LICENSE_KEY)",
            "db" => "运维后台数据库安装",
            _ => "未安装商业授权（AGPLv3 开源免费）",
        };
        let expiry_str = act
            .expires_at
            .as_deref()
            .map(|s| s.get(..10).unwrap_or(s).to_string())
            .unwrap_or_else(|| "永久有效".into());
        let expiry_hint = if act.in_grace_period {
            format!(
                "宽限期截至 {}",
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

        let kpis = wrap!(10.0;
            kpi_card("当前有效授权等级", tier_label.into(), source_label),
            kpi_card("ID-Only 推送中继月额度", fmt_limit_num(act.capabilities.push_relay_monthly_limit), "UTC 自然月自动重置"),
            kpi_card("授权有效期", expiry_str, &expiry_hint),
            kpi_card("客户 / 实例标识", act.customer_name.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "AGPLv3 Self-Hosted".into()), act.instance_id.as_deref().unwrap_or("*"))
        );

        let caps = wrap!(8.0;
            cap_chip("官方 ID-Only 推送中继 50 万/月", act.capabilities.push_relay_monthly_limit >= 500_000),
            cap_chip("单频道 Magic Link 外部访客", act.capabilities.magic_link_single_channel),
            cap_chip("多频道外部访客", act.capabilities.magic_link_multi_channel),
            cap_chip("ee/ 官方一键集成", act.capabilities.ee_integrations),
            cap_chip("SAML 2.0 / OIDC SSO + SCIM", act.capabilities.sso_scim),
            cap_chip("离职一键全令牌熔断", act.capabilities.offboarding_kill_switch),
            cap_chip("SIEM 审计流导出", act.capabilities.siem_audit_export),
            cap_chip("自定义白标登录页", act.capabilities.white_label_login),
            cap_chip("纯内网气隙离线授权", act.capabilities.air_gapped_offline)
        );

        let mut hero = st!(subtle_box(16.0, 12.0);
            child(row!(10.0; txt_sb("当前实例离线验签状态 (Ed25519 · 零外网回传)", T::SUBHEAD, P::ink()), license_status_pill(&act.status, &act.effective_tier, act.air_gapped)).justify_between()),
            child(kpis),
            child(caps)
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
        if let Some(ref err) = act.verify_error {
            hero = hero.child(st!(view(); p(px(10.0)), rounded(px(R::SM)), bg(P::amber_soft()), border_1, border_color(P::amber_border()),
                child(txt(format!("授权验签异常（已安全回退 Community，数据未受影响）：{err}"), T::MICRO, P::amber_text()))));
        }

        // Push relay quota & Apple 4.5.4 compliant admin notice strip
        let relay_info = format!(
            "当前推送派发模式：{} · 中继地址：{} · 实例标识：{}",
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
            },
        );
        let mut relay_box = st!(subtle_box(14.0, 8.0);
            child(txt_sb("官方 ID-Only 推送中继与免费社区推送状态", T::SUBHEAD, P::ink())),
            child(mono(relay_info, T::MICRO, P::ink2()))
        );
        if let Some(ref notice) = panel.latest_relay_notice {
            let warn_txt = format!(
                "本月 ({}) 官方 ID-Only 推送中继免费额度已达上限（{} / {} 次），重置时间：{}。成员登录、实时聊天、浏览器 VAPID Web Push 与 Android UnifiedPush（ntfy）均不受任何影响。",
                notice.year_month,
                notice.used_count,
                notice.limit_count,
                notice.reset_at.as_deref().unwrap_or("下个 UTC 自然月 1 日"),
            );
            relay_box = relay_box.child(st!(view(); p(px(10.0)), rounded(px(R::SM)), bg(P::amber_soft()), border_1, border_color(P::amber_border()),
                child(txt(warn_txt, T::CAPTION, P::amber_text()).line_height(px(19.0)))));
        }

        // Self-hosted install / remove card
        let can_cfg = state.has_perm("cfg");
        let install_card = if can_cfg {
            let on_install = move || {
                let blob = state.license_install_blob_input.get().trim().to_string();
                if blob.is_empty() {
                    return state
                        .show_toast("请先粘贴 .oar-license 授权文本", OpsToastTone::Warning);
                }
                state.mutate(
                    "POST",
                    "/ops/v1/license",
                    to_val(OpsInstallLicenseRequest {
                        license_blob: blob,
                        ticket_id: state.config_ticket_id.get(),
                        reason: "运维后台导入 .oar-license 商业授权".into(),
                    }),
                    "离线商业授权已通过 Ed25519 验签并激活",
                    OpsToastTone::Success,
                    Some(state.license_install_blob_input),
                );
            };
            let on_remove = move || {
                confirm!(state, true, "DELETE", "/ops/v1/license", json!({});
                    "确认移除已安装的 .oar-license？",
                    "移除后实例将平滑回退至 AGPLv3 Community，绝不会锁定或删除任何频道、消息、附件与数据导出能力。",
                    "确认移除",
                    "已移除商业授权并平滑回退至 AGPLv3 Community");
            };
            let btns = wrap!(8.0;
                dynamic(move || pri_btn(state, "btnInstallLicense", "离线验签并激活授权", on_install)),
                danger_btn("btnRemoveLicense", "移除后台安装的授权", on_remove)
            );
            st!(subtle_box(14.0, 10.0);
                child(txt_sb("导入 / 更新 .oar-license 商业授权（100% 本地离线验签）", T::SUBHEAD, P::ink())),
                child(txt("支持粘贴完整 OARLIC1.<payload>.<signature> 字符串或含注释的 .oar-license 文件内容；也可直接通过环境变量 OARCHAT_LICENSE_FILE 挂载以适配纯内网气隙环境。", T::CAPTION, P::ink2()).line_height(px(19.0))),
                child(fld("商业授权文本 (.oar-license)", "ops-license-blob-input", state.license_install_blob_input, "OARLIC1....")),
                child(btns)
            )
        } else {
            view()
        };

        let mut page_col = ui_col(14.0)
            .child(hero)
            .child(relay_box)
            .child(install_card);

        // Official issuance section (visible when official signing key configured)
        if can_cfg && panel.can_issue {
            let on_issue = move || {
                let name = state.license_issue_customer_name.get().trim().to_string();
                let email = state.license_issue_customer_email.get().trim().to_string();
                if name.is_empty() || email.is_empty() {
                    return state.show_toast("请填写客户名称与客户邮箱", OpsToastTone::Warning);
                }
                let days = state
                    .license_issue_days
                    .get()
                    .trim()
                    .parse::<i64>()
                    .unwrap_or(365)
                    .clamp(1, 3650);
                let req = OpsIssueLicenseRequest {
                    tier: state.license_issue_tier.get().trim().to_string(),
                    instance_id: state.license_issue_instance_id.get().trim().to_string(),
                    customer_name: name,
                    customer_email: email,
                    duration_days: Some(days),
                    grace_days: Some(14),
                    air_gapped: state.license_issue_air_gapped.get(),
                    order_id: None,
                    ticket_id: state.config_ticket_id.get(),
                    reason: "官方管理员签发 .oar-license".into(),
                };
                state.mutate(
                    "POST",
                    "/ops/v1/license/issue",
                    to_val(&req),
                    "已签发新的 Ed25519 .oar-license 商业授权",
                    OpsToastTone::Success,
                    None,
                );
            };
            let form_fields = flds!(10.0;
                ("授权等级 (push_relay_addon | self_hosted_pro | self_hosted_business)", "ops-lic-tier", state.license_issue_tier, "push_relay_addon"),
                ("绑定实例 ID（留空或 * 表示不限）", "ops-lic-inst", state.license_issue_instance_id, "*"),
                ("客户 / 团队名称", "ops-lic-cname", state.license_issue_customer_name, "Acme Corp"),
                ("客户邮箱", "ops-lic-cemail", state.license_issue_customer_email, "ops@acme.dev"),
                ("有效天数 (默认 365)", "ops-lic-days", state.license_issue_days, "365"),
            );
            let issue_card = st!(subtle_box(14.0, 10.0);
                child(txt_sb("官方侧：签发新的 .oar-license (Ed25519)", T::SUBHEAD, P::ink())),
                child(form_fields),
                child(toggle_row("允许纯内网气隙离线模式 (air_gapped)", "ops-lic-airgapped", state.license_issue_air_gapped)),
                child(sec_btn("btnIssueLicense", "签发 .oar-license", on_issue))
            );
            page_col = page_col.child(issue_card);
        }

        if !panel.issued_licenses.is_empty() {
            let hdr_t = ops_table(&[
                ("级别 / 客户", 0.0),
                ("JTI / 订单", 180.0),
                ("有效期", 110.0),
                ("状态", 100.0),
                ("操作", 180.0),
            ]);
            let table = panel.issued_licenses.iter().fold(hdr_t, |acc, item| {
                let blob_copy = item.license_blob.clone();
                let jti_rev = item.jti.clone();
                let revoked = item.revoked_at.is_some();
                let exp = item.expires_at.get(..10).unwrap_or(&item.expires_at).to_string();
                let short_jti = item.jti.get(..12).unwrap_or(&item.jti).to_string();
                let mut acts = ui_row(6.0).w(px(180.0));
                if !blob_copy.is_empty() {
                    acts = acts.child(sec_btn(&format!("btnCopyLic-{short_jti}"), "复制密钥", move || {
                        copy_with_toast(state, blob_copy.clone(), "已复制 .oar-license 密钥", "复制失败");
                    }));
                }
                if can_cfg && !revoked {
                    acts = acts.child(danger_btn(&format!("btnRevokeLic-{short_jti}"), "吊销", move || {
                        state.license_revoke_reason_input.set(String::new());
                        state.pending_revoke_jti.set(Some(jti_rev.clone()));
                    }));
                }
                let row_v = st!(ui_row(10.0); px(px(12.0)), py(px(10.0)), border_b_1, border_color(P::line()),
                    child(col!(2.0; txt_m(format!("{} · {}", item.tier, item.customer_name), T::CAPTION, P::ink()), txt(item.customer_email.clone(), T::MICRO, P::ink3())).flex_1()),
                    child(mono(format!("{short_jti}… {}", item.order_id.as_deref().unwrap_or("")), T::MICRO, P::ink2()).w(px(180.0))),
                    child(mono(exp, T::MICRO, P::ink2()).w(px(110.0))),
                    child(oarchat_badge(if revoked { "已吊销" } else { "有效" }, false).w(px(100.0))),
                    child(acts)
                );
                acc.child(row_v)
            });
            page_col = page_col
                .child(col!(8.0; txt_sb("已签发自托管商业授权记录", T::SUBHEAD, P::ink()), table));
        }

        if !panel.revoked_jtis.is_empty() {
            let hdr_r = ops_table(&[
                ("吊销 JTI", 260.0),
                ("原因", 0.0),
                ("推送中继同步状态", 180.0),
            ]);
            let rtable = panel.revoked_jtis.iter().fold(hdr_r, |acc, r| {
                let sync_lbl = r
                    .synced_to_relay_at
                    .as_deref()
                    .map(|s| format!("已同步 {}", s.get(..16).unwrap_or(s)))
                    .unwrap_or_else(|| "仅本地黑名单".into());
                acc.child(st!(ui_row(10.0); px(px(12.0)), py(px(9.0)), border_b_1, border_color(P::line()),
                    child(mono(r.jti.clone(), T::MICRO, P::red()).w(px(260.0))),
                    child(txt(r.reason.clone(), T::CAPTION, P::ink()).flex_1()),
                    child(mono(sync_lbl, T::MICRO, P::ink3()).w(px(180.0)))
                ))
            });
            page_col = page_col.child(
                col!(8.0; txt_sb("退款 / 拒付 JTI 吊销黑名单", T::SUBHEAD, P::ink()), rtable),
            );
        }

        page_col
    });

    st!(ops_page("离线商业授权与 ID-Only 推送中继", "管理 AGPLv3 免费 1,500 条/月与可选 $9/月官方 ID-Only 推送中继扩容包（.oar-license 本地离线验签、14 天宽限平滑回退与 JTI 吊销同步）", 14.0);
        child(body))
}

pub fn render_staff_admins(state: OpsConsoleState) -> View {
    let ops_v = perm_when(state, "staff_read", move || {
        view().child(dynamic(move || {
            state.operators.with(|ops| {
                let hdr = st!(view(); px(px(12.0)), py(px(8.0)), bg(P::subtle()), border_b_1, border_color(P::line()),
                    child(txt_sb(format!("官方运维团队 ({} 人)", ops.len()), T::SUBHEAD, P::ink())));
                let sh = st!(view(); flex_col, rounded(px(R::MD)), border_1, border_color(P::line()), overflow_hidden, child(hdr));
                ops.iter().fold(sh, |acc, op| acc.child(render_operator_row(state, op)))
            })
        }))
    });
    let on_create = move || {
        let req = OpsCreateOperatorRequest {
            email: state.new_operator_email.get().trim().to_string(),
            display_name: state.new_operator_name.get().trim().to_string(),
            password: state.new_operator_password.get(),
            role: state.new_operator_role.get().trim().to_string(),
        };
        if req.email.is_empty() || req.display_name.is_empty() || req.password.len() < 8 {
            return state.show_toast("请填写邮箱、姓名和至少 8 位初始密码", OpsToastTone::Warning);
        }
        mut_ok(
            state,
            "POST",
            "/ops/v1/operators",
            to_val(&req),
            "已创建新运维员账号",
        );
        for s in [
            state.new_operator_email,
            state.new_operator_name,
            state.new_operator_password,
        ] {
            s.set(String::new());
        }
    };
    let create_v = perm_when(state, "staff", move || {
        let inputs = wrap!(8.0;
            fld("管理员邮箱", "ops-new-op-email", state.new_operator_email, "sre@oarchat.com"),
            fld("显示名称", "ops-new-op-name", state.new_operator_name, "SRE Engineer"),
            sec_fld("初始密码（至少 8 位）", "ops-new-op-password", state.new_operator_password, "输入初始密码…"),
            fld("角色 (owner | sre | support | auditor)", "ops-new-op-role", state.new_operator_role, "sre"));
        let cbtn =
            dynamic(move || pri_btn(state, "btnCreateOperator", "创建运维员账号", on_create));
        st!(subtle_box(14.0, 10.0); child(txt_sb("新增官方运维员 (POST /ops/v1/operators)", T::SUBHEAD, P::ink())), child(inputs), child(cbtn))
    });
    let logs_v = dynamic(move || {
        state.audit_logs.with(|logs| {
            let t = ops_table(&[
                ("动作 / 工单", 200.0),
                ("操作员", 160.0),
                ("目标 / 说明", 0.0),
                ("时间", 150.0),
            ]);
            if logs.is_empty() {
                t.child(ops_empty("暂无运维审计日志"))
            } else {
                logs.iter()
                    .take(50)
                    .fold(t, |acc, e| acc.child(render_audit_row(state, e)))
            }
        })
    });
    st!(ops_page("官方运维人员与不可变审计日志", "管理内部 RBAC 运维人员账号、绑定 TOTP MFA，并检视全部带工单号的不可变审计记录", 14.0);
        child(render_mfa_box(state, false)), child(ops_v), child(create_v), child(logs_v))
}

pub fn render_cmd_palette(state: OpsConsoleState) -> View {
    let list_v = dynamic(move || {
        let q = state.cmd_query.get().trim().to_lowercase();
        let mut list = ui_col(4.0);
        for route in OpsRoute::ALL {
            if !state.has_perm(route.read_perm()) {
                continue;
            }
            let lbl = format!("跳转 · {} ({})", route.label(), route.path());
            if q.is_empty() || lbl.to_lowercase().contains(&q) {
                let r = ui_pressable("", move || {
                    state.cmd_palette_open.set(false);
                    state.navigate(route);
                });
                list = list.child(st!(r; px(px(10.0)), py(px(8.0)), rounded(px(R::SM)), bg(P::subtle()), hover(|s| s.bg(P::well())), child(txt(lbl, T::CAPTION, P::ink()))));
            }
        }
        let acts: [(&str, &str, Option<&str>); 5] = [
            ("refresh", "执行 · 刷新当前运维视图数据", None),
            ("gc", "执行 · 立即运行存储孤儿租约 GC", Some("security")),
            ("drain", "执行 · 切换全站维护排空广播开关", Some("drain")),
            ("mail", "执行 · 立即探测邮件通道连通性", Some("cfg")),
            ("theme", "执行 · 切换深色 / 浅色外观", None),
        ];
        for (aid, lbl, perm) in acts {
            if perm.is_some_and(|p| !state.has_perm(p))
                || (!q.is_empty() && !lbl.to_lowercase().contains(&q) && !aid.contains(&q))
            {
                continue;
            }
            let r = ui_pressable(&format!("ops-cmd-act-{aid}"), move || {
                state.cmd_palette_open.set(false);
                match aid {
                    "refresh" => state.refresh_with_feedback(),
                    "gc" => state.run_storage_gc(),
                    "drain" => state.set_maintenance_drain_mode(!state.maintenance_active.get()),
                    "mail" => state.run_mail_probe(),
                    "theme" => state.toggle_theme(),
                    _ => {}
                }
            });
            list = list.child(st!(r; px(px(10.0)), py(px(8.0)), rounded(px(R::SM)), bg(P::accent_soft()), hover(|s| s.opacity(0.88)), child(txt_m(lbl.to_string(), T::CAPTION, P::accent()))));
        }
        list
    });
    let scrim = st!(view(); test_id("ops-cmd-palette-scrim"), absolute, inset_0, bg(P::backdrop()), on_press(move |_: &()| state.cmd_palette_open.set(false)));
    let card = st!(col!(10.0; inp("ops-cmd-input", state.cmd_query, "⌘K 搜索运维视图或执行快捷命令（刷新 / GC / 维护广播 / 主题）…", false), list_v);
        relative, w(px(540.0)), max_w(px(540.0)), p(px(16.0)), rounded(px(R::LG)), bg(P::surface()), border_1, border_color(P::line_strong()));
    st!(view(); test_id("ops-cmd-palette-overlay"), absolute, inset_0, items_center, justify_start, pt(px(80.0)), child(scrim), child(card))
}

fn render_tenant_drawer(state: OpsConsoleState, ws: OpsWorkspaceItem) -> View {
    let (ws_id, ws_name, susp, is_sponsored) = (
        ws.id.clone(),
        ws.name.clone(),
        ws.status == "suspended",
        ws.lifecycle_status == "sponsored",
    );
    let sb = format!(
        "{} / {}",
        fmt_bytes(ws.storage_bytes),
        fmt_bytes(ws.storage_quota_bytes)
    );
    let mut meta_lines = vec![
        format!("ID: {}", ws.id),
        format!("所有者: {}", ws.owner_email),
        format!(
            "套餐: {} · 生命周期: {} · 成员: {} · 30d 消息: {}",
            ws.plan_tier, ws.lifecycle_status, ws.active_members, ws.msg_30d
        ),
        format!("存储: {sb}（扩容包: +{}）", ws.extra_storage_packs),
        format!("单文件上限: {}", fmt_bytes(ws.max_upload_bytes)),
    ];
    if let Some(ref ts) = ws.trial_ends_at {
        meta_lines.push(format!("试用截止: {ts}"));
    }
    if let Some(ref ts) = ws.grace_ends_at {
        meta_lines.push(format!("宽限截止: {ts}"));
    }
    if let Some(ref ts) = ws.frozen_at {
        meta_lines.push(format!("只读冻结时间: {ts}"));
    }
    if let Some(ref ts) = ws.storage_cleaned_at {
        meta_lines.push(format!("90d 存储清理完成: {ts}"));
    }
    if let Some(ref rsn) = ws.sponsored_reason {
        meta_lines.push(format!("公益赞助审核备注: {rsn}"));
    }
    let meta = meta_lines.join("\n");
    let btns = perm_when(state, "ws", move || {
        let rid = ws_id.clone();
        let sid = ws_id.clone();
        let sname = ws_name.clone();
        wrap!(8.0;
        btn("drawerBtnSaveQuota", "更新配额 (PUT)", V::Primary, move || if submit_workspace_quota_update(state, false) { state.active_drawer.set(None); }),
        sec_btn("drawerBtnResetQuota", "恢复套餐默认", move || if submit_workspace_quota_update(state, true) { state.active_drawer.set(None); }),
        sec_btn("drawerBtnToggleSponsor", if is_sponsored { "取消公益赞助云" } else { "设为公益赞助云" }, move || {
            state.active_drawer.set(None);
            state.sponsor_reason_input.set(String::new());
            state.pending_sponsor.set(Some(PendingSponsor {
                ws_id: sid.clone(),
                ws_name: sname.clone(),
                target_sponsored: !is_sponsored,
            }));
        }),
        btn("drawerBtnToggleSuspend", if susp { "解冻工作区" } else { "冻结工作区" }, if susp { V::Secondary } else { V::Danger }, move || {
            state.active_drawer.set(None);
            queue_workspace_suspend(state, !susp);
        }),
        danger_btn("drawerBtnRevokeWsHooks", "吊销全部 Webhooks", move || {
            state.active_drawer.set(None);
            let pl = json!({ "ticket_id": state.action_ticket_id.get(), "reason": state.action_reason.get() });
            confirm!(state, true, "POST", format!("/ops/v1/workspaces/{rid}/revoke-webhooks"), pl;
                "确认吊销工作区全部 Webhooks", format!("将立即吊销工作区 {rid} 下所有 Webhook。"), "确认吊销", "已吊销工作区全部 Webhooks");
        }))
    });
    let hdr_row = row!(8.0;
        txt_sb(format!("{} ({})", ws.name, ws.slug), T::TITLE, P::ink()),
        lifecycle_badge(&ws.lifecycle_status)
    );
    col!(12.0; hdr_row, mono(meta, T::MICRO, P::ink2()),
        fld("套餐等级 (free | team | business | enterprise)", "drawer-ws-plan", state.target_plan_tier, "team"),
        fld("基础存储覆盖 GB（不含扩容包，留空不修改）", "drawer-ws-quota-gb", state.target_quota_gb, "留空保持原覆盖"),
        fld("单文件大小上限覆盖 MB（留空不修改）", "drawer-ws-max-upload-mb", state.target_max_upload_mb, "留空保持原覆盖"),
        fld("工单号 (ticket_id)", "drawer-ws-ticket", state.action_ticket_id, "OPS-TICKET"),
        fld("操作原因 (reason)", "drawer-ws-reason", state.action_reason, "原因说明"), btns)
}

fn render_user_drawer(state: OpsConsoleState, u: OpsUserItem) -> View {
    let (uid, deact) = (u.id.clone(), u.deactivated_at.is_some());
    let meta = format!(
        "ID: {}\n认证方式: {} · 已验证邮箱: {} · 重置锁定: {} · 工作区数: {}",
        u.id, u.auth_kind, u.email_verified, u.email_reset_blocked, u.workspace_count
    );
    let btns = perm_when(state, "user", move || {
        let (u1, u2, u3) = (uid.clone(), uid.clone(), uid.clone());
        wrap!(8.0;
        btn("drawerBtnIssueRecovery", "签发 0032 救援令牌", V::Primary, move || if issue_recovery_for_user(state, u1.clone()) { state.active_drawer.set(None); }),
        sec_btn("drawerBtnRevokeSessions", "吊销全部登录会话", move || {
            state.active_drawer.set(None);
            confirm!(state, true, "POST", format!("/ops/v1/users/{u2}/revoke-sessions"), json!({});
                "确认强制吊销全部设备会话", "该用户的所有桌面、移动与 Web 登录态将被立即撤销并强制重新认证。", "确认吊销", "已强制吊销该用户全部设备会话");
        }),
        btn("drawerBtnToggleDeact", if deact { "重新启用账号" } else { "停用账号" }, if deact { V::Secondary } else { V::Danger }, move || {
            let bv = to_val(OpsUserDeactivationRequest { deactivated: !deact, ticket_id: state.action_ticket_id.get(), reason: state.action_reason.get() });
            let ep = format!("/ops/v1/users/{u3}/deactivation");
            state.active_drawer.set(None);
            if deact { mut_info(state, "POST", &ep, bv, "用户账号已重新启用"); }
            else {
                confirm!(state, true, "POST", ep, bv;
                    "确认停用用户账号", "停用后该用户将被强制下线且无法登录任何工作区，直到管理员重新启用。", "确认停用", "用户账号已停用");
            }
        }))
    });
    col!(12.0; txt_sb(format!("{} ({})", u.display_name, u.email), T::TITLE, P::ink()), mono(meta, T::MICRO, P::ink2()),
        fld("客服核验工单号 (必填 ticket_id)", "drawer-user-ticket", state.action_ticket_id, "SUPPORT-2026-001"),
        fld("核验说明 (必填 reason)", "drawer-user-reason", state.action_reason, "已核验身份并批准账户救援"),
        fld("可选：换绑新邮箱 (new_email)", "drawer-user-new-email", state.recovery_new_email, "留空则保持原邮箱"), btns)
}

pub fn render_ops_drawer(state: OpsConsoleState) -> View {
    let Some(drawer) = state.active_drawer.get() else {
        return view();
    };
    let (title, body): (&str, View) = match drawer {
        OpsDrawer::Tenant(ws) => ("租户工作区详情与操作", render_tenant_drawer(state, *ws)),
        OpsDrawer::User(u) => ("全局用户详情与 0032 救援操作", render_user_drawer(state, u)),
        OpsDrawer::AuditJson(raw) => {
            let c = raw.clone();
            let b = col!(10.0; mono(raw, 12.0, P::ink()), sec_btn("btnCopyDrawerJson", "复制 JSON", move || {
                copy_with_toast(state, c.clone(), "审计 JSON 已复制到剪贴板", "剪贴板写入被拒绝，请手动复制");
            }));
            ("不可变审计日志 JSON 详情", b)
        }
    };
    let scrim = st!(view(); test_id("ops-drawer-scrim"), absolute, inset_0, bg(P::backdrop()), on_press(move |_: &()| state.active_drawer.set(None)));
    let hdr = st!(row!(8.0; txt_sb(title, T::SUBHEAD, P::ink()), btn("btnCloseDrawer", "关闭", V::Ghost, move || state.active_drawer.set(None)));
        h(px(52.0)), px(px(16.0)), border_b_1, border_color(P::line()), justify_between);
    let panel = st!(view(); relative, w(px(520.0)), max_w(px(520.0)), h_full, bg(P::surface()),
        border_l_1, border_color(P::line_strong()), flex_col, child(hdr), child(scroll().flex_1().bounces(false).p(px(16.0)).child(body)));
    st!(view(); test_id("ops-drawer-overlay"), absolute, inset_0, flex_row, justify_end, child(scrim), child(panel))
}
