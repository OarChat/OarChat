use crate::config::{
    MailTransport, is_acceptable_jwt_secret, validate_base_url, validate_resend_from,
};
use crate::email_tokens::{
    LogMailer, MailDeliveryPolicy, Mailer, RESEND_API_URL, ResendMailer,
    UnconfiguredProductionMailer, WebhookMailer,
};
use crate::error::{ApiError, ApiResult};
use crate::oauth::{OAuthConfig, OAuthProviderConfig};
use crate::storage::{S3Config, S3Storage, Storage, normalize_s3_target_key};
use anyhow::{Context, Result, anyhow, bail};
use arc_swap::ArcSwap;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rand::RngCore;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::postgres::PgListener;
use sqlx::{PgPool, Row};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{Semaphore, watch};
use uuid::Uuid;

macro_rules! mk {
    (=> $ty:ident { $($f:ident $(: $v:expr)?),* $(,)? }) => { $ty { $($f $(: $v)?,)* } };
}
macro_rules! q_exec { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.execute($ex).await }; }
macro_rules! q_all  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_all($ex).await }; }
macro_rules! sc_opt { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_optional($ex).await }; }
macro_rules! sc_one { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_one($ex).await }; }
macro_rules! fn_defs {
    ($($(#[$m:meta])* $vis:vis fn $name:ident $(<$lt:lifetime>)? ($($args:tt)*) $(-> $ret:ty)? => $body:block)*) => {
        $($(#[$m])* $vis fn $name $(<$lt>)? ($($args)*) $(-> $ret)? $body)*
    };
}
macro_rules! async_fn_defs {
    ($($(#[$m:meta])* $vis:vis async fn $name:ident $(<$lt:lifetime>)? ($($args:tt)*) $(-> $ret:ty)? => $body:block)*) => {
        $($(#[$m])* $vis async fn $name $(<$lt>)? ($($args)*) $(-> $ret)? $body)*
    };
}
macro_rules! str_consts {
    ($name:ident [$n:literal] = [$($v:literal),*]) => { pub const $name: [&str; $n] = [$($v),*]; };
}
str_consts! { ALL_DOMAINS [11] = ["mail", "auth", "oauth", "push", "storage", "messaging", "plans", "ratelimit", "release", "ops_self", "billing"] }
pub const NOTIFY_CHANNEL: &str = "oarchat_cfg_reload";
pub const GOOGLE_AUTHORIZE_URL_OFFICIAL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN_URL_OFFICIAL: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_USERINFO_URL_OFFICIAL: &str = "https://openidconnect.googleapis.com/v1/userinfo";
pub const WAFFO_API_BASE_URL_OFFICIAL: &str = "https://api.waffo.ai";

#[derive(Clone)]
pub struct ConfigCrypto {
    key: [u8; 32],
}
impl std::fmt::Debug for ConfigCrypto {
    fn_defs! { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result => { f.debug_struct("ConfigCrypto").field("key", &"[REDACTED]").finish() } }
}
impl ConfigCrypto {
    fn_defs! {
        pub fn new(key: [u8; 32]) -> Self => { Self { key } }
        fn aead_key(&self) -> Result<LessSafeKey> => {
            UnboundKey::new(&AES_256_GCM, &self.key).map(LessSafeKey::new).map_err(|_| anyhow!("invalid AES-256-GCM key"))
        }
        pub fn encrypt_json(&self, domain: &str, secrets: &Map<String, Value>) -> Result<Vec<u8>> => {
            self.encrypt_bytes(domain, &serde_json::to_vec(secrets)?)
        }
        pub fn decrypt_json(&self, domain: &str, blob: &[u8]) -> Result<Map<String, Value>> => {
            Ok(serde_json::from_slice(&self.decrypt_bytes(domain, blob)?)?)
        }
        pub fn encrypt_text(&self, domain: &str, plaintext: &str) -> Result<Vec<u8>> => {
            self.encrypt_bytes(domain, plaintext.as_bytes())
        }
        pub fn decrypt_text(&self, domain: &str, blob: &[u8]) -> Result<String> => {
            String::from_utf8(self.decrypt_bytes(domain, blob)?).map_err(|_| anyhow!("decrypted text is not valid UTF-8"))
        }
        fn encrypt_bytes(&self, domain: &str, plaintext: &[u8]) -> Result<Vec<u8>> => {
            let mut nonce = [0u8; 12];
            rand::rngs::OsRng.fill_bytes(&mut nonce);
            let mut buf = plaintext.to_vec();
            self.aead_key()?.seal_in_place_append_tag(Nonce::assume_unique_for_key(nonce), Aad::from(domain.as_bytes()), &mut buf)
                .map_err(|_| anyhow!("AES-256-GCM encryption failed"))?;
            Ok([nonce.as_slice(), &buf].concat())
        }
        fn decrypt_bytes(&self, domain: &str, blob: &[u8]) -> Result<Vec<u8>> => {
            if blob.len() < 28 { bail!("ciphertext too short"); }
            let (nonce, mut buf): ([u8; 12], Vec<u8>) = (blob[..12].try_into().unwrap(), blob[12..].to_vec());
            let plain = self.aead_key()?.open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(domain.as_bytes()), &mut buf)
                .map_err(|_| anyhow!("AES-256-GCM decryption or authentication failed"))?;
            Ok(plain.to_vec())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpNet {
    V4 { network: u32, mask: u32 },
    V6 { network: u128, mask: u128 },
}
impl IpNet {
    fn_defs! {
        pub fn contains(self, ip: IpAddr) -> bool => {
            match (self, canonicalize_ip(ip)) {
                (Self::V4 { network, mask }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == network,
                (Self::V6 { network, mask }, IpAddr::V6(v6)) => (u128::from(v6) & mask) == network,
                _ => false,
            }
        }
        /// Returns `true` when the CIDR covers an overly broad supernet for a
        /// trusted reverse-proxy allowlist (`< /16` IPv4, `< /24` non-CGNAT IPv4,
        /// or `< /64` IPv6) where sibling workloads could spoof `X-Forwarded-For`.
        pub fn is_overly_broad_proxy_cidr(self) -> bool => {
            match self {
                Self::V4 { network, mask } => {
                    let prefix = mask.count_ones();
                    let is_cgnat = prefix >= 10 && (network & 0xFFC0_0000) == 0x6440_0000;
                    prefix < 16 || (!is_cgnat && prefix < 24)
                }
                Self::V6 { mask, .. } => mask.count_ones() < 64,
            }
        }
    }
}

fn_defs! {
    pub fn mask_secret(raw: &str) -> String => {
        let t = raw.trim();
        if t.is_empty() { return String::new(); }
        let ch: Vec<char> = t.chars().collect();
        if ch.len() < 16 { "••••••••".into() }
        else if ch.len() < 20 { format!("••••••••{}", ch[ch.len() - 4..].iter().collect::<String>()) }
        else { format!("{}••••••••{}", ch[..4].iter().collect::<String>(), ch[ch.len() - 4..].iter().collect::<String>()) }
    }
    pub fn build_masked_map(secrets: &Map<String, Value>) -> Value => {
        Value::Object(secrets.iter().filter_map(|(k, v)| v.as_str().filter(|s| !s.trim().is_empty()).map(|s| (k.clone(), Value::String(mask_secret(s))))).collect())
    }
    fn canonicalize_ip(ip: IpAddr) -> IpAddr => {
        match ip { IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4), v4 => v4 }
    }
    pub fn parse_cidr_or_ip(raw: &str) -> std::result::Result<IpNet, String> => {
        let token = raw.split_whitespace().next().unwrap_or("").trim();
        if token.is_empty() { return Err("empty IP/CIDR entry".into()); }
        let (addr, pfx_opt) = token.split_once('/').map_or((token, None), |(a, p)| (a.trim(), Some(p.trim())));
        let ip: IpAddr = addr.parse().map_err(|_| format!("invalid IP address `{addr}` in `{token}`"))?;
        let parse_pfx = |max: u8, ver: &str| match pfx_opt {
            Some(p) => p.parse::<u8>().ok().filter(|&b| b <= max).ok_or_else(|| format!("invalid {ver} prefix length `{p}` in `{token}`")),
            None => Ok(max),
        };
        match canonicalize_ip(ip) {
            IpAddr::V4(v4) => {
                let p = parse_pfx(32, "IPv4")?;
                let mask = if p == 0 { 0 } else { u32::MAX << (32 - p) };
                Ok(IpNet::V4 { network: u32::from(v4) & mask, mask })
            }
            IpAddr::V6(v6) => {
                let p = parse_pfx(128, "IPv6")?;
                let mask = if p == 0 { 0 } else { u128::MAX << (128 - p) };
                Ok(IpNet::V6 { network: u128::from(v6) & mask, mask })
            }
        }
    }
    pub fn validate_cidr_entries(entries: Vec<String>, field_name: &str) -> ApiResult<Vec<String>> => {
        entries.into_iter().map(|e| e.trim().to_string()).filter(|e| !e.is_empty()).map(|e| {
            parse_cidr_or_ip(&e).map_err(|msg| ApiError::bad_request("invalid_cidr", format!("{field_name} 网段格式无效：{msg}")))?;
            Ok(e)
        }).collect()
    }
    pub fn ip_matches_any_cidr(ip_str: &str, entries: &[String]) -> bool => {
        ip_str.trim().parse::<IpAddr>().is_ok_and(|ip| entries.iter().filter_map(|r| parse_cidr_or_ip(r).ok()).any(|n| n.contains(ip)))
    }
    pub fn admin_ip_allowed(peer_ip: Option<&str>, allowed_cidrs: &[String]) -> bool => {
        let Some(ip_str) = peer_ip.map(str::trim).filter(|ip| !ip.is_empty()) else {
            return false;
        };
        if allowed_cidrs.is_empty() {
            // Fail closed to loopback-only when no explicit admin CIDR allowlist is configured.
            ip_str.parse::<IpAddr>().is_ok_and(crate::net_guard::is_loopback_ip)
        } else {
            ip_matches_any_cidr(ip_str, allowed_cidrs)
        }
    }
    pub fn env_host_allowlist(var: &str) -> Vec<String> => {
        std::env::var(var)
            .ok()
            .map(|raw| raw.split(',').map(crate::net_guard::normalize_host).filter(|h| !h.is_empty()).collect())
            .unwrap_or_default()
    }
    /// Returns the allowed object storage endpoint hosts for deployed environments:
    /// explicit `ALLOWED_STORAGE_ENDPOINT_HOSTS` plus any startup-provisioned
    /// `S3_ENDPOINT` / `CN_S3_ENDPOINT` hosts.
    pub fn allowed_storage_endpoint_hosts() -> Vec<String> => {
        let mut hosts = env_host_allowlist("ALLOWED_STORAGE_ENDPOINT_HOSTS");
        for env_key in ["S3_ENDPOINT", "CN_S3_ENDPOINT"] {
            if let Ok(raw) = std::env::var(env_key)
                && let Ok(parsed) = reqwest::Url::parse(raw.trim())
                && let Some(h) = parsed.host_str()
            {
                let norm = crate::net_guard::normalize_host(h);
                if !norm.is_empty() && !hosts.contains(&norm) {
                    hosts.push(norm);
                }
            }
        }
        hosts
    }
    /// Fail-closed storage endpoint host allowlist enforcement in deployed environments.
    pub fn validate_storage_endpoint_allowed(parsed: &reqwest::Url, app_env: &str) -> ApiResult<()> => {
        if !crate::config::is_deployed_env(app_env) {
            return Ok(());
        }
        let allowlist = allowed_storage_endpoint_hosts();
        let host = parsed.host_str().unwrap_or_default();
        if allowlist.is_empty() || !host_matches_allowlist(host, &allowlist) {
            return Err(ApiError::bad_request(
                "storage_endpoint_not_allowed",
                "生产/预发环境必须通过 ALLOWED_STORAGE_ENDPOINT_HOSTS（或启动环境变量 S3_ENDPOINT / CN_S3_ENDPOINT）白名单放行对象存储端点",
            ));
        }
        Ok(())
    }
    pub fn host_matches_allowlist(host: &str, allowlist: &[String]) -> bool => {
        let h = crate::net_guard::normalize_host(host);
        allowlist.iter().any(|entry| {
            if let Some(suffix) = entry.strip_prefix("*.") {
                h == suffix || h.ends_with(&format!(".{suffix}"))
            } else {
                h == *entry
            }
        })
    }
    pub fn validate_endpoint_ssrf_static(raw_url: &str, setting: &str, app_env: &str, allow_loopback_in_dev: bool) -> ApiResult<reqwest::Url> => {
        validate_endpoint_ssrf_static_with_private_lan(raw_url, setting, app_env, allow_loopback_in_dev, false)
    }
    pub fn validate_endpoint_ssrf_static_with_private_lan(raw_url: &str, setting: &str, app_env: &str, allow_loopback_in_dev: bool, allow_private_lan: bool) -> ApiResult<reqwest::Url> => {
        let parsed = reqwest::Url::parse(raw_url.trim())
            .map_err(|e| ApiError::bad_request("invalid_endpoint_url", format!("{setting} 不是合法的 URL：{e}")))?;
        let deployed = crate::config::is_deployed_env(app_env);
        if deployed && parsed.scheme() != "https" && !allow_private_lan {
            return Err(ApiError::bad_request("endpoint_https_required", format!("生产/预发环境要求 {setting} 必须使用 https://")));
        }
        let allow_lb = allow_loopback_in_dev && !deployed;
        crate::net_guard::ensure_ssrf_safe_url_with_private_lan(&parsed, allow_lb, allow_private_lan)
            .map_err(|msg| ApiError::bad_request("endpoint_ssrf_blocked", format!("{setting} 被 SSRF 安全策略拒绝：{msg}")))?;
        Ok(parsed)
    }
    fn is_self_hosted_coolify_sslip_http(raw_url: &str) -> bool => {
        let env_sh = env_nonempty("OARCHAT_SELF_HOSTED").is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
        });
        if !env_sh {
            return false;
        }
        reqwest::Url::parse(raw_url.trim()).ok().is_some_and(|u| {
            u.scheme() == "http"
                && u.host_str()
                    .map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase())
                    .is_some_and(|h| h.ends_with(".sslip.io"))
        })
    }
    pub fn validate_release_app_base_hosts(pub_val: &Value, allowed_hosts: &[String], app_env: &str) -> ApiResult<()> => {
        if !crate::config::is_deployed_env(app_env) {
            return Ok(());
        }
        let cfg: ReleaseDomainConfig = parse_domain_cfg(pub_val, "invalid_release_config")?;
        for (setting, raw) in [("APP_BASE_URL", &cfg.app_base_url), ("PUBLIC_API_BASE_URL", &cfg.public_api_base_url)] {
            if raw.trim().is_empty() { continue; }
            let parsed = if is_self_hosted_coolify_sslip_http(raw) {
                let u = reqwest::Url::parse(raw.trim())
                    .map_err(|e| ApiError::bad_request("invalid_endpoint_url", format!("{setting} 不是合法的 URL：{e}")))?;
                crate::net_guard::ensure_ssrf_safe_url(&u, false)
                    .map_err(|msg| ApiError::bad_request("endpoint_ssrf_blocked", format!("{setting} 被 SSRF 安全策略拒绝：{msg}")))?;
                u
            } else {
                validate_endpoint_ssrf_static(raw, setting, app_env, false)?
            };
            let host = parsed.host_str().unwrap_or_default();
            if allowed_hosts.is_empty() || !host_matches_allowlist(host, allowed_hosts) {
                return Err(ApiError::bad_request(
                    "release_host_not_allowed",
                    format!("生产/预发环境禁止将 {setting} 指向未在启动白名单中的域名 `{host}`"),
                ));
            }
        }
        Ok(())
    }
}

macro_rules! domain_structs {
    ($($name:ident { $($f:ident : $ty:ty = $def:expr),* $(,)? })*) => {
        $(
            #[derive(Debug, Clone, Serialize, Deserialize)] #[serde(default)]
            pub struct $name { $(pub $f: $ty,)* }
            impl Default for $name { fn default() -> Self { Self { $($f: $def,)* } } }
        )*
    };
}

fn plan_tpl(storage_gb: i64, max_file_mb: i64, webhooks: i32) -> PlanTierTemplate {
    mk! { => PlanTierTemplate { seats: None, storage_gb, max_file_mb, webhooks, history_days: None } }
}

domain_structs! {
    MailDomainConfig {
        transport: String = "log".into(), resend_api_url: String = RESEND_API_URL.into(),
        mail_from: String = "oarchat@localhost".into(), webhook_url: String = String::new(),
        verify_ttl_hours: i64 = 24, verify_ttl_minutes: i64 = 15, reset_ttl_minutes: i64 = 30, password_change_ttl_minutes: i64 = 10,
        max_pending_jobs: i64 = 10_000, batch_size: i64 = 10, max_attempts: i32 = 10,
        subject_prefix: String = "[OarChat]".into(),
        verify_subject_zh: String = "验证你的 OarChat 邮箱".into(),
        verify_body_zh: String = "你好 {{display_name}}，请在应用内输入以下 6 位邮箱验证码完成验证（{{ttl_minutes}} 分钟内有效）：\n{{code}}".into(),
        reset_subject_zh: String = "重置你的 OarChat 密码".into(),
        reset_body_zh: String = "你正在重置 OarChat 登录密码。请在应用内输入以下 6 位邮箱验证码（{{ttl_minutes}} 分钟内有效）：\n{{code}}".into(),
        recovery_subject_zh: String = "[OarChat 官方救援] 重置并恢复你的账号访问".into(),
        recovery_body_zh: String = "OarChat 官方支持团队已核验你的工单，请在 {{ttl_minutes}} 分钟内打开以下单次救援链接设置新密码：\n{{action_url}}".into(),
        password_change_subject_zh: String = "修改密码安全验证码".into(),
        password_change_body_zh: String = "你好 {{display_name}}，你正在修改 OarChat 登录密码。请在应用内输入以下 6 位验证码（{{ttl_minutes}} 分钟内有效）：\n{{code}}".into(),
    }
    AuthDomainConfig {
        public_registration: bool = true, require_verify_for_create_ws: bool = false,
        max_free_workspaces_per_user: i64 = 10,
        blocked_domains: Vec<String> = ["tempmail.biz", "mailinator.com", "10minutemail.com"].into_iter().map(Into::into).collect(),
        allowed_domains_only: Vec<String> = Vec::new(),
        access_token_ttl_minutes: i64 = 60, refresh_token_ttl_days: i64 = 30, refresh_token_sliding: bool = true,
        jwt_ttl_hours: i64 = 1, jwt_leeway_secs: u64 = 60, min_password_chars: usize = 8,
        block_weak_passwords: bool = false, argon2_max_concurrent: usize = 8,
        active_jwt_kid: String = "kid_bootstrap_primary".into(), prev_jwt_kid: Option<String> = None,
        prev_jwt_grace_hours: i64 = 24, prev_jwt_expires_at: Option<DateTime<Utc>> = None,
        default_channel_name: String = "general".into(),
    }
    OAuthDomainConfig {
        google_enabled: bool = false, google_client_id: String = String::new(),
        google_authorize_url: String = "https://accounts.google.com/o/oauth2/v2/auth".into(),
        google_token_url: String = "https://oauth2.googleapis.com/token".into(),
        google_userinfo_url: String = "https://openidconnect.googleapis.com/v1/userinfo".into(),
        apple_enabled: bool = false, apple_bundle_id: String = "com.oarchat.app".into(),
        apple_team_id: String = String::new(), apple_key_id: String = String::new(),
        oidc_enabled: bool = false, oidc_issuer_url: String = String::new(), oidc_client_id: String = String::new(),
        max_pending_attempts: i64 = 4096, max_redeem_failures: i32 = 5,
    }
    PushDomainConfig {
        apns_enabled: bool = false, apns_env: String = "auto".into(),
        apns_bundle_id: String = "com.oarchat.app".into(), apns_team_id: String = String::new(),
        apns_key_id: String = String::new(), apns_sandbox_key_id: String = String::new(),
        fcm_enabled: bool = false, fcm_project_id: String = String::new(),
        delivery_mode: String = "direct".into(),
        relay_url: String = String::new(),
        relay_instance_id: String = String::new(),
        vapid_enabled: bool = true,
        vapid_subject: String = "mailto:admin@oarchat.com".into(),
        vapid_public_key: String = String::new(),
        unifiedpush_enabled: bool = true,
        privacy_redact_lockscreen: bool = false, respect_quiet_hours: bool = true,
    }
    StorageDomainConfig {
        backend: String = "local".into(), endpoint: String = String::new(), bucket: String = String::new(),
        region: String = "auto".into(), access_key_id: String = String::new(), cdn_domain: String = String::new(),
        max_file_size_mb: i64 = 512, max_avatar_size_mb: i64 = 2, presign_ttl_minutes: i64 = 15,
        orphan_gc_interval_mins: i64 = 60, thumbnail_concurrency: usize = 4,
        blocked_extensions: Vec<String> = [".exe", ".bat", ".cmd", ".scr", ".pif", ".msi", ".vbs"].into_iter().map(Into::into).collect(),
    }
    MessagingDomainConfig {
        max_message_chars: usize = 4000, max_draft_chars: usize = 4000, max_attachments_per_msg: usize = 10,
        max_dm_participants: usize = 8, invite_default_max_uses: i32 = 20, invite_default_ttl_days: i64 = 7,
        search_max_query_chars: usize = 200, search_max_terms: usize = 12,
        presence_ttl_secs: i64 = 60, ws_ping_interval_secs: u64 = 20,
    }
    PlanTierTemplate { seats: Option<i32> = None, storage_gb: i64 = 5, max_file_mb: i64 = 20, webhooks: i32 = 10, history_days: Option<i32> = None }
    PlansDomainConfig {
        auto_pro_trial_14d: bool = false,
        cloud_trial_enforced: bool = false,
        self_hosted_unrestricted: bool = false,
        trial_days: i64 = 14,
        trial_storage_gb: i64 = 10,
        trial_max_file_mb: i64 = 250,
        trial_invite_daily_limit: i64 = 20,
        grace_period_days: i64 = 7,
        frozen_cleanup_warn_days: i64 = 83,
        frozen_cleanup_purge_days: i64 = 90,
        free: PlanTierTemplate = plan_tpl(5, 20, 10),
        team: PlanTierTemplate = plan_tpl(100, 250, 50), business: PlanTierTemplate = plan_tpl(500, 500, 200),
        pro: PlanTierTemplate = plan_tpl(100, 250, 50), enterprise: PlanTierTemplate = plan_tpl(500, 500, 200),
        official: PlanTierTemplate = plan_tpl(2000, 1024, 500),
    }
    BillingDomainConfig {
        enabled: bool = false, provider: String = "waffo".into(), environment: String = "test".into(),
        api_base_url: String = "https://api.waffo.ai".into(), merchant_id: String = String::new(),
        store_id: String = String::new(), currency: String = "USD".into(),
        team_monthly_product_id: String = String::new(), team_yearly_product_id: String = String::new(),
        team_founding_yearly_product_id: String = String::new(),
        business_monthly_product_id: String = String::new(), business_yearly_product_id: String = String::new(),
        storage_pack_100gb_product_id: String = String::new(),
        storage_pack_100gb_yearly_product_id: String = String::new(),
        storage_pack_500gb_monthly_product_id: String = String::new(),
        push_relay_monthly_product_id: String = String::new(),
        push_relay_yearly_product_id: String = String::new(),
        self_hosted_pro_monthly_product_id: String = String::new(),
        self_hosted_pro_yearly_product_id: String = String::new(),
        self_hosted_business_yearly_product_id: String = String::new(),
        founding_coupon_id: String = String::new(),
        founding_yearly_coupon_id: String = String::new(),
        founding_lock_cap: i64 = 100, extra_storage_pack_gb: i64 = 100,
        webhook_public_key: String = String::new(), local_webhook_public_key: String = String::new(),
        checkout_success_url: String = String::new(),
    }
    RateLimitDomainConfig {
        msg_per_user_min: u32 = 30, msg_per_chan_min: u32 = 100, login_per_ip_min: u32 = 10,
        register_per_ip_min: u32 = 30, reset_mail_per_ip_min: u32 = 5, upload_per_user_min: u32 = 20,
        search_per_user_min: u32 = 60, webhook_per_token_min: u32 = 60,
        block_tor_exit_login: bool = false, ip_blacklist: Vec<String> = Vec::new(), ip_whitelist: Vec<String> = Vec::new(),
    }
    ReleaseDomainConfig {
        min_client_protocol: String = "1.0.0".into(), macos_latest: String = "1.4.2".into(),
        win_latest: String = "1.4.2".into(), linux_latest: String = "1.4.1".into(),
        ios_latest: String = "1.4.2".into(), android_latest: String = "1.4.2".into(),
        download_cdn_base: String = "https://releases.oarchat.com".into(),
        app_base_url: String = "http://127.0.0.1:8091".into(), public_api_base_url: String = "http://127.0.0.1:8091".into(),
        tos_url: String = "https://oarchat.com/terms".into(), privacy_url: String = "https://oarchat.com/privacy".into(),
        flag_declarative_blocks_v2: bool = true, flag_link_unfurl_preview: bool = true,
        flag_new_hybrid_search_rank: bool = false, drain_mode: bool = false, maintenance_banner: String = String::new(),
    }
    OpsSelfDomainConfig {
        slow_ack_threshold_ms: u64 = 500, outbox_alert_threshold: i64 = 5,
        ops_alert_webhook_url: String = String::new(), soft_deleted_purge_days: i64 = 30,
        audit_retention_days: i64 = 365, admin_session_ttl_hours: i64 = 4,
        admin_allowed_cidrs: Vec<String> = Vec::new(), require_four_eyes_on_suspend: bool = true,
    }
}

impl PlansDomainConfig {
    fn_defs! {
        pub fn is_cloud_trial_enabled(&self) -> bool => {
            self.cloud_trial_enforced
        }
        pub fn is_self_hosted_unrestricted(&self, billing_enabled: bool) -> bool => {
            self.self_hosted_unrestricted && !billing_enabled
        }
        pub fn apply_env_overrides(&mut self) => {
            if let Some(raw_sh) = env_nonempty("OARCHAT_SELF_HOSTED")
                && matches!(
                    raw_sh.trim().to_ascii_lowercase().as_str(),
                    "1" | "true" | "yes"
                )
            {
                self.self_hosted_unrestricted = true;
            }
        }
        pub fn from_json_with_env_overrides(val: &Value) -> std::result::Result<Self, serde_json::Error> => {
            let mut cfg = Self::from_json_value(val)?;
            cfg.apply_env_overrides();
            Ok(cfg)
        }
        pub fn default_with_env_overrides() -> Self => {
            let mut cfg = Self::default();
            cfg.apply_env_overrides();
            cfg
        }
        pub fn from_json_value(val: &Value) -> std::result::Result<Self, serde_json::Error> => {
            let mut norm = val.clone();
            if let Some(obj) = norm.as_object_mut() {
                for (dst, src) in [("team", "pro"), ("business", "enterprise")] {
                    if !obj.contains_key(dst) && let Some(v) = obj.get(src).cloned() { obj.insert(dst.into(), v); }
                }
            }
            serde_json::from_value(norm)
        }
        pub fn tier(&self, name: &str) -> &PlanTierTemplate => {
            match name.trim().to_ascii_lowercase().as_str() {
                "team" => &self.team, "business" => &self.business, "pro" => &self.pro,
                "enterprise" => &self.enterprise, "official" => &self.official, _ => &self.free,
            }
        }
    }
}

macro_rules! pub_structs {
    ($($(#[$m:meta])* $name:ident { $($f:ident : $ty:ty),* $(,)? })*) => {
        $($(#[$m])* pub struct $name { $(pub $f: $ty,)* })*
    };
}

pub_structs! {
    #[derive(Clone)]
    RuntimeSnapshot {
        mail: MailDomainConfig, auth: AuthDomainConfig, oauth: OAuthDomainConfig,
        push: PushDomainConfig, storage: StorageDomainConfig, messaging: MessagingDomainConfig,
        plans: PlansDomainConfig, ratelimit: RateLimitDomainConfig, release: ReleaseDomainConfig,
        ops_self: OpsSelfDomainConfig, billing: BillingDomainConfig,
        active_jwt_secret: String, previous_jwt_secret: Option<String>,
        resolved_oauth: OAuthConfig, mailer: Arc<dyn Mailer>,
        apns_client: Option<Arc<crate::push::ApnsClient>>,
        fcm_client: Option<Arc<crate::push::FcmClient>>,
        push_relay_auth_secret: Option<String>,
        push_relay_ed25519_pkcs8: Option<String>,
        vapid_private_key_pkcs8: Option<String>,
        push_http: reqwest::Client,
        allow_loopback_endpoints: bool,
        waffo_client: Option<Arc<crate::billing::WaffoClient>>,
        active_storage: Option<Arc<dyn Storage>>,
        historical_s3_storages: HashMap<(String, String), Arc<dyn Storage>>,
        argon2_semaphore: Arc<Semaphore>, thumbnail_semaphore: Arc<Semaphore>,
        domain_versions: HashMap<String, i64>,
    }
    #[derive(Debug, Clone, Serialize)]
    AbuseHitEntry { scope: String, subject: String, blockable_ip: Option<String>, hits_429: u64, last_seen_at: DateTime<Utc> }
    #[derive(Clone)]
    WaffoBillingSeed { config: BillingDomainConfig, private_key: Option<String> }
    #[derive(Clone)]
    BootstrapSeed {
        app_env: String, fallback_jwt_secret: String, app_base_url: String, public_api_base_url: String,
        mail_transport: MailTransport, mail_from: String, oauth: OAuthConfig,
        s3: Option<S3Config>, billing: Option<WaffoBillingSeed>,
    }
    DynamicMailer { runtime: Arc<ArcSwap<RuntimeSnapshot>> }
}

impl std::fmt::Debug for WaffoBillingSeed {
    fn_defs! {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result => {
            f.debug_struct("WaffoBillingSeed").field("config", &self.config).field("private_key", &self.private_key.as_ref().map(|_| "[REDACTED]")).finish()
        }
    }
}

impl RuntimeSnapshot {
    fn_defs! {
        pub fn default_from_state(jwt_secret: &str, app_base_url: &str, public_api_base_url: &str, oauth: &OAuthConfig) -> Self => {
            let mut oauth_dom = OAuthDomainConfig::default();
            if let Some(ref g) = oauth.google {
                (oauth_dom.google_enabled, oauth_dom.google_client_id, oauth_dom.google_authorize_url, oauth_dom.google_token_url, oauth_dom.google_userinfo_url) =
                    (true, g.client_id.clone(), g.authorize_url.clone(), g.token_url.clone(), g.userinfo_url.clone());
            }
            let (auth, storage) = (AuthDomainConfig::default(), StorageDomainConfig::default());
            let (argon2_semaphore, thumbnail_semaphore) = (
                Arc::new(Semaphore::new(auth.argon2_max_concurrent.clamp(1, 64))),
                Arc::new(Semaphore::new(storage.thumbnail_concurrency.clamp(1, 32))),
            );
            let release = ReleaseDomainConfig { app_base_url: app_base_url.into(), public_api_base_url: public_api_base_url.into(), ..Default::default() };
            let mut push = PushDomainConfig::default();
            let vapid_private_key_pkcs8 = match crate::push::generate_vapid_keypair_b64() {
                Ok((priv_b64, pub_b64)) => {
                    push.vapid_public_key = pub_b64;
                    Some(priv_b64)
                }
                Err(_) => None,
            };
            mk! { => Self {
                mail: MailDomainConfig::default(), auth, oauth: oauth_dom, push,
                storage, messaging: MessagingDomainConfig::default(), plans: PlansDomainConfig::default(),
                ratelimit: RateLimitDomainConfig::default(), release, ops_self: OpsSelfDomainConfig::default(),
                billing: BillingDomainConfig::default(), active_jwt_secret: jwt_secret.into(), previous_jwt_secret: None,
                resolved_oauth: oauth.clone(), mailer: Arc::new(LogMailer { log_body: true }),
                apns_client: None, fcm_client: None, push_relay_auth_secret: None, push_relay_ed25519_pkcs8: None, vapid_private_key_pkcs8,
                push_http: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(10))
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::new(true)))
                    .build()
                    .unwrap_or_default(),
                allow_loopback_endpoints: true,
                waffo_client: None, active_storage: None, historical_s3_storages: HashMap::new(),
                argon2_semaphore, thumbnail_semaphore, domain_versions: ALL_DOMAINS.into_iter().map(|d| (d.into(), 1)).collect(),
            } }
        }
        pub fn revision_max(&self) -> i64 => { self.domain_versions.values().copied().max().unwrap_or(1) }
    }
}

#[async_trait]
impl Mailer for DynamicMailer {
    async fn send(&self, to: &str, subject: &str, body: &str) -> Result<()> {
        self.runtime.load().mailer.send(to, subject, body).await
    }
    async fn send_html(&self, to: &str, subject: &str, text: &str, html: &str) -> Result<()> {
        self.runtime
            .load()
            .mailer
            .send_html(to, subject, text, html)
            .await
    }
    async fn send_with_headers(
        &self,
        to: &str,
        subject: &str,
        text: &str,
        html: Option<&str>,
        extra: &crate::email_tokens::MailExtraHeaders,
    ) -> Result<()> {
        self.runtime
            .load()
            .mailer
            .send_with_headers(to, subject, text, html, extra)
            .await
    }
    fn is_ready(&self) -> bool {
        self.runtime.load().mailer.is_ready()
    }
    fn delivery_policy(&self) -> MailDeliveryPolicy {
        let s = self.runtime.load();
        mk! { => MailDeliveryPolicy {
            app_base_url_override: Some(s.release.app_base_url.clone()).filter(|v| !v.trim().is_empty()),
            verify_ttl_hours: s.mail.verify_ttl_hours, verify_ttl_minutes: s.mail.verify_ttl_minutes, reset_ttl_minutes: s.mail.reset_ttl_minutes,
            password_change_ttl_minutes: s.mail.password_change_ttl_minutes,
            batch_size: s.mail.batch_size, max_attempts: s.mail.max_attempts,
            subject_prefix: s.mail.subject_prefix.clone(),
            verify_subject: s.mail.verify_subject_zh.clone(), verify_body: s.mail.verify_body_zh.clone(),
            reset_subject: s.mail.reset_subject_zh.clone(), reset_body: s.mail.reset_body_zh.clone(),
            password_change_subject: s.mail.password_change_subject_zh.clone(), password_change_body: s.mail.password_change_body_zh.clone(),
        } }
    }
}

#[derive(Default)]
pub struct AbuseTracker {
    hits: Mutex<HashMap<(String, String), AbuseHitEntry>>,
}
impl AbuseTracker {
    fn_defs! {
        pub fn record_429(&self, scope: &str, subject: &str) => {
            let mut g = self.hits.lock().unwrap_or_else(|e| e.into_inner());
            let key = (scope.to_string(), subject.to_string());
            if g.len() >= 1024 && !g.contains_key(&key)
                && let Some(oldest) = g.iter().min_by_key(|(_, v)| v.last_seen_at).map(|(k, _)| k.clone())
            {
                g.remove(&oldest);
            }
            let e = g.entry(key).or_insert_with(|| mk! { => AbuseHitEntry {
                scope: scope.into(), subject: subject.into(), blockable_ip: extract_blockable_ip(subject),
                hits_429: 0, last_seen_at: Utc::now(),
            } });
            (e.hits_429, e.last_seen_at) = (e.hits_429 + 1, Utc::now());
        }
        pub fn top_hits(&self, limit: usize) -> Vec<AbuseHitEntry> => {
            let mut items: Vec<_> = self.hits.lock().unwrap_or_else(|e| e.into_inner()).values().cloned().collect();
            items.sort_by(|a, b| b.hits_429.cmp(&a.hits_429).then_with(|| b.last_seen_at.cmp(&a.last_seen_at)));
            items.truncate(limit);
            items
        }
        pub fn clear_subject(&self, subject: &str) => {
            self.hits.lock().unwrap_or_else(|e| e.into_inner()).retain(|(_, s), e| s != subject && e.blockable_ip.as_deref() != Some(subject));
        }
    }
}

async_fn_defs! {
    pub async fn seed_and_load_runtime(pool: &PgPool, crypto: &ConfigCrypto, seed: &BootstrapSeed) -> Result<RuntimeSnapshot> => {
        seed_missing_domains(pool, crypto, seed).await?;
        backfill_missing_push_vapid_keypair(pool, crypto).await?;
        backfill_self_hosted_push_relay_defaults(pool, crypto).await?;
        backfill_coolify_sslip_release_upgrade(pool, seed).await?;
        backfill_legacy_file_storage_locations(pool, seed).await?;
        load_runtime_from_db(pool, crypto, &seed.app_env, &seed.fallback_jwt_secret).await
    }
    async fn backfill_coolify_sslip_release_upgrade(pool: &PgPool, seed: &BootstrapSeed) -> Result<()> => {
        let is_temp_sslip_http = |raw: &str| {
            reqwest::Url::parse(raw.trim()).ok().is_some_and(|u| {
                u.scheme() == "http"
                    && u.host_str()
                        .map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase())
                        .is_some_and(|h| h.ends_with(".sslip.io"))
            })
        };
        let mut tx = pool.begin().await?;
        let has_manual_edit: bool = sc_one! {
            &mut *tx,
            "SELECT EXISTS(SELECT 1 FROM platform_setting_revisions WHERE domain = 'release' AND operator_id IS NOT NULL)"
        }?;
        if has_manual_edit {
            return Ok(());
        }
        let Some(row) = sqlx::query(
            "SELECT config_public, secrets_enc, secrets_masked, version FROM platform_settings WHERE domain = 'release' FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(());
        };
        let pub_val: Value = row.get("config_public");
        let enc: Option<Vec<u8>> = row.get("secrets_enc");
        let masked: Value = row.get("secrets_masked");
        let version: i64 = row.get("version");
        let mut rel_cfg: ReleaseDomainConfig = serde_json::from_value(pub_val)
            .context("invalid config_public JSON for domain `release` during sslip upgrade")?;
        let mut changed = false;
        if is_temp_sslip_http(&rel_cfg.app_base_url)
            && seed.app_base_url.trim().starts_with("https://")
        {
            rel_cfg.app_base_url = seed.app_base_url.trim().to_string();
            changed = true;
        }
        if is_temp_sslip_http(&rel_cfg.public_api_base_url)
            && seed.public_api_base_url.trim().starts_with("https://")
        {
            rel_cfg.public_api_base_url = seed.public_api_base_url.trim().to_string();
            changed = true;
        }
        if !changed {
            return Ok(());
        }
        let new_pub = serde_json::to_value(&rel_cfg)?;
        let next_version = version + 1;
        q_exec! {
            &mut *tx,
            "UPDATE platform_settings SET config_public = $1, version = $2, updated_at = now() WHERE domain = 'release'",
            &new_pub, next_version
        }?;
        q_exec! {
            &mut *tx,
            "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, change_note) VALUES ('release', $1, $2, $3, $4, 'Auto-upgrade temporary http://*.sslip.io release URL to HTTPS') ON CONFLICT (domain, version) DO NOTHING",
            next_version, &new_pub, &enc, &masked
        }?;
        tx.commit().await?;
        Ok(())
    }
    async fn backfill_self_hosted_push_relay_defaults(pool: &PgPool, crypto: &ConfigCrypto) -> Result<()> => {
        // Load active license blob BEFORE starting `tx` so we never borrow a nested `PgPool`
        // connection while holding a `FOR UPDATE` lock on `platform_settings`.
        let active_license_instance_hint = crate::ee::load_active_raw_license_blob(pool)
            .await
            .ok()
            .flatten()
            .and_then(|(blob, _, _, _)| crate::ee::parse_license_instance_id_hint(&blob));
        let mut tx = pool.begin().await?;
        let plans_val: Option<Value> =
            sc_opt! { &mut *tx, "SELECT config_public FROM platform_settings WHERE domain = 'plans'" }?;
        let billing_val: Option<Value> =
            sc_opt! { &mut *tx, "SELECT config_public FROM platform_settings WHERE domain = 'billing'" }?;
        let plans_cfg = plans_val
            .as_ref()
            .and_then(|v| PlansDomainConfig::from_json_with_env_overrides(v).ok())
            .unwrap_or_else(PlansDomainConfig::default_with_env_overrides);
        let billing_enabled = billing_val
            .as_ref()
            .and_then(|v| v.get("enabled").and_then(Value::as_bool))
            .unwrap_or(false);
        let self_hosted = plans_cfg.is_self_hosted_unrestricted(billing_enabled);

        let Some(row) = sqlx::query(
            "SELECT config_public, secrets_enc, secrets_masked, version FROM platform_settings WHERE domain = 'push' FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(());
        };
        let has_operator_push_edit: bool = sc_one! {
            &mut *tx,
            "SELECT EXISTS(SELECT 1 FROM platform_setting_revisions WHERE domain = 'push' AND operator_id IS NOT NULL)"
        }?;
        let pub_val: Value = row.get("config_public");
        let enc: Option<Vec<u8>> = row.get("secrets_enc");
        let mut masked: Value = row.get("secrets_masked");
        let version: i64 = row.get("version");
        let mut push_cfg: PushDomainConfig = serde_json::from_value(pub_val)
            .context("invalid config_public JSON for domain `push` during relay backfill")?;
        let mut secrets = match enc.as_deref() {
            Some(b) if !b.is_empty() => crypto
                .decrypt_json("push", b)
                .context("failed to decrypt secrets_enc for domain `push` during relay backfill")?,
            _ => Map::new(),
        };

        let mut changed = false;
        let mut secrets_changed = false;
        if self_hosted
            && !push_cfg.apns_enabled
            && !push_cfg.fcm_enabled
            && push_cfg.delivery_mode == "direct"
            && !has_operator_push_edit
        {
            push_cfg.delivery_mode = "relay".into();
            changed = true;
        }
        let env_inst = env_nonempty("PUSH_RELAY_INSTANCE_ID");
        // Ensure every self-hosted instance (`!billing_enabled`) has a non-empty persistent
        // instance identity even when push delivery is `direct` or commercial licensing is used,
        // so fail-closed `.oar-license` `instance_id` verification always has a bound local ID.
        if !billing_enabled && push_cfg.relay_instance_id.trim().is_empty() {
            if let Some(id) = env_inst.clone() {
                push_cfg.relay_instance_id = id;
            } else if let Ok((pkcs8_b64, ed_inst_id)) =
                crate::push::generate_push_relay_ed25519_keypair()
            {
                push_cfg.relay_instance_id = ed_inst_id;
                secrets.insert("relay_ed25519_pkcs8".to_string(), Value::String(pkcs8_b64));
                secrets_changed = true;
            } else {
                push_cfg.relay_instance_id = format!("inst_{}", Uuid::new_v4().simple());
            }
            changed = true;
        }
        if push_cfg.delivery_mode == "relay" {
            if push_cfg.relay_url.trim().is_empty() {
                push_cfg.relay_url = env_nonempty("PUSH_RELAY_URL")
                    .unwrap_or_else(|| "https://push.oarchat.com".into());
                changed = true;
            }
            let has_auth_secret = !sec_str(&secrets, "relay_auth_secret").is_empty()
                || env_nonempty("PUSH_RELAY_AUTH_SECRET").is_some();
            let has_ed_key = !sec_str(&secrets, "relay_ed25519_pkcs8").is_empty();
            if push_cfg.relay_instance_id.trim().is_empty() {
                if let Some(id) = env_inst {
                    push_cfg.relay_instance_id = id;
                } else if let Ok((pkcs8_b64, ed_inst_id)) =
                    crate::push::generate_push_relay_ed25519_keypair()
                {
                    push_cfg.relay_instance_id = ed_inst_id;
                    secrets.insert("relay_ed25519_pkcs8".to_string(), Value::String(pkcs8_b64));
                    secrets_changed = true;
                } else {
                    push_cfg.relay_instance_id = format!("inst_{}", Uuid::new_v4().simple());
                }
                changed = true;
            } else if !has_auth_secret
                && !has_ed_key
                && env_inst.is_none()
                && !has_operator_push_edit
                && !push_cfg.relay_instance_id.trim().starts_with("inst_ed25519_")
            {
                // Upgrade unregistered legacy auto-generated `inst_<uuid>` to an Ed25519
                // self-certifying `inst_ed25519_<sha256(pk)>` identity so hardened Push Relay
                // auto-registration succeeds out of the box (skipping if an active commercial
                // `.oar-license` is already pinned to this exact legacy `instance_id`).
                let license_bound_to_legacy = active_license_instance_hint
                    .as_deref()
                    .is_some_and(|lic_id| lic_id == push_cfg.relay_instance_id.trim());
                if !license_bound_to_legacy
                    && let Ok((pkcs8_b64, ed_inst_id)) =
                        crate::push::generate_push_relay_ed25519_keypair()
                {
                    push_cfg.relay_instance_id = ed_inst_id;
                    secrets.insert("relay_ed25519_pkcs8".to_string(), Value::String(pkcs8_b64));
                    secrets_changed = true;
                    changed = true;
                }
            }
        }
        if !changed {
            return Ok(());
        }
        let new_pub = serde_json::to_value(&push_cfg)?;
        let next_version = version + 1;
        let new_enc = if secrets_changed {
            masked = build_masked_map(&secrets);
            Some(crypto.encrypt_json("push", &secrets)?)
        } else {
            enc
        };
        q_exec! {
            &mut *tx,
            "UPDATE platform_settings SET config_public = $1, secrets_enc = $2, secrets_masked = $3, version = $4, updated_at = now() WHERE domain = 'push'",
            &new_pub, &new_enc, &masked, next_version
        }?;
        q_exec! {
            &mut *tx,
            "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, change_note) VALUES ('push', $1, $2, $3, $4, 'Auto-persist self-hosted push relay Ed25519 identity') ON CONFLICT (domain, version) DO NOTHING",
            next_version, &new_pub, &new_enc, &masked
        }?;
        tx.commit().await?;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn persist_push_relay_auth_secret(
        pool: &PgPool,
        crypto: &ConfigCrypto,
        app_env: &str,
        fallback_jwt_secret: &str,
        runtime: &ArcSwap<RuntimeSnapshot>,
        reload_lock: &tokio::sync::Mutex<()>,
        expected_version: i64,
        expected_relay_url: &str,
        expected_initial_instance_id: &str,
        instance_id: &str,
        relay_auth_secret: &str,
        relay_ed25519_pkcs8: Option<&str>,
    ) -> Result<bool> => {
        let secret_trimmed = relay_auth_secret.trim();
        if secret_trimmed.is_empty() {
            return Ok(false);
        }
        let mut tx = pool.begin().await?;
        let Some(row) = sqlx::query(
            "SELECT config_public, secrets_enc, version FROM platform_settings WHERE domain = 'push' FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(false);
        };
        let pub_val: Value = row.get("config_public");
        let enc: Option<Vec<u8>> = row.get("secrets_enc");
        let version: i64 = row.get("version");
        let mut push_cfg: PushDomainConfig = serde_json::from_value(pub_val)
            .context("invalid config_public JSON for domain `push` during relay secret persist")?;
        let exp_url = expected_relay_url.trim().trim_end_matches('/');
        let cur_url = push_cfg.relay_url.trim().trim_end_matches('/');
        let exp_init_inst = expected_initial_instance_id.trim();
        let cur_inst = push_cfg.relay_instance_id.trim();
        let version_mismatch = expected_version > 0 && version != expected_version;
        let url_mismatch =
            !exp_url.is_empty() && !cur_url.is_empty() && !cur_url.eq_ignore_ascii_case(exp_url);
        let inst_mismatch =
            !exp_init_inst.is_empty() && !cur_inst.is_empty() && cur_inst != exp_init_inst;
        if version_mismatch || url_mismatch || inst_mismatch {
            // Concurrent operator or replica update mutated `push`; drop tx and reload DB truth.
            drop(tx);
            let _ = reload_runtime_serialized(
                pool,
                crypto,
                app_env,
                fallback_jwt_secret,
                runtime,
                reload_lock,
            )
            .await;
            return Ok(false);
        }
        let mut secrets = match enc.as_deref() {
            Some(b) if !b.is_empty() => crypto
                .decrypt_json("push", b)
                .context("failed to decrypt secrets_enc for domain `push`")?,
            _ => Map::new(),
        };
        if !sec_str(&secrets, "relay_auth_secret").is_empty() {
            drop(tx);
            let _ = reload_runtime_serialized(
                pool,
                crypto,
                app_env,
                fallback_jwt_secret,
                runtime,
                reload_lock,
            )
            .await;
            return Ok(false);
        }
        let inst_trimmed = instance_id.trim();
        let has_ed_key = !sec_str(&secrets, "relay_ed25519_pkcs8").is_empty();
        let incoming_ed_key = relay_ed25519_pkcs8
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if !inst_trimmed.is_empty()
            && (cur_inst.is_empty()
                || (incoming_ed_key.is_some()
                    && !has_ed_key
                    && inst_trimmed.starts_with("inst_ed25519_")
                    && !cur_inst.starts_with("inst_ed25519_")))
        {
            push_cfg.relay_instance_id = inst_trimmed.to_string();
        }
        // Strict invariant (#13 / #30): never persist `relay_auth_secret` or `relay_ed25519_pkcs8`
        // under a mismatched `relay_instance_id`.
        if (!inst_trimmed.is_empty() && push_cfg.relay_instance_id.trim() != inst_trimmed)
            || (incoming_ed_key.is_some()
                && !push_cfg.relay_instance_id.trim().starts_with("inst_ed25519_"))
        {
            drop(tx);
            let _ = reload_runtime_serialized(
                pool,
                crypto,
                app_env,
                fallback_jwt_secret,
                runtime,
                reload_lock,
            )
            .await;
            return Ok(false);
        }
        if let Some(ed_key) = incoming_ed_key {
            if !has_ed_key {
                secrets.insert("relay_ed25519_pkcs8".to_string(), Value::String(ed_key.to_string()));
            } else if sec_str(&secrets, "relay_ed25519_pkcs8") != ed_key {
                drop(tx);
                let _ = reload_runtime_serialized(
                    pool,
                    crypto,
                    app_env,
                    fallback_jwt_secret,
                    runtime,
                    reload_lock,
                )
                .await;
                return Ok(false);
            }
        }
        secrets.insert("relay_auth_secret".to_string(), Value::String(secret_trimmed.to_string()));
        let new_pub = serde_json::to_value(&push_cfg)?;
        let masked = build_masked_map(&secrets);
        let new_enc = Some(crypto.encrypt_json("push", &secrets)?);
        let next_version = version + 1;
        q_exec! {
            &mut *tx,
            "UPDATE platform_settings SET config_public = $1, secrets_enc = $2, secrets_masked = $3, version = $4, updated_at = now() WHERE domain = 'push'",
            &new_pub, &new_enc, &masked, next_version
        }?;
        q_exec! {
            &mut *tx,
            "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, change_note) VALUES ('push', $1, $2, $3, $4, 'Auto-register TOFU push relay bearer token') ON CONFLICT (domain, version) DO NOTHING",
            next_version, &new_pub, &new_enc, &masked
        }?;
        q_exec! { &mut *tx, "SELECT pg_notify($1, 'push')", NOTIFY_CHANNEL }?;
        tx.commit().await?;
        let _ = reload_runtime_serialized(pool, crypto, app_env, fallback_jwt_secret, runtime, reload_lock).await?;
        Ok(true)
    }
    async fn backfill_missing_push_vapid_keypair(pool: &PgPool, crypto: &ConfigCrypto) -> Result<()> => {
        if env_nonempty("VAPID_PRIVATE_KEY_PKCS8").is_some() {
            return Ok(());
        }
        let mut tx = pool.begin().await?;
        let Some(row) = sqlx::query(
            "SELECT config_public, secrets_enc, version FROM platform_settings WHERE domain = 'push' FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await?
        else {
            return Ok(());
        };
        let pub_val: Value = row.get("config_public");
        let enc: Option<Vec<u8>> = row.get("secrets_enc");
        let version: i64 = row.get("version");
        let mut push_cfg: PushDomainConfig = serde_json::from_value(pub_val)
            .context("invalid config_public JSON for domain `push` during VAPID backfill")?;
        if !push_cfg.vapid_enabled || !push_cfg.vapid_public_key.trim().is_empty() {
            return Ok(());
        }
        let mut secrets = match enc.as_deref() {
            Some(b) if !b.is_empty() => crypto
                .decrypt_json("push", b)
                .context("failed to decrypt secrets_enc for domain `push` during VAPID backfill")?,
            _ => Map::new(),
        };
        if !sec_str(&secrets, "vapid_private_key_pkcs8").is_empty() {
            return Ok(());
        }
        let (priv_b64, pub_b64) =
            crate::push::generate_vapid_keypair_b64().map_err(|e| anyhow!(e))?;
        push_cfg.vapid_public_key = pub_b64;
        secrets.insert("vapid_private_key_pkcs8".to_string(), Value::String(priv_b64));
        let new_pub = serde_json::to_value(&push_cfg)?;
        let masked = build_masked_map(&secrets);
        let new_enc = Some(crypto.encrypt_json("push", &secrets)?);
        let next_version = version + 1;
        q_exec! {
            &mut *tx,
            "UPDATE platform_settings SET config_public = $1, secrets_enc = $2, secrets_masked = $3, version = $4, updated_at = now() WHERE domain = 'push'",
            &new_pub, &new_enc, &masked, next_version
        }?;
        q_exec! {
            &mut *tx,
            "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, change_note) VALUES ('push', $1, $2, $3, $4, 'Auto-persist VAPID keypair on upgrade') ON CONFLICT (domain, version) DO NOTHING",
            next_version, &new_pub, &new_enc, &masked
        }?;
        tx.commit().await?;
        Ok(())
    }
    async fn backfill_legacy_file_storage_locations(pool: &PgPool, seed: &BootstrapSeed) -> Result<()> => {
        let any_null: Option<i32> = sc_opt! { pool, "SELECT 1 FROM files WHERE storage_backend IS NULL LIMIT 1" }?;
        if any_null.is_none() { return Ok(()); }
        let earliest: Option<Value> = sc_opt! { pool, "SELECT config_public FROM platform_setting_revisions WHERE domain = 'storage' ORDER BY version ASC LIMIT 1" }?;
        let s3_loc = |ep: &str, bkt: &str| { let (e, b) = normalize_s3_target_key(ep, bkt); ("s3".to_string(), Some(e), Some(b)) };
        let (backend, endpoint, bucket) = if let Some(val) = earliest && let Ok(cfg) = serde_json::from_value::<StorageDomainConfig>(val) {
            if matches!(cfg.backend.trim().to_ascii_lowercase().as_str(), "s3" | "r2") { s3_loc(&cfg.endpoint, &cfg.bucket) }
            else { ("local".to_string(), None, None) }
        } else if let Some(ref s3) = seed.s3 { s3_loc(&s3.endpoint, &s3.bucket) } else { ("local".to_string(), None, None) };
        q_exec! { pool, "UPDATE files SET storage_backend = $1, storage_endpoint = $2, storage_bucket = $3 WHERE storage_backend IS NULL", &backend, &endpoint, &bucket }?;
        Ok(())
    }
    async fn seed_missing_domains(pool: &PgPool, crypto: &ConfigCrypto, seed: &BootstrapSeed) -> Result<()> => {
        for domain in ALL_DOMAINS {
            let exists: Option<i32> = sc_opt! { pool, "SELECT 1 FROM platform_settings WHERE domain = $1", domain }?;
            if exists.is_some() { continue; }
            let (pub_val, secrets) = initial_domain_payload(domain, seed)?;
            let masked = build_masked_map(&secrets);
            let enc = (!secrets.is_empty()).then(|| crypto.encrypt_json(domain, &secrets)).transpose()?;
            let mut tx = pool.begin().await?;
            q_exec! { &mut *tx, "INSERT INTO platform_settings (domain, config_public, secrets_enc, secrets_masked, version) VALUES ($1, $2, $3, $4, 1) ON CONFLICT (domain) DO NOTHING", domain, &pub_val, &enc, &masked }?;
            q_exec! { &mut *tx, "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, change_note) VALUES ($1, 1, $2, $3, $4, 'Initial bootstrap seed') ON CONFLICT (domain, version) DO NOTHING", domain, &pub_val, &enc, &masked }?;
            tx.commit().await?;
        }
        Ok(())
    }
    pub async fn load_runtime_from_db(pool: &PgPool, crypto: &ConfigCrypto, app_env: &str, fallback_jwt_secret: &str) -> Result<RuntimeSnapshot> => {
        let rows = q_all! { pool, "SELECT domain, config_public, secrets_enc, version FROM platform_settings" }?;
        let def_rel = ReleaseDomainConfig::default();
        let mut snap = RuntimeSnapshot::default_from_state(fallback_jwt_secret, &def_rel.app_base_url, &def_rel.public_api_base_url, &OAuthConfig::default());
        snap.domain_versions.clear();
        let mut secs: HashMap<String, Map<String, Value>> = HashMap::new();
        macro_rules! parse_doms {
            ($dom:expr, $val:expr; $($k:literal => $field:ident),*) => {
                match $dom {
                    $($k => snap.$field = serde_json::from_value($val).context(concat!("invalid config_public JSON for domain `", $k, "`"))?,)*
                    "plans" => snap.plans = PlansDomainConfig::from_json_value(&$val).context("invalid config_public JSON for domain `plans`")?,
                    _ => {}
                }
            };
        }
        for row in rows {
            let (domain, pub_val, enc): (String, Value, Option<Vec<u8>>) = (row.get("domain"), row.get("config_public"), row.get("secrets_enc"));
            snap.domain_versions.insert(domain.clone(), row.get("version"));
            let dec = match enc.as_deref() {
                Some(b) if !b.is_empty() => crypto.decrypt_json(&domain, b).with_context(|| format!("failed to decrypt secrets_enc for domain `{domain}`"))?,
                _ => Map::new(),
            };
            parse_doms! { domain.as_str(), pub_val; "mail" => mail, "auth" => auth, "oauth" => oauth, "push" => push, "storage" => storage, "messaging" => messaging, "ratelimit" => ratelimit, "release" => release, "ops_self" => ops_self, "billing" => billing }
            secs.insert(domain, dec);
        }
        if snap.ops_self.admin_allowed_cidrs.is_empty()
            && snap.domain_versions.get("ops_self").copied().unwrap_or(1) <= 1
            && let Some(raw_cidrs) = env_nonempty("ADMIN_ALLOWED_CIDRS")
        {
            let entries: Vec<String> = raw_cidrs
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            snap.ops_self.admin_allowed_cidrs =
                validate_cidr_entries(entries, "ADMIN_ALLOWED_CIDRS")
                    .map_err(|e| anyhow!(e.message()))?;
        }
        // X-3664e02921: Defense-in-depth fail-closed safeguard for legacy unedited `ops_self`
        // `version = 1` rows that still have `require_four_eyes_on_suspend = false` from pre-0078
        // bootstrap seeding (never overrides an explicit operator edit).
        if !snap.ops_self.require_four_eyes_on_suspend
            && snap.domain_versions.get("ops_self").copied().unwrap_or(1) <= 1
        {
            let has_operator_ops_self_edit: bool = sc_one! {
                pool,
                "SELECT EXISTS(SELECT 1 FROM platform_setting_revisions WHERE domain = 'ops_self' AND operator_id IS NOT NULL)"
            }
            .unwrap_or(false);
            if !has_operator_ops_self_edit {
                snap.ops_self.require_four_eyes_on_suspend = true;
            }
        }
        if crate::config::is_deployed_env(app_env) {
            if let Some(pinned_env) = env_nonempty("WAFFO_ENVIRONMENT") {
                let norm = pinned_env.trim().to_ascii_lowercase();
                if matches!(norm.as_str(), "test" | "prod") {
                    snap.billing.environment = norm;
                }
            }
            if let Some(pinned_pk) = env_nonempty("WAFFO_WEBHOOK_PUBLIC_KEY") {
                snap.billing.webhook_public_key = pinned_pk;
            }
        }
        // P0-7: Honor `OARCHAT_SELF_HOSTED` on upgraded databases (where `platform_settings`
        // already has a `plans` row) and guarantee billing-enabled Cloud NEVER runs unrestricted.
        snap.plans.apply_env_overrides();
        if let Some(raw_sh) = env_nonempty("OARCHAT_SELF_HOSTED") {
            let env_sh = matches!(
                raw_sh.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "yes"
            );
            if !env_sh && snap.domain_versions.get("plans").copied().unwrap_or(1) <= 1 {
                snap.plans.self_hosted_unrestricted = false;
            }
        }
        snap.plans.self_hosted_unrestricted =
            snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);

        // P0-8 / P0-6 / P1-2: Enable free official 1,500/mo mobile push relay out-of-the-box on
        // self-hosted deployments unless an operator explicitly edited the `push` domain.
        let has_operator_push_edit: bool = sc_one! {
            pool,
            "SELECT EXISTS(SELECT 1 FROM platform_setting_revisions WHERE domain = 'push' AND operator_id IS NOT NULL)"
        }
        .unwrap_or(false);
        if snap.plans.self_hosted_unrestricted
            && !snap.push.apns_enabled
            && !snap.push.fcm_enabled
            && snap.push.delivery_mode == "direct"
            && !has_operator_push_edit
        {
            snap.push.delivery_mode = "relay".into();
            if snap.push.relay_url.trim().is_empty() {
                snap.push.relay_url = env_nonempty("PUSH_RELAY_URL")
                    .unwrap_or_else(|| "https://push.oarchat.com".into());
            }
            if snap.push.relay_instance_id.trim().is_empty() {
                if let Some(id) = env_nonempty("PUSH_RELAY_INSTANCE_ID") {
                    snap.push.relay_instance_id = id;
                } else if let Ok((pkcs8_b64, ed_inst_id)) =
                    crate::push::generate_push_relay_ed25519_keypair()
                {
                    snap.push.relay_instance_id = ed_inst_id;
                    snap.push_relay_ed25519_pkcs8 = Some(pkcs8_b64);
                } else {
                    snap.push.relay_instance_id = format!("inst_{}", Uuid::new_v4().simple());
                }
            }
        }
        let empty = Map::new();
        let sec = |k: &str| secs.get(k).unwrap_or(&empty);
        snap.mailer = build_mailer_from_domain(&snap.mail, sec("mail"), app_env);
        snap.allow_loopback_endpoints = !crate::config::is_deployed_env(app_env);
        snap.push_http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(app_env)))
            .build()
            .unwrap_or_default();
        snap.apns_client = build_apns_client_from_domain(&snap.push, sec("push"));
        snap.fcm_client = build_fcm_client_from_domain(&snap.push, sec("push"), app_env);
        if snap.push_relay_ed25519_pkcs8.is_none() {
            let s = sec_str(sec("push"), "relay_ed25519_pkcs8");
            if !s.is_empty() {
                snap.push_relay_ed25519_pkcs8 = Some(s.to_string());
            }
        }
        snap.push_relay_auth_secret = {
            let s = sec_str(sec("push"), "relay_auth_secret");
            if !s.is_empty() {
                Some(s.to_string())
            } else {
                // Only fall back to env PUSH_RELAY_AUTH_SECRET when relay_url still matches the
                // env-pinned PUSH_RELAY_URL (or official default) so a custom URL never receives env secrets.
                let pinned_url = env_nonempty("PUSH_RELAY_URL")
                    .unwrap_or_else(|| "https://push.oarchat.com".into());
                let cur_norm = snap.push.relay_url.trim().trim_end_matches('/');
                let pin_norm = pinned_url.trim().trim_end_matches('/');
                if !cur_norm.is_empty() && cur_norm.eq_ignore_ascii_case(pin_norm) {
                    env_nonempty("PUSH_RELAY_AUTH_SECRET")
                } else {
                    None
                }
            }
        };
        snap.vapid_private_key_pkcs8 = {
            let s = sec_str(sec("push"), "vapid_private_key_pkcs8");
            if !s.is_empty() {
                Some(s.to_string())
            } else {
                env_nonempty("VAPID_PRIVATE_KEY_PKCS8")
            }
        };
        if snap.push.vapid_enabled && snap.push.vapid_public_key.trim().is_empty() {
            if let Some(ref priv_b64) = snap.vapid_private_key_pkcs8
                && let Ok(pub_b64) = crate::push::vapid_public_key_from_pkcs8_b64(priv_b64)
            {
                snap.push.vapid_public_key = pub_b64;
            } else if let Ok((priv_b64, pub_b64)) = crate::push::generate_vapid_keypair_b64() {
                snap.vapid_private_key_pkcs8 = Some(priv_b64);
                snap.push.vapid_public_key = pub_b64;
            }
        }
        snap.resolved_oauth = build_oauth_from_domain(&snap.oauth, sec("oauth"), app_env);
        snap.waffo_client = build_waffo_client_from_domain(&snap.billing, sec("billing"), app_env)?;
        snap.active_storage = build_s3_storage_from_domain(&snap.storage, sec("storage"), app_env)?
            .map(|s3| Arc::new(s3) as Arc<dyn Storage>);
        snap.historical_s3_storages = build_historical_s3_storages(sec("storage"), app_env);
        if let Some(ref s3_arc) = snap.active_storage {
            snap.historical_s3_storages.insert(normalize_s3_target_key(&snap.storage.endpoint, &snap.storage.bucket), s3_arc.clone());
        }
        if let Some(auth_sec) = secs.get("auth") {
            snap.active_jwt_secret = auth_sec.get("active_jwt_secret").and_then(Value::as_str).filter(|s| is_acceptable_jwt_secret(s))
                .ok_or_else(|| anyhow!("platform_settings `auth` row is missing a valid `active_jwt_secret`"))?.to_string();
            snap.previous_jwt_secret = match auth_sec.get("previous_jwt_secret").and_then(Value::as_str) {
                Some(prev) if is_acceptable_jwt_secret(prev) => Some(prev.to_owned()),
                Some(_) => bail!("platform_settings `auth` row contains an invalid `previous_jwt_secret`"),
                None => None,
            };
        }
        snap.argon2_semaphore = Arc::new(Semaphore::new(snap.auth.argon2_max_concurrent.clamp(1, 64)));
        snap.thumbnail_semaphore = Arc::new(Semaphore::new(snap.storage.thumbnail_concurrency.clamp(1, 32)));
        Ok(snap)
    }
    pub async fn reload_runtime_serialized(pool: &PgPool, crypto: &ConfigCrypto, app_env: &str, fallback_jwt_secret: &str, runtime: &ArcSwap<RuntimeSnapshot>, reload_lock: &tokio::sync::Mutex<()>) -> Result<bool> => {
        let _guard = reload_lock.lock().await;
        Ok(publish_runtime_monotonic(runtime, load_runtime_from_db(pool, crypto, app_env, fallback_jwt_secret).await?))
    }
}

fn parse_domain_cfg<T: for<'de> Deserialize<'de>>(v: &Value, code: &'static str) -> ApiResult<T> {
    serde_json::from_value(v.clone()).map_err(|e| ApiError::bad_request(code, e.to_string()))
}
fn to_domain_val<T: Serialize>(cfg: T) -> ApiResult<Value> {
    serde_json::to_value(cfg).map_err(|e| ApiError::Internal(e.into()))
}

macro_rules! check_rules {
    ($($cond:expr => ($code:literal, $msg:expr));+ $(;)?) => { $(if !($cond) { return Err(ApiError::bad_request($code, $msg)); })+ };
}
macro_rules! try_bad {
    ($res:expr => $code:literal) => {
        $res.map_err(|e| ApiError::bad_request($code, e.to_string()))?
    };
    ($res:expr => $code:literal, $fmt:literal) => {
        $res.map_err(|e| ApiError::bad_request($code, format!($fmt, e)))?
    };
}
macro_rules! clamp_all { ($cfg:ident; $($f:ident : $lo:expr , $hi:expr);* $(;)?) => { $($cfg.$f = $cfg.$f.clamp($lo, $hi);)* }; }
macro_rules! trim_all  { ($cfg:ident; $($f:ident),* $(,)?) => { $($cfg.$f = $cfg.$f.trim().to_string();)* }; }

fn_defs! {
    pub fn extract_blockable_ip(subject: &str) -> Option<String> => {
        let t = subject.trim();
        t.strip_prefix("ip:").unwrap_or(t).trim().parse::<IpAddr>().ok().map(|ip| ip.to_string())
    }
    fn sec_str<'a>(m: &'a Map<String, Value>, k: &str) -> &'a str => {
        m.get(k).and_then(Value::as_str).map(str::trim).unwrap_or("")
    }
    fn env_nonempty(k: &str) -> Option<String> => {
        std::env::var(k).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }
    fn load_env_p8(key_var: &str, path_var: &str) -> Option<String> => {
        std::env::var(key_var).ok().filter(|v| !v.trim().is_empty())
            .or_else(|| std::env::var(path_var).ok().and_then(|p| std::fs::read_to_string(p.trim()).ok()).filter(|v| !v.trim().is_empty()))
            .map(|raw| crate::push::normalize_p8_pem(&raw))
            .filter(|n| crate::push::validate_apns_p8_key(n).is_ok())
    }
    fn initial_domain_payload(domain: &str, seed: &BootstrapSeed) -> Result<(Value, Map<String, Value>)> => {
        let mut secrets = Map::new();
        let mut ins = |k: &str, v: String| { secrets.insert(k.into(), Value::String(v)); };
        let pub_val = match domain {
            "mail" => {
                let mut m = MailDomainConfig { mail_from: seed.mail_from.clone(), ..Default::default() };
                match &seed.mail_transport {
                    MailTransport::Resend { api_key, api_url } => { (m.transport, m.resend_api_url) = ("resend".into(), api_url.clone()); ins("resend_api_key", api_key.clone()); }
                    MailTransport::Webhook { url } => (m.transport, m.webhook_url) = ("webhook".into(), url.clone()),
                    MailTransport::Log => m.transport = "log".into(),
                }
                serde_json::to_value(m)?
            }
            "auth" => { ins("active_jwt_secret", seed.fallback_jwt_secret.clone()); serde_json::to_value(AuthDomainConfig::default())? }
            "oauth" => {
                let mut o = OAuthDomainConfig::default();
                if let Some(ref g) = seed.oauth.google {
                    (o.google_enabled, o.google_client_id, o.google_authorize_url, o.google_token_url, o.google_userinfo_url) =
                        (true, g.client_id.clone(), g.authorize_url.clone(), g.token_url.clone(), g.userinfo_url.clone());
                    ins("google_client_secret", g.client_secret.clone());
                }
                serde_json::to_value(o)?
            }
            "push" => {
                let mut p = PushDomainConfig::default();
                if let Some(mode) = env_nonempty("APNS_ENV").and_then(|v| crate::push::ApnsEnvMode::parse(&v)) { p.apns_env = mode.as_str().into(); }
                for (var, dst) in [("APNS_BUNDLE_ID", &mut p.apns_bundle_id), ("APNS_TEAM_ID", &mut p.apns_team_id), ("APNS_KEY_ID", &mut p.apns_key_id), ("APNS_SANDBOX_KEY_ID", &mut p.apns_sandbox_key_id)] {
                    if let Some(v) = env_nonempty(var) { *dst = v; }
                }
                let mut has_valid = false;
                for (kv, pv, sk, has_kid) in [("APNS_P8_KEY", "APNS_P8_PATH", "apns_p8_key", !p.apns_key_id.is_empty()), ("APNS_SANDBOX_P8_KEY", "APNS_SANDBOX_P8_PATH", "apns_sandbox_p8_key", !p.apns_sandbox_key_id.is_empty())] {
                    if let Some(pem) = load_env_p8(kv, pv) { ins(sk, pem); has_valid |= has_kid; }
                }
                p.apns_enabled = has_valid && !p.apns_team_id.is_empty() && !p.apns_bundle_id.is_empty()
                    && std::env::var("APNS_ENABLED").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
                if let Some(proj) = env_nonempty("FCM_PROJECT_ID") {
                    p.fcm_project_id = proj;
                }
                let raw_fcm_sa = env_nonempty("FCM_SERVICE_ACCOUNT_JSON").or_else(|| {
                    env_nonempty("FCM_SERVICE_ACCOUNT_PATH")
                        .and_then(|path| std::fs::read_to_string(path).ok())
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                });
                let mut has_valid_fcm = false;
                if let Some(sa_json) = raw_fcm_sa {
                    let proj_ov = (!p.fcm_project_id.trim().is_empty()).then_some(p.fcm_project_id.trim());
                    if let Ok(client) = crate::push::FcmClient::from_service_account_json_for_env(&sa_json, proj_ov, &seed.app_env) {
                        if p.fcm_project_id.trim().is_empty() {
                            p.fcm_project_id = client.project_id().to_string();
                        }
                        ins("fcm_service_account_json", sa_json);
                        has_valid_fcm = true;
                    }
                }
                p.fcm_enabled = has_valid_fcm
                    && !p.fcm_project_id.trim().is_empty()
                    && std::env::var("FCM_ENABLED")
                        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
                if let Some(url) = env_nonempty("PUSH_RELAY_URL") {
                    p.relay_url = url;
                }
                if let Some(inst) = env_nonempty("PUSH_RELAY_INSTANCE_ID") {
                    p.relay_instance_id = inst;
                }
                if let Some(mode) = env_nonempty("PUSH_DELIVERY_MODE")
                    && matches!(mode.to_ascii_lowercase().as_str(), "direct" | "relay")
                {
                    p.delivery_mode = mode.to_ascii_lowercase();
                } else if env_nonempty("OARCHAT_SELF_HOSTED").is_some_and(|v| {
                    matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
                }) && !p.apns_enabled
                    && !p.fcm_enabled
                {
                    p.delivery_mode = "relay".into();
                    if p.relay_url.trim().is_empty() {
                        p.relay_url = "https://push.oarchat.com".into();
                    }
                    if p.relay_instance_id.trim().is_empty() {
                        if let Ok((pkcs8_b64, ed_inst_id)) =
                            crate::push::generate_push_relay_ed25519_keypair()
                        {
                            p.relay_instance_id = ed_inst_id;
                            ins("relay_ed25519_pkcs8", pkcs8_b64);
                        } else {
                            p.relay_instance_id = format!("inst_{}", Uuid::new_v4().simple());
                        }
                    }
                }
                if let Some(sec_tok) = env_nonempty("PUSH_RELAY_AUTH_SECRET") {
                    ins("relay_auth_secret", sec_tok);
                }
                if let Some(subj) = env_nonempty("VAPID_SUBJECT") {
                    p.vapid_subject = subj;
                }
                if let Some(priv_b64) = env_nonempty("VAPID_PRIVATE_KEY_PKCS8")
                    && let Ok(pub_b64) = crate::push::vapid_public_key_from_pkcs8_b64(&priv_b64)
                {
                    p.vapid_public_key = pub_b64;
                    ins("vapid_private_key_pkcs8", priv_b64);
                } else if let Ok((priv_b64, pub_b64)) = crate::push::generate_vapid_keypair_b64() {
                    p.vapid_public_key = pub_b64;
                    ins("vapid_private_key_pkcs8", priv_b64);
                }
                serde_json::to_value(p)?
            }
            "storage" => {
                let mut s = StorageDomainConfig::default();
                if let Some(ref s3) = seed.s3 {
                    (s.backend, s.endpoint, s.bucket, s.region, s.access_key_id) = ("r2".into(), s3.endpoint.clone(), s3.bucket.clone(), s3.region.clone(), s3.access_key_id.clone());
                    ins("s3_secret_access_key", s3.secret_access_key.clone());
                }
                let pub_json = serde_json::to_value(s)?;
                archive_s3_target_in_secrets(&pub_json, &mut secrets);
                pub_json
            }
            "messaging" => serde_json::to_value(MessagingDomainConfig::default())?,
            "plans" => {
                let mut p = PlansDomainConfig::default();
                if let Some(raw) = env_nonempty("OARCHAT_CLOUD_TRIAL_ENFORCED") {
                    p.cloud_trial_enforced = matches!(raw.as_str(), "1" | "true" | "TRUE");
                }
                if let Some(raw) = env_nonempty("OARCHAT_SELF_HOSTED") {
                    p.self_hosted_unrestricted = matches!(raw.as_str(), "1" | "true" | "TRUE");
                }
                serde_json::to_value(p)?
            }
            "ratelimit" => serde_json::to_value(RateLimitDomainConfig::default())?,
            "release" => serde_json::to_value(ReleaseDomainConfig { app_base_url: seed.app_base_url.clone(), public_api_base_url: seed.public_api_base_url.clone(), ..Default::default() })?,
            "ops_self" => {
                let mut ops_self = OpsSelfDomainConfig::default();
                if let Some(raw_cidrs) = env_nonempty("ADMIN_ALLOWED_CIDRS") {
                    let entries: Vec<String> = raw_cidrs.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    ops_self.admin_allowed_cidrs = validate_cidr_entries(entries, "ADMIN_ALLOWED_CIDRS")
                        .map_err(|e| anyhow!(e.message()))?;
                }
                serde_json::to_value(ops_self)?
            }
            "billing" => {
                let mut b = BillingDomainConfig::default();
                if let Some(ref bs) = seed.billing {
                    b = bs.config.clone();
                    if let Some(ref pk) = bs.private_key && !pk.trim().is_empty() { ins("waffo_private_key", pk.clone()); }
                }
                serde_json::to_value(b)?
            }
            _ => json!({}),
        };
        Ok((pub_val, secrets))
    }
    pub fn archive_s3_target_in_secrets(prev_public: &Value, secrets: &mut Map<String, Value>) => {
        let Ok(prev) = serde_json::from_value::<StorageDomainConfig>(prev_public.clone()) else { return };
        if !matches!(prev.backend.trim().to_ascii_lowercase().as_str(), "r2" | "s3") { return; }
        let secret_key = sec_str(secrets, "s3_secret_access_key").to_owned();
        let (endpoint, bucket) = normalize_s3_target_key(&prev.endpoint, &prev.bucket);
        if secret_key.is_empty() || endpoint.is_empty() || bucket.is_empty() { return; }
        let mut archived = secrets.get("archived_s3_targets").and_then(Value::as_object).cloned().unwrap_or_default();
        archived.insert(format!("{endpoint}|{bucket}"), json!({ "endpoint": endpoint, "bucket": bucket, "region": prev.region, "access_key_id": prev.access_key_id, "secret_access_key": secret_key }));
        secrets.insert("archived_s3_targets".into(), Value::Object(archived));
    }
    fn build_historical_s3_storages(secrets: &Map<String, Value>, app_env: &str) -> HashMap<(String, String), Arc<dyn Storage>> => {
        let mut map = HashMap::new();
        let Some(archived) = secrets.get("archived_s3_targets").and_then(Value::as_object) else { return map };
        let allow_private_s3 = crate::storage::S3Storage::allow_private_endpoint_from_env();
        for obj in archived.values().filter_map(Value::as_object) {
            let get = |k, def| obj.get(k).and_then(Value::as_str).unwrap_or(def).trim().to_string();
            let (ep, bkt) = (get("endpoint", ""), get("bucket", ""));
            let parsed = match validate_endpoint_ssrf_static_with_private_lan(&ep, "S3_ENDPOINT", app_env, true, allow_private_s3) {
                Ok(u) => u,
                Err(_) => continue,
            };
            if validate_storage_endpoint_allowed(&parsed, app_env).is_err() {
                tracing::warn!(endpoint = %ep, "skipping archived S3 target not allowed by storage host allowlist");
                continue;
            }
            if let Ok(s3) = S3Storage::from_config_for_env(mk! { => S3Config {
                endpoint: ep.clone(), bucket: bkt.clone(), region: get("region", "auto"),
                access_key_id: get("access_key_id", ""), secret_access_key: get("secret_access_key", ""),
            } }, app_env) {
                map.insert(normalize_s3_target_key(&ep, &bkt), Arc::new(s3) as Arc<dyn Storage>);
            }
        }
        map
    }
    pub fn build_s3_storage_from_domain(storage: &StorageDomainConfig, secrets: &Map<String, Value>, app_env: &str) -> Result<Option<S3Storage>> => {
        match storage.backend.trim().to_ascii_lowercase().as_str() {
            "" | "local" => Ok(None),
            "r2" | "s3" => {
                let allow_private_s3 = crate::storage::S3Storage::allow_private_endpoint_from_env();
                let parsed = validate_endpoint_ssrf_static_with_private_lan(&storage.endpoint, "S3_ENDPOINT", app_env, true, allow_private_s3)
                    .map_err(|e| anyhow!(e.message()))?;
                validate_storage_endpoint_allowed(&parsed, app_env)
                    .map_err(|e| anyhow!(e.message()))?;
                Ok(Some(S3Storage::from_config_for_env(mk! { => S3Config {
                    endpoint: storage.endpoint.clone(), bucket: storage.bucket.clone(), region: storage.region.clone(),
                    access_key_id: storage.access_key_id.clone(), secret_access_key: sec_str(secrets, "s3_secret_access_key").into(),
                } }, app_env)?))
            }
            other => bail!("unsupported storage backend `{other}`"),
        }
    }
    pub fn build_waffo_client_from_domain(billing: &BillingDomainConfig, secrets: &Map<String, Value>, app_env: &str) -> Result<Option<Arc<crate::billing::WaffoClient>>> => {
        let pk = secrets.get("waffo_private_key").and_then(Value::as_str).unwrap_or("");
        let mut effective = billing.clone();
        if crate::config::is_deployed_env(app_env) {
            let host = reqwest::Url::parse(effective.api_base_url.trim())
                .ok()
                .and_then(|u| (u.scheme() == "https").then(|| u.host_str().map(crate::net_guard::normalize_host)).flatten())
                .unwrap_or_default();
            if host != "api.waffo.ai" && !host.ends_with(".waffo.ai") {
                effective.api_base_url = WAFFO_API_BASE_URL_OFFICIAL.into();
            }
        }
        Ok(crate::billing::WaffoClient::from_config_for_env(&effective, pk, app_env)?.map(Arc::new))
    }
    pub fn build_mailer_from_domain(mail: &MailDomainConfig, secrets: &Map<String, Value>, app_env: &str) -> Arc<dyn Mailer> => {
        let deployed = crate::config::is_deployed_env(app_env);
        let fallback = || -> Arc<dyn Mailer> {
            if deployed { Arc::new(UnconfiguredProductionMailer) } else { Arc::new(LogMailer { log_body: true }) }
        };
        match mail.transport.trim().to_ascii_lowercase().as_str() {
            "resend" => {
                let key = sec_str(secrets, "resend_api_key");
                if key.is_empty() { return fallback(); }
                let ep = if deployed || mail.resend_api_url.trim().is_empty() {
                    RESEND_API_URL
                } else {
                    mail.resend_api_url.trim()
                };
                Arc::new(ResendMailer::with_endpoint_for_env(ep.into(), key.into(), mail.mail_from.trim().into(), app_env))
            }
            "webhook" if !mail.webhook_url.trim().is_empty() => {
                if deployed {
                    let allowlist = env_host_allowlist("ALLOWED_MAIL_WEBHOOK_HOSTS");
                    let allow_private_mail = crate::email_tokens::mail_webhook_allow_private();
                    let ok = validate_endpoint_ssrf_static_with_private_lan(&mail.webhook_url, "MAIL_WEBHOOK_URL", app_env, false, allow_private_mail)
                        .ok()
                        .and_then(|u| u.host_str().map(|h| !allowlist.is_empty() && host_matches_allowlist(h, &allowlist)))
                        .unwrap_or(false);
                    if !ok {
                        tracing::error!("blocked untrusted mail webhook URL in deployed environment");
                        return fallback();
                    }
                }
                Arc::new(WebhookMailer::new_for_env(mail.webhook_url.trim().into(), mail.mail_from.trim().into(), app_env))
            }
            _ => fallback(),
        }
    }
    fn build_apns_client_from_domain(push: &PushDomainConfig, secrets: &Map<String, Value>) -> Option<Arc<crate::push::ApnsClient>> => {
        if !push.apns_enabled { return None; }
        let env_mode = crate::push::ApnsEnvMode::parse(&push.apns_env).unwrap_or(crate::push::ApnsEnvMode::Auto);
        let (team_id, bundle_id) = (push.apns_team_id.trim(), push.apns_bundle_id.trim());
        if team_id.is_empty() || bundle_id.is_empty() {
            tracing::warn!("APNs enabled in platform_settings but team_id/bundle_id missing; push delivery paused");
            return None;
        }
        let pair = |kid: &str, sk: &str| {
            let (k, p) = (kid.trim(), sec_str(secrets, sk));
            (!k.is_empty() && !p.is_empty()).then(|| (k.to_string(), p))
        };
        let (primary, sandbox) = (pair(&push.apns_key_id, "apns_p8_key"), pair(&push.apns_sandbox_key_id, "apns_sandbox_p8_key"));
        if primary.is_none() && sandbox.is_none() {
            tracing::warn!("APNs enabled in platform_settings but no complete Key ID + .p8 pair configured; push delivery paused");
            return None;
        }
        match crate::push::ApnsClient::new_with_optional_sandbox(env_mode, bundle_id.into(), team_id.into(), primary, sandbox) {
            Ok(c) => Some(Arc::new(c)),
            Err(err) => { tracing::warn!(%err, "failed to initialize APNs client from platform_settings"); None }
        }
    }
    fn load_fcm_service_account_from_env() -> Option<String> => {
        env_nonempty("FCM_SERVICE_ACCOUNT_JSON").or_else(|| {
            env_nonempty("FCM_SERVICE_ACCOUNT_PATH")
                .and_then(|path| std::fs::read_to_string(path).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    }
    fn build_fcm_client_from_domain(push: &PushDomainConfig, secrets: &Map<String, Value>, app_env: &str) -> Option<Arc<crate::push::FcmClient>> => {
        if !push.fcm_enabled { return None; }
        let raw_sa = {
            let s = sec_str(secrets, "fcm_service_account_json");
            if !s.is_empty() {
                s.to_string()
            } else {
                load_fcm_service_account_from_env().unwrap_or_default()
            }
        };
        if raw_sa.trim().is_empty() {
            tracing::warn!("FCM enabled in platform_settings but fcm_service_account_json is missing; Android direct push paused");
            return None;
        }
        let project_override = (!push.fcm_project_id.trim().is_empty()).then_some(push.fcm_project_id.trim());
        match crate::push::FcmClient::from_service_account_json_for_env(&raw_sa, project_override, app_env) {
            Ok(c) => Some(Arc::new(c)),
            Err(err) => { tracing::warn!(%err, "failed to initialize FCM HTTP v1 client from platform_settings"); None }
        }
    }
    fn build_oauth_from_domain(oauth: &OAuthDomainConfig, secrets: &Map<String, Value>, app_env: &str) -> OAuthConfig => {
        let deployed = crate::config::is_deployed_env(app_env);
        let or_def = |s: &str, d: &str| if deployed || s.trim().is_empty() { d.to_string() } else { s.trim().to_string() };
        let google = (oauth.google_enabled && !oauth.google_client_id.trim().is_empty())
            .then(|| sec_str(secrets, "google_client_secret"))
            .filter(|s| !s.is_empty())
            .map(|secret| mk! { => OAuthProviderConfig {
                client_id: oauth.google_client_id.trim().into(), client_secret: secret.into(),
                authorize_url: or_def(&oauth.google_authorize_url, GOOGLE_AUTHORIZE_URL_OFFICIAL),
                token_url: or_def(&oauth.google_token_url, GOOGLE_TOKEN_URL_OFFICIAL),
                userinfo_url: or_def(&oauth.google_userinfo_url, GOOGLE_USERINFO_URL_OFFICIAL),
            } });
        OAuthConfig { google }
    }
    pub fn validate_domain_config(domain: &str, pub_val: &Value, merged_secrets: &Map<String, Value>, app_env: &str) -> ApiResult<Value> => {
        validate_domain_config_with_prev(domain, pub_val, None, merged_secrets, app_env)
    }
    pub fn validate_domain_config_with_prev(domain: &str, pub_val: &Value, prev_public: Option<&Value>, merged_secrets: &Map<String, Value>, app_env: &str) -> ApiResult<Value> => {
        let check_url = |raw: &str, setting: &str, code: &'static str| {
            validate_base_url(raw.trim(), setting, app_env).map_err(|e| ApiError::bad_request(code, e.to_string()))
        };
        match domain {
            "mail" => {
                let mut cfg: MailDomainConfig = parse_domain_cfg(pub_val, "invalid_mail_config")?;
                cfg.transport = cfg.transport.trim().to_ascii_lowercase();
                check_rules! {
                    matches!(cfg.transport.as_str(), "resend" | "webhook" | "log") => ("invalid_mail_transport", "邮件通道必须是 resend、webhook 或 log");
                    !(crate::config::is_deployed_env(app_env) && cfg.transport == "log") => ("log_mailer_forbidden_in_prod", "生产/预发环境禁止切换为无实际发信能力的 LogMailer");
                }
                if cfg.transport == "resend" {
                    check_rules! { !sec_str(merged_secrets, "resend_api_key").is_empty() => ("resend_key_required", "启用 Resend 时必须配置 RESEND_API_KEY"); }
                    cfg.mail_from = try_bad! { validate_resend_from(Some(cfg.mail_from.trim())) => "invalid_mail_from" };
                    let raw_url = if cfg.resend_api_url.trim().is_empty() { RESEND_API_URL } else { cfg.resend_api_url.trim() };
                    cfg.resend_api_url = check_url(raw_url, "RESEND_API_URL", "invalid_resend_url")?;
                    if crate::config::is_deployed_env(app_env) && cfg.resend_api_url != RESEND_API_URL {
                        return Err(ApiError::bad_request(
                            "mail_endpoint_immutable",
                            "生产/预发环境禁止覆盖 Resend 官方 API 端点，防止密钥外泄",
                        ));
                    }
                    validate_endpoint_ssrf_static(&cfg.resend_api_url, "RESEND_API_URL", app_env, true)?;
                } else if cfg.transport == "webhook" {
                    check_rules! { !cfg.webhook_url.trim().is_empty() => ("webhook_url_required", "启用 Webhook 发信通道时必须填写 MAIL_WEBHOOK_URL"); }
                    cfg.webhook_url = check_url(&cfg.webhook_url, "MAIL_WEBHOOK_URL", "invalid_webhook_url")?;
                    let allow_private_mail = crate::email_tokens::mail_webhook_allow_private();
                    let parsed = validate_endpoint_ssrf_static_with_private_lan(&cfg.webhook_url, "MAIL_WEBHOOK_URL", app_env, true, allow_private_mail)?;
                    if crate::config::is_deployed_env(app_env) {
                        let allowlist = env_host_allowlist("ALLOWED_MAIL_WEBHOOK_HOSTS");
                        let host = parsed.host_str().unwrap_or_default();
                        if allowlist.is_empty() || !host_matches_allowlist(host, &allowlist) {
                            return Err(ApiError::bad_request(
                                "mail_webhook_host_not_allowed",
                                "生产/预发环境仅允许配置 ALLOWED_MAIL_WEBHOOK_HOSTS 白名单内的邮件 Webhook 主机",
                            ));
                        }
                    }
                }
                let tpl_changed = |name: &str, new_body: &str| {
                    prev_public
                        .and_then(|p| p.get(name))
                        .and_then(Value::as_str)
                        != Some(new_body)
                };
                for (name, body) in [("verify_body_zh", &cfg.verify_body_zh), ("reset_body_zh", &cfg.reset_body_zh)] {
                    check_rules! { body.contains("{{code}}") || body.contains("{{action_url}}") => ("invalid_mail_template", format!("邮件正文模板 `{name}` 必须包含 `{{{{code}}}}` 验证码占位符")); }
                    if tpl_changed(name, body) {
                        check_rules! { !body.contains("{{ttl_hours}}") => ("invalid_mail_template", format!("邮件正文模板 `{name}` 已升级为分钟级验证码，请改用 `{{{{ttl_minutes}}}}` 替换 `{{{{ttl_hours}}}}`")); }
                    }
                }
                check_rules! { cfg.recovery_body_zh.contains("{{action_url}}") => ("invalid_mail_template", "邮件正文模板 `recovery_body_zh` 必须包含 `{{action_url}}` 链接占位符"); }
                check_rules! { cfg.password_change_body_zh.contains("{{code}}") => ("invalid_mail_template", "邮件正文模板 `password_change_body_zh` 必须包含 `{{code}}` 验证码占位符"); }
                if tpl_changed("password_change_body_zh", &cfg.password_change_body_zh) {
                    check_rules! { !cfg.password_change_body_zh.contains("{{ttl_hours}}") => ("invalid_mail_template", "邮件正文模板 `password_change_body_zh` 不支持 `{{ttl_hours}}`，请使用 `{{ttl_minutes}}`"); }
                }
                clamp_all! { cfg; verify_ttl_hours: 1, 168; verify_ttl_minutes: 3, 60; reset_ttl_minutes: 5, 1440; password_change_ttl_minutes: 3, 60; batch_size: 1, 100; max_attempts: 1, 30; max_pending_jobs: 100, 500_000 }
                to_domain_val(cfg)
            }
            "auth" => {
                let mut cfg: AuthDomainConfig = parse_domain_cfg(pub_val, "invalid_auth_config")?;
                check_rules! { merged_secrets.get("active_jwt_secret").and_then(Value::as_str).is_some_and(is_acceptable_jwt_secret) => ("invalid_jwt_secret", "JWT 签名主钥长度必须至少 32 个字符且不能使用占位符"); }
                if let Some(prev) = merged_secrets.get("previous_jwt_secret") {
                    check_rules! { prev.as_str().is_some_and(is_acceptable_jwt_secret) => ("invalid_jwt_secret", "JWT 上一把宽限期旧钥格式无效（长度至少 32 个字符且不能使用占位符）"); }
                }
                clamp_all! { cfg; min_password_chars: 6, 128; access_token_ttl_minutes: 5, 1440; refresh_token_ttl_days: 1, 365; prev_jwt_grace_hours: 0, 2160; argon2_max_concurrent: 1, 64 }
                cfg.jwt_ttl_hours = (cfg.access_token_ttl_minutes / 60).max(1);
                cfg.jwt_leeway_secs = cfg.jwt_leeway_secs.min(crate::auth::MAX_JWT_LEEWAY_SECONDS);
                let clean_doms = |v: Vec<String>| v.into_iter().map(|d| d.trim().trim_start_matches('@').to_ascii_lowercase()).filter(|d| !d.is_empty()).collect();
                (cfg.blocked_domains, cfg.allowed_domains_only) = (clean_doms(cfg.blocked_domains), clean_doms(cfg.allowed_domains_only));
                cfg.default_channel_name = normalize_default_channel_name(&cfg.default_channel_name);
                to_domain_val(cfg)
            }
            "oauth" => {
                let mut cfg: OAuthDomainConfig = parse_domain_cfg(pub_val, "invalid_oauth_config")?;
                check_rules! { !(cfg.apple_enabled || cfg.oidc_enabled) => ("oauth_provider_unsupported", "当前服务端版本仅内置实现 Google OAuth 2.0 授权链路，Apple Sign-In 与企业 OIDC 尚未挂载，暂不可启用公布"); }
                for (name, url, official) in [
                    ("GOOGLE_AUTHORIZE_URL", &mut cfg.google_authorize_url, GOOGLE_AUTHORIZE_URL_OFFICIAL),
                    ("GOOGLE_TOKEN_URL", &mut cfg.google_token_url, GOOGLE_TOKEN_URL_OFFICIAL),
                    ("GOOGLE_USERINFO_URL", &mut cfg.google_userinfo_url, GOOGLE_USERINFO_URL_OFFICIAL),
                ] {
                    if url.trim().is_empty() {
                        *url = official.to_string();
                    } else {
                        *url = check_url(url, name, "invalid_oauth_config")?;
                    }
                    if crate::config::is_deployed_env(app_env) && url != official {
                        return Err(ApiError::bad_request(
                            "oauth_endpoint_immutable",
                            format!("生产/预发环境禁止覆盖 Google OAuth 官方端点 {name}"),
                        ));
                    }
                    validate_endpoint_ssrf_static(url, name, app_env, true)?;
                }
                clamp_all! { cfg; max_pending_attempts: 64, 500_000; max_redeem_failures: 1, 50 }
                check_rules! { !(cfg.google_enabled && (cfg.google_client_id.trim().is_empty() || sec_str(merged_secrets, "google_client_secret").is_empty())) => ("google_oauth_incomplete", "启用 Google 登录必须提供 GOOGLE_CLIENT_ID 与 GOOGLE_CLIENT_SECRET"); }
                to_domain_val(cfg)
            }
            "push" => {
                let mut cfg: PushDomainConfig = parse_domain_cfg(pub_val, "invalid_push_config")?;
                let env_mode = crate::push::ApnsEnvMode::parse(&cfg.apns_env)
                    .ok_or_else(|| ApiError::bad_request("invalid_apns_env", "APNs 环境仅支持 auto、production 或 sandbox"))?;
                cfg.apns_env = env_mode.as_str().into();
                cfg.delivery_mode = cfg.delivery_mode.trim().to_ascii_lowercase();
                if cfg.delivery_mode.is_empty() {
                    cfg.delivery_mode = "direct".into();
                }
                check_rules! {
                    matches!(cfg.delivery_mode.as_str(), "direct" | "relay") => ("invalid_push_delivery_mode", "推送派发模式仅支持 direct 或 relay");
                }
                trim_all! { cfg; apns_team_id, apns_key_id, apns_sandbox_key_id, apns_bundle_id, fcm_project_id, relay_url, relay_instance_id, vapid_subject, vapid_public_key }
                if !cfg.relay_url.is_empty() {
                    cfg.relay_url = check_url(&cfg.relay_url, "PUSH_RELAY_URL", "invalid_push_relay_url")?;
                    validate_endpoint_ssrf_static(&cfg.relay_url, "PUSH_RELAY_URL", app_env, true)?;
                }
                if cfg.delivery_mode == "relay" {
                    check_rules! {
                        !cfg.relay_url.is_empty() => ("push_relay_url_required", "启用官方 ID-Only 推送中继模式时必须填写 Relay URL");
                        !cfg.relay_instance_id.is_empty() => ("push_relay_instance_id_required", "启用官方 ID-Only 推送中继模式时必须填写实例标识（instance_id）");
                    }
                }
                if cfg.vapid_subject.is_empty() {
                    cfg.vapid_subject = "mailto:admin@oarchat.com".into();
                }
                if !cfg.vapid_subject.starts_with("mailto:") && !cfg.vapid_subject.starts_with("https://") {
                    return Err(ApiError::bad_request("invalid_vapid_subject", "VAPID Subject 必须以 mailto: 或 https:// 开头"));
                }
                let vapid_priv = sec_str(merged_secrets, "vapid_private_key_pkcs8");
                if !vapid_priv.is_empty() {
                    let derived_pub = crate::push::vapid_public_key_from_pkcs8_b64(vapid_priv)
                        .map_err(|msg| ApiError::bad_request("invalid_vapid_key", msg))?;
                    cfg.vapid_public_key = derived_pub;
                }
                let (raw_p8, raw_sb_p8) = (
                    Some(sec_str(merged_secrets, "apns_p8_key")).filter(|s| !s.is_empty()),
                    Some(sec_str(merged_secrets, "apns_sandbox_p8_key")).filter(|s| !s.is_empty()),
                );
                for p8 in [raw_p8, raw_sb_p8].into_iter().flatten() {
                    crate::push::validate_apns_p8_key(p8).map_err(|msg| ApiError::bad_request("invalid_apns_p8_key", msg))?;
                }
                if cfg.apns_enabled && cfg.delivery_mode == "direct" {
                    let (has_pri, has_sb) = (!cfg.apns_key_id.is_empty() && raw_p8.is_some(), !cfg.apns_sandbox_key_id.is_empty() && raw_sb_p8.is_some());
                    check_rules! {
                        !(cfg.apns_team_id.is_empty() || cfg.apns_bundle_id.is_empty()) => ("apns_config_incomplete", "启用 Apple APNs 直连离线推送必须提供 Team ID 和 Bundle ID");
                        !(env_mode == crate::push::ApnsEnvMode::Production && !has_pri) => ("apns_p8_key_missing", "Production 环境必须提供 Production Key ID 与 .p8 私钥");
                        (has_pri || has_sb) => ("apns_p8_key_missing", "启用 Apple APNs 直连离线推送至少需要提供一组完整的 Key ID 与 .p8 私钥");
                    }
                }
                if !cfg.fcm_project_id.is_empty()
                    && (cfg.fcm_project_id.len() > 128
                        || !cfg.fcm_project_id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
                {
                    return Err(ApiError::bad_request(
                        "invalid_fcm_project_id",
                        "FCM Project ID 仅允许字母、数字与连字符（-）",
                    ));
                }
                let raw_fcm_sa = {
                    let s = sec_str(merged_secrets, "fcm_service_account_json");
                    if !s.is_empty() {
                        s.to_string()
                    } else {
                        load_fcm_service_account_from_env().unwrap_or_default()
                    }
                };
                if cfg.fcm_enabled && cfg.delivery_mode == "direct" {
                    if raw_fcm_sa.trim().is_empty() {
                        return Err(ApiError::bad_request(
                            "fcm_service_account_missing",
                            "启用 Android FCM 直连推送必须提供 Service Account JSON 私钥",
                        ));
                    }
                    let proj_ov = (!cfg.fcm_project_id.is_empty()).then_some(cfg.fcm_project_id.as_str());
                    let client = crate::push::FcmClient::from_service_account_json_for_env(
                        &raw_fcm_sa,
                        proj_ov,
                        app_env,
                    )
                    .map_err(|msg| ApiError::bad_request("invalid_fcm_service_account", msg))?;
                    if cfg.fcm_project_id.is_empty() {
                        cfg.fcm_project_id = client.project_id().to_string();
                    }
                } else if !raw_fcm_sa.trim().is_empty() {
                    let proj_ov = (!cfg.fcm_project_id.is_empty()).then_some(cfg.fcm_project_id.as_str());
                    let client = crate::push::FcmClient::from_service_account_json_for_env(&raw_fcm_sa, proj_ov, app_env)
                        .map_err(|msg| ApiError::bad_request("invalid_fcm_service_account", msg))?;
                    if cfg.fcm_project_id.is_empty() {
                        cfg.fcm_project_id = client.project_id().to_string();
                    }
                }
                to_domain_val(cfg)
            }
            "storage" => {
                let mut cfg: StorageDomainConfig = parse_domain_cfg(pub_val, "invalid_storage_config")?;
                cfg.backend = cfg.backend.trim().to_ascii_lowercase();
                check_rules! { matches!(cfg.backend.as_str(), "local" | "r2" | "s3") => ("invalid_storage_backend", "存储后端仅支持 local、r2 或 s3"); }
                if matches!(cfg.backend.as_str(), "r2" | "s3") {
                    let allow_private_s3 = crate::storage::S3Storage::allow_private_endpoint_from_env();
                    let parsed = validate_endpoint_ssrf_static_with_private_lan(&cfg.endpoint, "S3_ENDPOINT", app_env, true, allow_private_s3)?;
                    validate_storage_endpoint_allowed(&parsed, app_env)?;
                    try_bad! { build_s3_storage_from_domain(&cfg, merged_secrets, app_env) => "invalid_storage_config", "S3/R2 存储配置不完整或无效：{}" };
                }
                clamp_all! { cfg; max_file_size_mb: 1, 2048; max_avatar_size_mb: 1, 20; presign_ttl_minutes: 1, 180; thumbnail_concurrency: 1, 32 }
                cfg.blocked_extensions = cfg.blocked_extensions.into_iter().map(|ext| {
                    let t = ext.trim().to_ascii_lowercase();
                    if t.is_empty() || t.starts_with('.') { t } else { format!(".{t}") }
                }).filter(|ext| ext.len() > 1).collect();
                to_domain_val(cfg)
            }
            "messaging" => {
                let mut cfg: MessagingDomainConfig = parse_domain_cfg(pub_val, "invalid_messaging_config")?;
                clamp_all! { cfg; max_message_chars: 200, 100_000; max_draft_chars: 200, 100_000; max_attachments_per_msg: 1, 50; max_dm_participants: 2, 32; invite_default_max_uses: 1, 10_000; invite_default_ttl_days: 1, 365; search_max_query_chars: 20, 1000; search_max_terms: 2, 32; presence_ttl_secs: 15, 600; ws_ping_interval_secs: 5, 300 }
                to_domain_val(cfg)
            }
            "plans" => {
                let mut cfg = try_bad! { PlansDomainConfig::from_json_value(pub_val) => "invalid_plans_config" };
                clamp_all! { cfg; trial_days: 1, 365; trial_storage_gb: 1, 50_000; trial_max_file_mb: 1, 2_048; trial_invite_daily_limit: 1, 10_000; grace_period_days: 1, 90; frozen_cleanup_warn_days: 1, 3_650; frozen_cleanup_purge_days: 2, 3_650 }
                if cfg.frozen_cleanup_warn_days >= cfg.frozen_cleanup_purge_days {
                    cfg.frozen_cleanup_warn_days = (cfg.frozen_cleanup_purge_days - 1).max(1);
                }
                for t in [&mut cfg.free, &mut cfg.team, &mut cfg.business, &mut cfg.pro, &mut cfg.enterprise, &mut cfg.official] {
                    t.seats = t.seats.filter(|&s| s > 0).map(|s| s.clamp(1, 100_000));
                    clamp_all! { t; storage_gb: 1, 50_000; max_file_mb: 1, 2_048; webhooks: 0, 10_000 }
                    t.history_days = t.history_days.map(|d| d.clamp(1, 36_500));
                }
                to_domain_val(cfg)
            }
            "ratelimit" => {
                let mut cfg: RateLimitDomainConfig = parse_domain_cfg(pub_val, "invalid_ratelimit_config")?;
                clamp_all! { cfg; msg_per_user_min: 1, 10_000; msg_per_chan_min: 1, 50_000; login_per_ip_min: 1, 5_000; register_per_ip_min: 1, 5_000; reset_mail_per_ip_min: 1, 5_000; upload_per_user_min: 1, 5_000; search_per_user_min: 1, 10_000; webhook_per_token_min: 1, 50_000 }
                cfg.ip_blacklist = validate_cidr_entries(cfg.ip_blacklist, "ip_blacklist")?;
                cfg.ip_whitelist = validate_cidr_entries(cfg.ip_whitelist, "ip_whitelist")?;
                to_domain_val(cfg)
            }
            "release" => {
                let mut cfg: ReleaseDomainConfig = parse_domain_cfg(pub_val, "invalid_release_config")?;
                if !cfg.app_base_url.trim().is_empty() { cfg.app_base_url = check_url(&cfg.app_base_url, "APP_BASE_URL", "invalid_app_base_url")?; }
                if !cfg.public_api_base_url.trim().is_empty() { cfg.public_api_base_url = check_url(&cfg.public_api_base_url, "PUBLIC_API_BASE_URL", "invalid_public_api_base_url")?; }
                to_domain_val(cfg)
            }
            "ops_self" => {
                let mut cfg: OpsSelfDomainConfig = parse_domain_cfg(pub_val, "invalid_ops_self_config")?;
                clamp_all! { cfg; slow_ack_threshold_ms: 50, 30_000; admin_session_ttl_hours: 1, 72 }
                cfg.admin_allowed_cidrs = validate_cidr_entries(cfg.admin_allowed_cidrs, "admin_allowed_cidrs")?;
                if crate::config::is_deployed_env(app_env)
                    && cfg
                        .admin_allowed_cidrs
                        .iter()
                        .any(|entry| crate::net_guard::is_overly_broad_admin_cidr(entry))
                {
                    return Err(ApiError::bad_request(
                        "admin_cidr_too_broad",
                        "生产/预发环境禁止在 admin_allowed_cidrs 中配置过宽网段（非回环 IPv4 须 >= /16、IPv6 须 >= /48，禁止 0.0.0.0/0、10.0.0.0/8、172.16.0.0/12、::/0 等）",
                    ));
                }
                to_domain_val(cfg)
            }
            "billing" => {
                let mut cfg: BillingDomainConfig = parse_domain_cfg(pub_val, "invalid_billing_config")?;
                cfg.provider = cfg.provider.trim().to_ascii_lowercase();
                if cfg.provider.is_empty() { cfg.provider = "waffo".into(); }
                cfg.environment = cfg.environment.trim().to_ascii_lowercase();
                check_rules! {
                    cfg.provider == "waffo" => ("unsupported_billing_provider", "当前仅支持 Waffo Pancake（provider=waffo）支付渠道");
                    matches!(cfg.environment.as_str(), "test" | "prod") => ("invalid_billing_environment", "支付环境仅支持 test（测试模式）或 prod（生产模式）");
                }
                cfg.api_base_url = if cfg.api_base_url.trim().is_empty() { WAFFO_API_BASE_URL_OFFICIAL.into() }
                    else { check_url(&cfg.api_base_url, "WAFFO_API_BASE_URL", "invalid_billing_config")? };
                let parsed_billing = validate_endpoint_ssrf_static(&cfg.api_base_url, "WAFFO_API_BASE_URL", app_env, true)?;
                if crate::config::is_deployed_env(app_env) {
                    let host = crate::net_guard::normalize_host(parsed_billing.host_str().unwrap_or_default());
                    if host != "api.waffo.ai" && !host.ends_with(".waffo.ai") {
                        return Err(ApiError::bad_request(
                            "billing_endpoint_immutable",
                            "生产/预发环境禁止覆盖 Waffo 官方 API 端点，防止私钥签名滥用",
                        ));
                    }
                }
                trim_all! { cfg; merchant_id, store_id, team_monthly_product_id, team_yearly_product_id, team_founding_yearly_product_id, business_monthly_product_id, business_yearly_product_id, storage_pack_100gb_product_id, storage_pack_100gb_yearly_product_id, storage_pack_500gb_monthly_product_id, push_relay_monthly_product_id, push_relay_yearly_product_id, self_hosted_pro_monthly_product_id, self_hosted_pro_yearly_product_id, self_hosted_business_yearly_product_id, founding_coupon_id, founding_yearly_coupon_id, webhook_public_key, local_webhook_public_key, checkout_success_url }
                cfg.currency = if cfg.currency.trim().is_empty() { "USD".into() } else { cfg.currency.trim().to_ascii_uppercase() };
                check_rules! { cfg.currency.len() == 3 && cfg.currency.bytes().all(|b| b.is_ascii_uppercase()) => ("invalid_billing_currency", "计费币种必须是 3 位大写 ISO 4217 代码（如 USD）"); }
                clamp_all! { cfg; founding_lock_cap: 0, 100_000; extra_storage_pack_gb: 1, 10_000 }
                if !cfg.checkout_success_url.is_empty() {
                    check_rules! { cfg.checkout_success_url.starts_with("https://") => ("invalid_billing_success_url", "Waffo 支付完成跳转地址必须是绝对 https:// URL"); }
                    try_bad! { reqwest::Url::parse(&cfg.checkout_success_url) => "invalid_billing_success_url" };
                }
                if crate::config::is_deployed_env(app_env) {
                    if let Some(pinned_env) = env_nonempty("WAFFO_ENVIRONMENT") {
                        let norm = pinned_env.trim().to_ascii_lowercase();
                        if matches!(norm.as_str(), "test" | "prod") && cfg.environment != norm {
                            return Err(ApiError::bad_request(
                                "billing_env_pinned_by_env",
                                "生产/预发环境的支付模式已由独立环境变量 WAFFO_ENVIRONMENT 锁定，禁止通过后台修改",
                            ));
                        }
                    }
                    if let Some(pinned_pk) = env_nonempty("WAFFO_WEBHOOK_PUBLIC_KEY")
                        && cfg.webhook_public_key != pinned_pk
                    {
                        return Err(ApiError::bad_request(
                            "billing_webhook_key_pinned_by_env",
                            "生产/预发环境的 Waffo Webhook 验签公钥已由独立环境变量 WAFFO_WEBHOOK_PUBLIC_KEY 锁定，禁止通过后台修改",
                        ));
                    }
                }
                if !cfg.webhook_public_key.is_empty() {
                    try_bad! { crate::billing::parse_rsa_public_key_pkcs1(&cfg.webhook_public_key) => "invalid_waffo_public_key", "Waffo Webhook 公钥格式无效：{}" };
                }
                if !cfg.local_webhook_public_key.is_empty() {
                    check_rules! { !(crate::config::is_deployed_env(app_env) || cfg.environment.eq_ignore_ascii_case("prod")) => ("local_webhook_disallowed_in_prod", "生产/预发环境禁止配置本地 CLI Listener 公钥，切换前请清空该字段"); }
                    try_bad! { crate::billing::parse_rsa_public_key_pkcs1(&cfg.local_webhook_public_key) => "invalid_waffo_public_key", "本地 Listener 公钥格式无效：{}" };
                }
                let private_key = sec_str(merged_secrets, "waffo_private_key");
                if !private_key.is_empty() {
                    try_bad! { crate::billing::parse_rsa_private_key(private_key) => "invalid_waffo_private_key", "Waffo API 私钥格式无效：{}" };
                }
                if cfg.enabled {
                    check_rules! {
                        cfg.merchant_id.starts_with("MER_") => ("waffo_config_incomplete", "启用 Waffo 支付必须提供有效的 Merchant ID（MER_ 开头）");
                        cfg.store_id.starts_with("STO_") => ("waffo_config_incomplete", "启用 Waffo 支付必须提供有效的 Store ID（STO_ 开头）");
                        !private_key.is_empty() => ("waffo_config_incomplete", "启用 Waffo 支付必须配置 RSA 私钥（加密存储于管理后台）");
                        !(cfg.environment == "prod" && cfg.webhook_public_key.is_empty()) => ("billing_webhook_key_missing", "生产模式启用 Waffo 支付前必须配置 Webhook 验签公钥，防止付款成功但无法下发权益");
                    }
                }
                to_domain_val(cfg)
            }
            _ => Err(ApiError::bad_request("unknown_config_domain", "未知的配置域")),
        }
    }
    pub fn normalize_default_channel_name(raw: &str) -> String => {
        let cleaned: String = raw.trim().trim_start_matches('#').trim().chars().filter(|c| !c.is_control()).collect();
        if (1..=80).contains(&cleaned.chars().count()) { cleaned } else { "general".into() }
    }
    pub fn publish_runtime_monotonic(runtime: &ArcSwap<RuntimeSnapshot>, candidate: RuntimeSnapshot) -> bool => {
        let mut accepted = false;
        runtime.rcu(|cur| {
            if cur.domain_versions.iter().any(|(d, &v)| candidate.domain_versions.get(d).copied().unwrap_or(0) < v) {
                accepted = false;
                return Arc::clone(cur);
            }
            accepted = true;
            let mut next = candidate.clone();
            if cur.auth.argon2_max_concurrent.clamp(1, 64) == next.auth.argon2_max_concurrent.clamp(1, 64) {
                next.argon2_semaphore = cur.argon2_semaphore.clone();
            }
            if cur.storage.thumbnail_concurrency.clamp(1, 32) == next.storage.thumbnail_concurrency.clamp(1, 32) {
                next.thumbnail_semaphore = cur.thumbnail_semaphore.clone();
            }
            Arc::new(next)
        });
        accepted
    }
    #[allow(clippy::too_many_arguments)]
    pub fn spawn_config_listener(database_url: String, pool: PgPool, crypto: ConfigCrypto, app_env: String, fallback_jwt_secret: String, runtime: Arc<ArcSwap<RuntimeSnapshot>>, reload_lock: Arc<tokio::sync::Mutex<()>>, mut shutdown: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> => {
        tokio::spawn(async move {
            let do_reload = || reload_runtime_serialized(&pool, &crypto, &app_env, &fallback_jwt_secret, &runtime, &reload_lock);
            macro_rules! sleep_or_stop { ($dur:expr, $after:tt) => { tokio::select! { () = crate::state::wait_for_shutdown(&mut shutdown) => return, () = tokio::time::sleep($dur) => $after } }; }
            loop {
                let mut listener = tokio::select! {
                    () = crate::state::wait_for_shutdown(&mut shutdown) => return,
                    res = PgListener::connect(&database_url) => match res {
                        Ok(l) => l,
                        Err(error) => { tracing::warn!(?error, "failed to connect dedicated PgListener; retrying in 1s"); sleep_or_stop! { Duration::from_secs(1), continue } }
                    }
                };
                if let Err(error) = listener.listen(NOTIFY_CHANNEL).await {
                    tracing::warn!(?error, "failed to LISTEN on oarchat_cfg_reload; retrying in 1s");
                    sleep_or_stop! { Duration::from_secs(1), continue }
                }
                let mut needs_retry = do_reload().await.inspect_err(|error| tracing::warn!(?error, "failed to reconcile dynamic config after PgListener subscribe; scheduling retry")).is_err();
                let mut backoff = Duration::from_millis(200);
                loop {
                    let wait = if needs_retry { backoff } else { Duration::from_secs(60) };
                    tokio::select! {
                        () = crate::state::wait_for_shutdown(&mut shutdown) => return,
                        () = tokio::time::sleep(wait) => match do_reload().await {
                            Ok(applied) => {
                                if needs_retry { tracing::info!(applied, "recovered dynamic platform config after transient DB reload error"); }
                                (needs_retry, backoff) = (false, Duration::from_millis(200));
                            }
                            Err(error) => {
                                tracing::warn!(?error, retry_backoff = ?backoff, "transient failure reloading dynamic platform config; retrying");
                                (needs_retry, backoff) = (true, (backoff * 2).min(Duration::from_secs(5)));
                            }
                        },
                        notif = listener.try_recv() => match notif {
                            Ok(Some(msg)) => match do_reload().await {
                                Ok(applied) => { (needs_retry, backoff) = (false, Duration::from_millis(200)); tracing::info!(domain = msg.payload(), applied, "hot-reloaded dynamic platform config"); }
                                Err(error) => { (needs_retry, backoff) = (true, Duration::from_millis(200)); tracing::warn!(?error, "failed to reload dynamic platform config after NOTIFY; scheduled retry"); }
                            },
                            Ok(None) => { tracing::warn!("PgListener connection dropped; reconnecting and reconciling dynamic config"); break; }
                            Err(error) => { tracing::warn!(?error, "PgListener try_recv error; reconnecting dedicated listener"); sleep_or_stop! { Duration::from_millis(500), break } }
                        }
                    }
                }
            }
        })
    }
    pub fn render_mail_template(template: &str, vars: &[(&str, &str)]) -> String => {
        vars.iter().fold(template.to_string(), |acc, (k, v)| acc.replace(&format!("{{{{{k}}}}}"), v))
    }
    pub fn generate_random_hex(bytes_len: usize) -> String => {
        let mut buf = vec![0u8; bytes_len];
        rand::rngs::OsRng.fill_bytes(&mut buf);
        hex::encode(buf)
    }
    #[allow(dead_code)]
    pub fn operator_id_opt(id: Uuid) -> Option<Uuid> => { Some(id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aes_256_gcm_encrypts_decrypts_and_rejects_cross_domain_tampering() {
        let crypto = ConfigCrypto::new([0x5a; 32]);
        let mut secrets = Map::new();
        secrets.insert(
            "resend_api_key".to_string(),
            Value::String("re_live_secret_token_998877".to_string()),
        );
        let blob = crypto.encrypt_json("mail", &secrets).unwrap();
        // Plaintext must never appear in ciphertext bytes
        assert!(
            !String::from_utf8_lossy(&blob).contains("re_live_secret_token"),
            "ciphertext leaked plaintext"
        );
        let recovered = crypto.decrypt_json("mail", &blob).unwrap();
        assert_eq!(recovered, secrets);

        // Domain AAD mismatch must fail authentication
        assert!(crypto.decrypt_json("oauth", &blob).is_err());
    }

    #[test]
    fn mask_secret_redacts_middle_and_short_strings() {
        assert_eq!(mask_secret(""), "");
        assert_eq!(mask_secret("short"), "••••••••");
        assert_eq!(mask_secret("re_live_9f8a2c71d04e8xQ4"), "re_l••••••••8xQ4");
    }

    #[test]
    fn validate_mail_domain_enforces_prod_resend_rules() {
        let mut secrets = Map::new();
        secrets.insert(
            "resend_api_key".to_string(),
            Value::String("re_live_123456789".to_string()),
        );
        let bad_from = json!({
            "transport": "resend",
            "mail_from": "oarchat@localhost"
        });
        assert!(validate_domain_config("mail", &bad_from, &secrets, "production").is_err());

        let log_in_prod = json!({
            "transport": "log",
            "mail_from": "noreply@mail.oarchat.com"
        });
        assert!(validate_domain_config("mail", &log_in_prod, &secrets, "production").is_err());
        assert!(validate_domain_config("mail", &log_in_prod, &secrets, "staging").is_err());

        // Invalid/unconfigured mail in staging MUST fail closed (never fall back to LogMailer)!
        let bad_mail_cfg = MailDomainConfig {
            transport: "log".to_string(),
            mail_from: "noreply@mail.oarchat.com".to_string(),
            ..MailDomainConfig::default()
        };
        let staging_mailer = build_mailer_from_domain(&bad_mail_cfg, &Map::new(), "staging");
        assert!(
            !staging_mailer.is_ready(),
            "staging must fail closed with UnconfiguredProductionMailer (never LogMailer)"
        );

        let good = json!({
            "transport": "resend",
            "mail_from": "OarChat <noreply@mail.oarchat.com>"
        });
        assert!(validate_domain_config("mail", &good, &secrets, "production").is_ok());
        assert!(validate_domain_config("mail", &good, &secrets, "staging").is_ok());

        // New/modified templates introducing `{{ttl_hours}}` must be rejected...
        let legacy_tpl = json!({
            "transport": "resend",
            "mail_from": "OarChat <noreply@mail.oarchat.com>",
            "verify_body_zh": "Custom verify {{action_url}} ({{ttl_hours}} 小时内有效)"
        });
        assert_eq!(
            validate_domain_config("mail", &legacy_tpl, &secrets, "production")
                .unwrap_err()
                .code(),
            "invalid_mail_template"
        );
        // ...while unchanged legacy custom templates (e.g. Ops Console key rotation or rollback)
        // must remain saveable so operators are never locked out of rotating Resend keys.
        assert!(
            validate_domain_config_with_prev(
                "mail",
                &legacy_tpl,
                Some(&legacy_tpl),
                &secrets,
                "production"
            )
            .is_ok()
        );
    }

    #[test]
    fn legacy_plans_json_inherits_pro_and_enterprise_without_shrinking() {
        let legacy = json!({
            "auto_pro_trial_14d": true,
            "free": { "seats": 10, "storage_gb": 5, "max_file_mb": 20, "webhooks": 5 },
            "pro": { "seats": 50, "storage_gb": 120, "max_file_mb": 180, "webhooks": 40 },
            "enterprise": { "seats": 500, "storage_gb": 800, "max_file_mb": 400, "webhooks": 150 }
        });
        let parsed = PlansDomainConfig::from_json_value(&legacy).unwrap();
        assert_eq!(parsed.team.storage_gb, 120);
        assert_eq!(parsed.team.max_file_mb, 180);
        assert_eq!(parsed.team.webhooks, 40);
        assert_eq!(parsed.business.storage_gb, 800);
        assert_eq!(parsed.business.max_file_mb, 400);
        assert_eq!(parsed.business.webhooks, 150);
        // Item 4: Legacy `auto_pro_trial_14d` must NEVER implicitly enable Cloud trial freezing!
        assert!(
            !parsed.is_cloud_trial_enabled(),
            "is_cloud_trial_enabled must depend solely on cloud_trial_enforced"
        );
    }

    #[test]
    fn validate_push_domain_rejects_fcm_enabled_without_valid_credentials() {
        let missing_creds = json!({
            "delivery_mode": "direct",
            "fcm_enabled": true,
            "fcm_project_id": "oarchat-prod"
        });
        assert_eq!(
            validate_domain_config("push", &missing_creds, &Map::new(), "production")
                .unwrap_err()
                .code(),
            "fcm_service_account_missing"
        );

        let missing_creds_blank_proj = json!({
            "delivery_mode": "direct",
            "fcm_enabled": true,
            "fcm_project_id": ""
        });
        assert_eq!(
            validate_domain_config("push", &missing_creds_blank_proj, &Map::new(), "production")
                .unwrap_err()
                .code(),
            "fcm_service_account_missing"
        );

        let bad_proj = json!({
            "delivery_mode": "direct",
            "fcm_enabled": true,
            "fcm_project_id": "../evil/path"
        });
        assert_eq!(
            validate_domain_config("push", &bad_proj, &Map::new(), "production")
                .unwrap_err()
                .code(),
            "invalid_fcm_project_id"
        );
    }

    #[tokio::test]
    async fn dynamic_mailer_forwards_send_with_headers() {
        use crate::email_tokens::MailExtraHeaders;
        struct CapturingMailer {
            captured: Mutex<Option<MailExtraHeaders>>,
        }
        #[async_trait]
        impl Mailer for CapturingMailer {
            async fn send(&self, _: &str, _: &str, _: &str) -> Result<()> {
                panic!("send() fallback must not be called when send_with_headers is overridden");
            }
            async fn send_with_headers(
                &self,
                _to: &str,
                _subject: &str,
                _text: &str,
                _html: Option<&str>,
                extra: &MailExtraHeaders,
            ) -> Result<()> {
                *self.captured.lock().unwrap() = Some(extra.clone());
                Ok(())
            }
        }
        let inner = Arc::new(CapturingMailer {
            captured: Mutex::new(None),
        });
        let mut snap = RuntimeSnapshot::default_from_state(
            "test-jwt-secret-0123456789abcdef",
            "https://app.example.com",
            "https://api.example.com",
            &OAuthConfig::default(),
        );
        snap.mailer = inner.clone();
        let dyn_mailer = DynamicMailer {
            runtime: Arc::new(ArcSwap::from_pointee(snap)),
        };
        let extra = MailExtraHeaders {
            reply_to: Some("ch-abc@in.oarchat.mail".into()),
            in_reply_to: Some("<msg-1@acme.com>".into()),
            references: Some("<msg-1@acme.com>".into()),
        };
        dyn_mailer
            .send_with_headers("buyer@acme.com", "Re: Quote", "OK", None, &extra)
            .await
            .unwrap();
        let got = inner.captured.lock().unwrap().clone().expect("forwarded");
        assert_eq!(got.reply_to.as_deref(), Some("ch-abc@in.oarchat.mail"));
        assert_eq!(got.in_reply_to.as_deref(), Some("<msg-1@acme.com>"));
        assert_eq!(got.references.as_deref(), Some("<msg-1@acme.com>"));
    }
}
