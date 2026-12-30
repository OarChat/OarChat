use crate::dynamic_config::{BillingDomainConfig, WaffoBillingSeed};
use crate::email_tokens::RESEND_API_URL;
use crate::oauth::OAuthConfig;
use crate::storage::S3Config;
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::{env, fmt};

const DEFAULT_MAIL_FROM: &str = "oarchat@localhost";

macro_rules! ensure_all {
    ($($cond:expr => ($($msg:tt)+));+ $(;)?) => { $(ensure!($cond, $($msg)+);)+ };
}

macro_rules! build_struct {
    ($ty:ident { $($f:ident $(: $v:expr)?),* $(,)? }) => {
        $ty { $($f $(: $v)?,)* }
    };
}

#[derive(Clone, PartialEq, Eq)]
pub enum MailTransport {
    Log,
    Resend { api_key: String, api_url: String },
    Webhook { url: String },
}

impl fmt::Debug for MailTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Log => f.write_str("Log"),
            Self::Resend { api_url, .. } => f
                .debug_struct("Resend")
                .field("api_key", &"[REDACTED]")
                .field("api_url", api_url)
                .finish(),
            Self::Webhook { url } => f.debug_struct("Webhook").field("url", url).finish(),
        }
    }
}

macro_rules! define_config_struct {
    ($($f:ident : $ty:ty => $mode:ident),* $(,)?) => {
        #[derive(Clone)] pub struct Config { $(pub $f: $ty,)* }
        impl fmt::Debug for Config {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let mut d = f.debug_struct("Config");
                $(define_config_struct!(@f d, self, $f, $mode);)*
                d.finish()
            }
        }
    };
    (@f $d:ident, $s:ident, $f:ident, show) => { $d.field(stringify!($f), &$s.$f); };
    (@f $d:ident, $s:ident, $f:ident, redact) => { $d.field(stringify!($f), &"[REDACTED]"); };
    (@f $d:ident, $s:ident, $f:ident, redact_opt) => { $d.field(stringify!($f), &$s.$f.as_ref().map(|_| "[REDACTED]")); };
}

define_config_struct! {
    database_url: String => redact, redis_url: Option<String> => redact_opt, jwt_secret: String => redact,
    port: u16 => show, seed_demo: bool => show, demo_sandbox_mode: bool => show,
    demo_reset_interval_hours: u64 => show, files_dir: PathBuf => show, web_client_dir: Option<PathBuf> => show, s3: Option<S3Config> => show,
    cn_route_secret: Option<String> => redact_opt, cn_s3: Option<S3Config> => show, oauth: OAuthConfig => show,
    db_max_connections: u32 => show, app_base_url: String => show, app_base_url_explicit: bool => show,
    public_api_base_url: Option<String> => show, trust_proxy_headers: bool => show,
    trusted_proxy_cidrs: Vec<String> => show, app_env: String => show,
    mail_transport: MailTransport => show, mail_from: String => show, admin_bind: Option<String> => show,
    metrics_bearer_token: Option<String> => redact_opt,
    config_master_key: [u8; 32] => redact, admin_bootstrap_email: Option<String> => show,
    admin_bootstrap_password: Option<String> => redact_opt, admin_bootstrap_name: String => show,
    billing_seed: Option<WaffoBillingSeed> => show,
    analytics: crate::analytics::config::AnalyticsConfig => show,
}

/// Strictly validates `APP_ENV` so unset values fail closed to `production` and typos
/// such as `prod`, `PRODUCTION`, or whitespace-padded strings fail fast at startup instead
/// of silently entering development mode with weakened security checks.
pub fn parse_app_env(raw: Option<&str>) -> Result<String> {
    match raw {
        None => Ok("production".into()),
        Some(v) if matches!(v, "development" | "test" | "staging" | "production") => {
            Ok(v.to_owned())
        }
        Some(other) => bail!(
            "invalid APP_ENV `{other}` (must be exact lowercase: development, test, staging, or production)"
        ),
    }
}

pub fn is_production_env(app_env: &str) -> bool {
    app_env == "production"
}

pub fn is_deployed_env(app_env: &str) -> bool {
    matches!(app_env, "production" | "staging")
}

/// Returns the process `APP_ENV`, failing closed to `"production"` when unset or invalid.
pub fn current_app_env_fail_closed() -> String {
    parse_app_env(std::env::var("APP_ENV").ok().as_deref()).unwrap_or_else(|_| "production".into())
}

pub fn is_deployed_env_from_process_env() -> bool {
    is_deployed_env(&current_app_env_fail_closed())
}

pub fn default_trusted_proxy_cidrs() -> Vec<String> {
    // Only trust exact local loopback reverse proxies by default (matching docker-compose.yml);
    // operators running behind a remote reverse proxy must explicitly set TRUSTED_PROXY_CIDRS (M20).
    ["127.0.0.1/32", "::1/128"]
        .into_iter()
        .map(str::to_owned)
        .collect()
}

