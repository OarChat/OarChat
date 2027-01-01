//! Redesigned Master-Detail 11-Domain Dynamic Config Center (`apps/ops_console`).
//! Implements grouped domain rail, search, segmented enum controls, native switches,
//! secret-status badges, domain-scoped probes, and revision history / rollback.

use crate::api::*;
use crate::kit::*;
use crate::{
    OpsConsoleState, OpsDrawer, PendingConfirm, format_soft_deleted_purge_days,
    parse_soft_deleted_purge_days,
};
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon, ViewportProfile,
    oarchat_action_button, tide_icon, ui_col, ui_pressable, ui_row,
};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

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
    Probe,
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
        ($id, $l, $ph, CfgOp::Probe)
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

cfg_domains! {
    "mail" => [
        str(mail_transport_input, "cfg-mail-transport", "投递通道", "log", "transport", false),
        str(unsaved_mail_from, "cfg-mail-from", "发件人地址", "OarChat <noreply@oarchat.com>", "mail_from", false),
        str(mail_resend_url_input, "cfg-mail-resend", "Resend API Endpoint", "https://api.resend.com/emails", "resend_api_url", false),
        str(mail_webhook_url_input, "cfg-mail-webhook-url", "Webhook 发信地址", "https://hooks.example.com/oarchat-mail", "webhook_url", false),
        int(i64, mail_verify_ttl_input, "cfg-mail-verify-ttl", "邮箱验证码有效期（分钟，3–60）", "15", "verify_ttl_minutes", 3, "邮箱验证码有效期 (verify_ttl_minutes)"),
        probe_to(mail_probe_to_input, "cfg-mail-probe-to", "探测测试收件人（不落库）", "owner@oarchat.com"),
        secret(secret_resend_api_key, "cfg-secret-resend", "Resend API Key", "re_...", "resend_api_key"),
    ];
    "auth" => [
        bool(auth_public_reg, "cfg-auth-public-reg", "允许公开自助注册", "public_registration"),
        int(i64, auth_access_ttl_mins, "cfg-auth-ttl", "Access Token 有效期（分钟）", "15", "access_token_ttl_minutes", 1, "Access Token TTL"),
        int(u64, auth_min_password, "cfg-auth-min-pw", "最短密码长度", "8", "min_password_chars", 6, "最短密码长度"),
    ];
    "oauth" => [
        bool(oauth_google_enabled, "cfg-oauth-google-en", "启用 Google OAuth 2.0 登录", "google_enabled"),
        str(oauth_google_client_id, "cfg-oauth-google-id", "Google Client ID", "xxx.apps.googleusercontent.com", "google_client_id", false),
        secret(secret_google_client_secret, "cfg-oauth-google-secret", "Google Client Secret", "GOCSPX-...", "google_client_secret"),
    ];
    "push" => [
        str(push_delivery_mode, "cfg-push-delivery-mode", "派发模式", "direct", "delivery_mode", false),
        str(push_relay_url, "cfg-push-relay-url", "官方 ID-Only 推送中继地址", "https://push.oarchat.com", "relay_url", false),
        str(push_relay_instance_id, "cfg-push-relay-inst", "自托管实例标识", "inst-eu-01", "relay_instance_id", false),
        secret(secret_push_relay_auth_secret, "cfg-secret-push-relay", "推送中继认证密钥", "relay-secret-...", "relay_auth_secret"),
        bool(push_vapid_enabled, "cfg-push-vapid-en", "启用免费浏览器 VAPID Web Push", "vapid_enabled"),
        str(push_vapid_subject, "cfg-push-vapid-subj", "VAPID Subject", "mailto:admin@oarchat.com", "vapid_subject", false),
        bool(push_unifiedpush_enabled, "cfg-push-up-en", "启用免费 Android UnifiedPush / ntfy", "unifiedpush_enabled"),
        bool(push_apns_enabled, "cfg-push-en", "启用直连 APNs 推送", "apns_enabled"),
        str(push_apns_env, "cfg-push-env", "APNs 环境", "auto", "apns_env", false),
        str(push_bundle_id, "cfg-push-bundle", "APNs Bundle ID", "com.oarchat.app", "apns_bundle_id", false),
        str(push_team_id, "cfg-push-team", "Apple Team ID", "TEAMID1234", "apns_team_id", false),
        str(push_apns_key_id, "cfg-push-key-id", "APNs Key ID", "KEYID12345", "apns_key_id", false),
        secret(secret_apns_p8_key, "cfg-secret-apns", "APNs .p8 私钥", "-----BEGIN PRIVATE KEY-----", "apns_p8_key"),
        bool(push_fcm_enabled, "cfg-push-fcm-en", "启用直连 Google FCM 推送", "fcm_enabled"),
        str(push_fcm_project_id, "cfg-push-fcm-project", "Firebase Project ID", "oarchat-example", "fcm_project_id", false),
        secret(secret_fcm_service_account_json, "cfg-secret-fcm", "Firebase Service Account JSON", "{\"type\":\"service_account\",...}", "fcm_service_account_json"),
    ];
    "storage" => [
        str(storage_backend, "cfg-storage-backend", "存储后端", "local", "backend", false),
        str(storage_endpoint, "cfg-storage-endpoint", "S3 / R2 Endpoint URL", "https://<account>.r2.cloudflarestorage.com", "endpoint", false),
        str(storage_access_key_id, "cfg-storage-access-key", "Access Key ID", "AKIA...", "access_key_id", false),
        str(storage_bucket, "cfg-storage-bucket", "存储桶名称", "oarchat-media", "bucket", false),
        str(storage_region, "cfg-storage-region", "区域 (Region)", "auto", "region", false),
        int(i64, storage_max_file_mb, "cfg-storage-maxmb", "全局单文件上限 (MB)", "512", "max_file_size_mb", 1, "单文件上限 MB"),
        secret(secret_s3_secret_access_key, "cfg-secret-s3", "S3 / R2 Secret Access Key", "SK...", "s3_secret_access_key"),
    ];
    "messaging" => [
        int(u64, messaging_max_chars, "cfg-msg-maxchars", "单条消息最大字符数", "40000", "max_message_chars", 1, "单条消息最大字符数"),
        int(u64, messaging_max_attachments, "cfg-msg-maxatt", "单条消息最大附件数", "10", "max_attachments_per_msg", 1, "单条消息最大附件数"),
        int(i64, messaging_presence_ttl, "cfg-msg-presence", "在线状态心跳 TTL（秒）", "90", "presence_ttl_secs", 1, "在线状态 TTL 秒"),
    ];
    "plans" => [
        bool(plans_self_hosted_unrestricted, "cfg-plans-self-hosted-unrestricted", "自托管 AGPLv3 永久免费无限制模式", "self_hosted_unrestricted"),
        bool(plans_cloud_trial_enforced, "cfg-plans-trial-enforced", "启用旧版 14 天试用 + 只读冻结", "cloud_trial_enforced"),
        int(i64, plans_trial_days, "cfg-plans-trial-days", "试用期天数", "14", "trial_days", 1, "试用天数"),
        int(i64, plans_trial_storage_gb, "cfg-plans-trial-gb", "试用期存储上限 (GB)", "10", "trial_storage_gb", 1, "试用期存储 GB"),
        int(i64, plans_trial_invite_daily_limit, "cfg-plans-trial-inv-limit", "试用期单日邀请邮件上限", "20", "trial_invite_daily_limit", 1, "试用期单日邀请邮件上限"),
        int(i64, plans_grace_period_days, "cfg-plans-grace-days", "续费失败可写宽限天数", "7", "grace_period_days", 1, "续费失败宽限天数"),
        plan(plans_free_gb, "cfg-plans-free-gb", "Cloud Free 默认存储 (GB)", "5", "/free/storage_gb", "free", "Free 默认存储 GB"),
        plan(plans_team_gb, "cfg-plans-team-gb", "Cloud Team 默认存储 (GB)", "100", "/team/storage_gb", "team", "Team 默认存储 GB"),
        plan(plans_business_gb, "cfg-plans-biz-gb", "Cloud Business 默认存储 (GB)", "500", "/business/storage_gb", "business", "Business 默认存储 GB"),
    ];
    "billing" => [
        bool(billing_enabled, "cfg-billing-en", "启用 Waffo 账单订阅", "enabled"),
        str(billing_env, "cfg-billing-env", "账单环境", "test", "environment", false),
        str(billing_merchant_id, "cfg-billing-merchant", "Waffo Merchant ID", "MER_...", "merchant_id", false),
        str(billing_store_id, "cfg-billing-store", "Waffo Store ID", "STO_...", "store_id", false),
        str(billing_currency, "cfg-billing-curr", "结算币种", "USD", "currency", false),
        int(i64, billing_founding_cap, "cfg-billing-founding-cap", "创始锁价席位上限", "100", "founding_lock_cap", 0, "创始锁价席位上限"),
        str(billing_team_monthly_pid, "cfg-billing-team-m", "Cloud Team 月付 ($29/月)", "PROD_TEAM_M", "team_monthly_product_id", false),
        str(billing_team_yearly_pid, "cfg-billing-team-y", "Cloud Team 年付 ($288/年)", "PROD_TEAM_Y", "team_yearly_product_id", false),
        str(billing_founding_coupon_id, "cfg-billing-founding-c", "创始锁价月付 Coupon ($19/月)", "COUPON_FOUNDING_M", "founding_coupon_id", false),
        str(billing_team_founding_yearly_pid, "cfg-billing-founding-y-pid", "创始锁价年付独立 Product ($199/年)", "PROD_FOUNDING_Y", "team_founding_yearly_product_id", false),
        str(billing_founding_yearly_coupon_id, "cfg-billing-founding-y-c", "创始锁价年付 Coupon（可选）", "COUPON_FOUNDING_Y", "founding_yearly_coupon_id", false),
        str(billing_biz_monthly_pid, "cfg-billing-biz-m", "Cloud Business 月付 ($99/月)", "PROD_BIZ_M", "business_monthly_product_id", false),
        str(billing_biz_yearly_pid, "cfg-billing-biz-y", "Cloud Business 年付 ($948/年)", "PROD_BIZ_Y", "business_yearly_product_id", false),
        str(billing_storage_100gb_pid, "cfg-billing-st-100m", "+100 GB 存储月付 ($5/月)", "PROD_ST_100M", "storage_pack_100gb_product_id", false),
        str(billing_storage_100gb_yearly_pid, "cfg-billing-st-100y", "+100 GB 存储年付 ($50/年)", "PROD_ST_100Y", "storage_pack_100gb_yearly_product_id", false),
        str(billing_storage_500gb_pid, "cfg-billing-st-500m", "+500 GB 存储月付 ($20/月)", "PROD_ST_500M", "storage_pack_500gb_monthly_product_id", false),
        str(billing_push_relay_monthly_pid, "cfg-billing-relay-m", "推送中继月付 ($9/月)", "PROD_RELAY_M", "push_relay_monthly_product_id", false),
        str(billing_push_relay_yearly_pid, "cfg-billing-relay-y", "推送中继年付 ($90/年)", "PROD_RELAY_Y", "push_relay_yearly_product_id", false),
        str(billing_sh_pro_monthly_pid, "cfg-billing-sh-pro-m", "旧版自托管 Pro 月付（兼容）", "PROD_SH_PRO_M", "self_hosted_pro_monthly_product_id", false),
        str(billing_sh_pro_yearly_pid, "cfg-billing-sh-pro-y", "旧版自托管 Pro 年付（兼容）", "PROD_SH_PRO_Y", "self_hosted_pro_yearly_product_id", false),
        str(billing_sh_biz_yearly_pid, "cfg-billing-sh-biz-y", "旧版企业定制授权年付（兼容）", "PROD_SH_BIZ_Y", "self_hosted_business_yearly_product_id", false),
        str(billing_checkout_success_url, "cfg-billing-success-url", "支付成功跳转地址", "https://oarchat.com/billing/success", "checkout_success_url", true),
        str(billing_webhook_public_key, "cfg-billing-webhook-pk", "Waffo Webhook 验签公钥（生产模式必填 LIVE 公钥）", "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A... 或 -----BEGIN PUBLIC KEY-----", "webhook_public_key", true),
        secret(secret_waffo_private_key, "cfg-secret-waffo", "Waffo 商户私钥", "-----BEGIN PRIVATE KEY-----", "waffo_private_key"),
    ];
    "ratelimit" => [
        int(u64, ratelimit_msg_rpm, "cfg-rl-msg", "单用户发消息 / 分钟", "30", "msg_per_user_min", 1, "单用户发消息/分钟"),
        int(u64, ratelimit_login_rpm, "cfg-rl-login", "单 IP 登录尝试 / 分钟", "10", "login_per_ip_min", 1, "单 IP 登录/分钟"),
        int(u64, ratelimit_upload_rpm, "cfg-rl-upload", "单用户上传文件 / 分钟", "20", "upload_per_user_min", 1, "单用户上传/分钟"),
    ];
    "release" => [
        str(release_min_version, "cfg-rel-min", "最低客户端协议版本", "1.0.0", "min_client_protocol", false),
        str(release_macos_latest, "cfg-rel-macos", "macOS 最新版本", "1.4.2", "macos_latest", false),
        str(release_win_latest, "cfg-rel-win", "Windows 最新版本", "1.4.2", "win_latest", false),
        str(release_app_base_url, "cfg-rel-url", "Web Client 基础 URL", "https://oarchat.com", "app_base_url", false),
        bool(maintenance_active, "cfg-rel-drain", "开启全站维护排空广播", "drain_mode"),
        str(maintenance_banner_input, "cfg-rel-banner", "全站维护横幅文案", "系统维护升级中…", "maintenance_banner", false),
    ];
    "ops_self" => [
        purge(purge_days_input, "cfg-purge-days", "软删消息自动清理天数（0 = 永不自动清理）", "30", "soft_deleted_purge_days"),
        int(i64, ops_audit_retention_input, "cfg-audit-days", "不可变审计日志保留天数", "365", "audit_retention_days", 1, "审计日志保留天数"),
        int(u64, ops_slow_ack_ms_input, "cfg-slow-ack", "慢确认告警阈值 (ms)", "500", "slow_ack_threshold_ms", 1, "慢确认告警阈值 ms"),
        int(i64, ops_session_ttl_input, "cfg-sess-ttl", "运维会话有效期（小时）", "4", "admin_session_ttl_hours", 1, "运维会话有效期小时"),
        bool(ops_require_four_eyes_on_suspend, "cfg-ops-four-eyes", "工作区冻结强制四眼审批", "require_four_eyes_on_suspend"),
    ];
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

fn hydrate_domain_fields(s: OpsConsoleState, cfg: &OpsAllConfigsResponse, dom: &str) {
    s.reset_domain_defaults(dom);
    let Some(specs) = ALL_CFG.iter().find(|(k, _)| *k == dom).map(|(_, v)| *v) else {
        return;
    };
    let Some(d) = cfg.domains.get(dom) else {
        return;
    };
    let p = &d.config_public;
    for &(_, _, _, op) in specs {
        match op {
            CfgOp::Str(k, ne, f) => set_s(
                f,
                s,
                p.get(k)
                    .and_then(Value::as_str)
                    .filter(|v| !ne || !v.is_empty()),
            ),
            CfgOp::Bool(k, f) => {
                if let Some(v) = p.get(k).and_then(Value::as_bool) {
                    f(s).set(v);
                }
            }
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

pub(crate) fn hydrate_domain(s: OpsConsoleState, cfg: &OpsAllConfigsResponse, dom: &str) {
    hydrate_domain_fields(s, cfg, dom);
    let snap = snapshot_domain_fields(s, dom);
    let ver = cfg.domains.get(dom).map(|d| d.version);
    s.config_baseline.update(|base| {
        base.insert(dom.to_string(), snap);
    });
    s.config_base_versions.update(|vers| {
        if let Some(v) = ver {
            vers.insert(dom.to_string(), v);
        } else {
            vers.remove(dom);
        }
    });
}

pub(crate) fn hydrate_domains(s: OpsConsoleState, cfg: &OpsAllConfigsResponse) {
    let mut base = BTreeMap::new();
    let mut vers = BTreeMap::new();
    for &(dom, _) in ALL_CFG {
        hydrate_domain_fields(s, cfg, dom);
        base.insert(dom.to_string(), snapshot_domain_fields(s, dom));
        if let Some(d) = cfg.domains.get(dom) {
            vers.insert(dom.to_string(), d.version);
        }
    }
    s.config_baseline.set(base);
    s.config_base_versions.set(vers);
}

pub(crate) fn hydrate_domains_preserving_dirty(
    s: OpsConsoleState,
    cfg: &OpsAllConfigsResponse,
    force_domain: Option<&str>,
) {
    let had_baseline = s.config_baseline.with(|b| !b.is_empty());
    let mut base = if had_baseline {
        s.config_baseline.get_untracked()
    } else {
        BTreeMap::new()
    };
    let mut vers = if had_baseline {
        s.config_base_versions.get_untracked()
    } else {
        BTreeMap::new()
    };
    for &(dom, _) in ALL_CFG {
        let is_forced = force_domain == Some(dom);
        let is_dirty = had_baseline && !compute_domain_diffs(s, dom).is_empty();
        if is_forced || !is_dirty {
            hydrate_domain_fields(s, cfg, dom);
            base.insert(dom.to_string(), snapshot_domain_fields(s, dom));
            if let Some(d) = cfg.domains.get(dom) {
                vers.insert(dom.to_string(), d.version);
            } else {
                vers.remove(dom);
            }
        }
    }
    s.config_baseline.set(base);
    s.config_base_versions.set(vers);
}

/// Returns `Some((base_version, latest_server_version))` when the server moved ahead of
/// the version from which the current dirty draft was hydrated.
pub fn domain_version_conflict(s: OpsConsoleState, dom: &str) -> Option<(i64, i64)> {
    let base_ver = s.config_base_versions.with(|v| v.get(dom).copied())?;
    let latest_ver = s.configs.with(|c| {
        c.as_ref()
            .and_then(|all| all.domains.get(dom))
            .map(|d| d.version)
    })?;
    (latest_ver > base_ver).then_some((base_ver, latest_ver))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainWriteAccess {
    Full,
    ReleaseDrainOnly,
    ReadOnlyTrustBoundary,
    ReadOnlyNoCfg,
}

pub fn domain_is_trust_boundary(dom: &str) -> bool {
    !matches!(dom, "messaging" | "release")
}

pub fn domain_write_access(state: OpsConsoleState, dom: &str) -> DomainWriteAccess {
    if !state.has_perm("cfg") {
        return DomainWriteAccess::ReadOnlyNoCfg;
    }
    if state.has_perm("cfg_trust") {
        return DomainWriteAccess::Full;
    }
    match dom {
        "messaging" => DomainWriteAccess::Full,
        "release" if state.has_perm("drain") => DomainWriteAccess::ReleaseDrainOnly,
        _ => DomainWriteAccess::ReadOnlyTrustBoundary,
    }
}

pub fn release_has_non_drain_diffs(diffs: &[ConfigDiffRow]) -> bool {
    diffs
        .iter()
        .any(|d| !matches!(d.key.as_str(), "drain_mode" | "maintenance_banner"))
}

fn snapshot_domain_fields(s: OpsConsoleState, dom: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for &(_, _, _, op) in cfg_specs(dom) {
        match op {
            CfgOp::Str(k, _, f)
            | CfgOp::I64(k, _, _, f)
            | CfgOp::U64(k, _, _, f)
            | CfgOp::Purge(k, f) => {
                map.insert(k.to_string(), f(s).get().trim().to_string());
            }
            CfgOp::Bool(k, f) => {
                map.insert(k.to_string(), f(s).get().to_string());
            }
            CfgOp::Plan(_, t, _, f) => {
                map.insert(format!("{t}.storage_gb"), f(s).get().trim().to_string());
            }
            CfgOp::Sec(_, _) | CfgOp::Probe => {}
        }
    }
    map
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

fn patch_domain(
    s: OpsConsoleState,
    dom: &str,
    obj: &mut Map<String, Value>,
    sec: &mut BTreeMap<String, Value>,
) -> Result<Vec<Signal<String>>, String> {
    let mut clr = Vec::new();
    for &(_, _, _, op) in cfg_specs(dom) {
        match op {
            CfgOp::Str(k, _, f) => drop(obj.insert(k.into(), json!(f(s).get().trim()))),
            CfgOp::Bool(k, f) => drop(obj.insert(k.into(), json!(f(s).get()))),
            CfgOp::I64(k, m, e, f) => {
                let v = req_int::<i64>(e, &f(s).get(), m)?;
                if k == "verify_ttl_minutes" && v > 60 {
                    return Err(format!("{e} 不能大于 60"));
                }
                obj.insert(k.into(), json!(v));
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
                if let Some(m) = obj.entry(t).or_insert_with(|| json!({})).as_object_mut() {
                    m.insert("storage_gb".into(), json!(v));
                }
            }
            CfgOp::Sec(k, f) => {
                let v = f(s).get().trim().to_string();
                if !v.is_empty() {
                    sec.insert(k.into(), Value::String(v));
                    clr.push(f(s));
                }
            }
            CfgOp::Probe => {}
        }
    }
    Ok(clr)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigDiffRow {
    pub key: String,
    pub old_val: String,
    pub new_val: String,
}

pub fn compute_domain_diffs(s: OpsConsoleState, dom: &str) -> Vec<ConfigDiffRow> {
    let Some(base) = s.config_baseline.with(|b| b.get(dom).cloned()) else {
        return Vec::new();
    };
    let cur = snapshot_domain_fields(s, dom);
    let mut out = Vec::new();
    for &(_, _, _, op) in cfg_specs(dom) {
        match op {
            CfgOp::Str(k, _, _)
            | CfgOp::Bool(k, _)
            | CfgOp::I64(k, _, _, _)
            | CfgOp::U64(k, _, _, _)
            | CfgOp::Purge(k, _) => {
                let old = base.get(k).cloned().unwrap_or_default();
                let new = cur.get(k).cloned().unwrap_or_default();
                if old != new {
                    out.push(ConfigDiffRow {
                        key: k.into(),
                        old_val: old,
                        new_val: new,
                    });
                }
            }
            CfgOp::Plan(_, t, _, _) => {
                let key = format!("{t}.storage_gb");
                let old = base.get(&key).cloned().unwrap_or_default();
                let new = cur.get(&key).cloned().unwrap_or_default();
                if old != new {
                    out.push(ConfigDiffRow {
                        key,
                        old_val: old,
                        new_val: new,
                    });
                }
            }
            CfgOp::Sec(k, f) => {
                if !f(s).get().trim().is_empty() {
                    out.push(ConfigDiffRow {
                        key: k.into(),
                        old_val: if secret_configured(s, dom, k) {
                            "••••••".into()
                        } else {
                            "未配置".into()
                        },
                        new_val: "[新密文]".into(),
                    });
                }
            }
            CfgOp::Probe => {}
        }
    }
    out
}

pub fn any_domain_dirty(s: OpsConsoleState) -> bool {
    CONFIG_DOMAINS
        .iter()
        .any(|&(k, _)| !compute_domain_diffs(s, k).is_empty())
}

fn domain_status_dot(s: OpsConsoleState, dom: &str, dirty: bool) -> View {
    let col = if dirty {
        P::accent()
    } else {
        match dom {
            "billing" if !s.billing_enabled.get() => P::ink4(),
            "oauth" if !s.oauth_google_enabled.get() => P::ink4(),
            "release" if s.live_drain_mode.get() => P::amber(),
            _ => P::green_dot(),
        }
    };
    view().w(px(6.5)).h(px(6.5)).rounded(px(R::FULL)).bg(col)
}

fn secret_configured(state: OpsConsoleState, dom: &str, key: &str) -> bool {
    state.configs.with(|c| {
        c.as_ref()
            .and_then(|all| all.domains.get(dom))
            .and_then(|d| d.secrets_masked.get(key))
            .is_some_and(|v| match v {
                Value::Null => false,
                Value::Bool(b) => *b,
                Value::String(s) => !s.trim().is_empty(),
                _ => true,
            })
    })
}

fn domain_icon(dom: &str) -> TideIcon {
    match dom {
        "mail" => TideIcon::Mail,
        "storage" => TideIcon::Folder,
        "push" => TideIcon::Bell,
        "auth" => TideIcon::Lock,
        "oauth" => TideIcon::Globe,
        "ratelimit" => TideIcon::Shield,
        "messaging" => TideIcon::Chat,
        "plans" => TideIcon::Layers,
        "billing" => TideIcon::CreditCard,
        "release" => TideIcon::Compass,
        _ => TideIcon::FileText,
    }
}

fn enum_row(
    label: &str,
    key_hint: &str,
    id_prefix: &str,
    sig: Signal<String>,
    options: &'static [(&'static str, &'static str)],
) -> View {
    let cur = sig.get();
    let hdr = ui_row(6.0)
        .w_full()
        .justify_between()
        .child(txt_m(label.to_string(), T::CAPTION, P::ink()))
        .child(mono(key_hint.to_string(), T::MICRO, P::ink3()));
    ui_col(6.0)
        .w_full()
        .child(hdr)
        .child(
            ui_row(0.0).child(seg_control(id_prefix, options, &cur, move |k| {
                sig.set(k.to_string());
            })),
        )
}

fn field_grid(items: Vec<View>) -> View {
    let mut r = ui_row(14.0).w_full().flex_wrap().items_start();
    for it in items {
        r = r.child(it);
    }
    r
}

fn render_domain_sections(s: OpsConsoleState, dom: &str) -> View {
    match dom {
        "mail" => {
            let transport = s.mail_transport_input.get();
            let mut transport_fields = vec![
                enum_row(
                    "投递通道",
                    "transport",
                    "cfg-mail-transport",
                    s.mail_transport_input,
                    &[("resend", "Resend"), ("webhook", "Webhook"), ("log", "Log")],
                ),
                labeled_field(
                    "发件人地址",
                    "mail_from",
                    "cfg-mail-from",
                    s.unsaved_mail_from,
                    "OarChat <noreply@oarchat.com>",
                    false,
                    false,
                    false,
                ),
                labeled_field(
                    "邮箱验证码有效期（分钟，3–60）",
                    "verify_ttl_minutes",
                    "cfg-mail-verify-ttl",
                    s.mail_verify_ttl_input,
                    "15",
                    true,
                    false,
                    false,
                ),
            ];
            if transport == "webhook" {
                transport_fields.push(labeled_field(
                    "Webhook 发信地址 (MAIL_WEBHOOK_URL)",
                    "webhook_url",
                    "cfg-mail-webhook-url",
                    s.mail_webhook_url_input,
                    "https://hooks.example.com/oarchat-mail",
                    true,
                    false,
                    true,
                ));
            } else {
                transport_fields.push(labeled_field(
                    "Resend API Endpoint",
                    "resend_api_url",
                    "cfg-mail-resend",
                    s.mail_resend_url_input,
                    "https://api.resend.com/emails",
                    true,
                    false,
                    true,
                ));
            }
            ui_col(14.0)
                .child(fieldset_card(
                    "投递通道与发件人",
                    "生产环境推荐使用 Resend API 或自定义 Webhook；本地开发可切换为 Log 仅记录日志",
                    field_grid(transport_fields),
                ))
                .child(fieldset_card(
                    "密文凭据与连通性探测",
                    "API Key 以 AES-256-GCM 密文落库，留空提交将保留当前密钥不变；「测试邮件连通性」探测服务端当前已保存配置",
                    field_grid(vec![
                        secret_field(
                            "Resend API Key",
                            "resend_api_key",
                            "cfg-secret-resend",
                            s.secret_resend_api_key,
                            "re_...（留空保持不变）",
                            secret_configured(s, "mail", "resend_api_key"),
                            false,
                        ),
                        labeled_field(
                            "探测测试收件人（仅探测使用，不落库）",
                            "to",
                            "cfg-mail-probe-to",
                            s.mail_probe_to_input,
                            "owner@oarchat.com",
                            true,
                            false,
                            true,
                        ),
                    ]),
                ))
        }
        "storage" => ui_col(14.0)
            .child(fieldset_card(
                "存储后端与容量策略",
                "「探测对象存储」将检测服务端当前已保存的生效配置（不含未保存草稿）；修改后端参数后请先保存再执行探测",
                field_grid(vec![
                    enum_row(
                        "存储后端",
                        "backend",
                        "cfg-storage-backend",
                        s.storage_backend,
                        &[
                            ("local", "本地磁盘 (Local)"),
                            ("r2", "Cloudflare R2"),
                            ("s3", "S3 兼容对象存储"),
                        ],
                    ),
                    labeled_field(
                        "存储桶名称",
                        "bucket",
                        "cfg-storage-bucket",
                        s.storage_bucket,
                        "oarchat-media",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "区域 (Region)",
                        "region",
                        "cfg-storage-region",
                        s.storage_region,
                        "auto",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "S3 / R2 Endpoint URL",
                        "endpoint",
                        "cfg-storage-endpoint",
                        s.storage_endpoint,
                        "https://<account>.r2.cloudflarestorage.com",
                        true,
                        false,
                        true,
                    ),
                    labeled_field(
                        "全局单文件上限 (MB)",
                        "max_file_size_mb",
                        "cfg-storage-maxmb",
                        s.storage_max_file_mb,
                        "512",
                        true,
                        false,
                        false,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "访问凭据（密文存储）",
                "Secret Key 仅支持覆盖写入，后台永不回显明文",
                field_grid(vec![
                    labeled_field(
                        "Access Key ID",
                        "access_key_id",
                        "cfg-storage-access-key",
                        s.storage_access_key_id,
                        "AKIA...",
                        true,
                        false,
                        false,
                    ),
                    secret_field(
                        "Secret Access Key",
                        "s3_secret_access_key",
                        "cfg-secret-s3",
                        s.secret_s3_secret_access_key,
                        "SK...（留空保持不变）",
                        secret_configured(s, "storage", "s3_secret_access_key"),
                        false,
                    ),
                ]),
            )),
        "push" => ui_col(14.0)
            .child(fieldset_card(
                "派发架构与官方 ID-Only 推送中继",
                "零消息正文经由中继，仅传递 event_id 唤醒客户端本地拉取",
                field_grid(vec![
                    enum_row(
                        "派发模式",
                        "delivery_mode",
                        "cfg-push-delivery-mode",
                        s.push_delivery_mode,
                        &[("direct", "直连 (Direct)"), ("relay", "官方中继 (Relay)")],
                    ),
                    labeled_field(
                        "官方中继地址",
                        "relay_url",
                        "cfg-push-relay-url",
                        s.push_relay_url,
                        "https://push.oarchat.com",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "自托管实例标识",
                        "relay_instance_id",
                        "cfg-push-relay-inst",
                        s.push_relay_instance_id,
                        "inst-eu-01",
                        true,
                        false,
                        false,
                    ),
                    secret_field(
                        "推送中继认证密钥",
                        "relay_auth_secret",
                        "cfg-secret-push-relay",
                        s.secret_push_relay_auth_secret,
                        "relay-secret-...（留空保持不变）",
                        secret_configured(s, "push", "relay_auth_secret"),
                        false,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "免费社区推送通道（Web & Android）",
                "无需商业授权即可永久免费使用",
                field_grid(vec![
                    switch_row(
                        "cfg-push-vapid-en",
                        "启用浏览器 VAPID Web Push",
                        "vapid_enabled",
                        "支持桌面与移动端浏览器原生推送通知",
                        s.push_vapid_enabled,
                    ),
                    labeled_field(
                        "VAPID Subject",
                        "vapid_subject",
                        "cfg-push-vapid-subj",
                        s.push_vapid_subject,
                        "mailto:admin@oarchat.com",
                        true,
                        false,
                        true,
                    ),
                    switch_row(
                        "cfg-push-up-en",
                        "启用 Android UnifiedPush / ntfy",
                        "unifiedpush_enabled",
                        "支持无 Google Play 设备的开源离线推送",
                        s.push_unifiedpush_enabled,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "Apple APNs 直连凭据（可选）",
                "仅在使用自有 Apple Developer 证书直连推送时需要填写；「探测 APNs 凭据」探测服务端当前已保存配置",
                field_grid(vec![
                    switch_row(
                        "cfg-push-en",
                        "启用直连 APNs 推送",
                        "apns_enabled",
                        "开启后将校验 Team ID、Key ID 与 .p8 私钥",
                        s.push_apns_enabled,
                    ),
                    enum_row(
                        "APNs 环境",
                        "apns_env",
                        "cfg-push-env",
                        s.push_apns_env,
                        &[
                            ("auto", "自动"),
                            ("production", "Production"),
                            ("sandbox", "Sandbox"),
                        ],
                    ),
                    labeled_field(
                        "APNs Bundle ID",
                        "apns_bundle_id",
                        "cfg-push-bundle",
                        s.push_bundle_id,
                        "com.oarchat.app",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "Apple Team ID",
                        "apns_team_id",
                        "cfg-push-team",
                        s.push_team_id,
                        "TEAMID1234",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "APNs Key ID",
                        "apns_key_id",
                        "cfg-push-key-id",
                        s.push_apns_key_id,
                        "KEYID12345",
                        true,
                        false,
                        false,
                    ),
                    secret_field(
                        "APNs .p8 私钥",
                        "apns_p8_key",
                        "cfg-secret-apns",
                        s.secret_apns_p8_key,
                        "-----BEGIN PRIVATE KEY-----（留空保持不变）",
                        secret_configured(s, "push", "apns_p8_key"),
                        true,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "Google FCM 直连凭据（Android / Google Play）",
                "配置 Firebase Admin SDK 服务账号 JSON 后，服务端通过 FCM HTTP v1 直连推送至 Android 设备；「探测 FCM 凭据」将执行实时 OAuth2 令牌交换校验",
                field_grid(vec![
                    switch_row(
                        "cfg-push-fcm-en",
                        "启用直连 Google FCM 推送",
                        "fcm_enabled",
                        "开启后将校验 Service Account JSON 并向 Android FCM 设备直连投递",
                        s.push_fcm_enabled,
                    ),
                    labeled_field(
                        "Firebase Project ID",
                        "fcm_project_id",
                        "cfg-push-fcm-project",
                        s.push_fcm_project_id,
                        "oarchat-example（留空默认取 JSON 中 project_id）",
                        true,
                        false,
                        false,
                    ),
                    secret_field(
                        "Firebase Service Account JSON",
                        "fcm_service_account_json",
                        "cfg-secret-fcm",
                        s.secret_fcm_service_account_json,
                        "{\"type\":\"service_account\",...}（留空保持不变）",
                        secret_configured(s, "push", "fcm_service_account_json"),
                        true,
                    ),
                ]),
            )),
        "auth" => ui_col(14.0).child(fieldset_card(
            "注册与会话令牌策略",
            "保存后热生效；可通过右上角「轮换 JWT 签名密钥」平滑无感轮换 KID",
            field_grid(vec![
                switch_row(
                    "cfg-auth-public-reg",
                    "允许公开自助注册",
                    "public_registration",
                    "关闭后仅允许通过工作区邀请链接注册新账号",
                    s.auth_public_reg,
                ),
                labeled_field(
                    "Access Token 有效期（分钟）",
                    "access_token_ttl_minutes",
                    "cfg-auth-ttl",
                    s.auth_access_ttl_mins,
                    "15",
                    true,
                    false,
                    false,
                ),
                labeled_field(
                    "最短密码长度（字符）",
                    "min_password_chars",
                    "cfg-auth-min-pw",
                    s.auth_min_password,
                    "8",
                    true,
                    false,
                    false,
                ),
            ]),
        )),
        "oauth" => ui_col(14.0).child(fieldset_card(
            "Google OAuth 2.0",
            "配置后将同步启用 Web、macOS、iOS 与 Android 客户端的一键 Google 登录",
            field_grid(vec![
                switch_row(
                    "cfg-oauth-google-en",
                    "启用 Google OAuth 登录",
                    "google_enabled",
                    "需确保回调域名已在 Google Cloud Console 授权",
                    s.oauth_google_enabled,
                ),
                labeled_field(
                    "Google Client ID",
                    "google_client_id",
                    "cfg-oauth-google-id",
                    s.oauth_google_client_id,
                    "xxx.apps.googleusercontent.com",
                    true,
                    false,
                    true,
                ),
                secret_field(
                    "Google Client Secret",
                    "google_client_secret",
                    "cfg-oauth-google-secret",
                    s.secret_google_client_secret,
                    "GOCSPX-...（留空保持不变）",
                    secret_configured(s, "oauth", "google_client_secret"),
                    false,
                ),
            ]),
        )),
        "ratelimit" => ui_col(14.0).child(fieldset_card(
            "每分钟请求限流阈值 (RPM)",
            "超出阈值将返回 429 并自动上报至「安全与存储 GC → 风控命中」列表",
            field_grid(vec![
                labeled_field(
                    "单用户发消息 / 分钟",
                    "msg_per_user_min",
                    "cfg-rl-msg",
                    s.ratelimit_msg_rpm,
                    "30",
                    true,
                    false,
                    false,
                ),
                labeled_field(
                    "单 IP 登录尝试 / 分钟",
                    "login_per_ip_min",
                    "cfg-rl-login",
                    s.ratelimit_login_rpm,
                    "10",
                    true,
                    false,
                    false,
                ),
                labeled_field(
                    "单用户上传文件 / 分钟",
                    "upload_per_user_min",
                    "cfg-rl-upload",
                    s.ratelimit_upload_rpm,
                    "20",
                    true,
                    false,
                    false,
                ),
            ]),
        )),
        "messaging" => ui_col(14.0).child(fieldset_card(
            "消息长度与在线心跳策略",
            "变更后新消息与实时在线状态立即生效",
            field_grid(vec![
                labeled_field(
                    "单条消息最大字符数",
                    "max_message_chars",
                    "cfg-msg-maxchars",
                    s.messaging_max_chars,
                    "10000",
                    true,
                    false,
                    false,
                ),
                labeled_field(
                    "单条消息最大附件数",
                    "max_attachments_per_msg",
                    "cfg-msg-maxatt",
                    s.messaging_max_attachments,
                    "10",
                    true,
                    false,
                    false,
                ),
                labeled_field(
                    "在线状态心跳 TTL（秒）",
                    "presence_ttl_secs",
                    "cfg-msg-presence",
                    s.messaging_presence_ttl,
                    "90",
                    true,
                    false,
                    false,
                ),
            ]),
        )),
        "plans" => ui_col(14.0)
            .child(fieldset_card(
                "部署与试用模式开关",
                "默认采用永久 Cloud Free (5 GB) + 按需升级；自托管环境可开启永久免费无限制模式",
                field_grid(vec![
                    switch_row(
                        "cfg-plans-self-hosted-unrestricted",
                        "自托管 AGPLv3 永久免费无限制模式",
                        "self_hosted_unrestricted",
                        "开启后工作区不受云端席位与存储配额约束",
                        s.plans_self_hosted_unrestricted,
                    ),
                    switch_row(
                        "cfg-plans-trial-enforced",
                        "启用旧版 14 天试用 + 只读冻结",
                        "cloud_trial_enforced",
                        "默认关闭；仅当需兼容早期试用制工作区时开启",
                        s.plans_cloud_trial_enforced,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "默认套餐存储配额与宽限期",
                "单个工作区可在「租户工作区」右侧检视抽屉中独立覆盖",
                field_grid(vec![
                    labeled_field(
                        "Cloud Free 默认存储 (GB)",
                        "free.storage_gb",
                        "cfg-plans-free-gb",
                        s.plans_free_gb,
                        "5",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "Cloud Team 默认存储 (GB)",
                        "team.storage_gb",
                        "cfg-plans-team-gb",
                        s.plans_team_gb,
                        "100",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "Cloud Business 默认存储 (GB)",
                        "business.storage_gb",
                        "cfg-plans-biz-gb",
                        s.plans_business_gb,
                        "500",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "续费失败可写宽限天数",
                        "grace_period_days",
                        "cfg-plans-grace-days",
                        s.plans_grace_period_days,
                        "7",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "试用期天数",
                        "trial_days",
                        "cfg-plans-trial-days",
                        s.plans_trial_days,
                        "14",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "试用期存储上限 (GB)",
                        "trial_storage_gb",
                        "cfg-plans-trial-gb",
                        s.plans_trial_storage_gb,
                        "10",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "试用期单日邀请邮件上限",
                        "trial_invite_daily_limit",
                        "cfg-plans-trial-inv-limit",
                        s.plans_trial_invite_daily_limit,
                        "20",
                        true,
                        false,
                        false,
                    ),
                ]),
            )),
        "billing" => {
            let show_legacy = s.billing_show_legacy.get();
            let legacy_toggle = ui_pressable("btnToggleLegacyBilling", move || {
                s.billing_show_legacy.set(!s.billing_show_legacy.get());
            })
            .w_full()
            .px(px(16.0))
            .py(px(11.0))
            .bg(P::subtle())
            .hover(|st| st.bg(P::well()))
            .flex_row()
            .items_center()
            .justify_between()
            .child(txt_sb(
                "旧版兼容商品 ID（3 项 · 仅旧订阅兼容）",
                T::CAPTION,
                P::ink2(),
            ))
            .child(
                ui_row(4.0)
                    .child(txt(
                        if show_legacy {
                            "收起"
                        } else {
                            "展开查看"
                        },
                        T::MICRO,
                        P::ink3(),
                    ))
                    .child(tide_icon(
                        if show_legacy {
                            TideIcon::ChevronUp
                        } else {
                            TideIcon::ChevronDown
                        },
                        13.0,
                        P::ink3(),
                    )),
            );
            let mut legacy_card = surface_card().child(legacy_toggle);
            if show_legacy {
                legacy_card = legacy_card.child(
                    view()
                        .p(px(16.0))
                        .border_t_1()
                        .border_color(P::line())
                        .child(field_grid(vec![
                            labeled_field(
                                "旧版自托管 Pro 月付 Product ID",
                                "self_hosted_pro_monthly_product_id",
                                "cfg-billing-sh-pro-m",
                                s.billing_sh_pro_monthly_pid,
                                "PROD_SH_PRO_M",
                                true,
                                false,
                                false,
                            ),
                            labeled_field(
                                "旧版自托管 Pro 年付 Product ID",
                                "self_hosted_pro_yearly_product_id",
                                "cfg-billing-sh-pro-y",
                                s.billing_sh_pro_yearly_pid,
                                "PROD_SH_PRO_Y",
                                true,
                                false,
                                false,
                            ),
                            labeled_field(
                                "旧版企业定制授权年付 Product ID",
                                "self_hosted_business_yearly_product_id",
                                "cfg-billing-sh-biz-y",
                                s.billing_sh_biz_yearly_pid,
                                "PROD_SH_BIZ_Y",
                                true,
                                false,
                                false,
                            ),
                        ])),
                );
            }
            ui_col(14.0)
                .child(fieldset_card(
                    "Waffo 基础接入与运行环境",
                    "「探测计费通道」将检测服务端当前已保存的生效配置（不含未保存草稿）；生产模式开启前请先保存 LIVE 公钥与凭据后再探测",
                    field_grid(vec![
                        switch_row(
                            "cfg-billing-en",
                            "启用 Waffo 账单订阅",
                            "enabled",
                            "开启后工作区设置页开放自助订阅升级与账单管理",
                            s.billing_enabled,
                        ),
                        enum_row(
                            "账单环境",
                            "environment",
                            "cfg-billing-env",
                            s.billing_env,
                            &[("test", "沙箱测试 (Test)"), ("prod", "正式生产 (Prod)")],
                        ),
                        labeled_field(
                            "Waffo Merchant ID",
                            "merchant_id",
                            "cfg-billing-merchant",
                            s.billing_merchant_id,
                            "MER_...",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "Waffo Store ID",
                            "store_id",
                            "cfg-billing-store",
                            s.billing_store_id,
                            "STO_...",
                            true,
                            false,
                            false,
                        ),
                        enum_row(
                            "结算币种",
                            "currency",
                            "cfg-billing-curr",
                            s.billing_currency,
                            &[("USD", "USD ($)"), ("EUR", "EUR (€)"), ("CNY", "CNY (¥)")],
                        ),
                        labeled_field(
                            "创始锁价席位上限",
                            "founding_lock_cap",
                            "cfg-billing-founding-cap",
                            s.billing_founding_cap,
                            "100",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "支付成功跳转地址",
                            "checkout_success_url",
                            "cfg-billing-success-url",
                            s.billing_checkout_success_url,
                            "https://oarchat.com/billing/success",
                            true,
                            false,
                            true,
                        ),
                    ]),
                ))
                .child(fieldset_card(
                    "Cloud 订阅商品 ID 与创始锁价优惠券",
                    "对应 Waffo 后台 Active Products 与 Founding Lock 优惠券",
                    field_grid(vec![
                        labeled_field(
                            "Cloud Team 月付 ($29/月)",
                            "team_monthly_product_id",
                            "cfg-billing-team-m",
                            s.billing_team_monthly_pid,
                            "PROD_TEAM_M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "Cloud Team 年付 ($288/年)",
                            "team_yearly_product_id",
                            "cfg-billing-team-y",
                            s.billing_team_yearly_pid,
                            "PROD_TEAM_Y",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "Cloud Business 月付 ($99/月)",
                            "business_monthly_product_id",
                            "cfg-billing-biz-m",
                            s.billing_biz_monthly_pid,
                            "PROD_BIZ_M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "Cloud Business 年付 ($948/年)",
                            "business_yearly_product_id",
                            "cfg-billing-biz-y",
                            s.billing_biz_yearly_pid,
                            "PROD_BIZ_Y",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "创始锁价月付 Coupon ($19/月)",
                            "founding_coupon_id",
                            "cfg-billing-founding-c",
                            s.billing_founding_coupon_id,
                            "COUPON_FOUNDING_M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "创始锁价年付独立 Product ($199/年)",
                            "team_founding_yearly_product_id",
                            "cfg-billing-founding-y-pid",
                            s.billing_team_founding_yearly_pid,
                            "PROD_FOUNDING_Y",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "创始锁价年付 Coupon（可选）",
                            "founding_yearly_coupon_id",
                            "cfg-billing-founding-y-c",
                            s.billing_founding_yearly_coupon_id,
                            "COUPON_FOUNDING_Y",
                            true,
                            false,
                            false,
                        ),
                    ]),
                ))
                .child(fieldset_card(
                    "存储扩容包与推送中继扩容包",
                    "独立叠加型附加订阅（与基础套餐解耦）",
                    field_grid(vec![
                        labeled_field(
                            "+100 GB 存储月付 ($5/月)",
                            "storage_pack_100gb_product_id",
                            "cfg-billing-st-100m",
                            s.billing_storage_100gb_pid,
                            "PROD_ST_100M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "+100 GB 存储年付 ($50/年)",
                            "storage_pack_100gb_yearly_product_id",
                            "cfg-billing-st-100y",
                            s.billing_storage_100gb_yearly_pid,
                            "PROD_ST_100Y",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "+500 GB 存储月付 ($20/月)",
                            "storage_pack_500gb_monthly_product_id",
                            "cfg-billing-st-500m",
                            s.billing_storage_500gb_pid,
                            "PROD_ST_500M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "自托管推送中继月付 ($9/月)",
                            "push_relay_monthly_product_id",
                            "cfg-billing-relay-m",
                            s.billing_push_relay_monthly_pid,
                            "PROD_RELAY_M",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "自托管推送中继年付 ($90/年)",
                            "push_relay_yearly_product_id",
                            "cfg-billing-relay-y",
                            s.billing_push_relay_yearly_pid,
                            "PROD_RELAY_Y",
                            true,
                            false,
                            false,
                        ),
                    ]),
                ))
                .child(fieldset_card(
                    "Webhook 验签公钥与商户私钥",
                    "支持标准 PEM 或单行 Base64；商户私钥以密文保存不回显",
                    field_grid(vec![
                        labeled_field(
                            "Waffo Webhook 验签公钥（生产模式必填 LIVE 公钥）",
                            "webhook_public_key",
                            "cfg-billing-webhook-pk",
                            s.billing_webhook_public_key,
                            "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8A... 或 -----BEGIN PUBLIC KEY-----",
                            true,
                            true,
                            true,
                        ),
                        secret_field(
                            "Waffo 商户私钥",
                            "waffo_private_key",
                            "cfg-secret-waffo",
                            s.secret_waffo_private_key,
                            "-----BEGIN PRIVATE KEY-----（留空保持不变）",
                            secret_configured(s, "billing", "waffo_private_key"),
                            true,
                        ),
                    ]),
                ))
                .child(legacy_card)
        }
        "release" => ui_col(14.0)
            .child(fieldset_card(
                "客户端版本与基础 URL",
                "用于桌面与移动端更新提示及 Web Origin 对齐",
                field_grid(vec![
                    labeled_field(
                        "最低客户端协议版本",
                        "min_client_protocol",
                        "cfg-rel-min",
                        s.release_min_version,
                        "1.0.0",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "Web Client 基础 URL",
                        "app_base_url",
                        "cfg-rel-url",
                        s.release_app_base_url,
                        "https://oarchat.com",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "macOS 最新版本",
                        "macos_latest",
                        "cfg-rel-macos",
                        s.release_macos_latest,
                        "1.4.2",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "Windows 最新版本",
                        "win_latest",
                        "cfg-rel-win",
                        s.release_win_latest,
                        "1.4.2",
                        true,
                        false,
                        false,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "全站维护排空广播 (Drain Mode)",
                "开启后所有在线客户端顶部将实时展示维护横幅提示",
                field_grid(vec![
                    switch_row(
                        "cfg-rel-drain",
                        "开启全站维护排空广播",
                        "drain_mode",
                        "用于例行停机升级或数据库切换前提前通知在线成员",
                        s.maintenance_active,
                    ),
                    labeled_field(
                        "全站维护横幅文案",
                        "maintenance_banner",
                        "cfg-rel-banner",
                        s.maintenance_banner_input,
                        "系统即将进行例行维护升级，请提前保存工作。",
                        false,
                        false,
                        true,
                    ),
                ]),
            )),
        _ => ui_col(14.0)
            .child(fieldset_card(
                "运维治理与安全护栏",
                "建议生产环境启用高危租户冻结四眼审批护栏",
                field_grid(vec![
                    switch_row(
                        "cfg-ops-four-eyes",
                        "工作区冻结强制四眼审批",
                        "require_four_eyes_on_suspend",
                        "开启后冻结租户需第二名具备 ws 权限的管理员复核批准",
                        s.ops_require_four_eyes_on_suspend,
                    ),
                    labeled_field(
                        "运维会话有效期（小时）",
                        "admin_session_ttl_hours",
                        "cfg-sess-ttl",
                        s.ops_session_ttl_input,
                        "4",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "慢确认告警阈值 (ms)",
                        "slow_ack_threshold_ms",
                        "cfg-slow-ack",
                        s.ops_slow_ack_ms_input,
                        "500",
                        true,
                        false,
                        false,
                    ),
                ]),
            ))
            .child(fieldset_card(
                "数据保留与自动清理周期",
                "软删清理天数填 0 表示永不自动物理清除",
                field_grid(vec![
                    labeled_field(
                        "软删消息自动清理天数（默认 30，0 = 永不清理）",
                        "soft_deleted_purge_days",
                        "cfg-purge-days",
                        s.purge_days_input,
                        "30",
                        true,
                        false,
                        false,
                    ),
                    labeled_field(
                        "不可变审计日志保留天数",
                        "audit_retention_days",
                        "cfg-audit-days",
                        s.ops_audit_retention_input,
                        "365",
                        true,
                        false,
                        false,
                    ),
                ]),
            )),
    }
}

fn domain_probe_slot(state: OpsConsoleState, dom: &str) -> Option<Signal<Option<String>>> {
    match dom {
        "mail" => Some(state.mail_probe_result),
        "push" => Some(state.push_probe_result),
        "storage" => Some(state.storage_probe_result),
        "billing" => Some(state.billing_probe_result),
        _ => None,
    }
}

fn render_domain_header_action(state: OpsConsoleState, dom: &str) -> View {
    if dom == "auth" {
        if !state.has_perm("cfg_trust") {
            return view();
        }
        return view().child(dynamic(move || {
            let busy = state.mutation_busy.get();
            icon_action_btn(
                "btnRotateJwt",
                TideIcon::KeyRound,
                "轮换 JWT 签名密钥",
                V::Secondary,
                !busy,
                move || {
                    if state.mutation_busy.get_untracked() {
                        return;
                    }
                    let raw_tid = state.config_ticket_id.get_untracked();
                    let tid = if raw_tid.trim().is_empty() {
                        "OPS-JWT-ROTATE".to_string()
                    } else {
                        raw_tid
                    };
                    let pl = json!({ "ticket_id": tid, "reason": "定期密钥轮换" });
                    state.pending_confirm.set(Some(PendingConfirm::new(
                        [
                            "确认轮换 JWT 签名密钥".into(),
                            "将签发新 KID 并将旧密钥移入宽限期，现有用户会话保持平滑过渡。".into(),
                            "确认轮换".into(),
                            "POST".into(),
                            "/ops/v1/config/auth/rotate-jwt".into(),
                            "JWT 密钥已轮换生效".into(),
                        ],
                        false,
                        pl,
                    )));
                },
            )
        }));
    }
    if !state.has_perm("cfg") {
        return view();
    }
    match dom {
        "mail" => icon_action_btn(
            "btnProbeMail",
            TideIcon::Mail,
            "测试邮件连通性",
            V::Secondary,
            true,
            move || state.run_mail_probe(),
        ),
        "push" => ui_row(8.0)
            .child(icon_action_btn(
                "btnTestPush",
                TideIcon::Bell,
                "探测 APNs 凭据",
                V::Secondary,
                true,
                move || state.run_push_probe(),
            ))
            .child(icon_action_btn(
                "btnTestFcm",
                TideIcon::Bell,
                "探测 FCM 凭据",
                V::Secondary,
                true,
                move || state.run_fcm_probe(),
            )),
        "storage" => icon_action_btn(
            "btnProbeStorage",
            TideIcon::Folder,
            "探测对象存储",
            V::Secondary,
            true,
            move || state.run_storage_probe(),
        ),
        "billing" => icon_action_btn(
            "btnProbeBilling",
            TideIcon::CreditCard,
            "探测计费通道",
            V::Secondary,
            true,
            move || state.run_billing_probe(),
        ),
        _ => view(),
    }
}

pub fn render_config(state: OpsConsoleState) -> View {
    if !state.has_perm("cfg_read") {
        return page_shell(
            "动态配置中心",
            "当前运维账号缺少配置读取权限 (cfg_read)，已阻止访问。",
            None,
            ops_empty_state(
                TideIcon::Lock,
                "无配置访问权限",
                "请联系平台 Owner 授予 cfg_read 权限。",
            ),
        );
    }

    let rev_btn = dynamic(move || {
        let dom = state.active_config_domain.get();
        let rev_count = state.configs.with(|c| {
            c.as_ref().map_or(0, |all| {
                all.revisions.iter().filter(|r| r.domain == dom).count()
            })
        });
        let d_open = dom.clone();
        icon_action_btn(
            "btnOpenConfigRevisions",
            TideIcon::RotateCcw,
            format!("版本历史 ({rev_count})"),
            V::Secondary,
            true,
            move || {
                state
                    .active_drawer
                    .set(Some(OpsDrawer::ConfigRevisions(d_open.clone())));
            },
        )
    });

    // Left Master Domain Rail
    let rail = ui_col(10.0)
        .w(px(240.0))
        .child(search_bar(
            "ops-cfg-search",
            state.config_search_query,
            "过滤配置域或字段…",
        ))
        .child(dynamic(move || {
            let q = state.config_search_query.get().trim().to_lowercase();
            let active_dom = state.active_config_domain.get();
            let mut list_box = surface_card().p(px(8.0)).gap(px(8.0));
            let mut any_match = false;
            for &(grp_label, domains) in &CONFIG_DOMAIN_GROUPS {
                let matched: Vec<&str> = domains
                    .iter()
                    .copied()
                    .filter(|&k| {
                        if q.is_empty() {
                            return true;
                        }
                        let m = config_domain_meta(k);
                        k.contains(&q)
                            || m.title.to_lowercase().contains(&q)
                            || m.desc.to_lowercase().contains(&q)
                            || cfg_specs(k)
                                .iter()
                                .any(|(_, l, _, _)| l.to_lowercase().contains(&q))
                    })
                    .collect();
                if matched.is_empty() {
                    continue;
                }
                any_match = true;
                let mut gcol =
                    ui_col(2.0).child(view().px(px(8.0)).pt(px(4.0)).pb(px(2.0)).child(txt_sb(
                        grp_label.to_string(),
                        T::MICRO,
                        P::ink3(),
                    )));
                for k in matched {
                    let m = config_domain_meta(k);
                    let is_act = active_dom == k;
                    let icon_col = if is_act { P::accent() } else { P::ink3() };
                    let title_col = if is_act { P::accent() } else { P::ink() };
                    let left = ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tide_icon(domain_icon(k), 14.5, icon_col))
                        .child(
                            ui_col(0.0)
                                .min_w(px(0.0))
                                .child(txt_m(m.title.to_string(), T::CAPTION, title_col))
                                .child(mono(k.to_string(), T::MICRO, P::ink3())),
                        );
                    // Local isolated reactive node per domain so keystrokes in one domain NEVER
                    // recompute diffs for the other 10 domains or rebuild the rail.
                    let right_meta = view().child(dynamic(move || {
                        let ver = state.configs.with(|c| {
                            c.as_ref()
                                .and_then(|all| all.domains.get(k))
                                .map_or(0, |d| d.version)
                        });
                        let dirty = !compute_domain_diffs(state, k).is_empty();
                        ui_row(5.0)
                            .child(domain_status_dot(state, k, dirty))
                            .child(count_chip(format!("v{ver}"), PillTone::Neutral))
                    }));
                    let mut row_btn = ui_pressable(&format!("ops-cfg-tab-{k}"), move || {
                        state.select_config_domain(k);
                    })
                    .w_full()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .child(left)
                    .child(right_meta);
                    row_btn = if is_act {
                        row_btn
                            .bg(P::accent_soft())
                            .border_color(P::accent_border())
                    } else {
                        row_btn
                            .bg(P::transparent())
                            .border_color(P::transparent())
                            .hover(|st| st.bg(P::subtle()))
                    };
                    gcol = gcol.child(row_btn);
                }
                list_box = list_box.child(gcol);
            }
            if !any_match {
                list_box = list_box.child(ops_empty_state(
                    TideIcon::Search,
                    "无匹配的配置域",
                    "请尝试搜索 mail、billing、push 等关键词。",
                ));
            }
            list_box
        }));

    // Right Structured Domain Editor
    let editor = dynamic(move || {
        let dom = state.active_config_domain.get();
        let meta = config_domain_meta(&dom);
        let (ver, updated_at) = state.configs.with(|c| {
            c.as_ref()
                .and_then(|all| all.domains.get(&dom))
                .map_or((0, None), |d| (d.version, d.updated_at.clone()))
        });
        let updated_line = updated_at
            .as_deref()
            .map(|ts| format!("最近更新：{}", short_ts(ts)))
            .unwrap_or_else(|| "初始引导版本 · 尚未修改".to_string());

        let head_left = ui_col(4.0)
            .flex_1()
            .min_w(px(220.0))
            .child(
                ui_row(8.0)
                    .flex_wrap()
                    .child(txt_sb(meta.title.to_string(), T::TITLE, P::ink()))
                    .child(status_pill(format!("v{ver}"), PillTone::Accent, false))
                    .child(mono(format!("domain: {dom}"), T::MICRO, P::ink3())),
            )
            .child(txt(meta.desc.to_string(), T::CAPTION, P::ink2()))
            .child(txt(updated_line, T::MICRO, P::ink3()));

        let head_card = subtle_card(16.0, 0.0).child(
            ui_row(12.0)
                .w_full()
                .flex_wrap()
                .justify_between()
                .items_start()
                .child(head_left)
                .child(render_domain_header_action(state, &dom)),
        );

        let probe_banner = if let Some(slot) = domain_probe_slot(state, &dom) {
            if let Some(msg) = slot.get() {
                let is_err = msg.contains("失败");
                let (bg, fg, bd) = if is_err {
                    (P::red_soft(), P::red(), P::danger_border())
                } else {
                    (P::green_soft(), P::green(), P::green_border())
                };
                ui_row(10.0)
                    .w_full()
                    .justify_between()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(R::SM))
                    .bg(bg)
                    .border_1()
                    .border_color(bd)
                    .child(txt_m(msg, T::CAPTION, fg))
                    .child(ghost_btn("btnDismissProbe", "关闭", move || {
                        slot.set(None)
                    }))
            } else {
                view()
            }
        } else {
            view()
        };

        let dom_conflict = dom.clone();
        let conflict_banner = view().child(dynamic(move || {
            let Some((base_ver, latest_ver)) = domain_version_conflict(state, &dom_conflict) else {
                return view();
            };
            let d_reload = dom_conflict.clone();
            ui_row(10.0)
                .test_id("ops-config-version-conflict-banner")
                .w_full()
                .flex_wrap()
                .justify_between()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(R::SM))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(220.0))
                        .child(tide_icon(TideIcon::AlertTriangle, 14.5, P::amber_text()))
                        .child(txt_m(
                            format!(
                                "服务端版本已前进（当前草稿基准 v{base_ver}，服务端最新 v{latest_ver}）：直接保存将触发 409 乐观锁冲突，请先重新加载最新配置后再合并保存。"
                            ),
                            T::CAPTION,
                            P::amber_text(),
                        )),
                )
                .child(sec_btn(
                    "btnReloadLatestDomain",
                    format!("重新加载 v{latest_ver}"),
                    move || {
                        if let Some(cfg) = state.configs.get_untracked() {
                            hydrate_domain(state, &cfg, &d_reload);
                            state.show_toast(
                                format!("已重新加载配置域 {d_reload} 最新版本 v{latest_ver}"),
                                OpsToastTone::Info,
                            );
                        }
                    },
                ))
        }));

        let access = domain_write_access(state, &dom);
        let rbac_banner = match access {
            DomainWriteAccess::ReadOnlyTrustBoundary => ui_row(10.0)
                .test_id("ops-config-trust-readonly-banner")
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(R::SM))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .child(tide_icon(TideIcon::Lock, 14.5, P::amber_text()))
                .child(txt_m(
                    format!(
                        "只读保护：配置域 {dom} 属于信任边界，保存与回滚需要 cfg_trust 权限（仅限 Owner 超级管理员）。当前角色仅可查看配置与执行已保存配置的连通性探测。"
                    ),
                    T::CAPTION,
                    P::amber_text(),
                )),
            DomainWriteAccess::ReleaseDrainOnly => ui_row(10.0)
                .test_id("ops-config-release-drain-only-notice")
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line_strong())
                .child(tide_icon(TideIcon::Info, 14.5, P::ink2()))
                .child(txt_m(
                    "当前角色具备 drain 维护排空权限：可修改并保存「全站维护排空广播」与「全站维护横幅文案」；客户端版本与 Web Client 基础 URL 修改及历史回滚需 cfg_trust（Owner）权限。",
                    T::CAPTION,
                    P::ink2(),
                )),
            _ => view(),
        };

        let ds = dom.clone();
        let save_card = perm_when(state, "cfg", move || {
            let d_save = ds.clone();
            let save_btn = dynamic(move || {
                let d = d_save.clone();
                let busy = state.mutation_busy.get();
                let acc = domain_write_access(state, &d);
                let diffs = compute_domain_diffs(state, &d);
                let perm_allowed = match acc {
                    DomainWriteAccess::Full => true,
                    DomainWriteAccess::ReleaseDrainOnly => !release_has_non_drain_diffs(&diffs),
                    DomainWriteAccess::ReadOnlyTrustBoundary | DomainWriteAccess::ReadOnlyNoCfg => {
                        false
                    }
                };
                let enabled = perm_allowed && !busy;
                let var = if !perm_allowed {
                    V::Secondary
                } else {
                    config_save_button_variant(state, &d)
                };
                let lbl = if busy {
                    "保存中…"
                } else if !perm_allowed {
                    "保存受限（需 cfg_trust）"
                } else {
                    "保存并热生效 (PUT)"
                };
                oarchat_action_button(
                    "btnSaveConfig",
                    None,
                    lbl,
                    var,
                    ViewportProfile::default(),
                    enabled,
                    false,
                    false,
                    move || {
                        save_cfg(state, &d, None);
                    },
                )
            });
            let d_reset = ds.clone();
            let reset_btn = busy_btn(
                "btnResetConfigDraft",
                "重置为已保存值",
                "重置为已保存值",
                V::Secondary,
                state.mutation_busy,
                move || {
                    if let Some(cfg) = state.configs.get_untracked() {
                        hydrate_domain(state, &cfg, &d_reset);
                        state.show_toast("已还原当前配置域至服务端生效值", OpsToastTone::Info);
                    }
                },
            );
            fieldset_card(
                "变更审计与乐观锁提交",
                "携带 expected_version 乐观锁落库并通过 PostgreSQL NOTIFY 全集群热生效",
                ui_col(12.0)
                    .child(field_grid(vec![
                        labeled_field(
                            "工单号",
                            "ticket_id",
                            "cfg-ticket-id",
                            state.config_ticket_id,
                            "OPS-WEB",
                            true,
                            false,
                            false,
                        ),
                        labeled_field(
                            "变更原因",
                            "reason",
                            "cfg-change-note",
                            state.config_change_note,
                            "说明本次动态配置变更原因",
                            false,
                            false,
                            false,
                        ),
                    ]))
                    .child(ui_row(8.0).flex_wrap().child(save_btn).child(reset_btn)),
            )
        });

        ui_col(14.0)
            .flex_1()
            .min_w(px(360.0))
            .max_w(px(860.0))
            .child(head_card)
            .child(rbac_banner)
            .child(conflict_banner)
            .child(probe_banner)
            .child(render_domain_sections(state, &dom))
            .child(save_card)
    });

    let layout = ui_row(18.0)
        .w_full()
        .flex_wrap()
        .items_start()
        .child(rail)
        .child(editor);

    page_shell(
        "动态配置中心",
        "按 11 个独立域分类管理平台运行参数，支持乐观锁版本保护、密文状态可视化、域级连通性探测与历史版本一键回滚。",
        Some(view().child(rev_btn)),
        layout,
    )
}

pub fn render_revisions_drawer(state: OpsConsoleState, dom: String) -> View {
    let meta = config_domain_meta(&dom);
    let (cur_ver, revs) = state.configs.with(|c| {
        let cur = c
            .as_ref()
            .and_then(|all| all.domains.get(&dom))
            .map_or(0, |d| d.version);
        let list: Vec<OpsConfigRevision> = c
            .as_ref()
            .map(|all| {
                all.revisions
                    .iter()
                    .filter(|r| r.domain == dom)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        (cur, list)
    });
    if revs.is_empty() {
        return ops_empty_state(
            TideIcon::Clock,
            "暂无历史变更记录",
            &format!(
                "配置域 {} ({}) 当前处于初始引导版本 v{}。",
                meta.title, dom, cur_ver
            ),
        );
    }
    let can_rollback = domain_write_access(state, &dom) == DomainWriteAccess::Full;
    let notice = if !can_rollback && state.has_perm("cfg") {
        ui_row(8.0)
            .test_id("ops-revisions-trust-readonly-notice")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .child(tide_icon(TideIcon::Lock, 13.5, P::amber_text()))
            .child(txt(
                "回滚该配置域的历史快照需要 cfg_trust（Owner）权限，当前账号仅可审阅变更历史。",
                T::MICRO,
                P::amber_text(),
            ))
    } else {
        view()
    };
    revs.into_iter()
        .fold(ui_col(10.0).child(notice), |col, r| {
            let is_cur = r.version == cur_ver;
            let dom_c = dom.clone();
            let target_v = r.version;
            let act = if can_rollback && !is_cur {
                busy_btn(
                    &format!("btnRollback-{dom_c}-v{target_v}"),
                    "回滚至此版本",
                    "回滚中…",
                    V::Secondary,
                    state.mutation_busy,
                    move || {
                        if state.mutation_busy.get_untracked() {
                            return;
                        }
                        let raw_tid = state.config_ticket_id.get_untracked();
                        let tid = if raw_tid.trim().is_empty() {
                            "OPS-CONFIG-ROLLBACK".to_string()
                        } else {
                            raw_tid.trim().to_string()
                        };
                        let unsaved_n = compute_domain_diffs(state, &dom_c).len();
                        let pl = serde_json::to_value(OpsRollbackConfigRequest {
                            expected_version: Some(cur_ver),
                            target_version: Some(target_v),
                            ticket_id: tid.clone(),
                            reason: format!("从运维后台回滚配置域 {dom_c} 至 v{target_v}"),
                        })
                        .unwrap_or_else(|_| json!({}));
                        let mut body = format!(
                            "将创建新版本快照恢复 {dom_c} 的 v{target_v} 配置与密文（工单 [{tid}]），并实时热生效至全集群。"
                        );
                        if unsaved_n > 0 {
                            body.push_str(&format!(
                                "\n注意：当前配置域存在 {unsaved_n} 项未保存的本地草稿修改，回滚后将被覆盖或失效。"
                            ));
                        }
                        state.active_drawer.set(None);
                        state.pending_confirm.set(Some(PendingConfirm::new(
                            [
                                format!("确认回滚 {dom_c} 至 v{target_v}？"),
                                body,
                                "确认回滚".into(),
                                "POST".into(),
                                format!("/ops/v1/config/{dom_c}/rollback"),
                                format!("已将配置域 {dom_c} 回滚至 v{target_v}"),
                            ],
                            true,
                            pl,
                        )));
                    },
                )
            } else {
                view()
            };
            let card = subtle_card(12.0, 6.0).child(
                ui_row(10.0)
                    .w_full()
                    .justify_between()
                    .items_start()
                    .child(
                        ui_col(4.0)
                            .flex_1()
                            .child(
                                ui_row(6.0)
                                    .child(status_pill(
                                        format!("v{}", r.version),
                                        if is_cur {
                                            PillTone::Accent
                                        } else {
                                            PillTone::Neutral
                                        },
                                        false,
                                    ))
                                    .child(if is_cur {
                                        view().child(txt_sb("当前生效", T::MICRO, P::accent()))
                                    } else {
                                        view()
                                    })
                                    .child(mono(short_ts(&r.created_at), T::MICRO, P::ink3())),
                            )
                            .child(txt(r.change_note, T::CAPTION, P::ink()))
                            .child(txt(
                                format!(
                                    "操作员：{}",
                                    r.operator_name.as_deref().unwrap_or("System")
                                ),
                                T::MICRO,
                                P::ink3(),
                            )),
                    )
                    .child(act),
            );
            col.child(card)
        })
}

pub fn render_unsaved_bar(state: OpsConsoleState) -> View {
    view()
        .absolute()
        .inset_0()
        .flex_col()
        .items_center()
        .justify_end()
        .pb(px(18.0))
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let dom = state.active_config_domain.get();
            let diffs = compute_domain_diffs(state, &dom);
            if diffs.is_empty() || !state.has_perm("cfg") {
                return view();
            }
            let acc = domain_write_access(state, &dom);
            let can_commit = match acc {
                DomainWriteAccess::Full => true,
                DomainWriteAccess::ReleaseDrainOnly => !release_has_non_drain_diffs(&diffs),
                DomainWriteAccess::ReadOnlyTrustBoundary | DomainWriteAccess::ReadOnlyNoCfg => {
                    false
                }
            };
            let count = diffs.len();
            let d_discard = dom.clone();
            let busy = state.mutation_busy.get();
            let summary = if can_commit {
                format!("配置域 {dom} 有 {count} 项未保存更改")
            } else {
                format!("配置域 {dom} 有 {count} 项草稿更改（需 cfg_trust 权限方可保存）")
            };
            let review_btn = if can_commit {
                oarchat_action_button(
                    "btnFloatingReviewConfig",
                    None,
                    if busy {
                        "保存中…"
                    } else {
                        "审阅并热生效"
                    },
                    if state.has_blocking_overlay() {
                        V::Secondary
                    } else {
                        V::Primary
                    },
                    ViewportProfile::default(),
                    !busy,
                    false,
                    false,
                    move || {
                        if !state.mutation_busy.get_untracked() {
                            state.config_review_modal_open.set(true);
                        }
                    },
                )
            } else {
                oarchat_action_button(
                    "btnFloatingReviewConfig",
                    None,
                    "需要 cfg_trust 权限",
                    V::Secondary,
                    ViewportProfile::default(),
                    false,
                    false,
                    false,
                    || {},
                )
            };
            ui_row(12.0)
                .test_id("ops-config-unsaved-bar")
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(12.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .child(
                    view()
                        .w(px(8.0))
                        .h(px(8.0))
                        .rounded(px(R::FULL))
                        .bg(if can_commit { P::amber() } else { P::red() }),
                )
                .child(txt_m(summary, T::CAPTION, P::ink()))
                .child(oarchat_action_button(
                    "btnFloatingDiscardConfig",
                    None,
                    "放弃修改",
                    V::Ghost,
                    ViewportProfile::default(),
                    !busy,
                    false,
                    false,
                    move || {
                        if let Some(cfg) = state.configs.get_untracked() {
                            hydrate_domain(state, &cfg, &d_discard);
                            state.show_toast("已放弃当前配置域的未保存修改", OpsToastTone::Info);
                        }
                    },
                ))
                .child(review_btn)
        }))
}

pub fn render_save_review_modal(state: OpsConsoleState) -> View {
    let dom = state.active_config_domain.get();
    let meta = config_domain_meta(&dom);
    let latest_ver = state.configs.with(|c| {
        c.as_ref()
            .and_then(|all| all.domains.get(&dom))
            .map_or(0, |d| d.version)
    });
    let base_ver = state
        .config_base_versions
        .with(|v| v.get(&dom).copied())
        .unwrap_or(latest_ver);
    let conflict = domain_version_conflict(state, &dom);
    let diffs = compute_domain_diffs(state, &dom);
    let acc = domain_write_access(state, &dom);
    let can_commit = match acc {
        DomainWriteAccess::Full => true,
        DomainWriteAccess::ReleaseDrainOnly => !release_has_non_drain_diffs(&diffs),
        DomainWriteAccess::ReadOnlyTrustBoundary | DomainWriteAccess::ReadOnlyNoCfg => false,
    };
    let on_close = move || {
        if !state.mutation_busy.get_untracked() {
            state.config_review_modal_open.set(false);
        }
    };
    let d_save = dom.clone();
    let on_commit = move || {
        if state.mutation_busy.get_untracked() {
            return;
        }
        save_cfg(
            state,
            &d_save,
            Some(Box::new(move || {
                state.config_review_modal_open.set(false);
            })),
        );
    };

    let diff_list = diffs.into_iter().fold(ui_col(6.0).w_full(), |col, df| {
        let old_pill = view()
            .min_w(px(0.0))
            .max_w(px(210.0))
            .overflow_hidden()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .bg(P::diff_del_bg())
            .child(
                mono(
                    if df.old_val.is_empty() {
                        "(空)".into()
                    } else {
                        df.old_val
                    },
                    11.0,
                    P::diff_del_text(),
                )
                .truncate(),
            );
        let new_pill = view()
            .min_w(px(0.0))
            .max_w(px(210.0))
            .overflow_hidden()
            .px(px(6.0))
            .py(px(2.0))
            .rounded(px(5.0))
            .bg(P::diff_add_bg())
            .child(
                mono(
                    if df.new_val.is_empty() {
                        "(空)".into()
                    } else {
                        df.new_val
                    },
                    11.0,
                    P::diff_add_text(),
                )
                .truncate(),
            );
        col.child(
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
                    mono(df.key, T::MICRO, P::ink())
                        .font_weight(FontWeight::MEDIUM)
                        .min_w(px(0.0))
                        .max_w(px(200.0))
                        .truncate(),
                )
                .child(
                    ui_row(6.0)
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .flex_wrap()
                        .child(old_pill)
                        .child(txt("→", T::MICRO, P::ink3()))
                        .child(new_pill),
                ),
        )
    });

    let conflict_alert = if let Some((bv, lv)) = conflict {
        ui_row(8.0)
            .test_id("ops-config-review-conflict-banner")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .child(tide_icon(TideIcon::AlertTriangle, 14.0, P::amber_text()))
            .child(txt_m(
                format!(
                    "版本冲突预警：服务端已更新至 v{lv}，但本次提交基准仍为 expected_version: {bv}。继续提交将被服务端以 409 拒绝以保护他人变更。"
                ),
                T::MICRO,
                P::amber_text(),
            ))
    } else {
        view()
    };

    let trust_alert = if !can_commit {
        ui_row(8.0)
            .test_id("ops-config-review-trust-banner")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::red_soft())
            .border_1()
            .border_color(P::danger_border())
            .child(tide_icon(TideIcon::Lock, 14.0, P::red()))
            .child(txt_m(
                "权限不足：本次变更包含信任边界字段，需要 cfg_trust（Owner）权限方可提交。",
                T::MICRO,
                P::red(),
            ))
    } else {
        view()
    };

    let commit_cb = std::rc::Rc::new(on_commit);
    let close_cb = std::rc::Rc::new(on_close);
    let footer = dynamic(move || {
        let busy = state.mutation_busy.get();
        let c1 = close_cb.clone();
        let c2 = commit_cb.clone();
        ui_row(8.0)
            .w_full()
            .justify_end()
            .pt(px(6.0))
            .child(oarchat_action_button(
                "btnCancelReviewSave",
                None,
                "取消",
                V::Secondary,
                ViewportProfile::default(),
                !busy,
                false,
                false,
                move || c1(),
            ))
            .child(oarchat_action_button(
                "btnConfirmReviewSave",
                None,
                if busy {
                    "保存中…"
                } else {
                    "确认保存并热生效"
                },
                V::Primary,
                ViewportProfile::default(),
                !busy && can_commit,
                false,
                false,
                move || c2(),
            ))
    });

    let card = ui_col(12.0)
        .test_id("ops-config-review-dialog")
        .relative()
        .w(px(520.0))
        .max_w(px(520.0))
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(txt_sb(
            format!("审阅并热生效 · {} (v{base_ver} → v{})", meta.title, base_ver + 1),
            T::TITLE,
            P::ink(),
        ))
        .child(txt(
            format!("将携带乐观锁 expected_version: {base_ver} 写入配置并通过 PostgreSQL NOTIFY 广播至全部后端节点。"),
            T::CAPTION,
            P::ink2(),
        ))
        .child(conflict_alert)
        .child(trust_alert)
        .child(scroll().max_h(px(220.0)).bounces(false).child(diff_list))
        .child(field_grid(vec![
            labeled_field("工单号", "ticket_id", "review-cfg-ticket", state.config_ticket_id, "OPS-WEB", true, false, true),
            labeled_field("变更说明", "reason", "review-cfg-reason", state.config_change_note, "说明本次配置变更原因", false, false, true),
        ]))
        .child(footer);

    let scrim = view()
        .test_id("ops-config-review-scrim")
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

pub(crate) fn config_save_button_variant(state: OpsConsoleState, domain: &str) -> V {
    let floating_primary_visible = !compute_domain_diffs(state, domain).is_empty();
    if floating_primary_visible || state.has_blocking_overlay() {
        V::Secondary
    } else {
        V::Primary
    }
}

fn save_cfg(state: OpsConsoleState, domain: &str, on_ok: Option<Box<dyn FnOnce()>>) {
    if state.mutation_busy.get_untracked() {
        return;
    }
    match domain_write_access(state, domain) {
        DomainWriteAccess::ReadOnlyNoCfg => {
            return state.show_toast("当前角色缺少 cfg 写权限", OpsToastTone::Error);
        }
        DomainWriteAccess::ReadOnlyTrustBoundary => {
            return state.show_toast(
                "修改该信任边界配置域需要 cfg_trust 权限（仅限 Owner）",
                OpsToastTone::Error,
            );
        }
        DomainWriteAccess::ReleaseDrainOnly => {
            if release_has_non_drain_diffs(&compute_domain_diffs(state, domain)) {
                return state.show_toast(
                    "当前角色仅允许修改 release 的维护排空开关与横幅，修改版本/基础 URL 需要 cfg_trust 权限",
                    OpsToastTone::Error,
                );
            }
        }
        DomainWriteAccess::Full => {}
    }
    let snap = state
        .configs
        .get_untracked()
        .and_then(|c| c.domains.get(domain).cloned());
    let expected_version = state
        .config_base_versions
        .with_untracked(|v| v.get(domain).copied())
        .or_else(|| snap.as_ref().map(|d| d.version));
    let mut merged = snap
        .map(|d| d.config_public)
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    let mut secrets = BTreeMap::new();
    let clr = if domain_write_access(state, domain) == DomainWriteAccess::ReleaseDrainOnly {
        if let Some(obj) = merged.as_object_mut() {
            obj.insert(
                "drain_mode".into(),
                json!(state.maintenance_active.get_untracked()),
            );
            obj.insert(
                "maintenance_banner".into(),
                json!(state.maintenance_banner_input.get_untracked().trim()),
            );
        }
        Vec::new()
    } else {
        match patch_domain(state, domain, merged.as_object_mut().unwrap(), &mut secrets) {
            Ok(c) => c,
            Err(m) => return state.show_toast(m, OpsToastTone::Error),
        }
    };
    let req = OpsUpdateDomainConfigRequest {
        expected_version,
        config_public: merged,
        secrets,
        ticket_id: state.config_ticket_id.get_untracked(),
        reason: state.config_change_note.get_untracked(),
    };
    let msg = format!("配置域 {domain} 已通过乐观锁校验并热生效");
    let body = serde_json::to_value(&req).unwrap_or_else(|_| json!({}));
    state.mutate_on_ok(
        "PUT",
        &format!("/ops/v1/config/{domain}"),
        body,
        &msg,
        OpsToastTone::Success,
        clr,
        on_ok,
    );
}
