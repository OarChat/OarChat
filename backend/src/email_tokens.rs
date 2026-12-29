use crate::db::{
    ActiveUserAuthState, UserEmailStatus, lock_active_user_auth_state, set_recovery_email_in_tx,
};
use crate::dynamic_config::{AuthDomainConfig, ConfigCrypto};
use crate::error::{ApiError, ApiResult};
use crate::{mail_templates as mt, models::UserDto, state::AppState};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};
use std::{fmt, sync::Arc};
use tokio::{sync::watch, task::JoinHandle};
use uuid::Uuid;

type DT = DateTime<Utc>;
type OptDT = Option<DT>;
type OptStr = Option<String>;
type OptBytes = Option<Vec<u8>>;
type Pool = PgPool;
type Tx<'a> = Transaction<'a, Postgres>;
type Res<T = ()> = ApiResult<T>;
type ARes<T = ()> = anyhow::Result<T>;
type EmailSt = UserEmailStatus;
type Stop = watch::Receiver<bool>;
type ErrPair = (&'static str, &'static str);
type UserRow = (Uuid, String, String, bool, Option<Uuid>, OptStr, i64);

macro_rules! qexec { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.execute($e).await }; }
macro_rules! qopt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! qsc { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_one($e).await }; }
macro_rules! qsc_opt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! qsc_all { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_all($e).await }; }
macro_rules! qas { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_one($e).await }; }
macro_rules! qas_opt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! req {
    ($ok:expr, $e:expr) => {
        if !($ok) {
            return ebad($e);
        }
    };
}
macro_rules! some_or {
    ($e:expr, $r:expr) => {
        match $e {
            Some(v) => v,
            None => return $r,
        }
    };
}
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:tt)*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p)*) $(-> $r)? { $b })+
    };
}
macro_rules! afwd {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}

const E_TOK_INV: ErrPair = ("token_invalid", "链接无效或已使用");
const E_TOK_EXP: ErrPair = ("token_expired", "链接已过期");
const E_OTP_REQ: ErrPair = ("verification_code_required", "请输入 6 位邮箱验证码");
const E_OTP_FMT: ErrPair = (
    "verification_code_invalid",
    "邮箱验证码格式不正确，请输入 6 位数字",
);
const E_OTP_INV: ErrPair = (
    "verification_code_invalid",
    "验证码无效或已过期，请重新获取",
);
const E_OTP_USED: ErrPair = (
    "verification_code_invalid",
    "验证码无效或已使用，请重新获取",
);
const E_OTP_EXP: ErrPair = ("verification_code_expired", "验证码已过期，请重新获取");
const E_OTP_BIND: ErrPair = (
    "verification_code_invalid",
    "邮箱状态已变更，请重新获取验证码",
);
const E_OTP_MAX: ErrPair = (
    "verification_code_expired",
    "验证码错误次数过多，已失效，请重新获取",
);
const E_OTP_WRONG: ErrPair = ("verification_code_invalid", "邮箱验证码不正确");
const E_MAIL_FAIL: ErrPair = ("mail_delivery_failed", "验证码邮件发送失败，请稍后重试");
const E_MAIL_NR: ErrPair = (
    "mail_delivery_failed",
    "邮件服务尚未配置就绪，暂时无法发送验证码",
);
const E_PWD_UNSET: ErrPair = (
    "password_not_set",
    "当前账号尚未设置本地密码，请通过「忘记密码」设置初始密码",
);
const E_REC_REQ: ErrPair = (
    "recovery_email_required",
    "请先联系管理员绑定新的恢复邮箱后再操作",
);
const E_UNVER: ErrPair = ("email_not_verified", "请先验证你的邮箱后再修改密码");
const E_Q_FULL: ErrPair = ("mail_queue_full", "邮件投递队列暂时已满，请稍后重试");

pub const VERIFY_TTL_HOURS: i64 = 24;
pub const VERIFY_EMAIL_OTP_TTL_MINUTES: i64 = 15;
pub const VERIFY_EMAIL_OTP_COOLDOWN_SECONDS: i64 = 60;
pub const VERIFY_EMAIL_OTP_HOURLY_LIMIT: i64 = 5;
pub const VERIFY_EMAIL_OTP_MAX_ATTEMPTS: i32 = 5;
pub const RESET_TTL_MINUTES: i64 = 30;
pub const PASSWORD_RESET_OTP_MAX_TTL_MINUTES: i64 = 60;
pub const PASSWORD_RESET_OTP_MAX_ATTEMPTS: i32 = 5;
pub const PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS: i32 = 10;
pub const PASSWORD_RESET_OTP_LOCKOUT_WINDOW_MINUTES: i64 = 30;
pub const PASSWORD_CHANGE_OTP_TTL_MINUTES: i64 = 10;
pub const PASSWORD_CHANGE_OTP_COOLDOWN_SECONDS: i64 = 60;
pub const PASSWORD_CHANGE_OTP_MAX_ATTEMPTS: i32 = 5;
pub const REGISTER_OTP_TTL_MINUTES: i64 = 10;
pub const REGISTER_OTP_COOLDOWN_SECONDS: i64 = 60;
pub const REGISTER_OTP_MAX_ATTEMPTS: i32 = 5;
pub const REGISTER_OTP_PURGE_BATCH_SIZE: i64 = 1_000;
const REGISTER_OTP_PURGE_MAX_BATCHES: usize = 100;
pub const RESEND_API_URL: &str = "https://api.resend.com/emails";
const MAX_PENDING_MAIL_JOBS: i64 = 10_000;
const MAIL_BATCH_SIZE: i64 = 10;
const MAIL_MAX_ATTEMPTS: i32 = 10;
const LOCK_EXT_SQL: &str = "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))";

fn ebad<T>(e: ErrPair) -> Res<T> {
    Err(bad(e))
}
fn jstr<'a>(v: &'a Option<Value>, k: &str) -> Option<&'a str> {
    v.as_ref()?
        .get(k)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone)]