pub fn parse_trusted_proxy_cidrs(
    raw: Option<&str>,
    trust_proxy_headers: bool,
) -> Result<Vec<String>> {
    parse_trusted_proxy_cidrs_for_env(raw, trust_proxy_headers, "development")
}

pub fn parse_trusted_proxy_cidrs_for_env(
    raw: Option<&str>,
    trust_proxy_headers: bool,
    app_env: &str,
) -> Result<Vec<String>> {
    match non_empty_str(raw) {
        Some(list) => {
            let mut out = Vec::new();
            for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let net = crate::dynamic_config::parse_cidr_or_ip(item).map_err(|msg| {
                    anyhow::anyhow!("invalid TRUSTED_PROXY_CIDRS entry `{item}`: {msg}")
                })?;
                if trust_proxy_headers
                    && is_deployed_env(app_env)
                    && net.is_overly_broad_proxy_cidr()
                {
                    tracing::warn!(
                        cidr = %item,
                        app_env = %app_env,
                        "TRUSTED_PROXY_CIDRS contains an overly broad supernet in a deployed environment; pin exact reverse-proxy /32 (or isolated /24+) CIDRs to prevent X-Forwarded-For spoofing from sibling containers"
                    );
                }
                out.push(item.to_owned());
            }
            ensure!(
                !out.is_empty(),
                "TRUSTED_PROXY_CIDRS must contain at least one valid IP/CIDR"
            );
            Ok(out)
        }
        None if trust_proxy_headers && is_deployed_env(app_env) => {
            bail!(
                "TRUSTED_PROXY_CIDRS must be explicitly configured when TRUST_PROXY_HEADERS=true in production/staging (list exact reverse-proxy /32 IPs, e.g. 127.0.0.1/32 for host-local Nginx/Caddy or the Docker bridge gateway /32 such as 172.18.0.1/32)"
            );
        }
        None if trust_proxy_headers => Ok(default_trusted_proxy_cidrs()),
        None => Ok(Vec::new()),
    }
}

fn non_empty_str(v: Option<&str>) -> Option<&str> {
    v.map(str::trim).filter(|s| !s.is_empty())
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .and_then(|v| non_empty_str(Some(&v)).map(str::to_owned))
}

fn s3_with_prefix(endpoint: String, region: String, pfx: &str, when: &str) -> Result<S3Config> {
    let req =
        |k| env::var(format!("{pfx}_{k}")).with_context(|| format!("{pfx}_{k} is required {when}"));
    Ok(
        build_struct! { S3Config { endpoint, bucket: req("BUCKET")?, region, access_key_id: req("ACCESS_KEY_ID")?, secret_access_key: req("SECRET_ACCESS_KEY")? } },
    )
}

fn parse_num_env<T: std::str::FromStr>(key: &str, def: &str) -> Result<T> {
    env::var(key)
        .unwrap_or_else(|_| def.into())
        .parse()
        .map_err(|_| anyhow::anyhow!("{key} must be a number"))
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let app_env = parse_app_env(env::var("APP_ENV").ok().as_deref())?;
        let db_managed =
            env::var("DB_MANAGED_CONFIG").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
        let rv = |k| env::var(k).ok();
        let (mail_transport, mail_from) = if db_managed
            && non_empty_env("RESEND_API_KEY").is_none()
            && non_empty_env("MAIL_WEBHOOK_URL").is_none()
        {
            (
                MailTransport::Log,
                non_empty_env("MAIL_FROM").unwrap_or_else(|| DEFAULT_MAIL_FROM.into()),
            )
        } else {
            resolve_mail_config(
                &app_env,
                rv("RESEND_API_KEY").as_deref(),
                rv("RESEND_API_URL").as_deref(),
                rv("MAIL_WEBHOOK_URL").as_deref(),
                rv("MAIL_FROM").as_deref(),
            )?
        };
        let s3 = match env::var("STORAGE_BACKEND")
            .unwrap_or_else(|_| "local".into())
            .trim()
            .to_ascii_lowercase()
            .as_str()
        {
            "" | "local" => None,
            "s3" | "r2" => Some(s3_with_prefix(
                env::var("S3_ENDPOINT")
                    .context("S3_ENDPOINT is required when STORAGE_BACKEND=s3")?,
                env::var("S3_REGION").unwrap_or_else(|_| "auto".into()),
                "S3",
                "when STORAGE_BACKEND=s3",
            )?),
            other => bail!("unsupported STORAGE_BACKEND `{other}` (expected local, s3, or r2)"),
        };
        let cn_s3 = non_empty_env("CN_S3_ENDPOINT")
            .map(|ep| {
                s3_with_prefix(
                    ep,
                    non_empty_env("CN_S3_REGION").unwrap_or_else(|| "ap-guangzhou".into()),
                    "CN_S3",
                    "when CN_S3_ENDPOINT is set",
                )
            })
            .transpose()?;
        let raw_base = rv("APP_BASE_URL");
        let (app_base_url, app_base_url_explicit) =
            if db_managed && non_empty_str(raw_base.as_deref()).is_none() {
                ("http://127.0.0.1:8091".into(), false)
            } else {
                (
                    resolve_app_base_url(&app_env, raw_base.as_deref())?,
                    non_empty_str(raw_base.as_deref()).is_some(),
                )
            };
        let jwt_secret = env::var("JWT_SECRET").context("JWT_SECRET is required")?;
        ensure_all! { is_acceptable_jwt_secret(&jwt_secret) => ("JWT_SECRET must be at least 32 characters and must not be a placeholder value"); }
        let config_master_key =
            derive_config_master_key(rv("CONFIG_MASTER_KEY").as_deref(), &jwt_secret)?;
        let trust_proxy_headers = env::var("TRUST_PROXY_HEADERS")
            .is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE"));
        let trusted_proxy_cidrs = parse_trusted_proxy_cidrs_for_env(
            rv("TRUSTED_PROXY_CIDRS").as_deref(),
            trust_proxy_headers,
            &app_env,
        )?;
        let cn_route_secret = non_empty_env("CN_ROUTE_SECRET");
        if is_deployed_env(&app_env) && cn_route_secret.is_some() && !trust_proxy_headers {
            bail!(
                "TRUST_PROXY_HEADERS=true is required in production/staging when CN_ROUTE_SECRET is configured behind Nginx/EdgeOne reverse proxies"
            );
        }
        let demo_sandbox_mode =
            env::var("DEMO_SANDBOX_MODE").is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE"));
        let demo_reset_interval_hours =
            parse_num_env::<u64>("DEMO_RESET_INTERVAL_HOURS", "4")?.clamp(1, 168);
        let public_api_base_url = non_empty_env("PUBLIC_API_BASE_URL")
            .map(|v| validate_base_url(&v, "PUBLIC_API_BASE_URL", &app_env))
            .transpose()?;
        let files_dir =
            env::var("FILES_DIR").map_or_else(|_| PathBuf::from(".data/files"), PathBuf::from);
        let mut analytics = crate::analytics::config::AnalyticsConfig::from_env(
            &app_base_url,
            public_api_base_url.as_deref(),
        )?;
        if analytics.geoip_cache_dir.is_none() {
            analytics.geoip_cache_dir = Some(files_dir.join(".geoip"));
        }
        Ok(build_struct! { Config {
            database_url: env::var("DATABASE_URL").context("DATABASE_URL is required")?,
            redis_url: non_empty_env("REDIS_URL").filter(|v| !v.eq_ignore_ascii_case("none") && !v.eq_ignore_ascii_case("memory")),
            jwt_secret, port: parse_num_env("PORT", "8091")?, seed_demo: seed_demo_setting(&app_env, rv("SEED_DEMO").as_deref())? || demo_sandbox_mode,
            demo_sandbox_mode, demo_reset_interval_hours,
            files_dir,
            web_client_dir: non_empty_env("WEB_CLIENT_DIR").map(PathBuf::from),
            s3, cn_route_secret, cn_s3, oauth: OAuthConfig::from_env(),
            db_max_connections: parse_num_env("DATABASE_MAX_CONNECTIONS", "30")?, app_base_url, app_base_url_explicit,
            public_api_base_url,
            trust_proxy_headers, trusted_proxy_cidrs,
            app_env, mail_transport, mail_from, admin_bind: resolve_admin_bind(rv("OARCHAT_ADMIN_BIND").as_deref()),
            metrics_bearer_token: non_empty_env("METRICS_BEARER_TOKEN"),
            config_master_key, admin_bootstrap_email: non_empty_env("ADMIN_BOOTSTRAP_EMAIL"),
            admin_bootstrap_password: rv("ADMIN_BOOTSTRAP_PASSWORD").filter(|v| !v.trim().is_empty()),
            admin_bootstrap_name: non_empty_env("ADMIN_BOOTSTRAP_NAME").unwrap_or_else(|| "Official Super Admin".into()),
            billing_seed: load_waffo_billing_seed_from_env()?,
            analytics,
        } })
    }
}