pub struct MailDeliveryPolicy {
    pub app_base_url_override: OptStr,
    pub verify_ttl_hours: i64,
    pub verify_ttl_minutes: i64,
    pub reset_ttl_minutes: i64,
    pub password_change_ttl_minutes: i64,
    pub batch_size: i64,
    pub max_attempts: i32,
    pub subject_prefix: String,
    pub verify_subject: String,
    pub verify_body: String,
    pub reset_subject: String,
    pub reset_body: String,
    pub password_change_subject: String,
    pub password_change_body: String,
}
impl MailDeliveryPolicy {
    fn base<'a>(&'a self, fb: &'a str) -> &'a str {
        self.app_base_url_override
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(fb)
            .trim_end_matches('/')
    }
}
impl Default for MailDeliveryPolicy {
    fn default() -> Self {
        let pcb = "你好 {{display_name}}，你正在修改 OarChat 登录密码。请在应用内输入以下 6 位验证码（{{ttl_minutes}} 分钟内有效）：\n{{code}}";
        Self {
            app_base_url_override: None,
            verify_ttl_hours: VERIFY_TTL_HOURS,
            verify_ttl_minutes: VERIFY_EMAIL_OTP_TTL_MINUTES,
            reset_ttl_minutes: RESET_TTL_MINUTES,
            password_change_ttl_minutes: PASSWORD_CHANGE_OTP_TTL_MINUTES,
            batch_size: MAIL_BATCH_SIZE,
            max_attempts: MAIL_MAX_ATTEMPTS,
            subject_prefix: String::new(),
            verify_subject: "验证你的 OarChat 邮箱".into(),
            verify_body: "你好 {{display_name}}，请在应用内输入以下 6 位邮箱验证码完成验证（{{ttl_minutes}} 分钟内有效）：\n{{code}}".into(),
            reset_subject: "重置你的 OarChat 密码".into(),
            reset_body: "你正在重置 OarChat 登录密码。请在应用内输入以下 6 位邮箱验证码（{{ttl_minutes}} 分钟内有效）：\n{{code}}".into(),
            password_change_subject: "修改密码安全验证码".into(),
            password_change_body: pcb.into(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MailExtraHeaders {
    pub reply_to: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
}

#[async_trait]
pub trait Mailer: Send + Sync {
    async fn send(&self, to: &str, subject: &str, body: &str) -> ARes;
    async fn send_html(&self, to: &str, s: &str, t: &str, _h: &str) -> ARes {
        self.send(to, s, t).await
    }
    async fn send_with_headers(
        &self,
        to: &str,
        s: &str,
        t: &str,
        h: Option<&str>,
        _extra: &MailExtraHeaders,
    ) -> ARes {
        match h {
            Some(html) => self.send_html(to, s, t, html).await,
            None => self.send(to, s, t).await,
        }
    }
    fn is_ready(&self) -> bool {
        true
    }
    fn delivery_policy(&self) -> MailDeliveryPolicy {
        MailDeliveryPolicy::default()
    }
}

pub struct UnconfiguredProductionMailer;
#[async_trait]
impl Mailer for UnconfiguredProductionMailer {
    async fn send(&self, _: &str, _: &str, _: &str) -> ARes {
        anyhow::bail!(
            "生产环境发信通道尚未配置就绪（请在官方管理后台配置 Resend 或自定义 Webhook 后再发信）"
        )
    }
    fn is_ready(&self) -> bool {
        false
    }
}

pub struct LogMailer {
    pub log_body: bool,
}
#[async_trait]
impl Mailer for LogMailer {
    async fn send(&self, to: &str, subject: &str, body: &str) -> ARes {
        tracing::info!(to, subject, "mail sent (log mailer)");
        if self.log_body {
            tracing::info!(body, "mail body (development log mailer)");
        } else {
            tracing::warn!(
                to,
                "no mail provider configured; the message body was not logged in production"
            );
        }
        Ok(())
    }
}

macro_rules! impl_http_mailer {
    ($t:ty) => {
        #[async_trait]
        impl Mailer for $t {
            async fn send(&self, to: &str, s: &str, b: &str) -> ARes {
                self.post(to, s, b, None, None).await
            }
            async fn send_html(&self, to: &str, s: &str, t: &str, h: &str) -> ARes {
                self.post(to, s, t, Some(h), None).await
            }
            async fn send_with_headers(
                &self,
                to: &str,
                s: &str,
                t: &str,
                h: Option<&str>,
                extra: &MailExtraHeaders,
            ) -> ARes {
                self.post(to, s, t, h, Some(extra)).await
            }
            fn is_ready(&self) -> bool {
                self.client.is_ok()
            }
        }
    };
}

pub struct WebhookMailer {
    url: String,
    from: String,
    allow_loopback: bool,
    allow_private_lan: bool,
    client: Result<reqwest::Client, String>,
}
impl WebhookMailer {
    fwd! {
        pub fn new(url: String, from: String) -> Self => Self::new_for_env(url, from, "development");
        pub fn new_for_env(url: String, from: String, app_env: &str) -> Self => {
            let allow_loopback = !crate::config::is_deployed_env(app_env);
            let allow_private_lan = mail_webhook_allow_private();
            let client = validate_mailer_target_url(&url, allow_loopback, allow_private_lan)
                .and_then(|()| try_http_client_for_env(false, app_env, allow_private_lan));
            Self { url, from, allow_loopback, allow_private_lan, client }
        };
    }
    async fn post(
        &self,
        to: &str,
        s: &str,
        t: &str,
        h: Option<&str>,
        extra: Option<&MailExtraHeaders>,
    ) -> ARes {
        let client = self
            .client
            .as_ref()
            .map_err(|e| anyhow::anyhow!("SSRF-safe mail HTTP client unavailable: {e}"))?;
        validate_mailer_target_url(&self.url, self.allow_loopback, self.allow_private_lan)
            .map_err(|e| anyhow::anyhow!("mail webhook URL rejected by SSRF policy: {e}"))?;
        let mut pay = mail_json(&self.from, json!(to), s, t, h);
        attach_extra_mail_headers(&mut pay, extra);
        let st = client.post(&self.url).json(&pay).send().await?.status();
        anyhow::ensure!(st.is_success(), "mail webhook returned {st}");
        Ok(())
    }
}
impl_http_mailer!(WebhookMailer);

pub struct ResendMailer {
    endpoint: String,
    api_key: String,
    from: String,
    allow_loopback: bool,
    client: Result<reqwest::Client, String>,
}
impl fmt::Debug for ResendMailer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut d = f.debug_struct("ResendMailer");
        d.field("endpoint", &self.endpoint)
            .field("api_key", &"[REDACTED]");
        d.field("from", &self.from).finish()
    }
}
impl ResendMailer {
    fwd! {
        pub fn new(api_key: String, from: String) -> Self => Self::with_endpoint(RESEND_API_URL.into(), api_key, from);
        pub fn with_endpoint(endpoint: String, api_key: String, from: String) -> Self => Self::with_endpoint_for_env(endpoint, api_key, from, "development");
        pub fn with_endpoint_for_env(endpoint: String, api_key: String, from: String, app_env: &str) -> Self => {
            let allow_loopback = !crate::config::is_deployed_env(app_env);
            let client = validate_mailer_target_url(&endpoint, allow_loopback, false)
                .and_then(|()| try_http_client_for_env(true, app_env, false));
            Self { endpoint, api_key, from, allow_loopback, client }
        };
    }
    async fn post(
        &self,
        to: &str,
        s: &str,
        t: &str,
        h: Option<&str>,
        extra: Option<&MailExtraHeaders>,
    ) -> ARes {
        let client = self
            .client
            .as_ref()
            .map_err(|e| anyhow::anyhow!("SSRF-safe mail HTTP client unavailable: {e}"))?;
        validate_mailer_target_url(&self.endpoint, self.allow_loopback, false)
            .map_err(|e| anyhow::anyhow!("Resend endpoint rejected by SSRF policy: {e}"))?;
        let mut pay = mail_json(&self.from, json!([to]), s, t, h);
        attach_extra_mail_headers(&mut pay, extra);
        let req = client.post(&self.endpoint).bearer_auth(&self.api_key);
        let r = req.json(&pay).send().await?;
        let st = r.status();
        let body = crate::net_guard::read_bounded_response_text(r, 64 * 1024)
            .await
            .unwrap_or_default();
        if !st.is_success() {
            let ws = body.split_whitespace().collect::<Vec<_>>().join(" ");
            let d: String = ws.chars().take(400).collect();
            let suf = if d.is_empty() {
                String::new()
            } else {
                format!(": {d}")
            };
            anyhow::bail!("resend API returned {st}{suf}");
        }
        let v = serde_json::from_str::<Value>(&body).ok();
        let mid = v.as_ref().and_then(|x| x.get("id")?.as_str()).unwrap_or("");
        tracing::info!(to, subject = s, message_id = mid, "mail sent via resend");
        Ok(())
    }
}
impl_http_mailer!(ResendMailer);

#[derive(Debug, Clone)]
pub struct PasswordChangeCodeResult {
    pub email: String,
    pub expires_in_seconds: i64,
    pub cooldown_seconds: i64,
}
#[derive(Debug, Clone)]
pub struct RegisterCodeResult {
    pub email: String,
    pub expires_in_seconds: i64,
    pub cooldown_seconds: i64,
}

struct LockedTok {
    uid: Uuid,
    kind: String,
    em: OptStr,
    ev: Option<i32>,
}
impl LockedTok {
    fwd! { fn matches(&self, uid: Uuid, st: &ActiveUserAuthState) -> bool => self.uid == uid && self.em.as_deref() == Some(st.email_lower.as_str()) && self.ev == Some(st.email_version); }
}

#[derive(sqlx::FromRow)]
struct MailUser {
    id: Uuid,
    email: String,
    email_lower: String,
    display_name: String,
    email_version: i32,
    password_hash: String,
    email_verified: bool,
    recovery_email_lower: OptStr,
    email_reset_blocked: bool,
}
impl MailUser {
    fwd! { fn blocked_no_rec(&self) -> bool => self.email_reset_blocked && self.recovery_email_lower.as_deref() != Some(self.email_lower.as_str()); }
}
const MAIL_USER_SQL: &str = "SELECT u.id, u.email, lower(u.email) AS email_lower, u.display_name, u.email_version, u.password_hash, u.email_verified, lower(u.recovery_email) AS recovery_email_lower, (u.email_reset_blocked OR (u.email_version = 1 AND u.password_hash = '!oauth' AND EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'github') AND NOT EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'google'))) AS email_reset_blocked FROM users u";
const CLAIM_SQL: &str = "UPDATE mail_outbox SET attempts = attempts + 1, claim_lease = gen_random_uuid(), next_attempt_at = now() + interval '5 minutes' WHERE id = (SELECT id FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL AND next_attempt_at <= now() ORDER BY next_attempt_at ASC LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING id, kind, email, user_id, base_url, attempts, claim_lease, invite_id, payload";
const RENEW_SQL: &str = "UPDATE mail_outbox SET next_attempt_at = now() + interval '5 minutes' WHERE id = $1 AND claim_lease = $2 AND sent_at IS NULL AND abandoned_at IS NULL RETURNING 1";
const FIND_USER_SQL: &str = "SELECT id, email, display_name, email_verified, avatar_file_id, title, profile_version FROM users WHERE lower(email) = lower($1) AND deactivated_at IS NULL";
const PURGE_OUTBOX_SQL: &str = "DELETE FROM mail_outbox WHERE (sent_at IS NOT NULL OR abandoned_at IS NOT NULL) AND COALESCE(sent_at, abandoned_at) < now() - interval '7 days'";
const PURGE_EXPIRED_REGISTER_OTPS_BATCH_SQL: &str = "DELETE FROM registration_email_otps WHERE id IN (SELECT id FROM registration_email_otps WHERE expires_at <= now() ORDER BY expires_at ASC LIMIT $1 FOR UPDATE SKIP LOCKED)";
const PURGE_EXPIRED_EMAIL_TOKENS_BATCH_SQL: &str = "DELETE FROM email_tokens WHERE id IN (SELECT id FROM email_tokens WHERE expires_at <= now() AND created_at <= now() - interval '1 hour' ORDER BY expires_at ASC LIMIT $1 FOR UPDATE SKIP LOCKED)";
const PASSWORD_RESET_COOLDOWN_SECONDS: i64 = 60;
const COUNT_OUTBOX_SQL: &str =
    "SELECT count(*) FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL";

fn sanitize_mail_header_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.chars() {
        if matches!(ch, '\r' | '\n' | '\t') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else if ch.is_control() {
            continue;
        } else if ch.is_whitespace() {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(ch);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

fwd! {
    fn bad(e: ErrPair) -> ApiError => ApiError::bad_request(e.0, e.1);
    fn render_tpl(tpl: &str, name: &str, k: &str, v: &str, tk: &str, ttl: i64) -> String => { let mut o = tpl.replace("{{display_name}}", name).replace(k, v).replace(&format!("{{{{{tk}}}}}"), &ttl.to_string()); if !o.contains(v) { o.push('\n'); o.push_str(v); } o };
    pub fn format_mail_otp_body(tpl: &str, name: &str, code: &str, ttl_m: i64) -> String => render_tpl(tpl, name, "{{code}}", code, "ttl_minutes", ttl_m);
    pub fn format_mail_otp_body_compat(tpl: &str, name: &str, code: &str, ttl_m: i64, is_reset: bool) -> String => {
        let is_legacy = tpl.contains("{{ttl_hours}}")
            || tpl.contains("打开以下单次链接重置密码")
            || tpl.starts_with("Reset your OarChat password:")
            || tpl.contains("请打开以下链接验证邮箱")
            || tpl.starts_with("Verify your OarChat email:");
        if is_legacy {
            if is_reset {
                format_mail_otp_body(
                    "你正在重置 OarChat 登录密码。请在应用内输入以下 6 位邮箱验证码（{{ttl_minutes}} 分钟内有效）：\n{{code}}",
                    name,
                    code,
                    ttl_m,
                )
            } else {
                format_mail_otp_body(
                    "你好 {{display_name}}，请在应用内输入以下 6 位邮箱验证码完成验证（{{ttl_minutes}} 分钟内有效）：\n{{code}}",
                    name,
                    code,
                    ttl_m,
                )
            }
        } else if tpl.contains("{{code}}") {
            format_mail_otp_body(tpl, name, code, ttl_m)
        } else {
            let clean = tpl
                .replace("{{display_name}}", name)
                .replace("{{action_url}}", code)
                .replace("{{ttl_minutes}}", &ttl_m.to_string());
            if clean.contains(code) { clean } else { format!("{clean}\n{code}") }
        }
    };
    pub fn format_mail_body(tpl: &str, name: &str, url: &str, ttl: i64, tk: &str) -> String => render_tpl(tpl, name, "{{action_url}}", url, tk, ttl);
    pub fn format_mail_subject(pfx: &str, subj: &str) -> String => { let (p, s) = (sanitize_mail_header_text(pfx), sanitize_mail_header_text(subj)); if p.is_empty() || s.starts_with(&p) || p.strip_suffix(']').is_some_and(|x| !x.is_empty() && s.starts_with(x)) { s } else { format!("{p} {s}") } };
    pub fn extract_raw_or_url_token(inp: &str) -> String => { let t = inp.trim(); t.find("token=").map(|i| t[i + 6..].split(['&', '#', ' ', '\n', '\r', '\t']).next().unwrap_or("").trim()).filter(|p| !p.is_empty()).unwrap_or(t).into() };
    fn mail_json(from: &str, to: Value, subj: &str, txt: &str, html: Option<&str>) -> Value => { let clean_subj = sanitize_mail_header_text(subj); let mut o = json!({ "from": sanitize_mail_header_text(from), "to": to, "subject": clean_subj, "text": txt }); if let Some(h) = html { o["html"] = Value::String(h.into()); } o };
    fn attach_extra_mail_headers(pay: &mut Value, extra: Option<&MailExtraHeaders>) => {
        if let (Some(ex), Some(obj)) = (extra, pay.as_object_mut()) {
            if let Some(rt) = ex.reply_to.as_deref().map(sanitize_mail_header_text).filter(|s| !s.is_empty()) {
                obj.insert("reply_to".into(), Value::String(rt));
            }
            let mut hdrs = serde_json::Map::new();
            if let Some(irt) = ex.in_reply_to.as_deref().map(sanitize_mail_header_text).filter(|s| !s.is_empty()) {
                hdrs.insert("In-Reply-To".into(), Value::String(irt));
            }
            if let Some(refs) = ex.references.as_deref().map(sanitize_mail_header_text).filter(|s| !s.is_empty()) {
                hdrs.insert("References".into(), Value::String(refs));
            }
            if !hdrs.is_empty() {
                obj.insert("headers".into(), Value::Object(hdrs));
            }
        }
    };
    pub fn mail_webhook_allow_private() -> bool => std::env::var("MAIL_WEBHOOK_ALLOW_PRIVATE").ok().is_some_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"));
    fn validate_mailer_target_url(raw_url: &str, allow_loopback: bool, allow_private_lan: bool) -> Result<(), String> => {
        let parsed = reqwest::Url::parse(raw_url.trim()).map_err(|e| format!("invalid mail endpoint URL: {e}"))?;
        crate::net_guard::ensure_ssrf_safe_url_with_private_lan(&parsed, allow_loopback, allow_private_lan)
    };
    fn try_http_client_for_env(ua: bool, app_env: &str, allow_private_lan: bool) -> Result<reqwest::Client, String> => {
        let allow_loopback = !crate::config::is_deployed_env(app_env);
        let mut b = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .dns_resolver(std::sync::Arc::new(crate::net_guard::SsrfSafeDnsResolver::with_private_lan(
                allow_loopback,
                allow_private_lan,
            )));
        // Opt-in corporate egress proxy via explicit MAIL_HTTPS_PROXY; never trust ambient HTTP_PROXY.
        if let Some(proxy_url) = std::env::var("MAIL_HTTPS_PROXY").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            let proxy = reqwest::Proxy::all(&proxy_url).map_err(|e| format!("invalid MAIL_HTTPS_PROXY: {e}"))?;
            b = b.proxy(proxy);
        } else {
            b = b.no_proxy();
        }
        (if ua { b.user_agent(concat!("oarchat-server/", env!("CARGO_PKG_VERSION"))) } else { b })
            .build()
            .map_err(|e| e.to_string())
    };
    fn hash_token(tok: &str) -> String => format!("{:x}", Sha256::digest(tok.as_bytes()));
    fn hash_salted_otp(pfx: &[u8], tid: Uuid, subj: &[u8], code: &str) -> String => { let mut h = Sha256::new(); for p in [pfx, tid.as_bytes(), b":", subj, b":", code.as_bytes()] { h.update(p); } format!("{:x}", h.finalize()) };
    fn hash_otp(tid: Uuid, uid: Uuid, code: &str) -> String => hash_salted_otp(b"oarchat:pwd_otp:v1:", tid, uid.as_bytes(), code);
    fn hash_reset_otp(tid: Uuid, uid: Uuid, code: &str) -> String => hash_salted_otp(b"oarchat:reset_otp:v1:", tid, uid.as_bytes(), code);
    fn hash_verify_otp(tid: Uuid, uid: Uuid, code: &str) -> String => hash_salted_otp(b"oarchat:verify_otp:v1:", tid, uid.as_bytes(), code);
    fn hash_register_otp(tid: Uuid, em: &str, code: &str) -> String => hash_salted_otp(b"oarchat:reg_otp:v1:", tid, em.as_bytes(), code);
    fn constant_time_eq_hex(a: &str, b: &str) -> bool => a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0;
    fn random_token() -> String => { let mut b = [0u8; 32]; rand::rngs::OsRng.fill_bytes(&mut b); b.iter().map(|x| format!("{x:02x}")).collect() };
    fn rand_otp() -> String => { let lim = (u32::MAX / 1_000_000) * 1_000_000; loop { let mut b = [0u8; 4]; rand::rngs::OsRng.fill_bytes(&mut b); let v = u32::from_be_bytes(b); if v < lim { return format!("{:06}", v % 1_000_000); } } };
    pub fn normalize_otp_code(raw: &str) -> String => raw.chars().filter(|c| !c.is_whitespace() && *c != '-' && *c != '·').collect();
    pub fn looks_like_otp(raw: &str) -> bool => { let t = raw.trim(); if t.contains("://") || t.contains("token=") { return false; } let n = normalize_otp_code(t); n.len() == 6 && n.bytes().all(|b| b.is_ascii_digit()) };
    pub fn validate_otp_format(raw: &str) -> Res<String> => { let n = normalize_otp_code(raw); req!(!n.is_empty(), E_OTP_REQ); req!(n.len() == 6 && n.bytes().all(|b| b.is_ascii_digit()), E_OTP_FMT); Ok(n) };
    fn check_cooldown(last: OptDT, secs: i64) -> Res => { if let Some(at) = last { let el = (Utc::now() - at).num_seconds(); if el < secs { return Err(ApiError::bad_request("verification_code_cooldown", format!("验证码发送过于频繁，请 {} 秒后再试", (secs - el).max(1)))); } } Ok(()) };
    fn check_fresh(used: OptDT, exp: DT) -> Res => { req!(used.is_none(), E_TOK_INV); req!(exp > Utc::now(), E_TOK_EXP); Ok(()) };
    fn consume_otp_check(used: OptDT, exp: DT, ok: bool, cand: &str, sh: &str) -> Res => { req!(used.is_none(), E_OTP_USED); req!(exp > Utc::now(), E_OTP_EXP); req!(ok, E_OTP_BIND); req!(constant_time_eq_hex(cand, sh), E_OTP_WRONG); Ok(()) };
    fn row_user(r: UserRow) -> UserDto => UserDto { id: r.0, email: r.1, display_name: r.2, email_verified: r.3, avatar_file_id: r.4, title: r.5, profile_version: r.6 };
    pub fn spawn_mail_worker_with_crypto(p: Pool, m: Arc<dyn Mailer>, c: ConfigCrypto, s: Stop) -> JoinHandle<()> => spawn_loop(p, m, Some(c), s);
    #[allow(dead_code)]
    pub fn spawn_mail_worker_with_shutdown(p: Pool, m: Arc<dyn Mailer>, s: Stop) -> JoinHandle<()> => spawn_loop(p, m, None, s);
    #[allow(dead_code)]
    pub fn spawn_mail_worker(p: Pool, m: Arc<dyn Mailer>) => drop(spawn_mail_worker_with_shutdown(p, m, watch::channel(false).1));
}

afwd! {
    async fn deliver_otp_or_del(p: &Pool, m: &dyn Mailer, to: &str, subj: &str, rd: mt::RenderedMail, del_sql: &'static str, tid: Uuid) -> Res => { if let Err(error) = m.send_html(to, subj, &rd.text, &rd.html).await { tracing::warn!(to, ?error, "failed to deliver OTP email"); let _ = qexec!(p, del_sql, tid); return ebad(E_MAIL_FAIL); } Ok(()) };
    async fn mint_tok(tx: &mut Tx<'_>, u: Uuid, k: &str, t: Duration, e: &str, v: i32) -> Res<(String, DT)> => { let (tok, exp) = (random_token(), Utc::now() + t); qexec!(&mut **tx, "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at, target_email, email_version) VALUES ($1, $2, $3, $4, $5, lower($6), $7)", Uuid::new_v4(), u, k, hash_token(&tok), exp, e.trim(), v)?; Ok((tok, exp)) };
    pub async fn create_token(p: &Pool, u: Uuid, k: &str, ttl: Duration) -> Res<(String, DT)> => { let mut tx = p.begin().await?; let (em, ev): (String, i32) = qas_opt!(&mut *tx, "SELECT lower(email), email_version FROM users WHERE id = $1 FOR NO KEY UPDATE", u)?.ok_or(ApiError::Unauthorized)?; let out = mint_tok(&mut tx, u, k, ttl, &em, ev).await?; tx.commit().await?; Ok(out) };
    pub async fn create_token_for_email(p: &Pool, u: Uuid, k: &str, t: Duration, e: &str, v: i32) -> Res<(String, DT)> => { let mut tx = p.begin().await?; let out = mint_tok(&mut tx, u, k, t, e, v).await?; tx.commit().await?; Ok(out) };
    pub async fn issue_recovery_token(p: &Pool, u: Uuid, e: Option<&str>) -> Res<(UserDto, String, DT, EmailSt)> => { let mut tx = p.begin().await?; let (usr, tok, exp, _, st) = issue_recovery_token_in_tx(&mut tx, u, e, RESET_TTL_MINUTES).await?; tx.commit().await?; Ok((usr, tok, exp, st)) };
    pub async fn create_recovery_token(p: &Pool, u: Uuid) -> Res<(String, DT)> => issue_recovery_token(p, u, None).await.map(|(_, t, e, _)| (t, e));
    async fn peek_tok_uid(p: &Pool, tok: &str, kinds: &[&str]) -> Res<Uuid> => { let (uid, used, exp): (Uuid, OptDT, DT) = qas_opt!(p, "SELECT user_id, used_at, expires_at FROM email_tokens WHERE token_hash = $1 AND kind = ANY($2)", hash_token(tok.trim()), kinds)?.ok_or_else(|| bad(E_TOK_INV))?; check_fresh(used, exp)?; Ok(uid) };
    pub async fn token_user(p: &Pool, tok: &str, kind: &str) -> Res<Uuid> => peek_tok_uid(p, tok, &[kind]).await;
    pub async fn validate_reset_token(p: &Pool, tok: &str) -> Res<Uuid> => peek_tok_uid(p, &extract_raw_or_url_token(tok), &["reset", "recovery"]).await;
    pub async fn find_user_by_email(p: &Pool, email: &str) -> Res<Option<UserDto>> => Ok((qas_opt!(p, FIND_USER_SQL, email.trim())? as Option<UserRow>).map(row_user));
    async fn lock_mu_id(tx: &mut Tx<'_>, uid: Uuid) -> Res<Option<MailUser>> => Ok(qas_opt!(&mut **tx, sqlx::AssertSqlSafe(format!("{MAIL_USER_SQL} WHERE u.id = $1 AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL FOR NO KEY UPDATE")), uid)?);
    async fn lock_mu_em(tx: &mut Tx<'_>, em: &str) -> Res<Option<MailUser>> => Ok(qas_opt!(&mut **tx, sqlx::AssertSqlSafe(format!("{MAIL_USER_SQL} WHERE lower(u.email) = lower($1) AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL FOR NO KEY UPDATE")), em.trim())?);
    #[doc(hidden)]
    pub async fn insert_password_change_otp_for_test(p: &Pool, uid: Uuid, code: &str) -> Res<Uuid> => { let norm = validate_otp_format(code)?; let (em_l, ev): (String, i32) = qas!(p, "SELECT lower(email), email_version FROM users WHERE id = $1", uid)?; let tid = Uuid::new_v4(); qexec!(p, "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at, target_email, email_version, attempts) VALUES ($1, $2, 'password_change', $3, now() + interval '10 minutes', $4, $5, 0)", tid, uid, hash_otp(tid, uid, &norm), &em_l, ev)?; Ok(tid) };
    pub async fn reset_password(p: &Pool, tok: &str, pw: &str) -> Res<Uuid> => { let c = qsc_opt!(p, "SELECT config_public FROM platform_settings WHERE domain = 'auth'")?.and_then(|v: Value| serde_json::from_value::<AuthDomainConfig>(v).ok()); let (mc, bw) = c.map_or((8, false), |x| (x.min_password_chars, x.block_weak_passwords)); reset_password_with_policy(p, tok, pw, mc, bw).await };
    pub async fn reset_password_with_policy(p: &Pool, t: &str, pw: &str, mc: usize, bw: bool) -> Res<Uuid> => { crate::auth::validate_password_with_policy(pw, mc, bw)?; let u = validate_reset_token(p, t).await?; reset_with_hash(p, t, u, &crate::auth::hash_password_limited(pw).await?).await };
    pub async fn reset_password_for_state(s: &AppState, t: &str, pw: &str, mc: usize, bw: bool) -> Res<Uuid> => { crate::auth::validate_password_with_policy(pw, mc, bw)?; let u = validate_reset_token(&s.db, t).await?; reset_with_hash(&s.db, t, u, &crate::auth::hash_password_for_state(s, pw).await?).await };
    async fn purge_count_outbox(tx: &mut Tx<'_>) -> Res<i64> => { qexec!(&mut **tx, PURGE_OUTBOX_SQL)?; Ok(qsc!(&mut **tx, COUNT_OUTBOX_SQL)?) };
    pub async fn enqueue_password_reset(p: &Pool, b: &str, e: &str) -> Res => enqueue_password_reset_with_limit(p, b, e, MAX_PENDING_MAIL_JOBS).await;
    pub async fn enqueue_password_reset_with_limit(p: &Pool, b: &str, e: &str, max: i64) -> Res => {
        let Some(em) = crate::auth::normalize_lookup_email(e) else {
            return Ok(());
        };
        if !is_password_reset_eligible_for_enqueue(p, &em).await? {
            return Ok(());
        }
        enqueue_job(p, "password_reset", Some(&em), None, b, max.clamp(100, 500_000)).await
    };
    pub async fn enqueue_email_verification(p: &Pool, b: &str, uid: Uuid) -> Res => enqueue_email_verification_with_limit(p, b, uid, MAX_PENDING_MAIL_JOBS).await;
    pub async fn enqueue_email_verification_with_limit(p: &Pool, b: &str, u: Uuid, max: i64) -> Res => enqueue_job(p, "verify", None, Some(u), b, max.clamp(100, 500_000)).await;
    pub async fn enqueue_password_changed_notice(p: &Pool, u: Uuid, b: &str, mth: &str, dev: &str, max: i64) -> Res => { let mut tx = p.begin().await?; if purge_count_outbox(&mut tx).await? >= max.clamp(100, 500_000) { return Ok(()); } qexec!(&mut *tx, "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload) VALUES ($1, 'password_changed_notice', NULL, $2, $3, $4)", Uuid::new_v4(), u, b, json!({ "method": mth, "device": dev, "changed_at": Utc::now().to_rfc3339() }))?; tx.commit().await?; Ok(()) };
    pub(crate) async fn enqueue_export_notice_in_tx(tx: &mut Tx<'_>, kind: &str, user_ids: &[Uuid], base_url: &str, payload: Value, max: i64) -> ApiResult<i64> => {
        if user_ids.is_empty() { return Ok(0); }
        let mut pending = purge_count_outbox(tx).await?;
        // Reserve 20% of global mail_outbox capacity for critical auth emails (reset/verify) (#8).
        let cap = ((max.clamp(100, 500_000) * 4) / 5).max(10);
        let ws_id_str = payload.get("workspace_id").and_then(Value::as_str).unwrap_or("");
        let mut enqueued = 0i64;
        for &u in user_ids {
            if pending >= cap { break; }
            let dup: bool = qsc!(
                &mut **tx,
                "SELECT EXISTS(SELECT 1 FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL AND kind = $1 AND user_id = $2 AND COALESCE(payload->>'workspace_id', '') = $3)",
                kind,
                u,
                ws_id_str
            )?;
            if dup { continue; }
            qexec!(&mut **tx, "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload) VALUES ($1, $2, NULL, $3, $4, $5)", Uuid::new_v4(), kind, u, base_url, &payload)?;
            pending += 1;
            enqueued += 1;
        }
        Ok(enqueued)
    };
    pub async fn enqueue_export_notice(p: &Pool, kind: &str, user_ids: &[Uuid], base_url: &str, payload: Value, max: i64) -> ApiResult<i64> => {
        if user_ids.is_empty() { return Ok(0); }
        let mut tx = p.begin().await?;
        let enqueued = enqueue_export_notice_in_tx(&mut tx, kind, user_ids, base_url, payload, max).await?;
        tx.commit().await?;
        Ok(enqueued)
    };
    pub(crate) async fn claim_mail_job(p: &Pool) -> ARes<Option<PgRow>> => Ok(qopt!(p, CLAIM_SQL)?);
    pub(crate) async fn renew_mail_lease(p: &Pool, id: Uuid, lease: Uuid) -> ARes<bool> => Ok(qopt!(p, RENEW_SQL, id, lease)?.is_some());
    pub async fn process_mail_outbox_batch(p: &Pool, m: &dyn Mailer) -> ARes<usize> => process_mail_outbox_batch_with_crypto(p, m, None).await;
}

async fn precheck_otp(
    tx: &mut Tx<'_>,
    tbl: &str,
    s: (Uuid, DT, bool, i32, i32),
    eq: bool,
) -> Res<Uuid> {
    let (tid, exp, ok, att, max) = s;
    if exp <= Utc::now() || !ok {
        let mark = format!("UPDATE {tbl} SET used_at = now() WHERE id = $1");
        qexec!(&mut **tx, sqlx::AssertSqlSafe(mark), tid)?;
        return ebad(if !ok && exp > Utc::now() {
            E_OTP_BIND
        } else {
            E_OTP_EXP
        });
    }
    if !eq {
        let next = att.saturating_add(1);
        let col = if next >= max { ", used_at = now()" } else { "" };
        let sql = format!("UPDATE {tbl} SET attempts = $2{col} WHERE id = $1");
        qexec!(&mut **tx, sqlx::AssertSqlSafe(sql), tid, next)?;
        return ebad(if next >= max { E_OTP_MAX } else { E_OTP_WRONG });
    }
    Ok(tid)
}

#[cfg(test)]
pub async fn seed_register_otp_for_test(p: &Pool, email: &str) -> String {
    let em = email.trim().to_ascii_lowercase();
    let tid = Uuid::new_v4();
    let code = "123456";
    let ch = hash_register_otp(tid, &em, code);
    let exp = Utc::now() + Duration::minutes(REGISTER_OTP_TTL_MINUTES);
    sqlx::query(
        "UPDATE registration_email_otps SET used_at = now() WHERE email_lower = $1 AND used_at IS NULL",
    )
    .bind(&em)
    .execute(p)
    .await
    .expect("invalidate prior test register otps");
    sqlx::query(
        "INSERT INTO registration_email_otps (id, email_lower, code_hash, expires_at, attempts)
         VALUES ($1, $2, $3, $4, 0)",
    )
    .bind(tid)
    .bind(&em)
    .bind(ch)
    .bind(exp)
    .execute(p)
    .await
    .expect("seed test register otp");
    code.to_string()
}

pub struct PendingRegisterCodeDelivery {
    pub result: RegisterCodeResult,
    pub token_id: Uuid,
    pub subject: String,
    pub rendered: mt::RenderedMail,
}

pub async fn create_register_code_pending(
    p: &Pool,
    m: &dyn Mailer,
    e: &str,
) -> Res<PendingRegisterCodeDelivery> {
    let em = e.trim().to_ascii_lowercase();
    let pol = m.delivery_policy();
    let mut tx = p.begin().await?;
    let (lk, lk_s) = (
        format!("reg_otp:{em}"),
        "SELECT pg_advisory_xact_lock(hashtext($1))",
    );
    qexec!(&mut *tx, lk_s, lk)?;
    let sel = "SELECT created_at FROM registration_email_otps WHERE email_lower = $1 ORDER BY created_at DESC LIMIT 1";
    check_cooldown(qsc_opt!(&mut *tx, sel, &em)?, REGISTER_OTP_COOLDOWN_SECONDS)?;
    let inv = "UPDATE registration_email_otps SET used_at = now() WHERE email_lower = $1 AND used_at IS NULL";
    qexec!(&mut *tx, inv, &em)?;
    let (tid, code) = (Uuid::new_v4(), rand_otp());
    let ch = hash_register_otp(tid, &em, &code);
    let exp = Utc::now() + Duration::minutes(REGISTER_OTP_TTL_MINUTES);
    let ins = "INSERT INTO registration_email_otps (id, email_lower, code_hash, expires_at, attempts) VALUES ($1, $2, $3, $4, 0)";
    qexec!(&mut *tx, ins, tid, &em, ch, exp)?;
    tx.commit().await?;
    let subject = format_mail_subject(&pol.subject_prefix, "注册邮箱验证码");
    let rendered = mt::render_register_otp(&em, &code, REGISTER_OTP_TTL_MINUTES);
    let (es, cd) = (REGISTER_OTP_TTL_MINUTES * 60, REGISTER_OTP_COOLDOWN_SECONDS);
    Ok(PendingRegisterCodeDelivery {
        result: RegisterCodeResult {
            email: em,
            expires_in_seconds: es,
            cooldown_seconds: cd,
        },
        token_id: tid,
        subject,
        rendered,
    })
}

pub async fn deliver_pending_register_code(
    p: &Pool,
    m: &dyn Mailer,
    pending: PendingRegisterCodeDelivery,
) -> Res<RegisterCodeResult> {
    let del = "DELETE FROM registration_email_otps WHERE id = $1";
    deliver_otp_or_del(
        p,
        m,
        &pending.result.email,
        &pending.subject,
        pending.rendered,
        del,
        pending.token_id,
    )
    .await?;
    Ok(pending.result)
}

pub async fn request_register_code(p: &Pool, m: &dyn Mailer, e: &str) -> Res<RegisterCodeResult> {
    let pending = create_register_code_pending(p, m, e).await?;
    deliver_pending_register_code(p, m, pending).await
}

afwd! {
    pub async fn precheck_register_otp(p: &Pool, e: &str, raw: &str) -> Res<Uuid> => {
        let (code, em) = (validate_otp_format(raw)?, e.trim().to_ascii_lowercase());
        let mut tx = p.begin().await?;
        let (tid, sh, exp, att): (Uuid, String, DT, i32) = qas_opt!(
            &mut *tx,
            "SELECT id, code_hash, expires_at, attempts FROM registration_email_otps WHERE email_lower = $1 AND used_at IS NULL ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
            &em
        )?
        .ok_or_else(|| bad(E_OTP_INV))?;
        let eq = constant_time_eq_hex(&hash_register_otp(tid, &em, &code), &sh);
        let res = precheck_otp(
            &mut tx,
            "registration_email_otps",
            (tid, exp, true, att, REGISTER_OTP_MAX_ATTEMPTS),
            eq,
        )
        .await;
        tx.commit().await?;
        res
    };
    pub async fn consume_register_otp_in_tx(tx: &mut Tx<'_>, tid: Uuid, e: &str, raw: &str) -> Res => {
        let (code, em) = (validate_otp_format(raw)?, e.trim().to_ascii_lowercase());
        let (sh, exp, used): (String, DT, OptDT) = qas_opt!(
            &mut **tx,
            "SELECT code_hash, expires_at, used_at FROM registration_email_otps WHERE id = $1 AND email_lower = $2 FOR UPDATE",
            tid,
            &em
        )?
        .ok_or_else(|| bad(E_OTP_INV))?;
        consume_otp_check(used, exp, true, &hash_register_otp(tid, &em, &code), &sh)?;
        qexec!(&mut **tx, "UPDATE registration_email_otps SET used_at = now() WHERE id = $1", tid)?;
        Ok(())
    };
    pub async fn purge_expired_register_otps_batch(p: &Pool, batch_size: i64) -> Res<u64> => { let limit = batch_size.clamp(1, 10_000); Ok(qexec!(p, PURGE_EXPIRED_REGISTER_OTPS_BATCH_SQL, limit)?.rows_affected()) };
    pub async fn purge_expired_register_otps_with_limit(p: &Pool, batch_size: i64, max_batches: usize) -> Res<u64> => { let limit = batch_size.clamp(1, 10_000); let mut total = 0u64; for _ in 0..max_batches { let deleted = purge_expired_register_otps_batch(p, limit).await?; total = total.saturating_add(deleted); if deleted < limit as u64 { break; } } Ok(total) };
    pub async fn purge_expired_register_otps(p: &Pool) -> Res<u64> => purge_expired_register_otps_with_limit(p, REGISTER_OTP_PURGE_BATCH_SIZE, REGISTER_OTP_PURGE_MAX_BATCHES).await;
    pub async fn purge_expired_email_tokens_batch(p: &Pool, batch_size: i64) -> Res<u64> => { let limit = batch_size.clamp(1, 10_000); Ok(qexec!(p, PURGE_EXPIRED_EMAIL_TOKENS_BATCH_SQL, limit)?.rows_affected()) };
    pub async fn purge_expired_email_tokens_with_limit(p: &Pool, batch_size: i64, max_batches: usize) -> Res<u64> => { let limit = batch_size.clamp(1, 10_000); let mut total = 0u64; for _ in 0..max_batches { let deleted = purge_expired_email_tokens_batch(p, limit).await?; total = total.saturating_add(deleted); if deleted < limit as u64 { break; } } Ok(total) };
    pub async fn purge_expired_email_tokens(p: &Pool) -> Res<u64> => purge_expired_email_tokens_with_limit(p, REGISTER_OTP_PURGE_BATCH_SIZE, REGISTER_OTP_PURGE_MAX_BATCHES).await;
}

pub(crate) async fn issue_recovery_token_in_tx(
    tx: &mut Tx<'_>,
    uid: Uuid,
    e: Option<&str>,
    ttl_m: i64,
) -> Res<(UserDto, String, DT, i32, EmailSt)> {
    let (u, em_l, ev, st) = if let Some(addr) = e {
        set_recovery_email_in_tx(tx, uid, addr).await?
    } else {
        let c = lock_active_user_auth_state(tx, uid).await?;
        let inv = "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind = 'recovery' AND used_at IS NULL";
        qexec!(&mut **tx, inv, uid)?;
        let st = EmailSt {
            email: c.email.clone(),
            email_lower: c.email_lower.clone(),
            email_verified: c.email_verified,
            email_reset_blocked: c.email_reset_blocked,
            recovery_email_lower: c.recovery_email_lower.clone(),
        };
        let u = row_user((
            uid,
            c.email,
            c.display_name,
            c.email_verified,
            c.avatar_file_id,
            c.title,
            c.profile_version,
        ));
        (u, c.email_lower, c.email_version, st)
    };
    let dur = Duration::minutes(ttl_m.clamp(5, 1440));
    let (tok, exp) = mint_tok(tx, uid, "recovery", dur, &em_l, ev).await?;
    Ok((u, tok, exp, ev, st))
}

async fn lock_tok(tx: &mut Tx<'_>, tok: &str, kinds: &[&str]) -> Res<LockedTok> {
    type R = (Uuid, String, OptStr, Option<i32>, DT, OptDT);
    let sql = "SELECT user_id, kind, lower(target_email), email_version, expires_at, used_at FROM email_tokens WHERE token_hash = $1 AND kind = ANY($2) FOR UPDATE";
    let (uid, kind, em, ev, exp, used): R =
        qas_opt!(&mut **tx, sql, hash_token(tok.trim()), kinds)?.ok_or_else(|| bad(E_TOK_INV))?;
    check_fresh(used, exp)?;
    Ok(LockedTok { uid, kind, em, ev })
}

fn reset_otp_window_state(failed_attempts: i32, window_started_at: OptDT, now: DT) -> (bool, i32) {
    let window_active = window_started_at.is_some_and(|started| {
        now - started < Duration::minutes(PASSWORD_RESET_OTP_LOCKOUT_WINDOW_MINUTES)
    });
    let effective = if window_active {
        failed_attempts.max(0)
    } else {
        0
    };
    (window_active, effective)
}

async fn is_password_reset_eligible_for_enqueue(p: &Pool, norm_email: &str) -> Res<bool> {
    let mut tx = p.begin().await?;
    let Some(u) = lock_mu_em(&mut tx, norm_email).await? else {
        tx.commit().await?;
        return Ok(false);
    };
    if u.email_reset_blocked
        || (u.password_hash == "!oauth" && !u.email_verified)
        || crate::sso::is_local_password_blocked_for_user_in_tx(
            &mut tx,
            u.id,
            &u.email_lower,
            &u.password_hash,
        )
        .await?
    {
        tx.commit().await?;
        return Ok(false);
    }
    let (acct_failed, acct_window): (i32, OptDT) = qas!(
        &mut *tx,
        "SELECT reset_otp_failed_attempts, reset_otp_window_started_at FROM users WHERE id = $1",
        u.id
    )?;
    let (_, effective_failed) = reset_otp_window_state(acct_failed, acct_window, Utc::now());
    if effective_failed >= PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS {
        tx.commit().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

pub async fn preflight_password_reset_send(_p: &Pool, raw_email: &str) -> Res<String> {
    // Security (F-f46255ddcb): Validate syntax only and return a uniform success response
    // regardless of whether the email exists, is deactivated, is recovery-blocked, or is
    // SSO-enforced. Actual eligibility checks run silently during enqueue and delivery.
    crate::auth::normalize_lookup_email(raw_email)
        .ok_or_else(|| ApiError::bad_request("invalid_email", "请输入有效邮箱"))
}

pub async fn request_password_reset(p: &Pool, m: &dyn Mailer, _b: &str, e: &str) -> Res {
    let mut tx = p.begin().await?;
    let Some(u) = lock_mu_em(&mut tx, e).await? else {
        tx.commit().await?;
        return Ok(());
    };
    if u.email_reset_blocked
        || (u.password_hash == "!oauth" && !u.email_verified)
        || crate::sso::is_local_password_blocked_for_user_in_tx(
            &mut tx,
            u.id,
            &u.email_lower,
            &u.password_hash,
        )
        .await?
    {
        tx.commit().await?;
        return Ok(());
    }
    // Security (X-329236aa4f): Enforce account-level rolling reset-OTP failure cap across
    // successive challenges so requesting a fresh OTP never resets the brute-force budget.
    let (acct_failed, acct_window): (i32, OptDT) = qas!(
        &mut *tx,
        "SELECT reset_otp_failed_attempts, reset_otp_window_started_at FROM users WHERE id = $1",
        u.id
    )?;
    let (_, effective_failed) = reset_otp_window_state(acct_failed, acct_window, Utc::now());
    if effective_failed >= PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS {
        tx.commit().await?;
        return Ok(());
    }
    let last_reset: OptDT = qsc_opt!(
        &mut *tx,
        "SELECT created_at FROM email_tokens WHERE user_id = $1 AND kind IN ('reset', 'reset_otp') ORDER BY created_at DESC LIMIT 1",
        u.id
    )?;
    if let Some(at) = last_reset
        && (Utc::now() - at).num_seconds() < PASSWORD_RESET_COOLDOWN_SECONDS
    {
        tx.commit().await?;
        return Ok(());
    }
    qexec!(
        &mut *tx,
        "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('reset', 'reset_otp') AND used_at IS NULL",
        u.id
    )?;
    let pol = m.delivery_policy();
    let ttl = pol
        .reset_ttl_minutes
        .clamp(5, PASSWORD_RESET_OTP_MAX_TTL_MINUTES);
    let (tid, code) = (Uuid::new_v4(), rand_otp());
    let th = hash_reset_otp(tid, u.id, &code);
    let exp = Utc::now() + Duration::minutes(ttl);
    qexec!(
        &mut *tx,
        "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at, target_email, email_version, attempts) VALUES ($1, $2, 'reset_otp', $3, $4, lower($5), $6, 0)",
        tid,
        u.id,
        th,
        exp,
        &u.email_lower,
        u.email_version
    )?;
    tx.commit().await?;
    let subj = format_mail_subject(&pol.subject_prefix, &pol.reset_subject);
    let body = format_mail_otp_body_compat(&pol.reset_body, &u.display_name, &code, ttl, true);
    let rd = mt::render_password_reset_otp(&u.email, &code, ttl, body);
    if let Err(err) = m.send_html(&u.email, &subj, &rd.text, &rd.html).await {
        let _ = sqlx::query("DELETE FROM email_tokens WHERE id = $1")
            .bind(tid)
            .execute(p)
            .await;
        return Err(ApiError::Internal(err));
    }
    Ok(())
}

pub async fn preflight_email_verification_send(p: &Pool, uid: Uuid) -> Res {
    let mut tx = p.begin().await?;
    let email_version: Option<i32> = qsc_opt!(
        &mut *tx,
        "SELECT email_version FROM users WHERE id = $1",
        uid
    )?;
    let Some(email_version) = email_version else {
        tx.commit().await?;
        return Ok(());
    };
    let last_verify: OptDT = qsc_opt!(
        &mut *tx,
        "SELECT created_at FROM email_tokens WHERE user_id = $1 AND email_version = $2 AND kind IN ('verify', 'verify_otp') ORDER BY created_at DESC LIMIT 1",
        uid,
        email_version
    )?;
    check_cooldown(last_verify, VERIFY_EMAIL_OTP_COOLDOWN_SECONDS)?;
    let hourly_count: i64 = qsc!(
        &mut *tx,
        "SELECT count(*) FROM email_tokens WHERE user_id = $1 AND kind IN ('verify', 'verify_otp') AND created_at > now() - interval '1 hour'",
        uid
    )?;
    if hourly_count >= VERIFY_EMAIL_OTP_HOURLY_LIMIT {
        return Err(ApiError::bad_request(
            "verification_code_cooldown",
            "邮箱验证码发送过于频繁，请 1 小时后再试",
        ));
    }
    tx.commit().await?;
    Ok(())
}

pub async fn request_email_verification(
    p: &Pool,
    m: &dyn Mailer,
    _b: &str,
    uid: Uuid,
) -> Res<bool> {
    let mut tx = p.begin().await?;
    let Some(u) = lock_mu_id(&mut tx, uid).await? else {
        tx.commit().await?;
        return Ok(false);
    };
    if u.blocked_no_rec() {
        tx.commit().await?;
        return Ok(false);
    }
    if u.email_verified {
        tx.commit().await?;
        return Ok(true);
    }
    let last_verify: OptDT = qsc_opt!(
        &mut *tx,
        "SELECT created_at FROM email_tokens WHERE user_id = $1 AND email_version = $2 AND kind IN ('verify', 'verify_otp') ORDER BY created_at DESC LIMIT 1",
        uid,
        u.email_version
    )?;
    if let Some(at) = last_verify
        && (Utc::now() - at).num_seconds() < VERIFY_EMAIL_OTP_COOLDOWN_SECONDS
    {
        tx.commit().await?;
        return Ok(false);
    }
    let hourly_count: i64 = qsc!(
        &mut *tx,
        "SELECT count(*) FROM email_tokens WHERE user_id = $1 AND kind IN ('verify', 'verify_otp') AND created_at > now() - interval '1 hour'",
        uid
    )?;
    if hourly_count >= VERIFY_EMAIL_OTP_HOURLY_LIMIT {
        tx.commit().await?;
        return Ok(false);
    }
    qexec!(
        &mut *tx,
        "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('verify', 'verify_otp') AND used_at IS NULL",
        uid
    )?;
    let pol = m.delivery_policy();
    let ttl = pol.verify_ttl_minutes.clamp(3, 60);
    let (tid, code) = (Uuid::new_v4(), rand_otp());
    let th = hash_verify_otp(tid, uid, &code);
    let exp = Utc::now() + Duration::minutes(ttl);
    qexec!(
        &mut *tx,
        "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at, target_email, email_version, attempts) VALUES ($1, $2, 'verify_otp', $3, $4, lower($5), $6, 0)",
        tid,
        uid,
        th,
        exp,
        &u.email_lower,
        u.email_version
    )?;
    tx.commit().await?;
    let subj = format_mail_subject(&pol.subject_prefix, &pol.verify_subject);
    let body = format_mail_otp_body_compat(&pol.verify_body, &u.display_name, &code, ttl, false);
    let rd = mt::render_verify_email_otp(&u.display_name, &u.email, &code, ttl, body);
    if let Err(err) = m.send_html(&u.email, &subj, &rd.text, &rd.html).await {
        let _ = sqlx::query("DELETE FROM email_tokens WHERE id = $1")
            .bind(tid)
            .execute(p)
            .await;
        return Err(ApiError::Internal(err));
    }
    Ok(false)
}

pub async fn request_password_change_code(
    p: &Pool,
    m: &dyn Mailer,
    u_id: Uuid,
) -> Res<PasswordChangeCodeResult> {
    req!(m.is_ready(), E_MAIL_NR);
    let pol = m.delivery_policy();
    let ttl = pol.password_change_ttl_minutes.clamp(3, 60);
    let mut tx = p.begin().await?;
    let u = lock_mu_id(&mut tx, u_id)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    req!(
        !matches!(u.password_hash.as_str(), "!oauth" | "!recovery"),
        E_PWD_UNSET
    );
    req!(!u.blocked_no_rec(), E_REC_REQ);
    req!(u.email_verified, E_UNVER);
    if crate::sso::is_local_password_blocked_for_user_in_tx(
        &mut tx,
        u.id,
        &u.email_lower,
        &u.password_hash,
    )
    .await?
    {
        return Err(ApiError::forbidden(
            "sso_enforced",
            "该企业账号受企业 SSO 策略保护，无法修改本地密码",
        ));
    }
    let sel = "SELECT created_at FROM email_tokens WHERE user_id = $1 AND kind = 'password_change' ORDER BY created_at DESC LIMIT 1";
    check_cooldown(
        qsc_opt!(&mut *tx, sel, u_id)?,
        PASSWORD_CHANGE_OTP_COOLDOWN_SECONDS,
    )?;
    let inv = "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind = 'password_change' AND used_at IS NULL";
    qexec!(&mut *tx, inv, u_id)?;
    let (tid, code) = (Uuid::new_v4(), rand_otp());
    let th = hash_otp(tid, u_id, &code);
    let exp = Utc::now() + Duration::minutes(ttl);
    let (em_l, ev) = (&u.email_lower, u.email_version);
    let ins = "INSERT INTO email_tokens (id, user_id, kind, token_hash, expires_at, target_email, email_version, attempts) VALUES ($1, $2, 'password_change', $3, $4, lower($5), $6, 0)";
    qexec!(&mut *tx, ins, tid, u_id, th, exp, em_l, ev)?;
    tx.commit().await?;
    let subj = format_mail_subject(&pol.subject_prefix, &pol.password_change_subject);
    let body = format_mail_otp_body(&pol.password_change_body, &u.display_name, &code, ttl);
    let rd = mt::render_password_change_otp(&u.display_name, &u.email, &code, ttl, body);
    let del = "DELETE FROM email_tokens WHERE id = $1";
    deliver_otp_or_del(p, m, &u.email, &subj, rd, del, tid).await?;
    let cd = PASSWORD_CHANGE_OTP_COOLDOWN_SECONDS;
    Ok(PasswordChangeCodeResult {
        email: u.email,
        expires_in_seconds: ttl * 60,
        cooldown_seconds: cd,
    })
}

type PcPreRow = (Uuid, String, DT, OptStr, Option<i32>, i32);
type PcConRow = (String, DT, OptDT, OptStr, Option<i32>);
afwd! {
    pub async fn precheck_password_change_otp(p: &Pool, uid: Uuid, raw: &str) -> Res<Uuid> => { let code = validate_otp_format(raw)?; let mut tx = p.begin().await?; let st = lock_active_user_auth_state(&mut tx, uid).await?; req!(st.email_verified, E_UNVER); let (tid, sh, exp, em, ev, att): PcPreRow = qas_opt!(&mut *tx, "SELECT id, token_hash, expires_at, target_email, email_version, attempts FROM email_tokens WHERE user_id = $1 AND kind = 'password_change' AND used_at IS NULL ORDER BY created_at DESC LIMIT 1 FOR UPDATE", uid)?.ok_or_else(|| bad(E_OTP_INV))?; let ok = em.as_deref() == Some(st.email_lower.as_str()) && ev == Some(st.email_version); let eq = constant_time_eq_hex(&hash_otp(tid, uid, &code), &sh); let res = precheck_otp(&mut tx, "email_tokens", (tid, exp, ok, att, PASSWORD_CHANGE_OTP_MAX_ATTEMPTS), eq).await; tx.commit().await?; res };
    pub async fn consume_password_change_otp_in_tx(tx: &mut Tx<'_>, uid: Uuid, tid: Uuid, raw: &str, em_l: &str, ev_in: i32) -> Res => { let code = validate_otp_format(raw)?; let (sh, exp, used, em, ev): PcConRow = qas_opt!(&mut **tx, "SELECT token_hash, expires_at, used_at, target_email, email_version FROM email_tokens WHERE id = $1 AND user_id = $2 AND kind = 'password_change' FOR UPDATE", tid, uid)?.ok_or_else(|| bad(E_OTP_USED))?; consume_otp_check(used, exp, em.as_deref() == Some(em_l) && ev == Some(ev_in), &hash_otp(tid, uid, &code), &sh)?; qexec!(&mut **tx, "UPDATE email_tokens SET used_at = now() WHERE id = $1", tid)?; Ok(()) };
}

async fn reset_with_hash(p: &Pool, tok: &str, uid: Uuid, ph: &str) -> Res<Uuid> {
    let clean = extract_raw_or_url_token(tok);
    let mut tx = p.begin().await?;
    let st = lock_active_user_auth_state(&mut tx, uid).await?;
    let lk = lock_tok(&mut tx, &clean, &["reset", "recovery"]).await?;
    let sso_pwd_blocked = crate::sso::is_local_password_blocked_for_user_in_tx(
        &mut tx,
        uid,
        &st.email_lower,
        &st.password_hash,
    )
    .await?;
    if lk.kind == "reset" && sso_pwd_blocked {
        return Err(ApiError::forbidden(
            "sso_enforced",
            "该企业账号受企业 SSO 策略保护，无法通过密码找回设置本地密码",
        ));
    }
    let sblk = st.email_reset_blocked || (st.password_hash == "!oauth" && !st.email_verified);
    let ok = lk.matches(uid, &st) && (lk.kind != "reset" || !sblk);
    req!(ok, E_TOK_INV);
    let nblk = (lk.kind == "recovery" && (!st.email_verified || st.email_reset_blocked))
        || st.email_reset_blocked;
    let upd = "UPDATE users SET password_hash = $2, token_version = token_version + 1, auth_revoked_at = clock_timestamp(), email_reset_blocked = $3, reset_otp_failed_attempts = 0, reset_otp_window_started_at = NULL WHERE id = $1";
    qexec!(&mut *tx, upd, uid, ph, nblk)?;
    let ks: &[&str] = if lk.kind == "recovery" && nblk {
        &[
            "reset",
            "reset_otp",
            "recovery",
            "verify",
            "verify_otp",
            "password_change",
        ]
    } else {
        &["reset", "reset_otp", "recovery", "password_change"]
    };
    let rev = "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind = ANY($2) AND used_at IS NULL";
    qexec!(&mut *tx, rev, uid, ks)?;
    qexec!(
        &mut *tx,
        "DELETE FROM oauth_identities WHERE user_id = $1",
        uid
    )?;
    qexec!(
        &mut *tx,
        "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1",
        &st.email_lower
    )?;
    qexec!(
        &mut *tx,
        "DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1",
        &st.email_lower
    )?;
    crate::auth::revoke_all_user_sessions_in_tx(&mut tx, uid).await?;
    tx.commit().await?;
    Ok(uid)
}

async fn precheck_password_reset_otp(p: &Pool, email: &str, raw_code: &str) -> Res<(Uuid, Uuid)> {
    let code = validate_otp_format(raw_code)?;
    let norm = crate::auth::normalize_lookup_email(email).ok_or_else(|| bad(E_OTP_INV))?;
    let mut tx = p.begin().await?;
    let uid: Uuid = qsc_opt!(
        &mut *tx,
        "SELECT id FROM users WHERE lower(email) = lower($1) AND deactivated_at IS NULL AND platform_deactivated_at IS NULL",
        &norm
    )?
    .ok_or_else(|| bad(E_OTP_INV))?;
    let st = lock_active_user_auth_state(&mut tx, uid).await?;
    let sblk = st.email_reset_blocked || (st.password_hash == "!oauth" && !st.email_verified);
    req!(!sblk, E_OTP_INV);
    let now = Utc::now();
    let (acct_failed, acct_window): (i32, OptDT) = qas!(
        &mut *tx,
        "SELECT reset_otp_failed_attempts, reset_otp_window_started_at FROM users WHERE id = $1",
        uid
    )?;
    let (window_active, effective_acct_failed) =
        reset_otp_window_state(acct_failed, acct_window, now);
    if effective_acct_failed >= PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS {
        qexec!(
            &mut *tx,
            "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('reset', 'reset_otp') AND used_at IS NULL",
            uid
        )?;
        tx.commit().await?;
        return ebad(E_OTP_INV);
    }
    let (tid, sh, exp, em, ev, att): PcPreRow = qas_opt!(
        &mut *tx,
        "SELECT id, token_hash, expires_at, target_email, email_version, attempts FROM email_tokens WHERE user_id = $1 AND kind = 'reset_otp' AND used_at IS NULL ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
        uid
    )?
    .ok_or_else(|| bad(E_OTP_INV))?;
    let ok = em.as_deref() == Some(st.email_lower.as_str()) && ev == Some(st.email_version);
    if exp <= now || !ok {
        qexec!(
            &mut *tx,
            "UPDATE email_tokens SET used_at = now() WHERE id = $1",
            tid
        )?;
        tx.commit().await?;
        return ebad(E_OTP_INV);
    }
    let eq = constant_time_eq_hex(&hash_reset_otp(tid, uid, &code), &sh);
    if !eq {
        let next = att.saturating_add(1);
        let next_acct_failed = effective_acct_failed.saturating_add(1);
        let next_window_start = if window_active {
            acct_window.unwrap_or(now)
        } else {
            now
        };
        let col = if next >= PASSWORD_RESET_OTP_MAX_ATTEMPTS
            || next_acct_failed >= PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS
        {
            ", used_at = now()"
        } else {
            ""
        };
        let sql = format!("UPDATE email_tokens SET attempts = $2{col} WHERE id = $1");
        qexec!(&mut *tx, sqlx::AssertSqlSafe(sql), tid, next)?;
        qexec!(
            &mut *tx,
            "UPDATE users SET reset_otp_failed_attempts = $2, reset_otp_window_started_at = $3 WHERE id = $1",
            uid,
            next_acct_failed,
            next_window_start
        )?;
        if next_acct_failed >= PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS {
            qexec!(
                &mut *tx,
                "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('reset', 'reset_otp') AND used_at IS NULL",
                uid
            )?;
        }
        tx.commit().await?;
        return ebad(E_OTP_INV);
    }
    if crate::sso::is_local_password_blocked_for_user_in_tx(
        &mut tx,
        uid,
        &st.email_lower,
        &st.password_hash,
    )
    .await?
    {
        tx.commit().await?;
        return Err(ApiError::forbidden(
            "sso_enforced",
            "该企业账号受企业 SSO 策略保护，无法通过密码找回设置本地密码",
        ));
    }
    tx.commit().await?;
    Ok((uid, tid))
}

async fn reset_with_otp_hash(
    p: &Pool,
    uid: Uuid,
    tid: Uuid,
    raw_code: &str,
    ph: &str,
) -> Res<Uuid> {
    let code = validate_otp_format(raw_code)?;
    let mut tx = p.begin().await?;
    let st = lock_active_user_auth_state(&mut tx, uid).await?;
    let sblk = st.email_reset_blocked || (st.password_hash == "!oauth" && !st.email_verified);
    req!(!sblk, E_OTP_INV);
    let now = Utc::now();
    let (acct_failed, acct_window): (i32, OptDT) = qas!(
        &mut *tx,
        "SELECT reset_otp_failed_attempts, reset_otp_window_started_at FROM users WHERE id = $1",
        uid
    )?;
    let (_, effective_acct_failed) = reset_otp_window_state(acct_failed, acct_window, now);
    req!(
        effective_acct_failed < PASSWORD_RESET_OTP_ACCOUNT_MAX_ATTEMPTS,
        E_OTP_INV
    );
    let (sh, exp, used, em, ev): PcConRow = qas_opt!(
        &mut *tx,
        "SELECT token_hash, expires_at, used_at, target_email, email_version FROM email_tokens WHERE id = $1 AND user_id = $2 AND kind = 'reset_otp' FOR UPDATE",
        tid,
        uid
    )?
    .ok_or_else(|| bad(E_OTP_INV))?;
    let ok = em.as_deref() == Some(st.email_lower.as_str()) && ev == Some(st.email_version);
    if used.is_some()
        || exp <= now
        || !ok
        || !constant_time_eq_hex(&hash_reset_otp(tid, uid, &code), &sh)
    {
        return ebad(E_OTP_INV);
    }
    if crate::sso::is_local_password_blocked_for_user_in_tx(
        &mut tx,
        uid,
        &st.email_lower,
        &st.password_hash,
    )
    .await?
    {
        return Err(ApiError::forbidden(
            "sso_enforced",
            "该企业账号受企业 SSO 策略保护，无法通过密码找回设置本地密码",
        ));
    }
    let upd = "UPDATE users SET password_hash = $2, token_version = token_version + 1, auth_revoked_at = clock_timestamp(), reset_otp_failed_attempts = 0, reset_otp_window_started_at = NULL WHERE id = $1";
    qexec!(&mut *tx, upd, uid, ph)?;
    let ks: &[&str] = &["reset", "reset_otp", "recovery", "password_change"];
    let rev = "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind = ANY($2) AND used_at IS NULL";
    qexec!(&mut *tx, rev, uid, ks)?;
    qexec!(
        &mut *tx,
        "DELETE FROM oauth_identities WHERE user_id = $1",
        uid
    )?;
    qexec!(
        &mut *tx,
        "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1",
        &st.email_lower
    )?;
    qexec!(
        &mut *tx,
        "DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1",
        &st.email_lower
    )?;
    crate::auth::revoke_all_user_sessions_in_tx(&mut tx, uid).await?;
    tx.commit().await?;
    Ok(uid)
}

pub async fn reset_password_with_otp_for_state(
    s: &AppState,
    email: &str,
    raw_code: &str,
    pw: &str,
    mc: usize,
    bw: bool,
) -> Res<Uuid> {
    crate::auth::validate_password_with_policy(pw, mc, bw)?;
    let (uid, tid) = precheck_password_reset_otp(&s.db, email, raw_code).await?;
    let ph = crate::auth::hash_password_for_state(s, pw).await?;
    reset_with_otp_hash(&s.db, uid, tid, raw_code, &ph).await
}

#[allow(dead_code)]
pub async fn reset_password_with_otp(p: &Pool, email: &str, raw_code: &str, pw: &str) -> Res<Uuid> {
    let c = qsc_opt!(
        p,
        "SELECT config_public FROM platform_settings WHERE domain = 'auth'"
    )?
    .and_then(|v: Value| serde_json::from_value::<AuthDomainConfig>(v).ok());
    let (mc, bw) = c.map_or((8, false), |x| {
        (x.min_password_chars, x.block_weak_passwords)
    });
    crate::auth::validate_password_with_policy(pw, mc, bw)?;
    let (uid, tid) = precheck_password_reset_otp(p, email, raw_code).await?;
    let ph = crate::auth::hash_password_limited(pw).await?;
    reset_with_otp_hash(p, uid, tid, raw_code, &ph).await
}

pub async fn verify_email_otp(p: &Pool, uid: Uuid, raw_code: &str) -> Res<Uuid> {
    let code = validate_otp_format(raw_code)?;
    let mut tx = p.begin().await?;
    let st = lock_active_user_auth_state(&mut tx, uid).await?;
    let rec = st.is_approved_recovery_email();
    req!(!st.email_reset_blocked || rec, E_REC_REQ);
    let (tid, sh, exp, em, ev, att): PcPreRow = qas_opt!(
        &mut *tx,
        "SELECT id, token_hash, expires_at, target_email, email_version, attempts FROM email_tokens WHERE user_id = $1 AND kind = 'verify_otp' AND used_at IS NULL ORDER BY created_at DESC LIMIT 1 FOR UPDATE",
        uid
    )?
    .ok_or_else(|| bad(E_OTP_INV))?;
    let ok = em.as_deref() == Some(st.email_lower.as_str()) && ev == Some(st.email_version);
    let eq = constant_time_eq_hex(&hash_verify_otp(tid, uid, &code), &sh);
    let check = precheck_otp(
        &mut tx,
        "email_tokens",
        (tid, exp, ok, att, VERIFY_EMAIL_OTP_MAX_ATTEMPTS),
        eq,
    )
    .await;
    if let Err(err) = check {
        tx.commit().await?;
        return Err(err);
    }
    qexec!(
        &mut *tx,
        "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('verify', 'verify_otp') AND used_at IS NULL",
        uid
    )?;
    let upd = "UPDATE users SET email_verified = true, email_reset_blocked = $2, recovery_email = NULL WHERE id = $1";
    qexec!(&mut *tx, upd, uid, st.email_reset_blocked && !rec)?;
    tx.commit().await?;
    Ok(uid)
}

pub async fn verify_email_token(p: &Pool, tok: &str) -> Res<Uuid> {
    let clean = extract_raw_or_url_token(tok);
    let uid = token_user(p, &clean, "verify").await?;
    let mut tx = p.begin().await?;
    let st = lock_active_user_auth_state(&mut tx, uid).await?;
    let lk = lock_tok(&mut tx, &clean, &["verify"]).await?;
    let rec = st.is_approved_recovery_email();
    let ok = lk.matches(uid, &st) && (!st.email_reset_blocked || rec);
    req!(ok, E_TOK_INV);
    qexec!(
        &mut *tx,
        "UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND kind IN ('verify', 'verify_otp') AND used_at IS NULL",
        uid
    )?;
    let upd = "UPDATE users SET email_verified = true, email_reset_blocked = $2, recovery_email = NULL WHERE id = $1";
    qexec!(&mut *tx, upd, uid, st.email_reset_blocked && !rec)?;
    tx.commit().await?;
    Ok(uid)
}

pub async fn enqueue_workspace_invite_email_in_tx(
    tx: &mut Tx<'_>,
    inv_id: Uuid,
    em_in: &str,
    b: &str,
    inv: Option<&str>,
    max: i64,
) -> Res {
    let em = em_in.trim().to_ascii_lowercase();
    if em.is_empty() {
        return Ok(());
    }
    let lk = format!("workspace_invite:{inv_id}:{em}");
    qexec!(&mut **tx, LOCK_EXT_SQL, lk)?;
    let sel = "SELECT (claim_lease IS NOT NULL AND next_attempt_at > now()) FROM mail_outbox WHERE kind = 'workspace_invite' AND invite_id = $1 AND sent_at IS NULL AND abandoned_at IS NULL FOR UPDATE";
    let act: Vec<bool> = qsc_all!(&mut **tx, sel, inv_id)?;
    if act.into_iter().any(|a| a) {
        return Ok(());
    }
    let del = "DELETE FROM mail_outbox WHERE kind = 'workspace_invite' AND invite_id = $1 AND sent_at IS NULL AND abandoned_at IS NULL AND (claim_lease IS NULL OR next_attempt_at <= now())";
    qexec!(&mut **tx, del, inv_id)?;
    req!(purge_count_outbox(tx).await? < max, E_Q_FULL);
    let pay = inv
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|n| json!({ "inviter_name": n }));
    let ins = "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, invite_id, payload) VALUES ($1, 'workspace_invite', $2, NULL, $3, $4, $5)";
    let id = Uuid::new_v4();
    qexec!(&mut **tx, ins, id, &em, b, inv_id, pay)?;
    Ok(())
}

async fn send_inv_mail(
    p: &Pool,
    m: &dyn Mailer,
    em: &str,
    b: &str,
    inv_id: Option<Uuid>,
    pay: Option<Value>,
    cr: Option<&ConfigCrypto>,
) -> ARes {
    let id = some_or!(inv_id, Ok(()));
    type R = (
        Uuid,
        String,
        OptStr,
        OptBytes,
        OptDT,
        DT,
        i32,
        i32,
        String,
        OptDT,
        String,
        bool,
        OptStr,
        bool,
    );
    let sql = "SELECT i.workspace_id, i.role, i.note, i.code_ciphertext, i.revoked_at, i.expires_at, i.used_count, i.max_uses, w.name, w.suspended_at, u.display_name, (u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS creator_user_active, cm.role AS creator_role, (cm.user_id IS NOT NULL AND cm.deactivated_at IS NULL) AS creator_member_active FROM workspace_invites i JOIN workspaces w ON w.id = i.workspace_id JOIN users u ON u.id = i.created_by LEFT JOIN memberships cm ON cm.workspace_id = i.workspace_id AND cm.user_id = i.created_by WHERE i.id = $1";
    let (
        ws,
        role,
        note,
        blob,
        rev,
        exp,
        used,
        max,
        wname,
        susp,
        creator,
        creator_u_ok,
        creator_role,
        creator_m_ok,
    ): R = some_or!(qas_opt!(p, sql, id)?, Ok(()));
    let creator_role_ok = match role.as_str() {
        "admin" => creator_role.as_deref() == Some("owner"),
        "member" => matches!(creator_role.as_deref(), Some("owner" | "admin")),
        _ => false,
    };
    if rev.is_some()
        || susp.is_some()
        || exp <= Utc::now()
        || used >= max
        || !creator_u_ok
        || !creator_m_ok
        || !creator_role_ok
    {
        return Ok(());
    }
    let cr = cr.ok_or_else(|| {
        anyhow::anyhow!("missing config crypto for workspace invite mail delivery")
    })?;
    let code = cr.decrypt_text(
        &crate::invites::invite_crypto_aad(ws, id),
        &some_or!(blob, Ok(())),
    )?;
    let url = crate::invites::build_invite_url(b, &code);
    let inv = jstr(&pay, "inviter_name").unwrap_or(&creator);
    let rzh = if role == "admin" {
        "管理员"
    } else {
        "成员"
    };
    let cn = note.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let subj = format_mail_subject(
        &m.delivery_policy().subject_prefix,
        &format!("{inv} 邀请你加入工作区 {wname}"),
    );
    let mut body = format!("{inv} 邀请你以「{rzh}」身份加入 OarChat 工作区「{wname}」。\n");
    if let Some(n) = cn {
        body.push_str(&format!("\n附言：{n}\n"));
    }
    body.push_str(&format!(
        "\n点击链接立即加入：\n{url}\n\n或打开 OarChat 输入邀请码：{code}\n"
    ));
    let rd = mt::render_workspace_invite(&wname, inv, rzh, cn, &url, &code, body);
    m.send_html(em, &subj, &rd.text, &rd.html).await
}

async fn send_pwd_notice(p: &Pool, m: &dyn Mailer, uid: Uuid, b: &str, pay: Option<Value>) -> ARes {
    type R = (String, String, String, bool, bool, OptStr);
    let sql = "SELECT email, lower(email), display_name, email_verified, email_reset_blocked, lower(recovery_email) FROM users WHERE id = $1 AND deactivated_at IS NULL";
    let (em, em_l, name, ver, blk, rec_l): R = some_or!(qas_opt!(p, sql, uid)?, Ok(()));
    let mth = jstr(&pay, "method").unwrap_or("email_otp");
    if (blk && rec_l.as_deref() != Some(em_l.as_str()))
        || (!ver && !matches!(mth, "password_reset" | "password_reset_otp"))
    {
        return Ok(());
    }
    let ml = match mth {
        "password_reset_otp" => "邮箱验证码重置",
        "password_reset" => "邮件重置链接",
        _ => "邮箱验证码修改",
    };
    let dev = jstr(&pay, "device").unwrap_or("OarChat 客户端");
    let ts = jstr(&pay, "changed_at")
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map_or_else(Utc::now, |d| d.with_timezone(&Utc));
    let pol = m.delivery_policy();
    let url = format!("{}/#/forgot", pol.base(b));
    let subj = format_mail_subject(&pol.subject_prefix, "你的登录密码已修改");
    let rd = mt::render_password_changed_notice(&name, &em, ts, ml, dev, &url);
    m.send_html(&em, &subj, &rd.text, &rd.html).await
}

async fn send_export_notice(
    p: &Pool,
    m: &dyn Mailer,
    kind: &str,
    uid: Uuid,
    b: &str,
    pay: Option<Value>,
) -> ARes {
    let Some(r) = qopt!(
        p,
        "SELECT email, display_name, deactivated_at, email_verified, email_reset_blocked FROM users WHERE id = $1",
        uid
    )?
    else {
        return Ok(());
    };
    let deact: Option<DateTime<Utc>> = r.get("deactivated_at");
    let email_verified: bool = r.get("email_verified");
    let email_reset_blocked: bool = r.get("email_reset_blocked");
    if deact.is_some() || !email_verified || email_reset_blocked {
        return Ok(());
    }
    let (em, name): (String, String) = (r.get("email"), r.get("display_name"));
    let ws_name = jstr(&pay, "workspace_name").unwrap_or("OarChat");
    let pol = m.delivery_policy();
    let url = format!("{}/", pol.base(b));
    let (subj, body_text) = if kind == "export_consent_reminder" {
        (
            format_mail_subject(
                &pol.subject_prefix,
                &format!("工作区「{ws_name}」私聊迁出授权提醒"),
            ),
            format!(
                "你好 {name}，\n\n工作区「{ws_name}」的所有者正在准备数据迁出，邀请你在「设置 → 隐私与状态」中确认是否允许在整库迁出中包含你的私聊（默认关闭，可随时撤回）。\n\n前往 OarChat：{url}"
            ),
        )
    } else {
        (
            format_mail_subject(
                &pol.subject_prefix,
                &format!("工作区「{ws_name}」已发起整库数据迁出通知"),
            ),
            format!(
                "你好 {name}，\n\n工作区「{ws_name}」的所有者已发起一次整库迁移导出（Zero-Peek 隐私边界保护：仅包含已开启授权成员的私聊）。\n\n前往 OarChat：{url}"
            ),
        )
    };
    let escaped_html = body_text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\n', "<br>");
    let html = format!("<p>{escaped_html}</p>");
    m.send_html(&em, &subj, &body_text, &html).await
}

async fn send_billing_lifecycle_notice(
    p: &Pool,
    m: &dyn Mailer,
    kind: &str,
    email_opt: Option<&str>,
    uid_opt: Option<Uuid>,
    b: &str,
    pay: Option<Value>,
) -> ARes {
    let target_email = match (email_opt, uid_opt) {
        (Some(e), _) if !e.trim().is_empty() => e.trim().to_string(),
        (_, Some(uid)) => {
            let Some(r) = qopt!(
                p,
                "SELECT email, deactivated_at FROM users WHERE id = $1",
                uid
            )?
            else {
                return Ok(());
            };
            if r.get::<Option<DateTime<Utc>>, _>("deactivated_at")
                .is_some()
            {
                return Ok(());
            }
            r.get::<String, _>("email")
        }
        _ => return Ok(()),
    };
    let ws_name = jstr(&pay, "workspace_name").unwrap_or("OarChat");
    let pol = m.delivery_policy();
    let base = pol.base(b);
    let billing_url = format!("{base}/#/settings/billing");
    let export_url = format!("{base}/#/settings/data-export");
    let parse_ts = |k: &str, fallback_days: i64| {
        jstr(&pay, k)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map_or_else(
                || Utc::now() + Duration::days(fallback_days),
                |d| d.with_timezone(&Utc),
            )
    };
    let (subj, rendered) = match kind {
        "billing_grace_period" => {
            let grace_ends = parse_ts("grace_ends_at", 7);
            (
                format_mail_subject(
                    &pol.subject_prefix,
                    &format!("工作区「{ws_name}」续费扣款失败，请在 7 天宽限期内更新支付方式"),
                ),
                mt::render_billing_grace_period(ws_name, grace_ends, &billing_url),
            )
        }
        "billing_cleanup_warning" => {
            let purge_at = parse_ts("purge_at", 7);
            (
                format_mail_subject(
                    &pol.subject_prefix,
                    &format!("【重要提醒】工作区「{ws_name}」文件附件将于 7 天后清理"),
                ),
                mt::render_billing_cleanup_warning(ws_name, purge_at, &billing_url, &export_url),
            )
        }
        _ => {
            let reason = jstr(&pay, "reason").unwrap_or("trial_expired");
            let cleanup_days = pay
                .as_ref()
                .and_then(|v| v.get("cleanup_days"))
                .and_then(Value::as_i64)
                .unwrap_or(90);
            (
                format_mail_subject(
                    &pol.subject_prefix,
                    &format!("工作区「{ws_name}」已进入只读冻结状态"),
                ),
                mt::render_billing_frozen_notice(
                    ws_name,
                    reason,
                    &billing_url,
                    &export_url,
                    cleanup_days,
                ),
            )
        }
    };
    m.send_html(&target_email, &subj, &rendered.text, &rendered.html)
        .await
}

async fn send_support_offline_reply_mail(
    p: &Pool,
    m: &dyn Mailer,
    email_opt: Option<&str>,
    base_url: &str,
    pay: Option<Value>,
) -> ARes {
    let Some(target_email) = email_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let ws_id = jstr(&pay, "workspace_id").and_then(|s| Uuid::parse_str(s).ok());
    let mut allowed_domains: Vec<String> = Vec::new();
    if let Some(wid) = ws_id {
        let row = sqlx::query(
            "SELECT w.suspended_at IS NULL AS active, c.enabled, c.allowed_domains
             FROM workspaces w
             JOIN workspace_support_configs c ON c.workspace_id = w.id
             WHERE w.id = $1",
        )
        .bind(wid)
        .fetch_optional(p)
        .await?;
        let Some(r) = row else {
            return Ok(());
        };
        let active: bool = r.get("active");
        let enabled: bool = r.get("enabled");
        if !active || !enabled {
            return Ok(());
        }
        let raw_domains: Value = r.get("allowed_domains");
        allowed_domains = serde_json::from_value(raw_domains).unwrap_or_default();
    }
    let locale = jstr(&pay, "locale").unwrap_or("zh-CN");
    let is_zh = locale.trim().is_empty() || locale.trim().to_ascii_lowercase().starts_with("zh");
    let brand_name = jstr(&pay, "brand_name").unwrap_or(if is_zh {
        "OarChat 在线客服"
    } else {
        "OarChat Live Support"
    });
    let visitor_name = jstr(&pay, "visitor_name").unwrap_or(if is_zh { "您好" } else { "there" });
    let agent_name =
        jstr(&pay, "agent_name").unwrap_or(if is_zh { "在线客服" } else { "Support" });
    let reply_body = jstr(&pay, "reply_body").unwrap_or("");
    let raw_page_url = jstr(&pay, "page_url").unwrap_or("");
    let safe_page_url =
        crate::support::sanitize_support_email_cta_url(raw_page_url, &allowed_domains, &[base_url])
            .unwrap_or_default();
    if reply_body.trim().is_empty() {
        return Ok(());
    }
    let pol = m.delivery_policy();
    let subj = format_mail_subject(
        &pol.subject_prefix,
        &if is_zh {
            format!("{brand_name} 回复了您的咨询")
        } else {
            format!("New reply from {brand_name}")
        },
    );
    let rendered = mt::render_support_offline_reply(
        brand_name,
        visitor_name,
        agent_name,
        reply_body,
        &safe_page_url,
        locale,
    );
    m.send_html(target_email, &subj, &rendered.text, &rendered.html)
        .await
}

async fn send_push_relay_quota_notice(
    m: &dyn Mailer,
    email_opt: Option<&str>,
    b: &str,
    pay: Option<Value>,
) -> ARes {
    let Some(target_email) = email_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let instance_id = jstr(&pay, "instance_id").unwrap_or("self-hosted");
    let year_month = jstr(&pay, "year_month").unwrap_or("current");
    let used = pay
        .as_ref()
        .and_then(|v| v.get("used"))
        .and_then(Value::as_i64)
        .unwrap_or(1500);
    let limit = pay
        .as_ref()
        .and_then(|v| v.get("limit"))
        .and_then(Value::as_i64)
        .unwrap_or(1500);
    let reset_at = jstr(&pay, "reset_at")
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let pol = m.delivery_policy();
    let billing_url = format!("{}/#/settings/billing", pol.base(b).trim_end_matches('/'));
    let subj = format_mail_subject(
        &pol.subject_prefix,
        &format!("官方 ID-Only 推送中继本月额度已满（{year_month}）"),
    );
    let rendered = mt::render_push_relay_quota_exceeded(
        instance_id,
        year_month,
        used,
        limit,
        reset_at,
        &billing_url,
    );
    m.send_html(target_email, &subj, &rendered.text, &rendered.html)
        .await
}

#[allow(clippy::too_many_arguments)]
pub async fn enqueue_channel_email_reply_in_tx(
    tx: &mut Tx<'_>,
    to_email: &str,
    base_url: &str,
    subject: &str,
    text_body: &str,
    reply_to_address: &str,
    in_reply_to: Option<&str>,
    sender_name: &str,
    max_pending: i64,
) -> Res<Uuid> {
    if purge_count_outbox(tx).await? >= max_pending.clamp(100, 500_000) {
        return ebad(E_Q_FULL);
    }
    let id = Uuid::new_v4();
    let payload = json!({
        "subject": subject,
        "text": text_body,
        "reply_to": reply_to_address,
        "in_reply_to": in_reply_to,
        "sender_name": sender_name,
    });
    qexec!(
        &mut **tx,
        "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
         VALUES ($1, 'channel_email_reply', $2, NULL, $3, $4)",
        id,
        to_email.trim(),
        base_url,
        payload
    )?;
    Ok(id)
}

#[allow(clippy::too_many_arguments)]
pub async fn enqueue_channel_email_reply(
    pool: &Pool,
    to_email: &str,
    base_url: &str,
    subject: &str,
    text_body: &str,
    reply_to_address: &str,
    in_reply_to: Option<&str>,
    sender_name: &str,
    max_pending: i64,
) -> Res<Uuid> {
    let mut tx = pool.begin().await?;
    let id = enqueue_channel_email_reply_in_tx(
        &mut tx,
        to_email,
        base_url,
        subject,
        text_body,
        reply_to_address,
        in_reply_to,
        sender_name,
        max_pending,
    )
    .await?;
    tx.commit().await?;
    Ok(id)
}

async fn send_channel_email_reply_mail(
    m: &dyn Mailer,
    email_opt: Option<&str>,
    payload: Option<Value>,
) -> anyhow::Result<()> {
    let Some(target_email) = email_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let payload = payload.unwrap_or_else(|| json!({}));
    let subject = payload
        .get("subject")
        .and_then(Value::as_str)
        .unwrap_or("Re: OarChat Conversation");
    let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
    let sender_name = payload
        .get("sender_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let final_text = if let Some(name) = sender_name {
        format!("{text}\n\n— {name}")
    } else {
        text.to_string()
    };
    let in_reply_to = payload
        .get("in_reply_to")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let extra = MailExtraHeaders {
        reply_to: payload
            .get("reply_to")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        in_reply_to: in_reply_to.clone(),
        references: in_reply_to,
    };
    m.send_with_headers(target_email, subject, &final_text, None, &extra)
        .await
}

async fn send_guest_magic_link_mail(
    m: &dyn Mailer,
    email: Option<&str>,
    pay: Option<Value>,
) -> anyhow::Result<()> {
    let Some(target_email) = email.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let pay = pay.unwrap_or_else(|| json!({}));
    let ws_name = pay
        .get("workspace_name")
        .and_then(Value::as_str)
        .unwrap_or("Workspace");
    let magic_url = pay.get("magic_url").and_then(Value::as_str).unwrap_or("");
    let hide_branding = pay
        .get("hide_branding")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let channel_names: Vec<String> = pay
        .get("channel_names")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let expires_at = pay
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| Utc::now() + chrono::Duration::hours(24));
    let subj = if hide_branding {
        format!("「{ws_name}」外部访客免密登录链接")
    } else {
        format!("「{ws_name}」邀请你以外部访客身份加入 · OarChat")
    };
    let rendered = mt::render_guest_magic_link(
        ws_name,
        &channel_names,
        magic_url,
        expires_at,
        hide_branding,
    );
    m.send_html(target_email, &subj, &rendered.text, &rendered.html)
        .await
}

async fn send_license_issued_mail(
    m: &dyn Mailer,
    email_opt: Option<&str>,
    base_url: &str,
    payload: Option<Value>,
) -> anyhow::Result<()> {
    let target_email = email_opt.map(str::trim).unwrap_or("");
    if target_email.is_empty() {
        return Ok(());
    }
    let payload = payload.unwrap_or_else(|| json!({}));
    let tier = payload
        .get("tier")
        .and_then(Value::as_str)
        .unwrap_or("push_relay_addon");
    let tier_label = match tier {
        "push_relay_addon" => "官方手机推送中继扩容包（500,000 次/月）",
        "self_hosted_business" => "Self-Hosted Business",
        _ => "Self-Hosted Pro",
    };
    let order_id = payload
        .get("order_id")
        .and_then(Value::as_str)
        .unwrap_or("-");
    let blob = payload
        .get("license_blob")
        .and_then(Value::as_str)
        .unwrap_or("");
    let expires_at = payload
        .get("expires_at")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
        .unwrap_or_else(|| Utc::now() + Duration::days(31));
    let pol = m.delivery_policy();
    let billing_url = format!(
        "{}/#/settings/billing",
        pol.base(base_url).trim_end_matches('/')
    );
    let rendered = mt::render_license_issued(tier_label, order_id, expires_at, blob, &billing_url);
    let subj = format_mail_subject(
        &pol.subject_prefix,
        &format!("你的 {tier_label} .oar-license 密钥已签发"),
    );
    m.send_html(target_email, &subj, &rendered.text, &rendered.html)
        .await
}

#[allow(clippy::too_many_arguments)]
pub async fn enqueue_license_issued_mail_in_tx(
    tx: &mut Tx<'_>,
    workspace_id: Option<Uuid>,
    buyer_email: Option<&str>,
    tier: &str,
    order_id: &str,
    expires_at: &str,
    license_blob: &str,
    base_url: &str,
    max_pending: i64,
) -> Res<usize> {
    if purge_count_outbox(tx).await? >= max_pending.clamp(100, 500_000) {
        return Ok(0);
    }
    let mut recipients: Vec<String> = Vec::new();
    if let Some(em) = buyer_email.map(str::trim).filter(|s| s.contains('@')) {
        recipients.push(em.to_ascii_lowercase());
    }
    if let Some(ws_id) = workspace_id {
        let owner_emails: Vec<String> = sqlx::query_scalar(
            "SELECT u.email
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
               AND m.role = 'owner'
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL
             LIMIT 3",
        )
        .bind(ws_id)
        .fetch_all(&mut **tx)
        .await?;
        for em in owner_emails {
            let norm = em.trim().to_ascii_lowercase();
            if norm.contains('@') && !recipients.iter().any(|r| r == &norm) {
                recipients.push(norm);
            }
        }
    }
    let payload = json!({
        "tier": tier,
        "order_id": order_id,
        "expires_at": expires_at,
        "license_blob": license_blob,
    });
    let mut queued = 0usize;
    for email in recipients {
        qexec!(
            &mut **tx,
            "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
             VALUES ($1, 'license_issued', $2, NULL, $3, $4)",
            Uuid::new_v4(),
            &email,
            base_url,
            &payload
        )?;
        queued += 1;
    }
    Ok(queued)
}

#[allow(clippy::too_many_arguments)]
pub async fn enqueue_guest_magic_link_mail_in_tx(
    tx: &mut Tx<'_>,
    email: &str,
    workspace_name: &str,
    channel_names: &[String],
    magic_url: &str,
    expires_at: DateTime<Utc>,
    hide_branding: bool,
    base_url: &str,
    max_pending: i64,
) -> Res<bool> {
    if purge_count_outbox(tx).await? >= max_pending.clamp(100, 500_000) {
        return Ok(false);
    }
    let payload = json!({
        "workspace_name": workspace_name,
        "channel_names": channel_names,
        "magic_url": magic_url,
        "expires_at": expires_at.to_rfc3339(),
        "hide_branding": hide_branding,
    });
    qexec!(
        &mut **tx,
        "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
         VALUES ($1, 'guest_magic_link', $2, NULL, $3, $4)",
        Uuid::new_v4(),
        email,
        base_url,
        &payload
    )?;
    Ok(true)
}

/// Records a UTC-monthly push relay quota notice and enqueues AT MOST ONE email per UTC month
/// to platform operators (fallback: workspace owners). Strictly Apple 4.5.4 compliant: never
/// notifies mobile end-users or blocks foreground app features.
#[allow(clippy::too_many_arguments)]
pub async fn enqueue_push_relay_quota_notice_once_per_month(
    pool: &Pool,
    year_month: &str,
    instance_id: &str,
    used: i64,
    limit: i64,
    reset_at: Option<DateTime<Utc>>,
    base_url: &str,
    max_pending: i64,
) -> Res<usize> {
    let mut tx = pool.begin().await?;
    let inserted: Option<String> = qsc_opt!(
        &mut *tx,
        "INSERT INTO push_relay_monthly_notices (year_month, instance_id, used_count, limit_count, reset_at, notified_at)
         VALUES ($1, $2, $3, $4, $5, now())
         ON CONFLICT (year_month) DO NOTHING
         RETURNING year_month",
        year_month,
        instance_id,
        used,
        limit,
        reset_at
    )?;
    if inserted.is_none() {
        // Already notified admins once this UTC calendar month.
        tx.commit().await?;
        return Ok(0);
    }

    let mut recipients: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT email FROM admin_operators
         WHERE deactivated_at IS NULL AND email IS NOT NULL AND email <> ''
         ORDER BY email ASC
         LIMIT 20",
    )
    .fetch_all(&mut *tx)
    .await?;

    if recipients.is_empty() {
        recipients = sqlx::query_scalar(
            "SELECT DISTINCT u.email
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.role = 'owner'
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL
               AND u.platform_deactivated_at IS NULL
             ORDER BY u.email ASC
             LIMIT 20",
        )
        .fetch_all(&mut *tx)
        .await?;
    }

    let payload = json!({
        "instance_id": instance_id,
        "year_month": year_month,
        "used": used,
        "limit": limit,
        "reset_at": reset_at.map(|t| t.to_rfc3339()),
    });
    let max_cap = max_pending.clamp(100, 500_000);
    let mut queued = 0usize;
    for email in recipients {
        if purge_count_outbox(&mut tx).await? >= max_cap {
            break;
        }
        qexec!(
            &mut *tx,
            "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
             VALUES ($1, 'push_relay_quota_exceeded', $2, NULL, $3, $4)",
            Uuid::new_v4(),
            &email,
            base_url,
            &payload
        )?;
        queued += 1;
    }
    tx.commit().await?;
    Ok(queued)
}

pub async fn enqueue_workspace_billing_mail_in_tx(
    tx: &mut Tx<'_>,
    workspace_id: Uuid,
    kind: &str,
    base_url: &str,
    payload: Value,
    max_pending: i64,
) -> Res<usize> {
    if !matches!(
        kind,
        "billing_trial_expired" | "billing_grace_period" | "billing_cleanup_warning"
    ) {
        return Ok(0);
    }
    let admins: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT u.id, u.email
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND m.role IN ('owner', 'admin')
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
           AND u.platform_deactivated_at IS NULL
         ORDER BY CASE m.role WHEN 'owner' THEN 0 ELSE 1 END, m.joined_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut **tx)
    .await?;
    if admins.is_empty() {
        return Ok(0);
    }
    let mut queued = 0usize;
    let max_cap = max_pending.clamp(100, 500_000);
    for (uid, em) in admins {
        let already_pending: bool = qsc!(
            &mut **tx,
            "SELECT EXISTS(
                 SELECT 1 FROM mail_outbox
                 WHERE kind = $1
                   AND user_id = $2
                   AND sent_at IS NULL
                   AND abandoned_at IS NULL
                   AND COALESCE(payload->>'workspace_id', '') = $3
             )",
            kind,
            uid,
            workspace_id.to_string()
        )?;
        if already_pending {
            continue;
        }
        if purge_count_outbox(tx).await? >= max_cap {
            break;
        }
        qexec!(
            &mut **tx,
            "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
             VALUES ($1, $2, $3, $4, $5, $6)",
            Uuid::new_v4(),
            kind,
            &em,
            uid,
            base_url,
            &payload
        )?;
        queued += 1;
    }
    Ok(queued)
}

async fn enqueue_job(
    p: &Pool,
    k: &str,
    em: Option<&str>,
    uid: Option<Uuid>,
    b: &str,
    max: i64,
) -> Res {
    let key = match (em, uid) {
        (Some(e), _) => format!("{k}:email:{}", e.to_lowercase()),
        (_, Some(u)) => format!("{k}:user:{u}"),
        _ => format!("{k}:unknown"),
    };
    let mut tx = p.begin().await?;
    qexec!(&mut *tx, LOCK_EXT_SQL, &key)?;
    if em.is_some() || uid.is_some() {
        let sel = "SELECT (claim_lease IS NOT NULL AND next_attempt_at > now()) FROM mail_outbox WHERE kind = $1 AND sent_at IS NULL AND abandoned_at IS NULL AND (($2::text IS NOT NULL AND lower(email) = lower($2)) OR ($2::text IS NULL AND user_id = $3)) FOR UPDATE";
        let act: Vec<bool> = qsc_all!(&mut *tx, sel, k, em, uid)?;
        if act.into_iter().any(|a| a) {
            return Ok(());
        }
        let del = "DELETE FROM mail_outbox WHERE kind = $1 AND sent_at IS NULL AND abandoned_at IS NULL AND (claim_lease IS NULL OR next_attempt_at <= now()) AND (($2::text IS NOT NULL AND lower(email) = lower($2)) OR ($2::text IS NULL AND user_id = $3))";
        qexec!(&mut *tx, del, k, em, uid)?;
    }
    if purge_count_outbox(&mut tx).await? >= max {
        return Err(ApiError::Internal(anyhow::anyhow!("mail outbox is full")));
    }
    let ins =
        "INSERT INTO mail_outbox (id, kind, email, user_id, base_url) VALUES ($1, $2, $3, $4, $5)";
    let id = Uuid::new_v4();
    qexec!(&mut *tx, ins, id, k, em, uid, b)?;
    tx.commit().await?;
    Ok(())
}

fn spawn_loop(
    p: Pool,
    m: Arc<dyn Mailer>,
    cr: Option<ConfigCrypto>,
    mut stop: Stop,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut iv = tokio::time::interval(std::time::Duration::from_secs(2));
        iv.tick().await;
        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut stop) => break,
                _ = iv.tick() => if let Err(error) = process_mail_outbox_batch_with_crypto(&p, m.as_ref(), cr.as_ref()).await {
                    tracing::warn!(?error, "mail outbox worker failed");
                },
            }
        }
    })
}

pub async fn process_mail_outbox_batch_with_crypto(
    p: &Pool,
    m: &dyn Mailer,
    c: Option<&ConfigCrypto>,
) -> ARes<usize> {
    if !m.is_ready() {
        return Ok(0);
    }
    let pol = m.delivery_policy();
    let (batch, max_att) = (pol.batch_size.clamp(1, 100), pol.max_attempts.clamp(1, 30));
    let mut n = 0;
    for _ in 0..batch {
        let Some(r) = claim_mail_job(p).await? else {
            break;
        };
        let (id, lease): (Uuid, Uuid) = (r.get("id"), r.get("claim_lease"));
        if !renew_mail_lease(p, id, lease).await? {
            continue;
        }
        let (k, em, uid): (String, OptStr, Option<Uuid>) =
            (r.get("kind"), r.get("email"), r.get("user_id"));
        let (b, att): (String, i32) = (r.get("base_url"), r.get("attempts"));
        let (inv_id, pay): (Option<Uuid>, Option<Value>) = (r.get("invite_id"), r.get("payload"));
        let res: ARes = match (k.as_str(), em.as_deref(), uid) {
            ("password_reset", Some(e), _) => request_password_reset(p, m, &b, e)
                .await
                .map_err(Into::into),
            ("verify", _, Some(u)) => request_email_verification(p, m, &b, u)
                .await
                .map(|_| ())
                .map_err(Into::into),
            ("workspace_invite", Some(e), _) => send_inv_mail(p, m, e, &b, inv_id, pay, c).await,
            ("password_changed_notice", _, Some(u)) => send_pwd_notice(p, m, u, &b, pay).await,
            ("export_consent_reminder" | "workspace_migration_notice", _, Some(u)) => {
                send_export_notice(p, m, &k, u, &b, pay).await
            }
            (
                "billing_trial_expired" | "billing_grace_period" | "billing_cleanup_warning",
                em_opt,
                uid_opt,
            ) => send_billing_lifecycle_notice(p, m, &k, em_opt, uid_opt, &b, pay).await,
            ("push_relay_quota_exceeded", em_opt, _) => {
                send_push_relay_quota_notice(m, em_opt, &b, pay).await
            }
            ("guest_magic_link", em_opt, _) => send_guest_magic_link_mail(m, em_opt, pay).await,
            ("license_issued", em_opt, _) => send_license_issued_mail(m, em_opt, &b, pay).await,
            ("support_offline_reply", em_opt, _) => {
                send_support_offline_reply_mail(p, m, em_opt, &b, pay).await
            }
            ("channel_email_reply", em_opt, _) => {
                send_channel_email_reply_mail(m, em_opt, pay).await
            }
            _ => Ok(()),
        };
        match res {
            Ok(()) => {
                let s = "UPDATE mail_outbox SET sent_at = now(), last_error = NULL, claim_lease = NULL WHERE id = $1 AND claim_lease = $2";
                if qexec!(p, s, id, lease)?.rows_affected() == 0 {
                    tracing::warn!(%id, "mail job lease was lost before completion");
                }
            }
            Err(err) => {
                let msg: String = err.to_string().chars().take(1000).collect();
                tracing::warn!(%id, attempts = att, message = %msg, "mail delivery failed");
                if att >= max_att {
                    let ab = "UPDATE mail_outbox SET abandoned_at = now(), last_error = $2, claim_lease = NULL WHERE id = $1 AND claim_lease = $3";
                    qexec!(p, ab, id, &msg, lease)?;
                } else {
                    let d = i64::from((att * att * 10).min(3600));
                    let rt = "UPDATE mail_outbox SET next_attempt_at = now() + ($2::bigint * interval '1 second'), last_error = $3, claim_lease = NULL WHERE id = $1 AND claim_lease = $4";
                    qexec!(p, rt, id, d, &msg, lease)?;
                }
            }
        }
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::HeaderMap, http::StatusCode, routing::post};
    use std::sync::{Arc, Mutex};
    use tokio::net::TcpListener;

    #[derive(Clone, Default)]
    struct CapturedRequest {
        auth: Option<String>,
        user_agent: Option<String>,
        payload: Option<serde_json::Value>,
    }

    #[test]
    fn token_hash_is_sha256_hex() {
        assert_eq!(
            hash_token("hello"),
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert_ne!(random_token(), random_token());
    }

    #[test]
    fn resend_mailer_debug_redacts_api_key() {
        let mailer = ResendMailer::new(
            "re_super_secret_key_12345".to_string(),
            "OarChat <noreply@mail.example.com>".to_string(),
        );
        let rendered = format!("{mailer:?}");
        assert!(!rendered.contains("re_super_secret_key_12345"));
        assert!(rendered.contains("[REDACTED]"));
    }

    #[tokio::test]
    async fn resend_mailer_sends_expected_headers_and_payload() {
        let captured = Arc::new(Mutex::new(CapturedRequest::default()));
        let app = Router::new()
            .route(
                "/emails",
                post(
                    |State(state): State<Arc<Mutex<CapturedRequest>>>,
                     headers: HeaderMap,
                     Json(payload): Json<serde_json::Value>| async move {
                        let mut guard = state.lock().unwrap();
                        guard.auth = headers
                            .get(http::header::AUTHORIZATION)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        guard.user_agent = headers
                            .get(http::header::USER_AGENT)
                            .and_then(|value| value.to_str().ok())
                            .map(str::to_owned);
                        guard.payload = Some(payload);
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({ "id": "re_msg_123" })),
                        )
                    },
                ),
            )
            .with_state(captured.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mailer = ResendMailer::with_endpoint(
            format!("http://{addr}/emails"),
            "re_test_api_key".to_string(),
            "OarChat <noreply@mail.example.com>".to_string(),
        );
        mailer
            .send(
                "alice@example.com",
                "Verify your OarChat email",
                "Verify your OarChat email: https://chat.example.com/#/verify?token=abc",
            )
            .await
            .unwrap();

        server.abort();

        let captured = captured.lock().unwrap().clone();
        assert_eq!(captured.auth.as_deref(), Some("Bearer re_test_api_key"));
        assert!(
            captured
                .user_agent
                .as_deref()
                .is_some_and(|ua| ua.starts_with("oarchat-server/"))
        );
        assert_eq!(
            captured.payload,
            Some(serde_json::json!({
                "from": "OarChat <noreply@mail.example.com>",
                "to": ["alice@example.com"],
                "subject": "Verify your OarChat email",
                "text": "Verify your OarChat email: https://chat.example.com/#/verify?token=abc",
            }))
        );
    }

    #[tokio::test]
    async fn resend_mailer_surfaces_api_error_without_leaking_key() {
        let app = Router::new().route(
            "/emails",
            post(|| async {
                (
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({
                        "statusCode": 403,
                        "name": "validation_error",
                        "message": "The mail.example.com domain is not verified."
                    })),
                )
            }),
        );

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let secret_key = "re_secret_never_leak_999";
        let mailer = ResendMailer::with_endpoint(
            format!("http://{addr}/emails"),
            secret_key.to_string(),
            "noreply@mail.example.com".to_string(),
        );
        let err = mailer
            .send("alice@example.com", "Reset", "Body")
            .await
            .unwrap_err()
            .to_string();

        server.abort();

        assert!(err.contains("403"), "unexpected error: {err}");
        assert!(
            err.contains("domain is not verified"),
            "unexpected error: {err}"
        );
        assert!(!err.contains(secret_key), "error leaked API key: {err}");
    }

    #[tokio::test]
    async fn resend_mailer_send_html_includes_both_text_and_html() {
        let captured = Arc::new(Mutex::new(CapturedRequest::default()));
        let app = Router::new()
            .route(
                "/emails",
                post(
                    |State(captured): State<Arc<Mutex<CapturedRequest>>>,
                     Json(payload): Json<serde_json::Value>| async move {
                        captured.lock().unwrap().payload = Some(payload);
                        (
                            StatusCode::OK,
                            Json(serde_json::json!({ "id": "re_msg_html" })),
                        )
                    },
                ),
            )
            .with_state(captured.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mailer = ResendMailer::with_endpoint(
            format!("http://{addr}/emails"),
            "re_test_api_key".to_string(),
            "OarChat <noreply@mail.example.com>".to_string(),
        );
        mailer
            .send_html(
                "alice@example.com",
                "[OarChat] 修改密码安全验证码",
                "验证码：482916",
                "<html><body>482916</body></html>",
            )
            .await
            .unwrap();
        server.abort();

        let captured = captured.lock().unwrap().clone();
        assert_eq!(
            captured.payload,
            Some(serde_json::json!({
                "from": "OarChat <noreply@mail.example.com>",
                "to": ["alice@example.com"],
                "subject": "[OarChat] 修改密码安全验证码",
                "text": "验证码：482916",
                "html": "<html><body>482916</body></html>",
            }))
        );
    }

    #[test]
    fn otp_format_and_hashing_are_strict_and_salted() {
        assert_eq!(validate_otp_format("482 916").unwrap(), "482916");
        assert_eq!(validate_otp_format("482-916").unwrap(), "482916");
        assert!(matches!(
            validate_otp_format("   "),
            Err(ApiError::BadRequest {
                code: "verification_code_required",
                ..
            })
        ));
        assert!(matches!(
            validate_otp_format("12345"),
            Err(ApiError::BadRequest {
                code: "verification_code_invalid",
                ..
            })
        ));
        assert!(matches!(
            validate_otp_format("12345a"),
            Err(ApiError::BadRequest {
                code: "verification_code_invalid",
                ..
            })
        ));
        let u1 = Uuid::new_v4();
        let u2 = Uuid::new_v4();
        let t1 = Uuid::new_v4();
        let t2 = Uuid::new_v4();
        assert_ne!(hash_otp(t1, u1, "482916"), hash_otp(t2, u1, "482916"));
        assert_ne!(hash_otp(t1, u1, "482916"), hash_otp(t1, u2, "482916"));
        assert_ne!(
            hash_otp(t1, u1, "482916"),
            hash_reset_otp(t1, u1, "482916"),
            "password_change and reset_otp hashes must be domain-separated"
        );
        assert_ne!(
            hash_reset_otp(t1, u1, "482916"),
            hash_verify_otp(t1, u1, "482916"),
            "reset_otp and verify_otp hashes must be domain-separated"
        );
        assert!(looks_like_otp("591428"));
        assert!(looks_like_otp("591-428"));
        assert!(looks_like_otp(" 591 428 "));
        assert!(!looks_like_otp("59142"));
        assert!(!looks_like_otp("https://oarchat.com/#/reset?token=591428"));
        assert!(!looks_like_otp(&"a".repeat(64)));
        assert!(
            format_mail_otp_body_compat(
                "请在 {{ttl_minutes}} 分钟内输入：{{code}}",
                "Alice",
                "591428",
                15,
                true
            )
            .contains("591428")
        );
        let legacy_verify_upgraded = format_mail_otp_body_compat(
            "你好 {{display_name}}，请打开以下链接验证邮箱（{{ttl_hours}} 小时内有效）：\n{{action_url}}",
            "Alice",
            "830619",
            15,
            false,
        );
        assert!(legacy_verify_upgraded.contains("830619"));
        assert!(legacy_verify_upgraded.contains("15 分钟"));
        assert!(!legacy_verify_upgraded.contains("打开以下链接"));
        // Verify template mentioning "密码" + `{{ttl_hours}}` must NOT be misclassified as password reset.
        let legacy_verify_mentioning_pw = format_mail_otp_body_compat(
            "请验证邮箱以保障账号与密码安全（{{ttl_hours}} 小时内有效）：{{action_url}}",
            "Alice",
            "830619",
            15,
            false,
        );
        assert!(legacy_verify_mentioning_pw.contains("830619"));
        assert!(legacy_verify_mentioning_pw.contains("完成验证"));
        assert!(!legacy_verify_mentioning_pw.contains("重置 OarChat 登录密码"));
        let legacy_reset_upgraded = format_mail_otp_body_compat(
            "请在 {{ttl_minutes}} 分钟内打开以下单次链接重置密码：\n{{action_url}}",
            "Alice",
            "591428",
            30,
            true,
        );
        assert!(legacy_reset_upgraded.contains("591428"));
        assert!(!legacy_reset_upgraded.contains("单次链接"));
        let legacy_hours_custom = format_mail_otp_body_compat(
            "Legacy template: {{action_url}} ({{ttl_hours}} 小时)",
            "Alice",
            "830619",
            15,
            false,
        );
        assert!(legacy_hours_custom.contains("830619"));
        assert!(legacy_hours_custom.contains("15 分钟"));
        assert!(!legacy_hours_custom.contains("15 小时"));
        assert!(!legacy_hours_custom.contains("{{ttl_hours}}"));
        let mixed_code_hours = format_mail_otp_body_compat(
            "重置密码验证码 {{code}}（{{ttl_hours}} 小时内有效）",
            "Alice",
            "591428",
            15,
            true,
        );
        assert!(mixed_code_hours.contains("591428"));
        assert!(mixed_code_hours.contains("15 分钟"));
        assert!(!mixed_code_hours.contains("15 小时"));
        assert!(!mixed_code_hours.contains("{{ttl_hours}}"));
        assert_ne!(
            hash_register_otp(t1, "a@example.com", "482916"),
            hash_register_otp(t1, "b@example.com", "482916")
        );
        assert_ne!(
            hash_register_otp(t1, "a@example.com", "482916"),
            hash_register_otp(t2, "a@example.com", "482916")
        );
        assert!(constant_time_eq_hex(
            &hash_otp(t1, u1, "482916"),
            &hash_otp(t1, u1, "482916")
        ));
        assert_eq!(
            format_mail_subject("[OarChat]", "[OarChat 官方救援] 重置并恢复你的账号访问"),
            "[OarChat 官方救援] 重置并恢复你的账号访问"
        );
        assert_eq!(
            format_mail_subject("[OarChat]", "验证你的 OarChat 邮箱"),
            "[OarChat] 验证你的 OarChat 邮箱"
        );
        assert_eq!(
            extract_raw_or_url_token("https://oarchat.com/#/verify?token=abc123&foo=bar"),
            "abc123"
        );
        assert_eq!(
            extract_raw_or_url_token("https://oarchat.com/#/reset?token=deadbeef"),
            "deadbeef"
        );
        assert_eq!(extract_raw_or_url_token("  rawtoken99  "), "rawtoken99");
    }

    #[tokio::test]
    async fn resend_mailer_bounds_large_error_response_body() {
        use axum::{Router, http::StatusCode, routing::post};
        let huge = "E".repeat(128 * 1024);
        let app = Router::new().route(
            "/emails",
            post(move || {
                let body = huge.clone();
                async move { (StatusCode::INTERNAL_SERVER_ERROR, body) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let mailer = ResendMailer::with_endpoint_for_env(
            format!("http://{addr}/emails"),
            "re_test_key".into(),
            "OarChat <noreply@example.com>".into(),
            "development",
        );
        let err = mailer
            .send_html("alice@example.com", "Test", "hello", "<p>hello</p>")
            .await
            .expect_err("500 response should return error");
        let msg = err.to_string();
        assert!(msg.contains("500"), "unexpected error: {msg}");
        assert!(
            msg.len() < 512,
            "error diagnostic must remain bounded, got len {}",
            msg.len()
        );
        server.abort();
    }
}