fn resolve_mail_config(
    app_env: &str,
    resend_api_key: Option<&str>,
    resend_api_url: Option<&str>,
    mail_webhook_url: Option<&str>,
    mail_from: Option<&str>,
) -> Result<(MailTransport, String)> {
    let (key, hook, from) = (
        non_empty_str(resend_api_key),
        non_empty_str(mail_webhook_url),
        non_empty_str(mail_from),
    );
    ensure_all! { !(key.is_some() && hook.is_some()) => ("configure only one of RESEND_API_KEY or MAIL_WEBHOOK_URL"); }
    if let Some(api_key) = key {
        let api_url = non_empty_str(resend_api_url).map_or_else(
            || Ok(RESEND_API_URL.into()),
            |u| validate_base_url(u, "RESEND_API_URL", app_env),
        )?;
        return Ok((
            MailTransport::Resend {
                api_key: api_key.into(),
                api_url,
            },
            validate_resend_from(from)?,
        ));
    }
    let resolved_from = from.unwrap_or(DEFAULT_MAIL_FROM).to_owned();
    if let Some(url) = hook {
        let valid_url = validate_base_url(url, "MAIL_WEBHOOK_URL", app_env)?;
        return Ok((MailTransport::Webhook { url: valid_url }, resolved_from));
    }
    ensure_all! { !is_deployed_env(app_env) => ("RESEND_API_KEY (or MAIL_WEBHOOK_URL) is required when APP_ENV is production or staging"); }
    Ok((MailTransport::Log, resolved_from))
}

pub(crate) fn validate_resend_from(value: Option<&str>) -> Result<String> {
    let raw = value.context("MAIL_FROM is required when RESEND_API_KEY is configured (e.g. \"OarChat <noreply@mail.example.com>\" or \"onboarding@resend.dev\")")?;
    ensure_all! { !raw.chars().any(char::is_control) => ("MAIL_FROM must not contain control characters"); }
    let addr = if let Some(rest) = raw.strip_suffix('>') {
        let (_, inner) = rest
            .rsplit_once('<')
            .context("MAIL_FROM has an invalid display-name address format")?;
        ensure_all! { !inner.contains(['<', '>']) => ("MAIL_FROM has an invalid display-name address format"); }
        inner.trim()
    } else {
        ensure_all! { !raw.contains(['<', '>']) => ("MAIL_FROM has an invalid address format"); }
        raw
    };
    let mut parts = addr.split('@');
    let (Some(local), Some(domain), None) = (parts.next(), parts.next(), parts.next()) else {
        bail!("MAIL_FROM must contain a valid sender email address");
    };
    let d = domain.to_ascii_lowercase();
    ensure_all! {
        !local.is_empty() && !domain.is_empty() && !local.chars().any(char::is_whitespace) && !domain.chars().any(char::is_whitespace) => ("MAIL_FROM must contain a valid sender email address");
        d != "localhost" && d.contains('.') && !d.starts_with('.') && !d.ends_with('.') => ("MAIL_FROM must use a valid non-localhost domain when RESEND_API_KEY is configured");
    }
    Ok(raw.to_owned())
}

fn resolve_app_base_url(app_env: &str, value: Option<&str>) -> Result<String> {
    let raw = match non_empty_str(value) {
        Some(v) => v,
        None if is_deployed_env(app_env) => bail!(
            "APP_BASE_URL is required when APP_ENV is production or staging and must point to the client reset/verify landing page"
        ),
        None => "http://127.0.0.1:8091",
    };
    validate_base_url(raw, "APP_BASE_URL", app_env)
}

pub(crate) fn validate_base_url(raw: &str, setting: &str, app_env: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(raw)
        .with_context(|| format!("{setting} must be a valid absolute URL"))?;
    let auth = raw
        .split_once("://")
        .filter(|(s, _)| s.eq_ignore_ascii_case(parsed.scheme()))
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .unwrap_or_default();
    let host = parsed
        .host_str()
        .filter(|h| !h.is_empty())
        .with_context(|| format!("{setting} must include a host"))?;
    let h = host.trim_matches(['[', ']']).to_ascii_lowercase();
    ensure_all! {
        matches!(parsed.scheme(), "http" | "https") => ("{setting} must use http or https");
        !(is_deployed_env(app_env) && parsed.scheme() != "https") => ("{setting} must use https in production/staging");
        !auth.is_empty() && !auth.bytes().any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'\\') => ("{setting} must include a valid URL authority");
        parsed.username().is_empty() && parsed.password().is_none() => ("{setting} must not contain credentials");
        parsed.query().is_none() && parsed.fragment().is_none() => ("{setting} must not contain a query or fragment");
        !(is_deployed_env(app_env) && (matches!(h.as_str(), "localhost" | "0.0.0.0" | "::1") || h.starts_with("127."))) => ("{setting} must not be a loopback address in production/staging");
    }
    Ok(parsed.as_str().trim_end_matches('/').to_string())
}

fn seed_demo_setting(app_env: &str, value: Option<&str>) -> Result<bool> {
    let enabled = matches!(value, Some("1" | "true" | "TRUE"));
    ensure_all! { !(is_deployed_env(app_env) && enabled) => ("SEED_DEMO must not be enabled when APP_ENV is production or staging"); }
    Ok(enabled)
}

pub fn is_acceptable_jwt_secret(secret: &str) -> bool {
    let n = secret.trim().to_ascii_lowercase();
    secret.len() >= 32
        && !n.is_empty()
        && n != "secret"
        && !["change-me", "replace-", "dev-only"]
            .iter()
            .any(|p| n.contains(p))
}

pub fn derive_config_master_key(
    explicit: Option<&str>,
    fallback_jwt_secret: &str,
) -> Result<[u8; 32]> {
    let material = match non_empty_str(explicit) {
        Some(raw) => {
            ensure_all! { is_acceptable_jwt_secret(raw) => ("CONFIG_MASTER_KEY must be at least 32 characters and must not be a placeholder value"); }
            raw
        }
        None => fallback_jwt_secret,
    };
    let mut hasher = Sha256::new();
    hasher.update(b"oarchat-platform-settings-aes256gcm-v1:");
    hasher.update(material.as_bytes());
    Ok(hasher.finalize().into())
}

pub fn resolve_admin_bind(raw: Option<&str>) -> Option<String> {
    match raw.map(str::trim) {
        None | Some("") => Some("127.0.0.1:9091".into()),
        Some(v) if v.eq_ignore_ascii_case("none") || v.eq_ignore_ascii_case("off") || v == "0" => {
            None
        }
        Some(v) => Some(v.into()),
    }
}

fn load_waffo_billing_seed_from_env() -> Result<Option<WaffoBillingSeed>> {
    let es = |k| non_empty_env(k).unwrap_or_default();
    let (merchant_id, store_id) = (
        non_empty_env("WAFFO_MERCHANT_ID"),
        non_empty_env("WAFFO_STORE_ID"),
    );
    let private_key = match non_empty_env("WAFFO_PRIVATE_KEY") {
        Some(pk) => Some(pk),
        None => non_empty_env("WAFFO_PRIVATE_KEY_FILE")
            .map(|p| {
                std::fs::read_to_string(&p)
                    .with_context(|| format!("failed to read WAFFO_PRIVATE_KEY_FILE `{p}`"))
            })
            .transpose()?
            .and_then(|s| non_empty_str(Some(&s)).map(str::to_owned)),
    };
    if merchant_id.is_none() && store_id.is_none() && private_key.is_none() {
        return Ok(None);
    }
    let enabled = match non_empty_env("WAFFO_ENABLED").as_deref() {
        Some("0" | "false" | "FALSE") => false,
        Some("1" | "true" | "TRUE") => true,
        _ => merchant_id.is_some() && store_id.is_some() && private_key.is_some(),
    };
    Ok(Some(WaffoBillingSeed {
        config: build_struct! { BillingDomainConfig {
            enabled, provider: "waffo".into(),
            environment: non_empty_env("WAFFO_ENV").map(|s| s.to_ascii_lowercase()).filter(|s| matches!(s.as_str(), "test" | "prod")).unwrap_or_else(|| "test".into()),
            api_base_url: non_empty_env("WAFFO_API_BASE_URL").unwrap_or_else(|| "https://api.waffo.ai".into()),
            merchant_id: merchant_id.unwrap_or_default(), store_id: store_id.unwrap_or_default(),
            currency: non_empty_env("WAFFO_CURRENCY").unwrap_or_else(|| "USD".into()).to_ascii_uppercase(),
            team_monthly_product_id: es("WAFFO_TEAM_MONTHLY_PRODUCT_ID"), team_yearly_product_id: es("WAFFO_TEAM_YEARLY_PRODUCT_ID"),
            team_founding_yearly_product_id: es("WAFFO_TEAM_FOUNDING_YEARLY_PRODUCT_ID"),
            business_monthly_product_id: es("WAFFO_BUSINESS_MONTHLY_PRODUCT_ID"), business_yearly_product_id: es("WAFFO_BUSINESS_YEARLY_PRODUCT_ID"),
            storage_pack_100gb_product_id: es("WAFFO_STORAGE_100GB_PRODUCT_ID"),
            storage_pack_100gb_yearly_product_id: es("WAFFO_STORAGE_100GB_YEARLY_PRODUCT_ID"),
            storage_pack_500gb_monthly_product_id: es("WAFFO_STORAGE_500GB_MONTHLY_PRODUCT_ID"),
            push_relay_monthly_product_id: es("WAFFO_PUSH_RELAY_MONTHLY_PRODUCT_ID"),
            push_relay_yearly_product_id: es("WAFFO_PUSH_RELAY_YEARLY_PRODUCT_ID"),
            self_hosted_pro_monthly_product_id: es("WAFFO_SELF_HOSTED_PRO_MONTHLY_PRODUCT_ID"),
            self_hosted_pro_yearly_product_id: es("WAFFO_SELF_HOSTED_PRO_YEARLY_PRODUCT_ID"),
            self_hosted_business_yearly_product_id: es("WAFFO_SELF_HOSTED_BUSINESS_YEARLY_PRODUCT_ID"),
            founding_coupon_id: es("WAFFO_FOUNDING_COUPON_ID"),
            founding_yearly_coupon_id: es("WAFFO_FOUNDING_YEARLY_COUPON_ID"),
            founding_lock_cap: non_empty_env("WAFFO_FOUNDING_LOCK_CAP").and_then(|v| v.parse::<i64>().ok()).unwrap_or(100).clamp(0, 100_000),
            extra_storage_pack_gb: 100, webhook_public_key: es("WAFFO_WEBHOOK_PUBLIC_KEY"),
            local_webhook_public_key: es("WAFFO_LOCAL_WEBHOOK_PUBLIC_KEY"), checkout_success_url: es("WAFFO_CHECKOUT_SUCCESS_URL"),
        } },
        private_key,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_missing_short_and_placeholder_secrets() {
        assert!(!is_acceptable_jwt_secret(""));
        assert!(!is_acceptable_jwt_secret("short-secret"));
        assert!(!is_acceptable_jwt_secret("dev-only-change-me"));
        assert!(!is_acceptable_jwt_secret(
            "replace-with-a-long-random-secret"
        ));
        assert!(is_acceptable_jwt_secret(
            "5d9fad840274762a0719b0d6974f16e50580234e0ea064759c4cc34d1ea1ec4f"
        ));
    }

    #[test]
    fn production_requires_mail_delivery() {
        assert!(resolve_mail_config("production", None, None, None, None).is_err());
        assert!(resolve_mail_config("production", Some(" "), None, Some(" "), None).is_err());

        assert_eq!(
            resolve_mail_config("development", None, None, None, None).unwrap(),
            (MailTransport::Log, "oarchat@localhost".to_owned())
        );

        assert_eq!(
            resolve_mail_config(
                "production",
                Some(" re_live_123 "),
                None,
                None,
                Some(" OarChat <noreply@mail.example.com> ")
            )
            .unwrap(),
            (
                MailTransport::Resend {
                    api_key: "re_live_123".to_owned(),
                    api_url: RESEND_API_URL.to_owned(),
                },
                "OarChat <noreply@mail.example.com>".to_owned(),
            )
        );

        assert_eq!(
            resolve_mail_config(
                "development",
                Some("re_test_123"),
                Some("http://127.0.0.1:9000/emails/"),
                None,
                Some("onboarding@resend.dev")
            )
            .unwrap(),
            (
                MailTransport::Resend {
                    api_key: "re_test_123".to_owned(),
                    api_url: "http://127.0.0.1:9000/emails".to_owned(),
                },
                "onboarding@resend.dev".to_owned(),
            )
        );

        assert_eq!(
            resolve_mail_config(
                "production",
                None,
                None,
                Some(" https://mail.example.com/send "),
                None
            )
            .unwrap(),
            (
                MailTransport::Webhook {
                    url: "https://mail.example.com/send".to_owned(),
                },
                "oarchat@localhost".to_owned(),
            )
        );

        // Reject configuring both providers at once.
        assert!(
            resolve_mail_config(
                "production",
                Some("re_live_123"),
                None,
                Some("https://mail.example.com/send"),
                Some("noreply@mail.example.com"),
            )
            .is_err()
        );

        // Resend requires an explicit non-localhost MAIL_FROM.
        assert!(resolve_mail_config("production", Some("re_live_123"), None, None, None).is_err());
        assert!(
            resolve_mail_config(
                "production",
                Some("re_live_123"),
                None,
                None,
                Some("oarchat@localhost"),
            )
            .is_err()
        );
        assert!(
            resolve_mail_config(
                "production",
                Some("re_live_123"),
                None,
                None,
                Some("OarChat <oarchat@localhost>"),
            )
            .is_err()
        );
        assert!(
            resolve_mail_config(
                "production",
                Some("re_live_123"),
                Some("http://127.0.0.1:9000/emails"),
                None,
                Some("noreply@mail.example.com"),
            )
            .is_err()
        );
    }

    #[test]
    fn app_base_url_is_required_and_non_loopback_in_production() {
        assert!(resolve_app_base_url("production", None).is_err());
        assert!(resolve_app_base_url("production", Some("http://127.0.0.1:8091")).is_err());
        assert!(resolve_app_base_url("production", Some("http://localhost:8091")).is_err());
        assert!(
            resolve_app_base_url("production", Some("http://chat.example.com")).is_err(),
            "production must reject plain HTTP public APP_BASE_URL"
        );
        assert!(
            validate_base_url(
                "http://api.example.com",
                "PUBLIC_API_BASE_URL",
                "production"
            )
            .is_err(),
            "production must reject plain HTTP PUBLIC_API_BASE_URL"
        );
        assert!(
            resolve_mail_config(
                "production",
                None,
                None,
                Some("http://mail.example.com/send"),
                None
            )
            .is_err(),
            "production must reject plain HTTP MAIL_WEBHOOK_URL"
        );
        assert_eq!(
            resolve_app_base_url("production", Some("https://app.example.com/")).unwrap(),
            "https://app.example.com"
        );
        assert_eq!(
            resolve_app_base_url("development", None).unwrap(),
            "http://127.0.0.1:8091"
        );
        assert_eq!(
            resolve_app_base_url("development", Some("http://chat.local:8091")).unwrap(),
            "http://chat.local:8091"
        );
        assert!(resolve_app_base_url("production", Some("http:///reset")).is_err());
        assert!(resolve_app_base_url("production", Some("http://?next=1")).is_err());
        assert!(resolve_app_base_url("production", Some("http://\t/reset")).is_err());
        assert!(resolve_app_base_url("development", Some("http://\t/reset")).is_err());
        assert!(
            resolve_app_base_url("production", Some("https://app.example.com\\reset")).is_err()
        );
        assert!(
            resolve_app_base_url("production", Some("https://app.example.com?next=1")).is_err()
        );
        assert!(
            resolve_app_base_url("production", Some("https://app.example.com/#/reset")).is_err()
        );
        assert_eq!(
            resolve_app_base_url("production", Some("https://app.example.com/app/")).unwrap(),
            "https://app.example.com/app"
        );
    }

    #[test]
    fn demo_seed_requires_explicit_development_opt_in() {
        assert!(!seed_demo_setting("production", None).unwrap());
        assert!(!seed_demo_setting("staging", None).unwrap());
        assert!(!seed_demo_setting("development", None).unwrap());
        assert!(seed_demo_setting("development", Some("true")).unwrap());
        assert!(seed_demo_setting("production", Some("false")).is_ok());
        assert!(seed_demo_setting("staging", Some("false")).is_ok());
        assert!(seed_demo_setting("production", Some("true")).is_err());
        assert!(seed_demo_setting("staging", Some("true")).is_err());
    }

    #[test]
    fn trusted_proxy_cidrs_requires_explicit_config_in_deployed_envs() {
        assert!(
            parse_trusted_proxy_cidrs_for_env(None, false, "production")
                .unwrap()
                .is_empty()
        );
        assert!(
            parse_trusted_proxy_cidrs_for_env(None, true, "production").is_err(),
            "production must fail fast when TRUST_PROXY_HEADERS=true without TRUSTED_PROXY_CIDRS"
        );
        assert!(
            parse_trusted_proxy_cidrs_for_env(None, true, "staging").is_err(),
            "staging must fail fast when TRUST_PROXY_HEADERS=true without TRUSTED_PROXY_CIDRS"
        );
        assert_eq!(
            parse_trusted_proxy_cidrs_for_env(Some("172.18.0.1/32"), true, "production").unwrap(),
            vec!["172.18.0.1/32".to_string()]
        );
        assert_eq!(
            parse_trusted_proxy_cidrs_for_env(None, true, "development").unwrap(),
            default_trusted_proxy_cidrs()
        );
        // S7-3: overly broad supernet detection (< /16 IPv4 or < /24 non-CGNAT IPv4)
        for broad in [
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.168.0.0/16",
            "100.64.0.0/10",
            "10.20.0.0/20",
            "::/0",
        ] {
            let net = crate::dynamic_config::parse_cidr_or_ip(broad).unwrap();
            assert!(
                net.is_overly_broad_proxy_cidr(),
                "expected `{broad}` to trigger broad proxy CIDR warning"
            );
        }
        for narrow in [
            "127.0.0.1/32",
            "172.18.0.1/32",
            "172.30.240.0/28",
            "10.0.1.0/24",
            "100.64.1.0/16",
            "::1/128",
        ] {
            let net = crate::dynamic_config::parse_cidr_or_ip(narrow).unwrap();
            assert!(
                !net.is_overly_broad_proxy_cidr(),
                "expected `{narrow}` to be accepted without broad supernet warning"
            );
        }
    }

    #[test]
    fn staging_inherits_deployed_security_baseline() {
        assert!(is_deployed_env("staging"));
        assert!(is_deployed_env("production"));
        assert!(!is_deployed_env("development"));
        assert!(!is_deployed_env("test"));
        assert!(resolve_mail_config("staging", None, None, None, None).is_err());
        assert!(resolve_app_base_url("staging", None).is_err());
        assert!(resolve_app_base_url("staging", Some("http://127.0.0.1:8091")).is_err());
        assert!(resolve_app_base_url("staging", Some("http://localhost:8091")).is_err());
        assert!(
            resolve_app_base_url("staging", Some("http://staging.example.com")).is_err(),
            "staging must reject plain HTTP APP_BASE_URL"
        );
        assert!(
            validate_base_url(
                "http://staging-api.example.com",
                "PUBLIC_API_BASE_URL",
                "staging"
            )
            .is_err(),
            "staging must reject plain HTTP PUBLIC_API_BASE_URL"
        );
        assert_eq!(
            resolve_app_base_url("staging", Some("https://staging.example.com/")).unwrap(),
            "https://staging.example.com"
        );
    }

    #[test]
    fn debug_formatting_redacts_secrets_across_config_structs() {
        let cfg = Config {
            database_url: "postgres://user:super-secret-db-pass@db.internal:5432/oarchat"
                .to_string(),
            redis_url: Some("redis://:super-secret-redis-pass@redis.internal:6379".to_string()),
            jwt_secret: "super-secret-jwt-signing-key-value-1234567890".to_string(),
            port: 8091,
            seed_demo: false,
            demo_sandbox_mode: false,
            demo_reset_interval_hours: 4,
            files_dir: PathBuf::from(".data/files"),
            web_client_dir: None,
            s3: Some(S3Config {
                endpoint: "https://s3.example.com".to_string(),
                bucket: "oarchat".to_string(),
                region: "auto".to_string(),
                access_key_id: "AKIAEXAMPLE".to_string(),
                secret_access_key: "super-secret-s3-access-key".to_string(),
            }),
            cn_route_secret: Some("super-secret-cn-route-token".to_string()),
            cn_s3: Some(S3Config {
                endpoint: "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com".to_string(),
                bucket: "oarchat-1250000000".to_string(),
                region: "ap-guangzhou".to_string(),
                access_key_id: "AKIDCNEXAMPLE".to_string(),
                secret_access_key: "super-secret-cn-cos-key".to_string(),
            }),
            oauth: OAuthConfig {
                google: Some(crate::oauth::OAuthProviderConfig {
                    client_id: "google-client".to_string(),
                    client_secret: "super-secret-oauth-client-secret".to_string(),
                    authorize_url: "https://accounts.google.com/o/oauth2/v2/auth".to_string(),
                    token_url: "https://oauth2.googleapis.com/token".to_string(),
                    userinfo_url: "https://openidconnect.googleapis.com/v1/userinfo".to_string(),
                }),
            },
            db_max_connections: 30,
            app_base_url: "https://app.example.com".to_string(),
            app_base_url_explicit: true,
            public_api_base_url: Some("https://api.example.com".to_string()),
            trust_proxy_headers: false,
            trusted_proxy_cidrs: Vec::new(),
            app_env: "production".to_string(),
            mail_transport: MailTransport::Resend {
                api_key: "super-secret-resend-api-key".to_string(),
                api_url: RESEND_API_URL.to_string(),
            },
            mail_from: "oarchat@example.com".to_string(),
            admin_bind: Some("127.0.0.1:9091".to_string()),
            metrics_bearer_token: Some("super-secret-metrics-bearer-token".to_string()),
            config_master_key: [0x42; 32],
            admin_bootstrap_email: Some("admin@oarchat.com".to_string()),
            admin_bootstrap_password: Some("super-secret-admin-bootstrap-pass".to_string()),
            admin_bootstrap_name: "Official Super Admin".to_string(),
            billing_seed: Some(WaffoBillingSeed {
                config: BillingDomainConfig::default(),
                private_key: Some("super-secret-waffo-rsa-private-key".to_string()),
            }),
            analytics: crate::analytics::config::AnalyticsConfig::default(),
        };
        let rendered = format!("{cfg:?}");
        for secret in [
            "super-secret-db-pass",
            "super-secret-redis-pass",
            "super-secret-jwt-signing-key-value-1234567890",
            "super-secret-s3-access-key",
            "super-secret-cn-route-token",
            "super-secret-cn-cos-key",
            "super-secret-oauth-client-secret",
            "super-secret-resend-api-key",
            "super-secret-metrics-bearer-token",
            "super-secret-admin-bootstrap-pass",
            "super-secret-waffo-rsa-private-key",
        ] {
            assert!(
                !rendered.contains(secret),
                "Debug output leaked secret `{secret}`: {rendered}"
            );
        }
        assert!(rendered.contains("[REDACTED]"));
    }

    #[test]
    fn parse_app_env_rejects_typos_and_case_variants() {
        assert_eq!(parse_app_env(None).unwrap(), "production");
        for valid in ["development", "test", "staging", "production"] {
            assert_eq!(parse_app_env(Some(valid)).unwrap(), valid);
        }
        for invalid in [
            "",
            " ",
            "prod",
            "PRODUCTION",
            "Production",
            "production ",
            "dev",
        ] {
            assert!(
                parse_app_env(Some(invalid)).is_err(),
                "APP_ENV `{invalid}` must be rejected at startup"
            );
        }
    }

    #[test]
    fn validate_base_url_rejects_plain_http_in_prod() {
        assert!(
            validate_base_url("http://chat.example.com", "APP_BASE_URL", "production").is_err()
        );
        assert!(
            validate_base_url(
                "http://demo.127.0.0.1.sslip.io",
                "APP_BASE_URL",
                "production"
            )
            .is_err()
        );
        assert_eq!(
            validate_base_url("https://chat.example.com/", "APP_BASE_URL", "production").unwrap(),
            "https://chat.example.com"
        );
    }
}
