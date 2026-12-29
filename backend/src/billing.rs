use crate::db;
use crate::dynamic_config::{BillingDomainConfig, PlansDomainConfig};
use crate::error::{ApiError, ApiResult};
use anyhow::{anyhow, ensure};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use ring::rand::SystemRandom;
use ring::signature::{
    RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_SHA256, RsaKeyPair, UnparsedPublicKey,
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::sync::Arc;
use uuid::Uuid;

pub const WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY: &str = "MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEAxnmRY6yMMA3lVqmAU6ZGb1sjL/+r/z6E+ZjkXaDAKiqOhk9rpazni0bNsGXwmftTPk9jy2wn+j6JHODD/WH/SCnSfvKkLIjy4Hk7BuCgB174C0ydan7J+KgXLkOwgCAxxB68t2tezldwo74ZpXgnF49opzMvQ9prEwIAWOE+kV9iK6gx/AckSMtHIHpUesoPDkldpmFHlB2qpf1vsFTZ5kD6DmGl+2GIVK01aChy2lk8pLv0yUMu18v44sLkO5M44TkGPJD9qG09wrvVG2wpOTVCn1n5pP8P+HRLcgzbUB3OlZVfdFurn6EZwtyL4ZD9kdkQ4EZE/9inKcp3c1h4xwIDAQAB";
const WEBHOOK_TIMESTAMP_TOLERANCE_MS: i64 = 45 * 60 * 1000;
const FOUNDING_LOCK_ADVISORY_KEY: i64 = 7_041_100;
const MAX_ACTIVE_FOUNDING_RESERVATIONS_PER_USER: i64 = 1;
const FOUNDING_RESERVATION_TTL_MINUTES: i64 = 30;
const MAX_CONCURRENT_WAFFO_API_CALLS: usize = 8;
const MAX_CONCURRENT_WEBHOOK_LIVE_KEY_READS: usize = 4;
pub const BYTES_PER_MIB: i64 = 1024 * 1024;
pub const BYTES_PER_GIB: i64 = 1024 * 1024 * 1024;
pub const MAX_EXTRA_STORAGE_PACKS: i32 = 50;
pub use oarchat_protocol::billing::*;

fn shared_waffo_api_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    static SEM: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| {
        Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_WAFFO_API_CALLS))
    });
    &SEM
}

fn shared_webhook_live_key_semaphore() -> &'static Arc<tokio::sync::Semaphore> {
    static SEM: std::sync::LazyLock<Arc<tokio::sync::Semaphore>> = std::sync::LazyLock::new(|| {
        Arc::new(tokio::sync::Semaphore::new(
            MAX_CONCURRENT_WEBHOOK_LIVE_KEY_READS,
        ))
    });
    &SEM
}

type PgTx<'a> = Transaction<'a, Postgres>;
type PlanClass = (&'static str, &'static str, &'static str, i32);

macro_rules! q_exec { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.execute($ex).await }; }
macro_rules! q_opt  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_optional($ex).await }; }
macro_rules! q_all  { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query($sql)$(.bind($a))*.fetch_all($ex).await }; }
macro_rules! sc_one { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_one($ex).await }; }
macro_rules! sc_opt { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_optional($ex).await }; }
macro_rules! sc_all { ($ex:expr, $sql:expr $(, $a:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($a))*.fetch_all($ex).await }; }

macro_rules! mk { (=> $ty:ident { $($f:ident $(: $v:expr)?),* $(,)? }) => { $ty { $($f $(: $v)?,)* } }; }
macro_rules! bail_api {
    (bad $code:literal, $msg:expr) => {
        return Err(ApiError::bad_request($code, $msg))
    };
    (conflict $code:literal, $msg:expr) => {
        return Err(ApiError::conflict($code, $msg))
    };
    (unavail $code:literal, $msg:expr, $secs:expr) => {
        return Err(ApiError::service_unavailable($code, $msg, $secs))
    };
}
macro_rules! from_row {
    ($r:expr => $ty:ident { $($f:ident $(: $col:literal)?),* $(,)? }) => { $ty { $($f: from_row!(@g $r, $f $(, $col)?),)* } };
    (@g $r:expr, $f:ident) => { $r.get(stringify!($f)) };
    (@g $r:expr, $f:ident, $col:literal) => { $r.get($col) };
}
macro_rules! row_tuple { ($r:expr => $($col:literal : $ty:ty),+ $(,)?) => { ( $($r.get::<$ty, _>($col)),+ ) }; }
macro_rules! struct_defs {
    ($($(#[$m:meta])* $vis:vis struct $name:ident $(<$lt:lifetime>)? { $($fvis:vis $f:ident : $ty:ty),* $(,)? })*) => {
        $($(#[$m])* $vis struct $name $(<$lt>)? { $($fvis $f: $ty,)* })*
    };
}
macro_rules! fn_defs {
    ($($(#[$m:meta])* $vis:vis fn $name:ident $(<$lt:lifetime>)? ($($args:tt)*) $(-> $ret:ty)? => $body:block)*) => {
        $($(#[$m])* $vis fn $name $(<$lt>)? ($($args)*) $(-> $ret)? $body)*
    };
}
macro_rules! async_fn_defs {
    ($($(#[$m:meta])* $vis:vis fn $name:ident $(<$lt:lifetime>)? ($($args:tt)*) $(-> $ret:ty)? => $body:block)*) => {
        $($(#[$m])* $vis async fn $name $(<$lt>)? ($($args)*) $(-> $ret)? $body)*
    };
}

struct_defs! {
    #[derive(Clone)]
    pub struct WaffoClient { http: reqwest::Client, api_base_url: String, allow_loopback: bool, merchant_id: String, environment: String, key_pair: Arc<RsaKeyPair> }
    struct OfferMeta<'a> { code: &'static str, kind: &'static str, tier: &'static str, period: &'static str, price: &'static str, mo: &'static str, founding: bool, packs: i32, label: &'static str, pid: &'a str }
    struct ResolvedOffer { kind: &'static str, target_plan_tier: &'static str, billing_period: &'static str, product_id: String, coupon_id: Option<String>, founding_lock: bool, storage_packs: i32 }
    #[derive(Debug, Clone)]
    struct ResolvedSubscriptionContext { workspace_id: Uuid, checkout_session_id: Option<Uuid>, kind: String, plan_tier: String, billing_period: String, founding_lock: bool, storage_packs: i32, waffo_product_id: Option<String>, buyer_identity: Option<String> }
}

enum CheckoutPrep {
    Reuse(String, String, DateTime<Utc>, bool),
    New(Uuid, String, Option<String>, bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WebhookProcessOutcome {
    Processed {
        event_type: String,
        event_id: String,
        workspace_id: Option<Uuid>,
    },
    Duplicate {
        event_type: String,
        event_id: String,
    },
    Ignored {
        event_type: String,
        event_id: String,
    },
}

impl std::fmt::Debug for WaffoClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WaffoClient")
            .field("api_base_url", &self.api_base_url)
            .field("merchant_id", &self.merchant_id)
            .field("environment", &self.environment)
            .field("key_pair", &"[REDACTED]")
            .finish()
    }
}

fn_defs! {
    fn norm_env(e: &str) -> &'static str => { if e.eq_ignore_ascii_case("prod") { "prod" } else { "test" } }
    fn norm_period(s: Option<&str>) -> Option<&'static str> => { s.map(|v| if v.eq_ignore_ascii_case("yearly") { "yearly" } else { "monthly" }) }
    fn str_at<'a>(v: &'a Value, k: &str) -> Option<&'a str> => { v.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) }
    fn raw_str<'a>(v: &'a Value, k: &str) -> Option<&'a str> => { v.get(k).and_then(Value::as_str) }
    fn req_data_str<'a>(data: &'a Value, k: &str, msg: &'static str) -> ApiResult<&'a str> => { str_at(data, k).ok_or_else(|| ApiError::Internal(anyhow!(msg))) }
    fn parse_expires(data: &Value, fallback: Duration) -> DateTime<Utc> => {
        str_at(data, "expiresAt").and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map_or_else(|| Utc::now() + fallback, |dt| dt.with_timezone(&Utc))
    }

    fn decode_pem_or_raw_base64(raw: &str) -> anyhow::Result<Vec<u8>> => {
        let norm = raw.trim().replace("\\r\\n", "\n").replace("\\n", "\n").replace("\r\n", "\n");
        ensure!(!norm.is_empty(), "key material is empty");
        // Strip `-----BEGIN ...-----` / `-----END ...-----` headers even if a single-line HTML
        // `<input>` paste collapsed newlines into a single line.
        let mut stripped = String::with_capacity(norm.len());
        let mut rest = norm.as_str();
        while let Some(start) = rest.find("-----") {
            stripped.push_str(&rest[..start]);
            let after = &rest[start + 5..];
            if let Some(end) = after.find("-----") {
                rest = &after[end + 5..];
            } else {
                rest = "";
                break;
            }
        }
        stripped.push_str(rest);
        let b64: String = stripped.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        ensure!(!b64.is_empty(), "key material contains no base64 payload");
        BASE64.decode(b64.as_bytes()).map_err(|e| anyhow!("invalid base64 key payload: {e}"))
    }

    pub fn parse_rsa_private_key(raw: &str) -> anyhow::Result<Arc<RsaKeyPair>> => {
        let der = decode_pem_or_raw_base64(raw)?;
        RsaKeyPair::from_pkcs8(&der).or_else(|_| RsaKeyPair::from_der(&der)).map(Arc::new).map_err(|_| anyhow!("failed to parse RSA private key as PKCS#8 or PKCS#1 DER"))
    }

    fn read_der_tlv(input: &[u8], expected_tag: u8) -> anyhow::Result<(&[u8], &[u8])> => {
        ensure!(input.len() >= 2, "truncated DER TLV");
        ensure!(input[0] == expected_tag, "unexpected DER tag 0x{:02x}, expected 0x{:02x}", input[0], expected_tag);
        let b1 = input[1];
        let (len, hdr) = if b1 & 0x80 == 0 {
            (usize::from(b1), 2usize)
        } else {
            let n = usize::from(b1 & 0x7f);
            ensure!((1..=4).contains(&n) && input.len() >= 2 + n, "invalid DER length octets");
            (input[2..2 + n].iter().fold(0usize, |acc, &b| (acc << 8) | usize::from(b)), 2 + n)
        };
        let end = hdr.checked_add(len).ok_or_else(|| anyhow!("DER length overflow"))?;
        ensure!(end <= input.len(), "DER element extends beyond input");
        Ok((&input[hdr..end], &input[end..]))
    }

    fn check_two_der_ints(seq: &[u8], err: &'static str) -> anyhow::Result<()> => {
        let (_, after_n) = read_der_tlv(seq, 0x02)?;
        let (_, after_e) = read_der_tlv(after_n, 0x02)?;
        ensure!(after_e.is_empty(), "{err}");
        Ok(())
    }

    pub fn parse_rsa_public_key_pkcs1(raw: &str) -> anyhow::Result<Vec<u8>> => {
        let der = decode_pem_or_raw_base64(raw)?;
        let (seq_body, trailing) = read_der_tlv(&der, 0x30)?;
        ensure!(trailing.is_empty(), "trailing bytes after DER public key");
        ensure!(!seq_body.is_empty(), "empty DER SEQUENCE");
        if seq_body[0] == 0x02 {
            check_two_der_ints(seq_body, "invalid PKCS#1 RSAPublicKey structure")?;
            return Ok(der);
        }
        let (_, after_alg) = read_der_tlv(seq_body, 0x30)?;
        let (bit_str, after_bits) = read_der_tlv(after_alg, 0x03)?;
        ensure!(after_bits.is_empty() && bit_str.len() >= 2 && bit_str[0] == 0x00, "invalid SubjectPublicKeyInfo BIT STRING");
        let pkcs1 = &bit_str[1..];
        let (inner_seq, inner_trailing) = read_der_tlv(pkcs1, 0x30)?;
        ensure!(inner_trailing.is_empty(), "invalid inner PKCS#1 RSAPublicKey");
        check_two_der_ints(inner_seq, "invalid inner PKCS#1 RSAPublicKey integers")?;
        Ok(pkcs1.to_vec())
    }

    pub fn sign_waffo_request(key_pair: &RsaKeyPair, method: &str, path: &str, timestamp: &str, body_bytes: &[u8]) -> anyhow::Result<String> => {
        let canonical = format!("{method}\n{path}\n{timestamp}\n{}", BASE64.encode(Sha256::digest(body_bytes)));
        let mut sig = vec![0u8; key_pair.public().modulus_len()];
        key_pair.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), canonical.as_bytes(), &mut sig).map_err(|_| anyhow!("RSA-SHA256 signing failed"))?;
        Ok(BASE64.encode(&sig))
    }

    fn parse_waffo_webhook_signature_header(signature_header: &str, now_ms: i64) -> Result<(&str, i64, Vec<u8>), &'static str> => {
        let (mut t_str, mut v1_str) = (None, None);
        for (k, v) in signature_header.split(',').filter_map(|p| p.split_once('=')) {
            match k.trim() {
                "t" => t_str = Some(v.trim()),
                "v1" => v1_str = Some(v.trim()),
                _ => {}
            }
        }
        let t_raw = t_str.filter(|s| !s.is_empty()).ok_or("missing_timestamp")?;
        let v1_raw = v1_str.filter(|s| !s.is_empty()).ok_or("missing_signature")?;
        let ts_ms: i64 = t_raw.parse().map_err(|_| "invalid_timestamp")?;
        if now_ms.saturating_sub(ts_ms).abs() > WEBHOOK_TIMESTAMP_TOLERANCE_MS {
            return Err("timestamp_out_of_window");
        }
        let sig_bytes = BASE64.decode(v1_raw.as_bytes()).map_err(|_| "invalid_signature_encoding")?;
        Ok((t_raw, ts_ms, sig_bytes))
    }

    pub fn verify_waffo_webhook_signature(raw_body: &[u8], signature_header: &str, public_key_pkcs1: &[u8], now_ms: i64) -> Result<i64, &'static str> => {
        let (t_raw, ts_ms, sig_bytes) = parse_waffo_webhook_signature_header(signature_header, now_ms)?;
        let signed = [t_raw.as_bytes(), b".", raw_body].concat();
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, public_key_pkcs1).verify(&signed, &sig_bytes).map_err(|_| "signature_mismatch")?;
        Ok(ts_ms)
    }

    fn apply_live_billing_overrides(base: &BillingDomainConfig, cfg_json: Option<&Value>) -> (BillingDomainConfig, String, String) => {
        let (expected_env, expected_store) = (norm_env(&base.environment), base.store_id.trim());
        let mut live_billing = base.clone();
        if let Some(obj) = cfg_json.and_then(Value::as_object) {
            if let Some(er) = obj.get("environment").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                live_billing.environment = norm_env(er).to_string();
            }
            if let Some(sr) = obj.get("store_id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
                live_billing.store_id = sr.to_string();
            }
            if let Some(pk) = obj.get("webhook_public_key").and_then(Value::as_str) {
                live_billing.webhook_public_key = pk.trim().to_string();
            }
            if let Some(lpk) = obj.get("local_webhook_public_key").and_then(Value::as_str) {
                live_billing.local_webhook_public_key = lpk.trim().to_string();
            }
        }
        if crate::config::is_deployed_env_from_process_env() {
            if let Ok(pinned_env) = std::env::var("WAFFO_ENVIRONMENT") {
                let norm = pinned_env.trim().to_ascii_lowercase();
                if matches!(norm.as_str(), "test" | "prod") {
                    live_billing.environment = norm;
                }
            }
            if let Ok(pinned_pk) = std::env::var("WAFFO_WEBHOOK_PUBLIC_KEY") {
                let trimmed = pinned_pk.trim();
                if !trimmed.is_empty() {
                    live_billing.webhook_public_key = trimmed.to_string();
                }
            }
        }
        let live_env = if live_billing.environment.trim().is_empty() {
            expected_env.to_string()
        } else {
            norm_env(&live_billing.environment).to_string()
        };
        let live_store = if live_billing.store_id.trim().is_empty() {
            expected_store.to_string()
        } else {
            live_billing.store_id.trim().to_string()
        };
        (live_billing, live_env, live_store)
    }

    pub fn webhook_verification_ready(cfg: &BillingDomainConfig) -> bool => {
        let raw = cfg.webhook_public_key.trim();
        if cfg.environment.eq_ignore_ascii_case("prod") {
            !raw.is_empty() && parse_rsa_public_key_pkcs1(raw).is_ok()
        } else {
            parse_rsa_public_key_pkcs1(if raw.is_empty() { WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY } else { raw }).is_ok()
        }
    }

    pub fn resolve_webhook_public_key_pkcs1(cfg: &BillingDomainConfig, use_local_key: bool) -> ApiResult<Vec<u8>> => {
        if use_local_key && cfg.environment.eq_ignore_ascii_case("prod") {
            tracing::warn!("rejected local CLI webhook verification in prod billing environment");
            return Err(ApiError::Forbidden);
        }
        let raw = if use_local_key {
            cfg.local_webhook_public_key.trim()
        } else if !cfg.webhook_public_key.trim().is_empty() {
            cfg.webhook_public_key.trim()
        } else if cfg.environment.eq_ignore_ascii_case("test") {
            WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY
        } else {
            ""
        };
        if raw.is_empty() {
            bail_api! { unavail "billing_webhook_key_missing", "尚未配置 Waffo Webhook 公钥", 30 };
        }
        parse_rsa_public_key_pkcs1(raw).map_err(|e| ApiError::Internal(anyhow!("configured Waffo webhook public key is invalid: {e}")))
    }

    fn build_authenticated_checkout_url(base_url: &str, environment: &str, token: &str) -> String => {
        let sep = if environment == "test" && !base_url.contains("test=true") {
            if base_url.contains('?') { "&test=true" } else { "?test=true" }
        } else {
            ""
        };
        format!("{base_url}{sep}#token={token}")
    }

    fn normalize_waffo_language(raw: Option<&str>) -> Option<&'static str> => {
        let s = raw?.trim().to_ascii_lowercase();
        [("zh-tw", "zh-Hant-TW"), ("zh-hant", "zh-Hant-TW"), ("zh-hk", "zh-Hant-HK"), ("zh", "zh-Hans"), ("en", "en"), ("ja", "ja-JP"), ("ko", "ko-KR")]
            .into_iter()
            .find_map(|(pfx, tag)| s.starts_with(pfx).then_some(tag))
    }

    fn parse_waffo_datetime(raw: Option<&str>) -> Option<DateTime<Utc>> => {
        let s = raw?.trim();
        (!s.is_empty()).then(|| {
            DateTime::parse_from_rfc3339(s).ok().map(|dt| dt.with_timezone(&Utc))
                .or_else(|| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok()?.and_hms_opt(0, 0, 0).map(|n| Utc.from_utc_datetime(&n)))
        })?
    }

    fn map_subscription_row(row: &PgRow) -> BillingSubscriptionDto => {
        from_row! { row => BillingSubscriptionDto {
            id, kind, plan_tier, billing_period, status, waffo_order_id,
            product_name: "waffo_product_name", currency, amount_display, founding_lock, storage_packs,
            current_period_start, current_period_end, canceled_at, pending_plan_tier, pending_plan_effective_at,
        } }
    }

    fn offer_catalog(b: &BillingDomainConfig) -> [OfferMeta<'_>; 14] => {
        let founding_yearly_pid = if !b.team_founding_yearly_product_id.trim().is_empty() {
            &b.team_founding_yearly_product_id
        } else {
            &b.team_yearly_product_id
        };
        [
            OfferMeta { code: "team_founding", kind: "plan", tier: "team", period: "monthly", price: "19.00", mo: "19.00", founding: true, packs: 0, label: "Cloud Team 创始月付", pid: &b.team_monthly_product_id },
            OfferMeta { code: "team_founding_yearly", kind: "plan", tier: "team", period: "yearly", price: "199.00", mo: "16.58", founding: true, packs: 0, label: "Cloud Team 创始年付", pid: founding_yearly_pid },
            OfferMeta { code: "team_monthly", kind: "plan", tier: "team", period: "monthly", price: "29.00", mo: "29.00", founding: false, packs: 0, label: "Cloud Team 月付", pid: &b.team_monthly_product_id },
            OfferMeta { code: "team_yearly", kind: "plan", tier: "team", period: "yearly", price: "288.00", mo: "24.00", founding: false, packs: 0, label: "Cloud Team 年付", pid: &b.team_yearly_product_id },
            OfferMeta { code: "business_monthly", kind: "plan", tier: "business", period: "monthly", price: "99.00", mo: "99.00", founding: false, packs: 0, label: "Cloud Business 月付", pid: &b.business_monthly_product_id },
            OfferMeta { code: "business_yearly", kind: "plan", tier: "business", period: "yearly", price: "948.00", mo: "79.00", founding: false, packs: 0, label: "Cloud Business 年付", pid: &b.business_yearly_product_id },
            OfferMeta { code: "storage_100gb_monthly", kind: "storage_addon", tier: "team", period: "monthly", price: "5.00", mo: "5.00", founding: false, packs: 1, label: "+100GB 存储扩展包（月付）", pid: &b.storage_pack_100gb_product_id },
            OfferMeta { code: "storage_100gb_yearly", kind: "storage_addon", tier: "team", period: "yearly", price: "50.00", mo: "4.17", founding: false, packs: 1, label: "+100GB 存储扩展包（年付）", pid: &b.storage_pack_100gb_yearly_product_id },
            OfferMeta { code: "storage_500gb_monthly", kind: "storage_addon", tier: "team", period: "monthly", price: "20.00", mo: "20.00", founding: false, packs: 5, label: "+500GB 存储扩展包（月付）", pid: &b.storage_pack_500gb_monthly_product_id },
            OfferMeta { code: "push_relay_monthly", kind: "self_hosted_license", tier: "push_relay_addon", period: "monthly", price: "9.00", mo: "9.00", founding: false, packs: 0, label: "自托管官方手机推送中继包（月付）", pid: &b.push_relay_monthly_product_id },
            OfferMeta { code: "push_relay_yearly", kind: "self_hosted_license", tier: "push_relay_addon", period: "yearly", price: "90.00", mo: "7.50", founding: false, packs: 0, label: "自托管官方手机推送中继包（年付）", pid: &b.push_relay_yearly_product_id },
            OfferMeta { code: "self_hosted_pro_monthly", kind: "self_hosted_license", tier: "self_hosted_pro", period: "monthly", price: "19.00", mo: "19.00", founding: false, packs: 0, label: "自托管商业授权 Pro（月付）", pid: &b.self_hosted_pro_monthly_product_id },
            OfferMeta { code: "self_hosted_pro_yearly", kind: "self_hosted_license", tier: "self_hosted_pro", period: "yearly", price: "199.00", mo: "16.58", founding: false, packs: 0, label: "自托管商业授权 Pro（年付）", pid: &b.self_hosted_pro_yearly_product_id },
            OfferMeta { code: "self_hosted_business_yearly", kind: "self_hosted_license", tier: "self_hosted_business", period: "yearly", price: "790.00", mo: "65.83", founding: false, packs: 0, label: "自托管商业授权 Business（年付）", pid: &b.self_hosted_business_yearly_product_id },
        ]
    }

    fn founding_yearly_offer_configured(b: &BillingDomainConfig) -> bool => {
        !b.team_founding_yearly_product_id.trim().is_empty()
            || (!b.team_yearly_product_id.trim().is_empty() && !b.founding_yearly_coupon_id.trim().is_empty())
    }

    fn resolve_offer(code: &str, cfg: &BillingDomainConfig) -> ApiResult<ResolvedOffer> => {
        let norm = code.trim().to_ascii_lowercase();
        let o = offer_catalog(cfg).into_iter().find(|o| o.code == norm).ok_or_else(|| ApiError::bad_request("invalid_plan_code", "不支持的套餐或扩展包编码"))?;
        let coupon_id = if o.code == "team_founding" {
            let c = cfg.founding_coupon_id.trim();
            if c.is_empty() { bail_api! { bad "founding_coupon_unconfigured", "尚未在官方后台配置创始锁价优惠券 ID" }; }
            Some(c.to_string())
        } else if o.code == "team_founding_yearly" {
            let has_dedicated_pid = !cfg.team_founding_yearly_product_id.trim().is_empty();
            let c = cfg.founding_yearly_coupon_id.trim();
            if has_dedicated_pid {
                (!c.is_empty()).then(|| c.to_string())
            } else if !c.is_empty() {
                Some(c.to_string())
            } else {
                bail_api! { bad "founding_coupon_unconfigured", "尚未在官方后台配置创始年付锁价优惠券 ID 或专属商品 ID" };
            }
        } else {
            None
        };
        let pid = o.pid.trim();
        if pid.is_empty() { bail_api! { bad "billing_product_unconfigured", format!("尚未在官方后台配置 {} 对应的 Waffo 商品 ID", o.label) }; }
        Ok(mk! { => ResolvedOffer { kind: o.kind, target_plan_tier: o.tier, billing_period: o.period, product_id: pid.into(), coupon_id, founding_lock: o.founding, storage_packs: o.packs } })
    }

    fn product_specs(b: &BillingDomainConfig) -> [(&str, PlanClass); 13] => {
        [
            (&b.team_founding_yearly_product_id, ("plan", "team", "yearly", 0)),
            (&b.team_monthly_product_id, ("plan", "team", "monthly", 0)),
            (&b.team_yearly_product_id, ("plan", "team", "yearly", 0)),
            (&b.business_monthly_product_id, ("plan", "business", "monthly", 0)),
            (&b.business_yearly_product_id, ("plan", "business", "yearly", 0)),
            (&b.storage_pack_100gb_product_id, ("storage_addon", "team", "monthly", 1)),
            (&b.storage_pack_100gb_yearly_product_id, ("storage_addon", "team", "yearly", 1)),
            (&b.storage_pack_500gb_monthly_product_id, ("storage_addon", "team", "monthly", 5)),
            (&b.push_relay_monthly_product_id, ("self_hosted_license", "push_relay_addon", "monthly", 0)),
            (&b.push_relay_yearly_product_id, ("self_hosted_license", "push_relay_addon", "yearly", 0)),
            (&b.self_hosted_pro_monthly_product_id, ("self_hosted_license", "self_hosted_pro", "monthly", 0)),
            (&b.self_hosted_pro_yearly_product_id, ("self_hosted_license", "self_hosted_pro", "yearly", 0)),
            (&b.self_hosted_business_yearly_product_id, ("self_hosted_license", "self_hosted_business", "yearly", 0)),
        ]
    }

    fn classify_configured_product(b: &BillingDomainConfig, product_id: &str) -> Option<PlanClass> => {
        let pid = product_id.trim();
        (!pid.is_empty()).then(|| product_specs(b).into_iter().find_map(|(cp, out)| (!cp.trim().is_empty() && pid == cp.trim()).then_some(out)))?
    }

    fn is_dedicated_founding_yearly_product(b: &BillingDomainConfig, product_id: &str) -> bool => {
        let dedicated = b.team_founding_yearly_product_id.trim();
        !dedicated.is_empty() && product_id.trim() == dedicated
    }

    fn configured_product_id_for_classification(b: &BillingDomainConfig, kind: &str, plan_tier: &str, billing_period: &str, storage_packs: i32) -> Option<String> => {
        let raw = match (kind, plan_tier, billing_period, storage_packs) {
            ("storage_addon", _, _, p) if p >= 5 => &b.storage_pack_500gb_monthly_product_id,
            ("storage_addon", _, "yearly", _) => &b.storage_pack_100gb_yearly_product_id,
            ("storage_addon", _, _, _) => &b.storage_pack_100gb_product_id,
            ("self_hosted_license", "push_relay_addon", "yearly", _) => &b.push_relay_yearly_product_id,
            ("self_hosted_license", "push_relay_addon", _, _) => &b.push_relay_monthly_product_id,
            ("self_hosted_license", "self_hosted_pro", "yearly", _) => &b.self_hosted_pro_yearly_product_id,
            ("self_hosted_license", "self_hosted_pro", _, _) => &b.self_hosted_pro_monthly_product_id,
            ("self_hosted_license", "self_hosted_business", _, _) => &b.self_hosted_business_yearly_product_id,
            ("plan", "team", "yearly", _) => &b.team_yearly_product_id,
            ("plan", "team", _, _) => &b.team_monthly_product_id,
            ("plan", "business", "yearly", _) => &b.business_yearly_product_id,
            ("plan", "business", _, _) => &b.business_monthly_product_id,
            _ => return None,
        }.trim();
        (!raw.is_empty()).then(|| raw.to_string())
    }

    fn meta_uuid(meta: Option<&Map<String, Value>>, key: &str) -> Option<Uuid> => {
        meta?.get(key)?.as_str().and_then(|s| Uuid::parse_str(s).ok())
    }

    fn classify_from_order_metadata(order_meta: Option<&Map<String, Value>>, workspace_id: Uuid, webhook_period: Option<&'static str>) -> Option<PlanClass> => {
        let meta = order_meta?;
        if meta_uuid(Some(meta), "workspace_id")? != workspace_id { return None; }
        let period = webhook_period.or_else(|| norm_period(meta.get("billing_period").and_then(Value::as_str))).unwrap_or("monthly");
        let kind_str = meta.get("kind").and_then(Value::as_str).map(|s| s.trim().to_ascii_lowercase());
        if kind_str.as_deref() == Some("storage_addon") {
            let packs = meta.get("storage_packs").and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok())).unwrap_or(1).clamp(1, 100) as i32;
            return Some(("storage_addon", "team", period, packs));
        }
        if kind_str.as_deref() == Some("self_hosted_license") {
            let raw_tier = meta.get("plan_tier").and_then(Value::as_str)?.trim().to_ascii_lowercase();
            return match raw_tier.as_str() {
                "push_relay_addon" => Some(("self_hosted_license", "push_relay_addon", period, 0)),
                "self_hosted_pro" => Some(("self_hosted_license", "self_hosted_pro", period, 0)),
                "self_hosted_business" => Some(("self_hosted_license", "self_hosted_business", "yearly", 0)),
                _ => None,
            };
        }
        let tier = canonical_plan_tier(meta.get("plan_tier").and_then(Value::as_str)?);
        matches!(tier, "team" | "business").then_some(("plan", tier, period, 0))
    }

    fn classify_product_meta_plan(product_meta: Option<&Map<String, Value>>, webhook_period: Option<&'static str>) -> Option<PlanClass> => {
        let pm = product_meta?;
        let raw_tier = pm.get("plan_tier").and_then(Value::as_str)?.trim().to_ascii_lowercase();
        let period = webhook_period.or_else(|| norm_period(pm.get("billing_period").and_then(Value::as_str))).unwrap_or("monthly");
        match raw_tier.as_str() {
            "push_relay_addon" => return Some(("self_hosted_license", "push_relay_addon", period, 0)),
            "self_hosted_pro" => return Some(("self_hosted_license", "self_hosted_pro", period, 0)),
            "self_hosted_business" => return Some(("self_hosted_license", "self_hosted_business", "yearly", 0)),
            _ => {}
        }
        let tier = canonical_plan_tier(&raw_tier);
        matches!(tier, "team" | "business").then_some(("plan", tier, period, 0))
    }

    fn infer_plan_from_product_name(name: &str) -> Option<PlanClass> => {
        let l = name.to_ascii_lowercase();
        let period = if l.contains("year") || l.contains("annual") { "yearly" } else { "monthly" };
        if l.contains("push relay") || l.contains("push_relay") || l.contains("推送中继") {
            return Some(("self_hosted_license", "push_relay_addon", period, 0));
        }
        if l.contains("self-hosted") || l.contains("self_hosted") || l.contains("self hosted") || l.contains("license") {
            if l.contains("business") || l.contains("enterprise") {
                return Some(("self_hosted_license", "self_hosted_business", "yearly", 0));
            }
            if l.contains("pro") {
                return Some(("self_hosted_license", "self_hosted_pro", period, 0));
            }
        }
        if l.contains("500gb") { return Some(("storage_addon", "team", period, 5)); }
        if l.contains("storage") || l.contains("100gb") { return Some(("storage_addon", "team", period, 1)); }
        if l.contains("business") || l.contains("enterprise") { Some(("plan", "business", period, 0)) }
        else if l.contains("team") || l.contains("pro") { Some(("plan", "team", period, 0)) }
        else { None }
    }

    fn is_partial_non_revoking_refund(data: &Value) -> bool => {
        if raw_str(data, "orderStatus").is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "refunded" | "canceled")) {
            return false;
        }
        let money = |v: Option<&Value>| v.and_then(|x| x.as_f64().or_else(|| x.as_str()?.trim().parse().ok())).filter(|n| n.is_finite() && *n >= 0.0);
        let refunded = money(data.get("refundedAmount").or_else(|| data.get("amount")));
        let original = money(data.get("originalChargedAmount").or_else(|| data.get("originalPayment").and_then(|p| p.get("total"))).or_else(|| data.get("total")));
        matches!((refunded, original), (Some(r), Some(orig)) if orig > 0.0 && r + 0.005 < orig)
    }

    fn is_stale_sub_row(r: &PgRow, event_at: DateTime<Utc>, event_type: &str) -> bool => {
        let status = r.get::<String, _>("status");
        let last_event_at = r.get::<Option<DateTime<Utc>>, _>("last_event_at");
        is_stale_sub_state(
            &status,
            last_event_at,
            r.get::<Option<String>, _>("superseded_by_order_id").is_some(),
            event_at,
            event_type,
        )
    }

    fn is_stale_sub_state(
        status: &str,
        last_event_at: Option<DateTime<Utc>>,
        superseded: bool,
        event_at: DateTime<Utc>,
        event_type: &str,
    ) -> bool => {
        if status == "replaced" || superseded {
            return true;
        }
        if last_event_at.is_some_and(|prev| event_at < prev) {
            return true;
        }
        if status == "canceled" {
            // Allow a strictly newer reactivation/refund/chargeback event (`event_at > prev`)
            // to update a canceled subscription, while ignoring older/equal-timestamp events
            // and never downgrading `canceled` back into `canceling`/`past_due`.
            if last_event_at.is_some_and(|prev| event_at <= prev) {
                return true;
            }
            if matches!(
                event_type,
                "subscription.canceling"
                    | "subscription.past_due"
                    | "subscription.plan_change_scheduled"
            ) {
                return true;
            }
            return false;
        }
        false
    }
}

impl WaffoClient {
    fn_defs! {
        pub fn from_config(cfg: &BillingDomainConfig, private_key_raw: &str) -> anyhow::Result<Option<Self>> => {
            Self::from_config_for_env(cfg, private_key_raw, "development")
        }
        pub fn from_config_for_env(cfg: &BillingDomainConfig, private_key_raw: &str, app_env: &str) -> anyhow::Result<Option<Self>> => {
            let (merchant_id, key) = (cfg.merchant_id.trim(), private_key_raw.trim());
            if !cfg.enabled || merchant_id.is_empty() || key.is_empty() { return Ok(None); }
            let api_base_url = if cfg.api_base_url.trim().is_empty() { "https://api.waffo.ai".into() } else { cfg.api_base_url.trim().trim_end_matches('/').to_string() };
            let allow_loopback = !crate::config::is_deployed_env(app_env);
            let parsed = reqwest::Url::parse(&api_base_url)
                .map_err(|e| anyhow!("invalid Waffo api_base_url `{api_base_url}`: {e}"))?;
            crate::net_guard::ensure_ssrf_safe_url(&parsed, allow_loopback)
                .map_err(|e| anyhow!("Waffo api_base_url rejected: {e}"))?;
            Ok(Some(mk! { => Self {
                http: reqwest::Client::builder()
                    .timeout(std::time::Duration::from_secs(20))
                    .redirect(reqwest::redirect::Policy::none())
                    .no_proxy()
                    .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(app_env)))
                    .build()?,
                api_base_url, allow_loopback, merchant_id: merchant_id.into(), environment: norm_env(&cfg.environment).into(), key_pair: parse_rsa_private_key(key)?,
            } }))
        }
        pub fn environment(&self) -> &str => { &self.environment }
    }

    async_fn_defs! {
        fn post_signed(&self, path: &str, body: &Value, extra_env_header: bool) -> ApiResult<Value> => {
            let _permit = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                shared_waffo_api_semaphore().clone().acquire_owned(),
            )
            .await
            .map_err(|_| ApiError::service_unavailable("billing_busy", "支付服务当前请求繁忙，请稍后重试", 5))?
            .map_err(|_| ApiError::Internal(anyhow!("waffo api semaphore closed")))?;
            let target_url = format!("{}{path}", self.api_base_url);
            let parsed_url = reqwest::Url::parse(&target_url)
                .map_err(|e| ApiError::Internal(anyhow!("invalid Waffo request URL: {e}")))?;
            crate::net_guard::ensure_ssrf_safe_url(&parsed_url, self.allow_loopback)
                .map_err(|e| ApiError::service_unavailable("waffo_unreachable", format!("Waffo 端点被 SSRF 策略拦截：{e}"), 5))?;
            let body_bytes = serde_json::to_vec(body).map_err(|e| ApiError::Internal(anyhow!(e)))?;
            let ts = Utc::now().timestamp().to_string();
            let sig = sign_waffo_request(&self.key_pair, "POST", path, &ts, &body_bytes).map_err(ApiError::Internal)?;
            let mut req = self.http.post(parsed_url)
                .header("Content-Type", "application/json")
                .header("X-Merchant-Id", &self.merchant_id)
                .header("X-Timestamp", &ts)
                .header("X-Signature", &sig);
            if extra_env_header { req = req.header("X-Environment", &self.environment); }
            let resp = req.body(body_bytes).send().await.map_err(|e| ApiError::service_unavailable("waffo_unreachable", format!("连接 Waffo 支付服务失败：{e}"), 5))?;
            let status = resp.status();
            let raw_text = crate::net_guard::read_bounded_response_text(resp, 256 * 1024)
                .await
                .unwrap_or_default();
            let payload: Value = serde_json::from_str(&raw_text).unwrap_or_else(|_| json!({}));
            let first_err = payload.get("errors").and_then(Value::as_array).and_then(|a| a.first()).and_then(|e| raw_str(e, "message"));
            if !status.is_success() {
                let msg = first_err.unwrap_or("Waffo API 请求失败");
                tracing::warn!(status = %status, path, msg, "Waffo API returned non-2xx");
                bail_api! { bad "waffo_api_error", format!("Waffo 支付接口返回错误（HTTP {}）：{msg}", status.as_u16()) };
            }
            if let Some(err_msg) = first_err { bail_api! { bad "waffo_api_error", format!("Waffo 接口错误：{err_msg}") }; }
            Ok(payload)
        }

        fn post_data(&self, path: &str, body: &Value, extra_env: bool, missing_msg: &'static str) -> ApiResult<Value> => {
            self.post_signed(path, body, extra_env).await?.get("data").cloned().ok_or_else(|| ApiError::Internal(anyhow!(missing_msg)))
        }

        pub fn probe_store(&self, store_id: &str) -> ApiResult<WaffoProbeResult> => {
            let query = json!({ "query": "query($storeId: String!) { store(id: $storeId) { id name status slug subscriptionProducts { id } } }", "variables": { "storeId": store_id } });
            let resp = self.post_signed("/v1/graphql", &query, false).await?;
            let store = resp.get("data").and_then(|d| d.get("store")).filter(|v| !v.is_null()).ok_or_else(|| ApiError::bad_request("waffo_store_not_found", "未找到对应的 Waffo Store ID，请确认 Store ID 与环境匹配"))?;
            let s_or = |k, def| raw_str(store, k).unwrap_or(def).to_string();
            Ok(mk! { => WaffoProbeResult {
                store_id: s_or("id", store_id), store_name: s_or("name", ""), store_slug: s_or("slug", ""),
                store_status: s_or("status", "unknown"), environment: self.environment.clone(),
                subscription_product_count: store.get("subscriptionProducts").and_then(Value::as_array).map_or(0, Vec::len),
            } })
        }

        pub fn create_checkout_session(&self, body: &Value) -> ApiResult<(String, String, DateTime<Utc>)> => {
            let data = self.post_data("/v1/actions/checkout/create-session", body, false, "Waffo checkout response missing data").await?;
            Ok((
                req_data_str(&data, "sessionId", "Waffo response missing sessionId")?.into(),
                req_data_str(&data, "checkoutUrl", "Waffo response missing checkoutUrl")?.into(),
                parse_expires(&data, Duration::hours(24)),
            ))
        }

        pub fn issue_buyer_session_token(&self, store_id: &str, buyer_identity: &str) -> ApiResult<(String, DateTime<Utc>)> => {
            let data = self.post_data("/v1/actions/auth/issue-session-token", &json!({ "storeId": store_id, "buyerIdentity": buyer_identity }), true, "Waffo session token response missing data").await?;
            Ok((req_data_str(&data, "token", "Waffo response missing token")?.into(), parse_expires(&data, Duration::minutes(15))))
        }

        pub fn create_customer_portal_link(&self, store_id: &str, buyer_identity: &str) -> ApiResult<(String, DateTime<Utc>)> => {
            let data = self.post_data("/v1/actions/auth/issue-session-token", &json!({ "storeId": store_id, "buyerIdentity": buyer_identity, "purpose": "portal" }), false, "Waffo portal response missing data").await?;
            let (tok, base) = (req_data_str(&data, "token", "Waffo portal missing token")?, req_data_str(&data, "portalUrl", "Waffo portal missing portalUrl")?);
            Ok((format!("{base}#token={tok}"), parse_expires(&data, Duration::minutes(15))))
        }
    }
}

/// Whether a checkout session with expiry `exp` had already expired when the (signed) webhook
/// event occurred. Uses the event time rather than processing time so late or retried deliveries
/// for checkouts paid before expiry are honored; clamps to `now` so a future-dated event (clock
/// skew) can never expire a session earlier than wall-clock time would.
fn checkout_expired_at(exp: DateTime<Utc>, event_at: DateTime<Utc>) -> bool {
    exp <= event_at.min(Utc::now())
}

struct_defs! {
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct EffectiveWorkspaceQuota {
        pub effective_tier: String,
        pub seat_limit: Option<i32>,
        pub base_storage_quota_bytes: i64,
        pub storage_quota_bytes: i64,
        pub max_upload_bytes: i64,
        pub webhook_limit: i32,
    }
    #[derive(Debug, Clone, Default, PartialEq, Eq)]
    pub struct BillingLifecycleSweepOutcome {
        pub trials_frozen: usize,
        pub grace_frozen: usize,
        pub cleanup_warned: usize,
        pub storages_cleaned: usize,
        pub files_queued_for_deletion: usize,
    }
}

pub fn err_workspace_read_only_frozen() -> ApiError {
    ApiError::forbidden(
        "workspace_read_only_frozen",
        "当前工作区已进入只读冻结状态，暂无法发送或修改内容；你仍可浏览历史消息与导出数据，管理员可升级套餐立即恢复写入。",
    )
}

pub fn normalize_lifecycle_status(raw: Option<&str>) -> &'static str {
    match raw.map(str::trim).unwrap_or("active") {
        "trialing" => "trialing",
        "grace_period" => "grace_period",
        "read_only_frozen" => "read_only_frozen",
        "sponsored" => "sponsored",
        _ => "active",
    }
}

#[allow(clippy::too_many_arguments)]
pub fn effective_workspace_quota_limits(
    raw_plan_tier: &str,
    lifecycle_status: &str,
    plans: &PlansDomainConfig,
    seat_ov: Option<i32>,
    storage_ov: Option<i64>,
    upload_ov: Option<i64>,
    webhook_ov: Option<i32>,
    extra_storage_packs: i32,
    extra_pack_gb: i64,
    global_max_file_bytes: i64,
) -> EffectiveWorkspaceQuota {
    let lifecycle = normalize_lifecycle_status(Some(lifecycle_status));
    if plans.self_hosted_unrestricted && lifecycle != "read_only_frozen" {
        let tpl = plans.tier("official");
        let base_storage_quota_bytes = storage_ov.unwrap_or(tpl.storage_gb * BYTES_PER_GIB);
        let max_upload_bytes = upload_ov
            .unwrap_or(global_max_file_bytes)
            .min(global_max_file_bytes);
        let webhook_limit = webhook_ov.unwrap_or(tpl.webhooks).max(0);
        return EffectiveWorkspaceQuota {
            effective_tier: "official".to_string(),
            seat_limit: seat_ov,
            base_storage_quota_bytes,
            storage_quota_bytes: base_storage_quota_bytes,
            max_upload_bytes,
            webhook_limit,
        };
    }
    let effective_tier = match lifecycle {
        "trialing" => "team",
        "sponsored" => {
            if plan_tier_rank(raw_plan_tier) >= 1 {
                raw_plan_tier
            } else {
                "team"
            }
        }
        _ => raw_plan_tier,
    };
    let tpl = plans.tier(effective_tier);
    let seat_limit = seat_ov.or(tpl.seats);
    let base_storage_quota_bytes = storage_ov.unwrap_or_else(|| {
        if lifecycle == "trialing" {
            plans.trial_storage_gb.clamp(1, 50_000) * BYTES_PER_GIB
        } else {
            tpl.storage_gb * BYTES_PER_GIB
        }
    });
    let pack_gb = extra_pack_gb.clamp(1, 10_000);
    let storage_quota_bytes = base_storage_quota_bytes.saturating_add(
        i64::from(extra_storage_packs.max(0)).saturating_mul(pack_gb * BYTES_PER_GIB),
    );
    let max_upload_bytes = upload_ov
        .unwrap_or_else(|| {
            if lifecycle == "trialing" {
                plans.trial_max_file_mb.clamp(1, 2_048) * BYTES_PER_MIB
            } else {
                tpl.max_file_mb * BYTES_PER_MIB
            }
        })
        .min(global_max_file_bytes);
    let webhook_limit = webhook_ov.unwrap_or(tpl.webhooks).max(0);
    EffectiveWorkspaceQuota {
        effective_tier: effective_tier.to_string(),
        seat_limit,
        base_storage_quota_bytes,
        storage_quota_bytes,
        max_upload_bytes,
        webhook_limit,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuotaRecomputeTrigger {
    Normal,
    SubscriptionRevoked,
    Chargeback,
}

const CK_SESSION_COLS: &str = "id, workspace_id, kind, target_plan_tier, billing_period, founding_lock, storage_packs, waffo_product_id, buyer_identity";

async_fn_defs! {
    pub fn ensure_workspace_writable_in_tx(tx: &mut PgTx<'_>, workspace_id: Uuid) -> ApiResult<()> => {
        let status: Option<String> = sc_opt! { &mut **tx, "SELECT lifecycle_status FROM workspace_quotas WHERE workspace_id = $1", workspace_id }?;
        if status.as_deref() == Some("read_only_frozen") {
            return Err(err_workspace_read_only_frozen());
        }
        Ok(())
    }

    pub fn ensure_workspace_writable(pool: &PgPool, workspace_id: Uuid) -> ApiResult<()> => {
        let status: Option<String> = sc_opt! { pool, "SELECT lifecycle_status FROM workspace_quotas WHERE workspace_id = $1", workspace_id }?;
        if status.as_deref() == Some("read_only_frozen") {
            return Err(err_workspace_read_only_frozen());
        }
        Ok(())
    }

    pub fn provision_trial_workspace_in_tx(tx: &mut PgTx<'_>, workspace_id: Uuid, plans: &PlansDomainConfig) -> ApiResult<()> => {
        let trial_days = plans.trial_days.clamp(1, 365) as i32;
        q_exec! {
            &mut **tx,
            "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, lifecycle_status, trial_ends_at, updated_at)
             VALUES ($1, 'team', 'system', 'trialing', now() + make_interval(days => $2), now())
             ON CONFLICT (workspace_id) DO NOTHING",
            workspace_id,
            trial_days
        }?;
        Ok(())
    }

    fn count_founding_claimed(pool: &PgPool, environment: &str) -> ApiResult<i64> => {
        Ok(sc_one! { pool, "SELECT count(*)::bigint FROM billing_founding_claims WHERE environment = $1 AND (status = 'claimed' OR (status = 'reserved' AND reserved_until > now()))", environment }?)
    }

    pub fn workspace_entitlements(pool: &PgPool, workspace_id: Uuid) -> ApiResult<WorkspaceEntitlementsDto> => {
        let q_row = q_opt! {
            pool,
            "SELECT plan_tier, lifecycle_status, entitlements_override FROM workspace_quotas WHERE workspace_id = $1",
            workspace_id
        }?;
        let (raw_plan_tier, lifecycle_status, ent_ov) = match q_row {
            Some(r) => (
                r.get::<String, _>("plan_tier"),
                r.get::<String, _>("lifecycle_status"),
                r.get::<Option<Value>, _>("entitlements_override"),
            ),
            None => ("free".into(), "active".into(), None),
        };
        let eff_tier = match lifecycle_status.as_str() {
            "trialing" => "team",
            "sponsored" if plan_tier_rank(&raw_plan_tier) < 1 => "team",
            _ => raw_plan_tier.as_str(),
        };
        Ok(entitlements_for_plan(eff_tier, ent_ov.as_ref()))
    }

    pub fn require_audit_export_siem_for_snap(
        pool: &PgPool,
        workspace_id: Uuid,
        snap: &crate::dynamic_config::RuntimeSnapshot,
    ) -> ApiResult<()> => {
        if snap.plans.is_self_hosted_unrestricted(snap.billing.enabled) {
            return Ok(());
        }
        if !snap.billing.enabled {
            let inst_id = (!snap.push.relay_instance_id.trim().is_empty())
                .then_some(snap.push.relay_instance_id.trim());
            let lic = crate::ee::load_effective_license_at(pool, inst_id, None, Utc::now()).await?;
            if lic.capabilities.siem_audit_export {
                return Ok(());
            }
        }
        if !workspace_entitlements(pool, workspace_id).await?.audit_export_siem {
            return Err(ApiError::forbidden(
                "siem_plan_required",
                "当前工作区套餐不支持 SIEM 审计流导出，请升级至商业版或开启对应权益",
            ));
        }
        Ok(())
    }

    pub fn require_audit_export_siem_for_mode(
        pool: &PgPool,
        workspace_id: Uuid,
        self_hosted_unrestricted: bool,
    ) -> ApiResult<()> => {
        let billing_enabled = sc_opt! { pool, "SELECT config_public FROM platform_settings WHERE domain = 'billing'" }?
            .and_then(|v: Value| v.get("enabled").and_then(Value::as_bool))
            .unwrap_or(false);
        if self_hosted_unrestricted && !billing_enabled {
            return Ok(());
        }
        if !billing_enabled {
            let expected_inst = sc_opt! { pool, "SELECT config_public FROM platform_settings WHERE domain = 'push'" }?
                .and_then(|v: Value| {
                    v.get("relay_instance_id")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                });
            let lic = crate::ee::load_effective_license_at(
                pool,
                expected_inst.as_deref(),
                None,
                Utc::now(),
            )
            .await?;
            if lic.capabilities.siem_audit_export {
                return Ok(());
            }
        }
        if !workspace_entitlements(pool, workspace_id).await?.audit_export_siem {
            return Err(ApiError::forbidden(
                "siem_plan_required",
                "当前工作区套餐不支持 SIEM 审计流导出，请升级至商业版或开启对应权益",
            ));
        }
        Ok(())
    }

    pub fn require_audit_export_siem(pool: &PgPool, workspace_id: Uuid) -> ApiResult<()> => {
        require_audit_export_siem_for_mode(pool, workspace_id, false).await
    }

    pub fn get_workspace_billing_overview(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, plans: &PlansDomainConfig, billing: &BillingDomainConfig, global_max_file_bytes: i64, client_ready: bool) -> ApiResult<WorkspaceBillingDto> => {
        let role = db::workspace_role(pool, workspace_id, user_id).await?.ok_or(ApiError::Forbidden)?;
        // Security (P1): Single/multi-channel external guests must never read main workspace billing overview.
        if role == "guest" {
            return Err(ApiError::Forbidden);
        }
        let can_manage_billing = role == "owner" || role == "admin";
        let self_hosted_unrestricted = plans.is_self_hosted_unrestricted(billing.enabled);
        let mut effective_plans = plans.clone();
        effective_plans.self_hosted_unrestricted = self_hosted_unrestricted;
        let q_row = q_opt! {
            pool,
            "SELECT plan_tier, seat_limit, storage_quota_bytes, max_upload_bytes, webhook_limit, extra_storage_packs, founding_lock, entitlements_override, lifecycle_status, trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at, storage_cleaned_at FROM workspace_quotas WHERE workspace_id = $1",
            workspace_id
        }?;
        let (
            raw_plan_tier, seat_ov, storage_ov, upload_ov, hook_ov, extra_storage_packs, founding_lock, ent_ov,
            lifecycle_status, trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at, storage_cleaned_at,
        ) = match q_row {
            Some(r) => {
                let (pt, s, sq, mu, wh, ep, fl, eo) = row_tuple! { r => "plan_tier": String, "seat_limit": Option<i32>, "storage_quota_bytes": Option<i64>, "max_upload_bytes": Option<i64>, "webhook_limit": Option<i32>, "extra_storage_packs": i32, "founding_lock": bool, "entitlements_override": Option<Value> };
                let (ls, te, ge, fr, cw, sc) = row_tuple! { r => "lifecycle_status": String, "trial_ends_at": Option<DateTime<Utc>>, "grace_ends_at": Option<DateTime<Utc>>, "frozen_at": Option<DateTime<Utc>>, "cleanup_warned_at": Option<DateTime<Utc>>, "storage_cleaned_at": Option<DateTime<Utc>> };
                (pt, s, sq, mu, wh, ep.max(0), fl, eo, normalize_lifecycle_status(Some(&ls)).to_string(), te, ge, fr, cw, sc)
            }
            None => ("free".into(), None, None, None, None, 0, false, None, "active".into(), None, None, None, None, None),
        };

        let pack_gb = billing.extra_storage_pack_gb.clamp(1, 10_000);
        let eff_quota = effective_workspace_quota_limits(
            &raw_plan_tier,
            &lifecycle_status,
            &effective_plans,
            seat_ov,
            storage_ov,
            upload_ov,
            hook_ov,
            extra_storage_packs,
            pack_gb,
            global_max_file_bytes,
        );
        let canonical = canonical_plan_tier(&eff_quota.effective_tier).to_string();
        let seat_limit = eff_quota.seat_limit;
        let base_storage_quota_bytes = eff_quota.base_storage_quota_bytes;
        let storage_quota_bytes = eff_quota.storage_quota_bytes;
        let max_upload_bytes = eff_quota.max_upload_bytes;
        let webhook_limit = eff_quota.webhook_limit;

        let active_members: i64 = sc_one! { pool, "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL", workspace_id }?;
        let storage_used_bytes: i64 = sc_one! { pool, "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND uploaded_at IS NOT NULL GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND uploaded_at IS NOT NULL) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments WHERE workspace_id = $1))::bigint", workspace_id }?;
        let active_webhooks: i64 = sc_one! { pool, "SELECT count(*)::bigint FROM incoming_webhooks WHERE workspace_id = $1 AND revoked_at IS NULL AND quota_suspended_at IS NULL", workspace_id }?;
        let active_env = norm_env(&billing.environment);

        let sub_rows = q_all! { pool, "SELECT id, kind, plan_tier, billing_period, status, waffo_order_id, waffo_product_name, currency, amount_display, founding_lock, storage_packs, current_period_start, current_period_end, canceled_at, pending_plan_tier, pending_plan_effective_at FROM workspace_subscriptions WHERE workspace_id = $1 AND environment = $2 AND status IN ('active', 'canceling', 'past_due') ORDER BY updated_at DESC", workspace_id, active_env }?;
        let (mut primary_subscription, mut addons) = (None, Vec::new());
        for dto in sub_rows.iter().map(map_subscription_row) {
            if dto.kind == "plan" && primary_subscription.is_none() { primary_subscription = Some(dto); }
            else if matches!(dto.kind.as_str(), "storage_addon" | "self_hosted_license") { addons.push(dto); }
        }
        let licenses: Vec<oarchat_protocol::billing::WorkspaceIssuedLicenseDto> = if can_manage_billing {
            let lic_rows = q_all! {
                pool,
                "SELECT jti, tier, instance_id, order_id, issued_at, expires_at, license_blob
                 FROM issued_licenses
                 WHERE workspace_id = $1 AND revoked_at IS NULL
                 ORDER BY created_at DESC
                 LIMIT 10",
                workspace_id
            }?;
            lic_rows
                .into_iter()
                .map(|r| oarchat_protocol::billing::WorkspaceIssuedLicenseDto {
                    jti: r.get::<Uuid, _>("jti").to_string(),
                    tier: r.get("tier"),
                    instance_id: r.get("instance_id"),
                    order_id: r.get("order_id"),
                    issued_at: r.get("issued_at"),
                    expires_at: r.get("expires_at"),
                    license_blob: r.get("license_blob"),
                })
                .collect()
        } else {
            Vec::new()
        };

        let founding_cap = billing.founding_lock_cap.max(0);
        let founding_claimed = count_founding_claimed(pool, active_env).await?;
        let founding_remaining = (founding_cap - founding_claimed).max(0);
        let ws_claimed_founding: bool = sc_one! { pool, "SELECT EXISTS(SELECT 1 FROM billing_founding_claims WHERE workspace_id = $1 AND environment = $2 AND status = 'claimed')", workspace_id, active_env }?;
        let ready = billing.enabled && client_ready && !billing.store_id.trim().is_empty() && webhook_verification_ready(billing);
        let currency = if billing.currency.trim().is_empty() { "USD".into() } else { billing.currency.trim().to_ascii_uppercase() };

        let (free_tpl, team_tpl, biz_tpl) = (plans.tier("free"), plans.tier("team"), plans.tier("business"));
        let g_mb = (global_max_file_bytes / BYTES_PER_MIB).max(1);
        let (free_mb, team_mb, biz_mb) = (free_tpl.max_file_mb.min(g_mb), team_tpl.max_file_mb.min(g_mb), biz_tpl.max_file_mb.min(g_mb));
        let addon_tier = if canonical == "business" { "business" } else { "team" };
        let addon_plan_eligible = matches!(canonical.as_str(), "team" | "business")
            && !matches!(lifecycle_status.as_str(), "trialing" | "read_only_frozen");
        let offers = offer_catalog(billing).into_iter().map(|o| {
            let has_pid = !o.pid.trim().is_empty();
            let (tier, avail, gb, mb, packs_opt) = if o.kind == "storage_addon" {
                let pack_count = o.packs.max(1);
                (addon_tier, has_pid && addon_plan_eligible, Some(i64::from(pack_count) * pack_gb), None, Some(pack_count))
            } else if o.kind == "self_hosted_license" {
                (o.tier, has_pid, None, None, None)
            } else {
                let (gb, mb) = if o.tier == "business" { (biz_tpl.storage_gb, biz_mb) } else { (team_tpl.storage_gb, team_mb) };
                let founding_ok = if o.code == "team_founding" {
                    !billing.founding_coupon_id.trim().is_empty() && founding_remaining > 0 && !founding_lock && !ws_claimed_founding
                } else if o.code == "team_founding_yearly" {
                    founding_yearly_offer_configured(billing) && founding_remaining > 0 && !founding_lock && !ws_claimed_founding
                } else {
                    true
                };
                (o.tier, has_pid && founding_ok, Some(gb), Some(mb), None)
            };
            mk! { => BillingOfferDto {
                code: o.code.into(), kind: o.kind.into(), plan_tier: tier.into(), billing_period: o.period.into(),
                currency: currency.clone(), price_display: o.price.into(), monthly_equivalent_display: Some(o.mo.into()),
                founding_lock: o.founding, available: ready && avail, storage_gb: gb, max_file_mb: mb,
                storage_packs: packs_opt,
            } }
        }).collect();

        let mut entitlements = entitlements_for_plan(&eff_quota.effective_tier, ent_ov.as_ref());
        if seat_limit.is_some() { entitlements.unlimited_members = false; }
        let provider = if billing.provider.trim().is_empty() { "waffo".into() } else { billing.provider.clone() };
        let usage = mk! { => BillingUsageDto {
            active_members, seat_limit, storage_used_bytes, base_storage_quota_bytes, extra_storage_packs,
            extra_storage_pack_gb: pack_gb, storage_quota_bytes, max_upload_bytes, active_webhooks, webhook_limit,
        } };
        Ok(mk! { => WorkspaceBillingDto {
            workspace_id, plan_tier: canonical, raw_plan_tier, founding_lock,
            founding_lock_cap: founding_cap, founding_lock_claimed: founding_claimed, founding_lock_remaining: founding_remaining,
            billing_enabled: ready, provider, environment: active_env.into(), can_manage_billing,
            self_hosted_unrestricted,
            free_storage_gb: free_tpl.storage_gb, free_max_file_mb: free_mb,
            lifecycle_status, trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at, storage_cleaned_at,
            trial_invite_daily_limit: plans.trial_invite_daily_limit.clamp(1, 10_000),
            usage, entitlements, subscription: primary_subscription, addons, offers, licenses,
        } })
    }

    fn require_billing_admin_and_client<'a>(pool: &PgPool, workspace_id: Uuid, actor_id: Uuid, billing: &'a BillingDomainConfig, waffo: Option<&'a WaffoClient>) -> ApiResult<(&'a WaffoClient, &'a str)> => {
        let role = db::workspace_role(pool, workspace_id, actor_id).await?.ok_or(ApiError::Forbidden)?;
        if role != "owner" && role != "admin" { return Err(ApiError::Forbidden); }
        let Some(client) = waffo else { bail_api! { unavail "billing_not_configured", "支付服务尚未在官方后台启用或配置完整", 30 } };
        let store_id = billing.store_id.trim();
        if store_id.is_empty() { bail_api! { unavail "billing_not_configured", "尚未配置 Waffo Store ID", 30 }; }
        Ok((client, store_id))
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_checkout_in_tx(pool: &PgPool, workspace_id: Uuid, actor_id: Uuid, env: &str, actor_email: &str, buyer_identity: &str, offer: &ResolvedOffer, billing: &BillingDomainConfig) -> ApiResult<CheckoutPrep> => {
        let mut tx = pool.begin().await?;
        if offer.founding_lock { q_exec! { &mut *tx, "SELECT pg_advisory_xact_lock($1)", FOUNDING_LOCK_ADVISORY_KEY }?; }
        let ws_ok: Option<Uuid> = sc_opt! { &mut *tx, "SELECT id FROM workspaces WHERE id = $1 FOR UPDATE", workspace_id }?;
        if ws_ok.is_none() { return Err(ApiError::NotFound); }
        let cur_q = q_opt! { &mut *tx, "SELECT plan_tier, lifecycle_status FROM workspace_quotas WHERE workspace_id = $1", workspace_id }?;
        let (cur_plan, cur_lifecycle) = match cur_q {
            Some(r) => (r.get::<String, _>("plan_tier"), r.get::<String, _>("lifecycle_status")),
            None => ("free".into(), "active".into()),
        };
        let cur_canon = canonical_plan_tier(&cur_plan);

        if offer.kind == "storage_addon" {
            if cur_canon == "free" || matches!(cur_lifecycle.as_str(), "trialing" | "read_only_frozen") {
                bail_api! { bad "addon_requires_paid_plan", "请先升级至 Cloud Team 或 Cloud Business 套餐后再加购存储扩展包" };
            }
            let active_packs: i32 = sc_one! { &mut *tx, "SELECT COALESCE(SUM(storage_packs), 0)::int FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'storage_addon' AND status IN ('active', 'canceling', 'past_due')", workspace_id, env }?;
            let settling_packs: i32 = sc_one! { &mut *tx, "SELECT COALESCE(SUM(bcs.storage_packs), 0)::int FROM billing_checkout_sessions bcs LEFT JOIN workspace_subscriptions ws ON ws.provider = 'waffo' AND ws.environment = bcs.environment AND ws.waffo_order_id = bcs.waffo_order_id WHERE bcs.workspace_id = $1 AND bcs.provider = 'waffo' AND bcs.environment = $2 AND bcs.kind = 'storage_addon' AND bcs.status = 'completed' AND ((bcs.waffo_order_id IS NOT NULL AND ws.id IS NULL) OR (bcs.waffo_order_id IS NULL AND bcs.updated_at > now() - interval '1 hour'))", workspace_id, env }?;
            if active_packs.saturating_add(settling_packs).saturating_add(offer.storage_packs) > MAX_EXTRA_STORAGE_PACKS {
                bail_api! { conflict "storage_pack_limit_reached", format!("单工作区最多叠加 {MAX_EXTRA_STORAGE_PACKS} 个存储扩容包") };
            }
        }

        let existing_plan = if offer.kind == "plan" {
            q_opt! { &mut *tx, "SELECT waffo_order_id, COALESCE(waffo_product_id, '') AS prod, status FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling', 'past_due') ORDER BY updated_at DESC LIMIT 1", workspace_id, env }?
        } else {
            None
        };
        let origin_oid = match existing_plan {
            Some(r) => {
                let (oid, prod, st) = row_tuple! { r => "waffo_order_id": String, "prod": String, "status": String };
                if st == "past_due" { bail_api! { conflict "subscription_past_due", "当前订阅存在逾期账单，请先打开客户门户完成补缴后再变更套餐" }; }
                if prod == offer.product_id && !offer.founding_lock { bail_api! { conflict "already_on_plan", "当前工作区已经处于该订阅方案" }; }
                Some(oid)
            }
            None => None,
        };
        let session_kind = if offer.kind == "plan" && origin_oid.is_some() { "plan_change" } else { offer.kind };

        if matches!(session_kind, "plan" | "plan_change") {
            let settling: Option<Uuid> = sc_opt! { &mut *tx, "SELECT bcs.id FROM billing_checkout_sessions bcs LEFT JOIN workspace_subscriptions ws ON ws.provider = 'waffo' AND ws.environment = bcs.environment AND ws.waffo_order_id = bcs.waffo_order_id WHERE bcs.workspace_id = $1 AND bcs.provider = 'waffo' AND bcs.environment = $2 AND bcs.kind IN ('plan', 'plan_change') AND bcs.status = 'completed' AND ((bcs.waffo_order_id IS NOT NULL AND ws.id IS NULL) OR (bcs.waffo_order_id IS NULL AND bcs.updated_at > now() - interval '1 hour')) ORDER BY bcs.updated_at DESC LIMIT 1", workspace_id, env }?;
            if settling.is_some() { bail_api! { conflict "checkout_already_in_progress", "该工作区已有已完成支付的套餐订单正在同步激活，请稍后刷新后再试" }; }
        }

        if matches!(session_kind, "plan" | "plan_change" | "storage_addon" | "self_hosted_license")
            && let Some(r) = q_opt! { &mut *tx, "SELECT id, status, waffo_session_id, waffo_product_id, founding_lock, origin_order_id, checkout_url, expires_at FROM billing_checkout_sessions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = $3 AND status IN ('pending', 'open') AND expires_at > now() ORDER BY created_at DESC LIMIT 1", workspace_id, env, session_kind }?
        {
            let (ck_id, st, sid, pid, fl, orig, url, exp) = row_tuple! { r => "id": Uuid, "status": String, "waffo_session_id": String, "waffo_product_id": String, "founding_lock": bool, "origin_order_id": Option<String>, "checkout_url": String, "expires_at": DateTime<Utc> };
            let live_exp: Option<DateTime<Utc>> = if fl {
                let reserved_until: Option<DateTime<Utc>> = sc_opt! {
                    &mut *tx,
                    "SELECT reserved_until
                     FROM billing_founding_claims
                     WHERE workspace_id = $1
                       AND environment = $2
                       AND checkout_session_id = $3
                       AND status = 'reserved'
                       AND reserved_until > now()",
                    workspace_id,
                    env,
                    ck_id
                }?;
                reserved_until.map(|ru| exp.min(ru))
            } else {
                Some(exp)
            };
            if let Some(reuse_exp) = live_exp {
                if st == "open" && pid == offer.product_id && fl == offer.founding_lock && orig == origin_oid && !url.is_empty() {
                    tx.commit().await?;
                    return Ok(CheckoutPrep::Reuse(sid, url, reuse_exp, origin_oid.is_some()));
                }
                bail_api! { conflict "checkout_already_in_progress", "该工作区已有未完成的套餐结账会话，请先完成原订单或等待其过期后再试" };
            }
            q_exec! {
                &mut *tx,
                "UPDATE billing_checkout_sessions SET status = 'expired', updated_at = now() WHERE id = $1",
                ck_id
            }?;
        }

        let row_id = Uuid::new_v4();
        let ext_id = format!("oarchat_{}", row_id.simple());
        let pending_exp = Utc::now() + Duration::minutes(5);
        let mut res_founding = false;
        if offer.founding_lock {
            // F-aa5d0b9d27: Reclaim expired/abandoned reservations before checking the global
            // cap and enforce a strict per-user cap on unpaid founding reservations.
            q_exec! {
                &mut *tx,
                "DELETE FROM billing_founding_claims bfc
                 WHERE bfc.environment = $1
                   AND bfc.status = 'reserved'
                   AND (
                       bfc.reserved_until IS NULL
                       OR bfc.reserved_until <= now()
                       OR (bfc.checkout_session_id IS NOT NULL AND EXISTS (
                           SELECT 1 FROM billing_checkout_sessions bcs
                           WHERE bcs.id = bfc.checkout_session_id
                             AND (
                                 bcs.status IN ('expired', 'failed')
                                 OR (bcs.status IN ('pending', 'open') AND bcs.expires_at <= now())
                             )
                       ))
                   )",
                env
            }?;
            let claim: Option<String> = sc_opt! { &mut *tx, "SELECT status FROM billing_founding_claims WHERE workspace_id = $1 AND environment = $2", workspace_id, env }?;
            if claim.as_deref() == Some("claimed") { bail_api! { conflict "founding_lock_already_claimed", "该工作区已领取过创始锁价名额，无法重复申领" }; }
            let user_reserved: i64 = sc_one! {
                &mut *tx,
                "SELECT count(*)::bigint
                 FROM billing_founding_claims
                 WHERE environment = $1
                   AND reserved_by_user_id = $2
                   AND workspace_id <> $3
                   AND status = 'reserved'
                   AND reserved_until > now()",
                env, actor_id, workspace_id
            }?;
            if user_reserved >= MAX_ACTIVE_FOUNDING_RESERVATIONS_PER_USER {
                bail_api! { conflict "founding_reservation_limit_reached", "您已有未完成的创始锁价结账会话，请先完成原订单或等待其过期后再试" };
            }
            let used: i64 = sc_one! { &mut *tx, "SELECT count(*)::bigint FROM billing_founding_claims WHERE environment = $1 AND workspace_id <> $2 AND (status = 'claimed' OR (status = 'reserved' AND reserved_until > now()))", env, workspace_id }?;
            let cap = billing.founding_lock_cap.max(0);
            if used >= cap {
                let msg = if cap > 0 { format!("前 {cap} 名创始锁价名额已抢完，请选择标准 Cloud Team 套餐") } else { "创始锁价名额已抢完，请选择标准 Cloud Team 套餐".into() };
                bail_api! { conflict "founding_lock_sold_out", msg };
            }
            res_founding = true;
        }
        q_exec! { &mut *tx, "INSERT INTO billing_checkout_sessions (id, workspace_id, actor_id, provider, environment, kind, target_plan_tier, billing_period, founding_lock, storage_packs, waffo_session_id, waffo_product_id, waffo_coupon_id, merchant_external_id, origin_order_id, checkout_url, buyer_email, buyer_identity, status, expires_at) VALUES ($1, $2, $3, 'waffo', $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, '', $15, $16, 'pending', $17)", row_id, workspace_id, actor_id, env, session_kind, offer.target_plan_tier, offer.billing_period, offer.founding_lock, offer.storage_packs, format!("pending_{}", row_id.simple()), &offer.product_id, &offer.coupon_id, &ext_id, &origin_oid, actor_email, buyer_identity, pending_exp }?;
        if res_founding {
            q_exec! { &mut *tx, "INSERT INTO billing_founding_claims (workspace_id, environment, status, checkout_session_id, reserved_until, reserved_by_user_id, updated_at) VALUES ($1, $2, 'reserved', $3, $4, $5, now()) ON CONFLICT (workspace_id, environment) DO UPDATE SET status = 'reserved', checkout_session_id = EXCLUDED.checkout_session_id, reserved_until = EXCLUDED.reserved_until, reserved_by_user_id = EXCLUDED.reserved_by_user_id, updated_at = now() WHERE billing_founding_claims.status <> 'claimed'", workspace_id, env, row_id, pending_exp, actor_id }?;
        }
        tx.commit().await?;
        Ok(CheckoutPrep::New(row_id, ext_id, origin_oid, res_founding))
    }

    pub fn create_workspace_checkout(pool: &PgPool, workspace_id: Uuid, actor_id: Uuid, req: &CreateBillingCheckoutRequest, billing: &BillingDomainConfig, waffo: Option<&WaffoClient>, app_base_url: &str) -> ApiResult<CreateBillingCheckoutResponse> => {
        let (client, store_id) = require_billing_admin_and_client(pool, workspace_id, actor_id, billing, waffo).await?;
        if !webhook_verification_ready(billing) { bail_api! { unavail "billing_webhook_key_missing", "生产环境尚未配置 Waffo Webhook 验签公钥，已暂停结账以防付款后无法授予权益", 30 }; }
        let offer = resolve_offer(&req.plan_code, billing)?;
        let (env, buyer_identity) = (client.environment(), workspace_buyer_identity(workspace_id));
        let actor_email: String = sc_opt! { pool, "SELECT email FROM users WHERE id = $1", actor_id }?.ok_or(ApiError::Unauthorized)?;

        let (row_id, ext_id, origin_oid, res_founding) = match prepare_checkout_in_tx(pool, workspace_id, actor_id, env, &actor_email, &buyer_identity, &offer, billing).await? {
            CheckoutPrep::Reuse(sid, url, exp, plan_change) => {
                let (tok, _) = client.issue_buyer_session_token(store_id, &buyer_identity).await?;
                return Ok(mk! { => CreateBillingCheckoutResponse { session_id: sid, checkout_url: build_authenticated_checkout_url(&url, env, &tok), expires_at: exp, environment: env.into(), plan_change } });
            }
            CheckoutPrep::New(r, e, o, f) => (r, e, o, f),
        };

        let currency = if billing.currency.trim().is_empty() { "USD" } else { billing.currency.trim() };
        let mut body = json!({
            "productId": offer.product_id, "currency": currency.to_ascii_uppercase(), "orderMerchantExternalId": ext_id,
            "metadata": {
                "workspace_id": workspace_id.to_string(), "actor_id": actor_id.to_string(), "checkout_session_id": row_id.to_string(),
                "kind": offer.kind, "plan_tier": offer.target_plan_tier, "billing_period": offer.billing_period,
                "founding_lock": if offer.founding_lock { "true" } else { "false" }, "storage_packs": offer.storage_packs.to_string(),
            }
        });
        let payload = body.as_object_mut().unwrap();
        match origin_oid {
            Some(ref origin) => payload.insert("originOrderId".into(), Value::String(origin.clone())),
            None => payload.insert("buyerEmail".into(), Value::String(actor_email)),
        };
        if let Some(ref cid) = offer.coupon_id { payload.insert("couponId".into(), Value::String(cid.clone())); }
        if let Some(lang) = normalize_waffo_language(req.language.as_deref()) { payload.insert("language".into(), Value::String(lang.into())); }
        if let Some(dark) = req.dark_mode { payload.insert("darkMode".into(), Value::Bool(dark)); }
        let cand_success = if !billing.checkout_success_url.trim().is_empty() {
            billing.checkout_success_url.trim().to_string()
        } else if app_base_url.trim().starts_with("https://") {
            format!("{}/#/settings/billing?checkout=success", app_base_url.trim_end_matches('/'))
        } else {
            String::new()
        };
        if cand_success.starts_with("https://") { payload.insert("successUrl".into(), Value::String(cand_success)); }

        let outcome = async {
            let (sid, bare_url, exp) = client.create_checkout_session(&body).await?;
            let (tok, _) = client.issue_buyer_session_token(store_id, &buyer_identity).await?;
            Ok::<_, ApiError>((sid, bare_url, exp, tok))
        }.await;

        let (waffo_sid, bare_url, expires_at, tok) = match outcome {
            Ok(v) => v,
            Err(err) => {
                let _ = q_exec! { pool, "UPDATE billing_checkout_sessions SET status = 'failed', updated_at = now() WHERE id = $1 AND status = 'pending'", row_id };
                if res_founding { let _ = q_exec! { pool, "DELETE FROM billing_founding_claims WHERE checkout_session_id = $1 AND status = 'reserved'", row_id }; }
                return Err(err);
            }
        };

        let session_expires_at = if res_founding {
            expires_at.min(Utc::now() + Duration::minutes(FOUNDING_RESERVATION_TTL_MINUTES))
        } else {
            expires_at
        };
        let mut tx = pool.begin().await?;
        q_exec! { &mut *tx, "UPDATE billing_checkout_sessions SET status = 'open', waffo_session_id = $2, checkout_url = $3, expires_at = $4, updated_at = now() WHERE id = $1 AND status = 'pending'", row_id, &waffo_sid, &bare_url, session_expires_at }?;
        if res_founding {
            q_exec! { &mut *tx, "UPDATE billing_founding_claims SET reserved_until = $2, updated_at = now() WHERE checkout_session_id = $1 AND status = 'reserved'", row_id, session_expires_at }?;
        }
        tx.commit().await?;

        Ok(mk! { => CreateBillingCheckoutResponse {
            session_id: waffo_sid, checkout_url: build_authenticated_checkout_url(&bare_url, env, &tok),
            expires_at: session_expires_at, environment: env.into(), plan_change: origin_oid.is_some(),
        } })
    }

    pub fn create_workspace_portal(pool: &PgPool, workspace_id: Uuid, actor_id: Uuid, billing: &BillingDomainConfig, waffo: Option<&WaffoClient>) -> ApiResult<BillingPortalResponse> => {
        let (client, store_id) = require_billing_admin_and_client(pool, workspace_id, actor_id, billing, waffo).await?;
        let (portal_url, expires_at) = client.create_customer_portal_link(store_id, &workspace_buyer_identity(workspace_id)).await?;
        Ok(mk! { => BillingPortalResponse { portal_url, expires_at, environment: client.environment().into() } })
    }

    fn resolve_subscription_context(tx: &mut PgTx<'_>, environment: &str, event_type: &str, billing: &BillingDomainConfig, data: &Value) -> ApiResult<Option<ResolvedSubscriptionContext>> => {
        let order_id = raw_str(data, "orderId").unwrap_or("");
        let (order_ext_id, webhook_pid) = (str_at(data, "orderMerchantExternalId"), str_at(data, "productId"));
        let (order_meta, product_meta) = (data.get("orderMetadata").and_then(Value::as_object), data.get("productMetadata").and_then(Value::as_object));
        let product_name = raw_str(data, "productName").unwrap_or("");
        let pc_new_name = data.get("planChange").and_then(|pc| raw_str(pc, "newPlanName")).unwrap_or("");

        let explicit_product = match webhook_pid {
            Some(pid) => match classify_configured_product(billing, pid) {
                Some(m) => Some((pid.to_string(), m)),
                None => {
                    tracing::warn!(product_id = pid, order_id, event_type, "ignoring Waffo webhook for unconfigured productId");
                    return Ok(None);
                }
            },
            None => None,
        };

        let existing_sub = if !order_id.is_empty() {
            q_opt! { &mut **tx, "SELECT workspace_id, kind, plan_tier, billing_period, founding_lock, storage_packs, waffo_product_id, buyer_identity FROM workspace_subscriptions WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2", environment, order_id }?
        } else {
            None
        };

        let meta_ws_id = meta_uuid(order_meta, "workspace_id").or_else(|| raw_str(data, "merchantProvidedBuyerIdentity")?.strip_prefix("ws_").and_then(|s| Uuid::parse_str(s).ok()));
        let mut checkout_row = match order_ext_id {
            Some(ext) => q_opt! { &mut **tx, sqlx::AssertSqlSafe(format!("SELECT {CK_SESSION_COLS} FROM billing_checkout_sessions WHERE merchant_external_id = $1 AND environment = $2")), ext, environment }?,
            None => None,
        };
        if checkout_row.is_none() && !order_id.is_empty() {
            checkout_row = q_opt! { &mut **tx, sqlx::AssertSqlSafe(format!("SELECT {CK_SESSION_COLS} FROM billing_checkout_sessions WHERE waffo_order_id = $1 AND environment = $2 ORDER BY created_at DESC LIMIT 1")), order_id, environment }?;
        }
        if checkout_row.is_none()
            && let Some(ck_sid) = meta_uuid(order_meta, "checkout_session_id")
            && let Some(row) = q_opt! { &mut **tx, sqlx::AssertSqlSafe(format!("SELECT {CK_SESSION_COLS} FROM billing_checkout_sessions WHERE id = $1 AND environment = $2")), ck_sid, environment }?
            && meta_ws_id.is_none_or(|ws| ws == row.get::<Uuid, _>("workspace_id"))
        {
            checkout_row = Some(row);
        }

        let Some(workspace_id) = existing_sub.as_ref().map(|r| r.get("workspace_id")).or_else(|| checkout_row.as_ref().map(|r| r.get("workspace_id"))).or(meta_ws_id) else {
            return Ok(None);
        };
        if sc_opt! { &mut **tx, "SELECT id FROM workspaces WHERE id = $1 FOR UPDATE", workspace_id }?.map(|_: Uuid| ()).is_none() {
            return Ok(None);
        }

        let webhook_period = norm_period(raw_str(data, "billingPeriod"));
        let is_plan_change = matches!(event_type, "subscription.plan_changed" | "subscription.plan_change_scheduled");
        let from_order_meta = classify_from_order_metadata(order_meta, workspace_id, webhook_period);
        let infer_change_name = || (!pc_new_name.is_empty()).then(|| infer_plan_from_product_name(pc_new_name)).flatten();
        let map_cand = |(k, tier, period, packs): (&str, &str, &str, i32)| {
            configured_product_id_for_classification(billing, k, tier, period, packs).map(|pid| (k.to_string(), tier.to_string(), period.to_string(), packs, Some(pid)))
        };

        let classified = if let Some((pid, (k, tier, period, packs))) = explicit_product {
            Some((k.into(), tier.into(), period.into(), packs, Some(pid)))
        } else if let Some(ref r) = checkout_row {
            let ck_prod: String = r.get("waffo_product_id");
            if let Some((k, tier, period, packs)) = classify_configured_product(billing, &ck_prod) {
                Some((k.into(), tier.into(), period.into(), packs, Some(ck_prod)))
            } else {
                let raw_kind: String = r.get("kind");
                let k = match raw_kind.as_str() {
                    "storage_addon" => "storage_addon",
                    "self_hosted_license" => "self_hosted_license",
                    _ => "plan",
                };
                let packs = if k == "storage_addon" { r.get::<i32, _>("storage_packs").max(1) } else { 0 };
                let target_tier: String = r.get("target_plan_tier");
                let tier = if k == "self_hosted_license" {
                    target_tier
                } else {
                    canonical_plan_tier(&target_tier).into()
                };
                Some((k.into(), tier, r.get("billing_period"), packs, Some(ck_prod)))
            }
        } else if let Some(ref r) = existing_sub {
            if is_plan_change {
                classify_product_meta_plan(product_meta, webhook_period).or(from_order_meta).or_else(infer_change_name).or_else(|| infer_plan_from_product_name(product_name)).and_then(map_cand)
            } else {
                let ex_kind: String = r.get("kind");
                let ex_tier_raw: String = r.get("plan_tier");
                let ex_tier = if ex_kind == "self_hosted_license" {
                    ex_tier_raw
                } else {
                    canonical_plan_tier(&ex_tier_raw).into()
                };
                Some((ex_kind, ex_tier, r.get("billing_period"), r.get("storage_packs"), r.get("waffo_product_id")))
            }
        } else {
            let from_pm = match product_meta.and_then(|m| m.get("addon_kind")).and_then(Value::as_str) {
                Some("storage_500gb") => Some(("storage_addon", "team", webhook_period.unwrap_or("monthly"), 5)),
                Some("storage_100gb") => Some(("storage_addon", "team", webhook_period.unwrap_or("monthly"), 1)),
                _ => classify_product_meta_plan(product_meta, webhook_period),
            };
            let cand = match from_pm.or(from_order_meta) {
                Some(m) => Some(m),
                None if is_plan_change => {
                    let has_base: bool = sc_one! { &mut **tx, "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling', 'past_due'))", workspace_id, environment }?;
                    has_base.then(|| infer_change_name().or_else(|| infer_plan_from_product_name(product_name))).flatten()
                }
                None => None,
            };
            cand.and_then(map_cand)
        };

        let Some((kind, mut plan_tier, billing_period, storage_packs, waffo_product_id)) = classified else {
            tracing::warn!(%workspace_id, order_id, event_type, product_name, "ignoring Waffo subscription webhook for unrecognized or unconfigured product");
            return Ok(None);
        };
        if kind == "storage_addon" && plan_tier == "free" { plan_tier = "team".into(); }
        let dedicated_founding = waffo_product_id.as_deref().is_some_and(|p| is_dedicated_founding_yearly_product(billing, p));
        let raw_founding = dedicated_founding
            || checkout_row.as_ref().map(|r| r.get("founding_lock")).or_else(|| existing_sub.as_ref().map(|r| r.get("founding_lock"))).unwrap_or(false);
        let buyer_identity = raw_str(data, "merchantProvidedBuyerIdentity").map(str::to_owned)
            .or_else(|| checkout_row.as_ref().map(|r| r.get("buyer_identity")))
            .or_else(|| existing_sub.as_ref().and_then(|r| r.get("buyer_identity")))
            .or_else(|| Some(workspace_buyer_identity(workspace_id)));

        Ok(Some(mk! { => ResolvedSubscriptionContext {
            workspace_id, checkout_session_id: checkout_row.as_ref().map(|r| r.get("id")),
            founding_lock: raw_founding && plan_tier == "team" && kind == "plan",
            kind, plan_tier, billing_period, storage_packs, waffo_product_id, buyer_identity,
        } }))
    }

    pub fn recompute_workspace_quota_from_subscriptions_in_tx(tx: &mut PgTx<'_>, workspace_id: Uuid, active_environment: &str, prefer_waffo_plan: bool) -> ApiResult<()> => {
        recompute_workspace_quota_with_trigger_in_tx(tx, workspace_id, active_environment, prefer_waffo_plan, QuotaRecomputeTrigger::Normal).await?;
        Ok(())
    }

    fn recompute_workspace_quota_with_trigger_in_tx(
        tx: &mut PgTx<'_>,
        workspace_id: Uuid,
        active_environment: &str,
        prefer_waffo_plan: bool,
        trigger: QuotaRecomputeTrigger,
    ) -> ApiResult<(String, Option<DateTime<Utc>>)> => {
        let env = norm_env(active_environment);
        let mut plans_cfg: PlansDomainConfig = sc_opt! { &mut **tx, "SELECT config_public FROM platform_settings WHERE domain = 'plans'" }?
            .and_then(|v: Value| PlansDomainConfig::from_json_with_env_overrides(&v).ok())
            .unwrap_or_else(PlansDomainConfig::default_with_env_overrides);
        let billing_enabled = sc_opt! { &mut **tx, "SELECT config_public FROM platform_settings WHERE domain = 'billing'" }?
            .and_then(|v: Value| v.get("enabled").and_then(Value::as_bool))
            .unwrap_or(false);
        plans_cfg.self_hosted_unrestricted = plans_cfg.is_self_hosted_unrestricted(billing_enabled);
        let grace_days = plans_cfg.grace_period_days.clamp(1, 90);
        let (ex_tier, ex_src, ex_founding, ex_lifecycle, ex_trial_ends, ex_grace_ends, ex_frozen_at, ex_cleanup_warned) = match q_opt! {
            &mut **tx,
            "SELECT plan_tier, plan_source, founding_lock, lifecycle_status, trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at FROM workspace_quotas WHERE workspace_id = $1 FOR UPDATE",
            workspace_id
        }? {
            Some(r) => {
                let (pt, ps, fl, ls) = row_tuple! { r => "plan_tier": String, "plan_source": String, "founding_lock": bool, "lifecycle_status": String };
                let (te, ge, fr, cw) = row_tuple! { r => "trial_ends_at": Option<DateTime<Utc>>, "grace_ends_at": Option<DateTime<Utc>>, "frozen_at": Option<DateTime<Utc>>, "cleanup_warned_at": Option<DateTime<Utc>> };
                (pt, ps, fl, ls, te, ge, fr, cw)
            }
            None => ("free".into(), "system".into(), false, "active".into(), None, None, None, None),
        };
        let active_rows = q_all! { &mut **tx, "SELECT kind, plan_tier, status, founding_lock, storage_packs FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND status IN ('active', 'canceling', 'past_due')", workspace_id, env }?;
        let (mut w_tier, mut w_founding, mut extra_packs) = (None::<&'static str>, false, 0i32);
        let (mut has_active_or_canceling_plan, mut has_past_due_plan) = (false, false);
        for r in active_rows {
            let kind: String = r.get("kind");
            if kind == "plan" {
                let canon = canonical_plan_tier(&r.get::<String, _>("plan_tier"));
                let st: String = r.get("status");
                if st == "past_due" {
                    has_past_due_plan = true;
                } else {
                    has_active_or_canceling_plan = true;
                }
                if w_tier.is_none_or(|cur| plan_tier_rank(canon) > plan_tier_rank(cur)) { w_tier = Some(canon); }
                w_founding |= r.get::<bool, _>("founding_lock") && canon == "team";
            } else if kind == "storage_addon" {
                extra_packs = extra_packs.saturating_add(r.get::<i32, _>("storage_packs").max(0));
            }
        }
        let is_sponsored = ex_lifecycle == "sponsored" || ex_src == "sponsored";
        let (f_tier, f_src, f_founding, next_lifecycle, next_trial, next_grace, next_frozen, next_warned) = if is_sponsored {
            let kept_tier = if plan_tier_rank(&ex_tier) >= 1 { ex_tier } else { "team".into() };
            (kept_tier, "sponsored", ex_founding, "sponsored", None, None, None, None)
        } else if ex_src == "manual" && !prefer_waffo_plan {
            (ex_tier, "manual", ex_founding, normalize_lifecycle_status(Some(&ex_lifecycle)), ex_trial_ends, ex_grace_ends, ex_frozen_at, ex_cleanup_warned)
        } else if let Some(wt) = w_tier {
            if has_active_or_canceling_plan {
                (wt.to_string(), "waffo", wt == "team" && w_founding, "active", None, None, None, None)
            } else if has_past_due_plan {
                let ge = ex_grace_ends.unwrap_or_else(|| Utc::now() + Duration::days(grace_days));
                (wt.to_string(), "waffo", wt == "team" && w_founding, "grace_period", None, Some(ge), None, None)
            } else {
                (wt.to_string(), "waffo", wt == "team" && w_founding, "active", None, None, None, None)
            }
        } else if ex_src == "manual" {
            (ex_tier, "manual", ex_founding, normalize_lifecycle_status(Some(&ex_lifecycle)), ex_trial_ends, ex_grace_ends, ex_frozen_at, ex_cleanup_warned)
        } else if trigger == QuotaRecomputeTrigger::Chargeback {
            let fr = ex_frozen_at.unwrap_or_else(Utc::now);
            ("free".into(), "system", false, "read_only_frozen", None, None, Some(fr), ex_cleanup_warned)
        } else if trigger == QuotaRecomputeTrigger::SubscriptionRevoked {
            // P0-5: Under the 4-tier permanent Cloud Free model (`!cloud_trial_enforced`),
            // regular cancellation or refund smoothly falls back to active permanent Cloud Free
            // without freezing messaging or scheduling 90-day attachment deletion.
            if plans_cfg.is_cloud_trial_enabled() {
                let fr = ex_frozen_at.unwrap_or_else(Utc::now);
                ("free".into(), "system", false, "read_only_frozen", None, None, Some(fr), ex_cleanup_warned)
            } else {
                ("free".into(), "system", false, "active", None, None, None, None)
            }
        } else {
            ("free".into(), "system", false, normalize_lifecycle_status(Some(&ex_lifecycle)), ex_trial_ends, ex_grace_ends, ex_frozen_at, ex_cleanup_warned)
        };
        // X-18696df860: Only count extra storage packs when the workspace holds an active/canceling
        // (or still-writable grace_period) paid base plan (Team/Business) or an active
        // sponsored/manual paid tier.
        let addon_eligible_base = ((has_active_or_canceling_plan
            || (has_past_due_plan && next_lifecycle == "grace_period"))
            && w_tier.is_some_and(|t| plan_tier_rank(t) >= 1))
            || ((is_sponsored || f_src == "manual")
                && plan_tier_rank(&f_tier) >= 1
                && !matches!(next_lifecycle, "trialing" | "read_only_frozen"));
        let effective_extra_packs = if addon_eligible_base {
            extra_packs.clamp(0, MAX_EXTRA_STORAGE_PACKS)
        } else {
            0
        };
        // X-9902bcc3b9: Clear `storage_cleaned_at` whenever the workspace reactivates out of
        // `read_only_frozen` so any subsequent freeze runs a fresh 83-day warning and 90-day purge.
        q_exec! {
            &mut **tx,
            "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, extra_storage_packs, founding_lock, lifecycle_status, trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at, storage_cleaned_at, updated_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, NULL, now())
             ON CONFLICT (workspace_id) DO UPDATE SET
                 plan_tier = EXCLUDED.plan_tier,
                 plan_source = EXCLUDED.plan_source,
                 extra_storage_packs = EXCLUDED.extra_storage_packs,
                 founding_lock = EXCLUDED.founding_lock,
                 lifecycle_status = EXCLUDED.lifecycle_status,
                 trial_ends_at = EXCLUDED.trial_ends_at,
                 grace_ends_at = EXCLUDED.grace_ends_at,
                 frozen_at = EXCLUDED.frozen_at,
                 cleanup_warned_at = EXCLUDED.cleanup_warned_at,
                 storage_cleaned_at = CASE
                     WHEN EXCLUDED.lifecycle_status = 'read_only_frozen' THEN workspace_quotas.storage_cleaned_at
                     ELSE NULL
                 END,
                 updated_at = now()",
            workspace_id, &f_tier, f_src, effective_extra_packs, f_founding, next_lifecycle, next_trial, next_grace, next_frozen, next_warned
        }?;
        if next_lifecycle == "read_only_frozen" {
            cancel_active_import_jobs_for_frozen_workspace_in_tx(tx, workspace_id).await?;
        }
        let _ = crate::webhooks::enforce_workspace_webhook_limit_in_tx(tx, workspace_id, &plans_cfg).await?;
        Ok((next_lifecycle.to_string(), next_grace))
    }

    fn cancel_active_import_jobs_for_frozen_workspace_in_tx(tx: &mut PgTx<'_>, workspace_id: Uuid) -> ApiResult<()> => {
        q_exec! {
            &mut **tx,
            "UPDATE data_import_jobs
             SET status = 'canceled',
                 stage = 'canceled',
                 error_message = COALESCE(error_message, 'workspace_read_only_frozen'),
                 completed_at = COALESCE(completed_at, now())
             WHERE workspace_id = $1
               AND status IN ('queued', 'running')",
            workspace_id
        }?;
        Ok(())
    }

    pub fn recompute_all_billing_quotas_for_env_in_tx(tx: &mut PgTx<'_>, active_environment: &str) -> ApiResult<usize> => {
        let ws_ids: Vec<Uuid> = sc_all! { &mut **tx, "SELECT DISTINCT workspace_id FROM (SELECT workspace_id FROM workspace_subscriptions WHERE provider = 'waffo' UNION SELECT workspace_id FROM workspace_quotas WHERE plan_source = 'waffo' OR extra_storage_packs > 0 OR founding_lock = true) AS affected ORDER BY workspace_id" }?;
        for &ws_id in &ws_ids {
            recompute_workspace_quota_from_subscriptions_in_tx(tx, ws_id, active_environment, false).await?;
        }
        Ok(ws_ids.len())
    }

    fn release_reserved_founding_in_tx(tx: &mut PgTx<'_>, ck_id: Uuid) -> ApiResult<()> => {
        q_exec! { &mut **tx, "DELETE FROM billing_founding_claims WHERE checkout_session_id = $1 AND status = 'reserved'", ck_id }?;
        Ok(())
    }

    fn clear_pending_plan_in_tx(tx: &mut PgTx<'_>, ws_id: Uuid, env: &str) -> ApiResult<()> => {
        q_exec! { &mut **tx, "UPDATE workspace_subscriptions SET pending_plan_tier = NULL, pending_plan_effective_at = NULL, updated_at = now() WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling')", ws_id, env }?;
        Ok(())
    }

    fn claim_founding_lock_in_tx(tx: &mut PgTx<'_>, ws_id: Uuid, env: &str, ck_id: Option<Uuid>, oid: &str, founding_cap: i64) -> ApiResult<bool> => {
        q_exec! { &mut **tx, "SELECT pg_advisory_xact_lock($1)", FOUNDING_LOCK_ADVISORY_KEY }?;
        let existing: Option<String> = sc_opt! { &mut **tx, "SELECT status FROM billing_founding_claims WHERE workspace_id = $1 AND environment = $2", ws_id, env }?;
        if existing.as_deref() != Some("claimed") {
            let cap = founding_cap.max(0);
            let used: i64 = sc_one! { &mut **tx, "SELECT count(*)::bigint FROM billing_founding_claims WHERE environment = $1 AND workspace_id <> $2 AND (status = 'claimed' OR (status = 'reserved' AND reserved_until > now()))", env, ws_id }?;
            if used >= cap {
                return Ok(false);
            }
        }
        q_exec! { &mut **tx, "INSERT INTO billing_founding_claims (workspace_id, environment, status, checkout_session_id, waffo_order_id, reserved_until, claimed_at, updated_at) VALUES ($1, $2, 'claimed', $3, $4, NULL, now(), now()) ON CONFLICT (workspace_id, environment) DO UPDATE SET status = 'claimed', checkout_session_id = COALESCE(EXCLUDED.checkout_session_id, billing_founding_claims.checkout_session_id), waffo_order_id = COALESCE(EXCLUDED.waffo_order_id, billing_founding_claims.waffo_order_id), reserved_until = NULL, claimed_at = COALESCE(billing_founding_claims.claimed_at, now()), updated_at = now()", ws_id, env, ck_id, oid }?;
        Ok(true)
    }

    fn record_billing_audit_in_tx(tx: &mut PgTx<'_>, ws_id: Uuid, action: &str, oid: &str, meta: Value) -> ApiResult<()> => {
        q_exec! { &mut **tx, "INSERT INTO audit_logs (workspace_id, actor_id, action, target_type, target_id, meta, ip) VALUES ($1, NULL, $2, 'subscription', $3, $4, NULL)", ws_id, action, oid, meta }?;
        Ok(())
    }

    fn fail_pending_plan_change_sessions_for_origin_in_tx(tx: &mut PgTx<'_>, workspace_id: Uuid, environment: &str, origin_order_id: &str) -> ApiResult<()> => {
        let failed_ids: Vec<Uuid> = sc_all! { &mut **tx, "UPDATE billing_checkout_sessions bcs SET status = 'failed', updated_at = now() WHERE bcs.workspace_id = $1 AND bcs.provider = 'waffo' AND bcs.environment = $2 AND bcs.kind = 'plan_change' AND bcs.origin_order_id = $3 AND bcs.status IN ('pending', 'open', 'completed') AND (bcs.waffo_order_id IS NULL OR NOT EXISTS (SELECT 1 FROM workspace_subscriptions ws WHERE ws.provider = 'waffo' AND ws.environment = bcs.environment AND ws.waffo_order_id = bcs.waffo_order_id)) RETURNING bcs.id", workspace_id, environment, origin_order_id }?;
        for ck_id in failed_ids { release_reserved_founding_in_tx(tx, ck_id).await?; }
        Ok(())
    }

    fn handle_checkout_webhook(tx: &mut PgTx<'_>, live_env: &str, event_type: &str, event_at: DateTime<Utc>, order_id: &Option<String>, billing: &BillingDomainConfig, data: &Value) -> ApiResult<(Option<Uuid>, &'static str)> => {
        let Some(sid) = raw_str(data, "sessionId") else { return Ok((None, "processed")) };
        let Some(r) = q_opt! { &mut **tx, "SELECT id, workspace_id, founding_lock, status, expires_at FROM billing_checkout_sessions WHERE waffo_session_id = $1 AND environment = $2 FOR UPDATE", sid, live_env }? else { return Ok((None, "processed")) };
        let (ck_id, ws_id, is_founding, cur_st, expires_at) = row_tuple! { r => "id": Uuid, "workspace_id": Uuid, "founding_lock": bool, "status": String, "expires_at": Option<DateTime<Utc>> };
        // Judge expiry at the signed event time (not webhook processing time) so late/retried
        // deliveries for checkouts paid before expiry are still honored.
        let past_expiry = expires_at.is_some_and(|exp| checkout_expired_at(exp, event_at));
        if event_type == "checkout.expired" {
            if !matches!(cur_st.as_str(), "pending" | "open") { return Ok((Some(ws_id), "ignored")); }
            q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'expired', updated_at = now() WHERE id = $1", ck_id }?;
            release_reserved_founding_in_tx(tx, ck_id).await?;
        } else if matches!(cur_st.as_str(), "failed" | "expired") || (matches!(cur_st.as_str(), "pending" | "open") && past_expiry) {
            if matches!(cur_st.as_str(), "pending" | "open") && past_expiry {
                q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'expired', updated_at = now() WHERE id = $1", ck_id }?;
                release_reserved_founding_in_tx(tx, ck_id).await?;
            }
            return Ok((Some(ws_id), "ignored"));
        } else {
            let updated = q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'completed', waffo_order_id = COALESCE($2, waffo_order_id), updated_at = now() WHERE id = $1 AND status IN ('pending', 'open', 'completed')", ck_id, order_id }?;
            if updated.rows_affected() == 0 {
                return Ok((Some(ws_id), "ignored"));
            }
            if is_founding {
                if let Some(oid) = order_id {
                    let claimed = claim_founding_lock_in_tx(tx, ws_id, live_env, Some(ck_id), oid, billing.founding_lock_cap).await?;
                    if !claimed {
                        release_reserved_founding_in_tx(tx, ck_id).await?;
                        record_billing_audit_in_tx(tx, ws_id, "billing.founding_lock.cap_exceeded", oid, json!({
                            "provider": "waffo", "environment": live_env, "checkout_session_id": ck_id, "event_type": event_type,
                        })).await?;
                    }
                } else {
                    // Only extend a still-live reservation within the founding cap; never resurrect an expired reservation (M48).
                    q_exec! { &mut **tx, "SELECT pg_advisory_xact_lock($1)", FOUNDING_LOCK_ADVISORY_KEY }?;
                    let cap = billing.founding_lock_cap.max(0);
                    let used: i64 = sc_one! { &mut **tx, "SELECT count(*)::bigint FROM billing_founding_claims WHERE environment = $1 AND workspace_id <> $2 AND (status = 'claimed' OR (status = 'reserved' AND reserved_until > now()))", live_env, ws_id }?;
                    if used < cap {
                        q_exec! { &mut **tx, "UPDATE billing_founding_claims SET reserved_until = GREATEST(reserved_until, now() + interval '24 hours'), updated_at = now() WHERE checkout_session_id = $1 AND status = 'reserved' AND reserved_until > now()", ck_id }?;
                    } else {
                        release_reserved_founding_in_tx(tx, ck_id).await?;
                    }
                }
            }
        }
        Ok((Some(ws_id), "processed"))
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_subscription_webhook(tx: &mut PgTx<'_>, live_env: &str, event_type: &str, event_at: DateTime<Utc>, oid: &str, billing: &BillingDomainConfig, data: &Value, app_base_url: &str, max_pending_mail: i64) -> ApiResult<(Option<Uuid>, &'static str)> => {
        let Some(ctx) = resolve_subscription_context(tx, live_env, event_type, billing, data).await? else {
            if event_type == "subscription.plan_change_failed" {
                let failed_rows = q_all! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'failed', updated_at = now() WHERE environment = $1 AND kind = 'plan_change' AND waffo_order_id = $2 RETURNING id, workspace_id", live_env, oid }?;
                if failed_rows.is_empty() { return Ok((None, "ignored")); }
                let mut ws = None;
                for r in &failed_rows {
                    let (ck_id, ws_id) = row_tuple! { r => "id": Uuid, "workspace_id": Uuid };
                    ws = Some(ws_id);
                    release_reserved_founding_in_tx(tx, ck_id).await?;
                    clear_pending_plan_in_tx(tx, ws_id, live_env).await?;
                }
                return Ok((ws, "processed"));
            }
            return Ok((None, "ignored"));
        };

        let ws_id = ctx.workspace_id;
        if let Some(ex) = q_opt! { &mut **tx, "SELECT status, last_event_at, superseded_by_order_id FROM workspace_subscriptions WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2 FOR UPDATE", live_env, oid }?
            && is_stale_sub_row(&ex, event_at, event_type)
        {
            return Ok((Some(ws_id), "ignored"));
        }

        match event_type {
            "subscription.plan_change_scheduled" => {
                let effective_at = parse_waffo_datetime(data.get("planChange").and_then(|pc| raw_str(pc, "effectiveDate")));
                let ck_state = match ctx.checkout_session_id {
                    Some(ck_id) => q_opt! { &mut **tx, "SELECT id, status, origin_order_id, expires_at FROM billing_checkout_sessions WHERE id = $1 AND environment = $2 FOR UPDATE", ck_id, live_env }?,
                    None => q_opt! { &mut **tx, "SELECT id, status, origin_order_id, expires_at FROM billing_checkout_sessions WHERE workspace_id = $1 AND environment = $2 AND waffo_order_id = $3 ORDER BY created_at DESC LIMIT 1 FOR UPDATE", ws_id, live_env, oid }?,
                };
                let session_failed = ck_state.as_ref().is_some_and(|r| {
                    let st = r.get::<String, _>("status");
                    let exp = r.get::<Option<DateTime<Utc>>, _>("expires_at");
                    matches!(st.as_str(), "failed" | "expired")
                        || (matches!(st.as_str(), "pending" | "open") && exp.is_some_and(|e| checkout_expired_at(e, event_at)))
                });
                let failed_evt: bool = sc_one! { &mut **tx, "SELECT EXISTS(SELECT 1 FROM billing_webhook_events WHERE provider = 'waffo' AND environment = $1 AND event_type = 'subscription.plan_change_failed' AND waffo_order_id = $2)", live_env, oid }?;
                let origin_active: bool = match ck_state.as_ref().and_then(|r| r.get::<Option<String>, _>("origin_order_id")) {
                    Some(orig) => sc_one! { &mut **tx, "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND waffo_order_id = $3 AND status IN ('active', 'canceling'))", ws_id, live_env, orig }?,
                    None => sc_one! { &mut **tx, "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling'))", ws_id, live_env }?,
                };
                if session_failed || failed_evt || !origin_active {
                    if !origin_active && let Some(ref ck_r) = ck_state && !matches!(ck_r.get::<String, _>("status").as_str(), "failed" | "expired") {
                        let ck_id: Uuid = ck_r.get("id");
                        q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'failed', updated_at = now() WHERE id = $1 AND environment = $2", ck_id, live_env }?;
                        release_reserved_founding_in_tx(tx, ck_id).await?;
                    }
                    return Ok((Some(ws_id), "ignored"));
                }
                if let Some(ref ck_r) = ck_state {
                    let ck_id: Uuid = ck_r.get("id");
                    q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'completed', waffo_order_id = COALESCE(waffo_order_id, $2), updated_at = now() WHERE id = $1 AND environment = $3 AND status NOT IN ('failed', 'expired')", ck_id, oid, live_env }?;
                }
                q_exec! { &mut **tx, "UPDATE workspace_subscriptions SET pending_plan_tier = $2, pending_plan_effective_at = $3, updated_at = now() WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $4 AND kind = 'plan' AND status IN ('active', 'canceling')", ws_id, &ctx.plan_tier, effective_at, live_env }?;
            }
            "subscription.plan_change_failed" => {
                let failed_ids: Vec<Uuid> = sc_all! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'failed', waffo_order_id = COALESCE(waffo_order_id, $3), updated_at = now() WHERE workspace_id = $1 AND environment = $2 AND kind = 'plan_change' AND (waffo_order_id = $3 OR ($4::uuid IS NOT NULL AND id = $4)) RETURNING id", ws_id, live_env, oid, ctx.checkout_session_id }?;
                for ck_id in failed_ids { release_reserved_founding_in_tx(tx, ck_id).await?; }
                clear_pending_plan_in_tx(tx, ws_id, live_env).await?;
            }
            _ => {
                let (period_start, period_end, canceled_at) = (parse_waffo_datetime(raw_str(data, "currentPeriodStart")), parse_waffo_datetime(raw_str(data, "currentPeriodEnd")), parse_waffo_datetime(raw_str(data, "canceledAt")));
                let (buyer_email, product_name) = (raw_str(data, "buyerEmail").map(str::to_owned), raw_str(data, "productName").map(str::to_owned));
                let currency = raw_str(data, "currency").unwrap_or("USD").to_ascii_uppercase();
                let amount_display = data.get("planPrice").and_then(|p| raw_str(p, "total")).or_else(|| raw_str(data, "amount")).map(str::to_owned);

                let newer_oid: Option<String> = if ctx.kind == "plan" && matches!(event_type, "subscription.plan_changed" | "subscription.activated") {
                    sc_opt! { &mut **tx, "SELECT waffo_order_id FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND waffo_order_id <> $3 AND status IN ('active', 'canceling', 'past_due') AND last_event_at > $4 ORDER BY last_event_at DESC LIMIT 1", ws_id, live_env, oid, event_at }?
                } else {
                    None
                };
                if let Some(newer) = newer_oid {
                    q_exec! { &mut **tx, "INSERT INTO workspace_subscriptions (id, workspace_id, provider, environment, kind, plan_tier, billing_period, status, waffo_order_id, waffo_product_id, waffo_product_name, buyer_email, buyer_identity, currency, amount_display, founding_lock, storage_packs, current_period_start, current_period_end, canceled_at, last_event_at, last_event_type, superseded_by_order_id) VALUES ($1, $2, 'waffo', $3, $4, $5, $6, 'replaced', $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, 'subscription.replaced', $20) ON CONFLICT (provider, environment, waffo_order_id) DO UPDATE SET status = 'replaced', superseded_by_order_id = COALESCE(workspace_subscriptions.superseded_by_order_id, EXCLUDED.superseded_by_order_id), canceled_at = COALESCE(workspace_subscriptions.canceled_at, EXCLUDED.canceled_at), last_event_at = GREATEST(COALESCE(workspace_subscriptions.last_event_at, EXCLUDED.last_event_at), EXCLUDED.last_event_at), updated_at = now()", Uuid::new_v4(), ws_id, live_env, &ctx.kind, &ctx.plan_tier, &ctx.billing_period, oid, &ctx.waffo_product_id, &product_name, &buyer_email, &ctx.buyer_identity, &currency, &amount_display, ctx.founding_lock, ctx.storage_packs, period_start, period_end, event_at, event_at, &newer }?;
                    return Ok((Some(ws_id), "ignored"));
                }

                let next_st = match event_type {
                    "subscription.canceling" => "canceling",
                    "subscription.past_due" => "past_due",
                    "subscription.canceled" => "canceled",
                    _ => "active",
                };
                let clear_cancel = matches!(event_type, "subscription.activated" | "subscription.renewed" | "subscription.recovered" | "subscription.uncanceled" | "subscription.plan_changed");
                if event_type == "subscription.plan_changed" && ctx.kind == "plan" {
                    q_exec! { &mut **tx, "UPDATE workspace_subscriptions SET status = 'replaced', superseded_by_order_id = $3, canceled_at = COALESCE(canceled_at, now()), last_event_at = GREATEST(COALESCE(last_event_at, $4), $4), last_event_type = 'subscription.replaced', pending_plan_tier = NULL, pending_plan_effective_at = NULL, updated_at = now() WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND waffo_order_id <> $3 AND status IN ('active', 'canceling', 'past_due') AND (last_event_at IS NULL OR last_event_at <= $4)", ws_id, live_env, oid, event_at }?;
                }
                let checkout_terminal_denied = if let Some(ext_id) = str_at(data, "orderMerchantExternalId") {
                    let st_row = q_opt! { &mut **tx, "SELECT id, status, expires_at FROM billing_checkout_sessions WHERE merchant_external_id = $1 AND environment = $2 FOR UPDATE", ext_id, live_env }?;
                    if let Some(r) = st_row {
                        let (ck_id, st, exp) = row_tuple! { r => "id": Uuid, "status": String, "expires_at": Option<DateTime<Utc>> };
                        let expired_now = matches!(st.as_str(), "pending" | "open") && exp.is_some_and(|e| checkout_expired_at(e, event_at));
                        if matches!(st.as_str(), "failed" | "expired") || expired_now {
                            if expired_now {
                                q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'expired', updated_at = now() WHERE id = $1", ck_id }?;
                                release_reserved_founding_in_tx(tx, ck_id).await?;
                            }
                            true
                        } else {
                            q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'completed', waffo_order_id = $2, updated_at = now() WHERE id = $1 AND status NOT IN ('failed', 'expired')", ck_id, oid }?;
                            false
                        }
                    } else {
                        false
                    }
                } else if let Some(ck_id) = ctx.checkout_session_id {
                    let st_row = q_opt! { &mut **tx, "SELECT status, expires_at FROM billing_checkout_sessions WHERE id = $1 AND environment = $2 FOR UPDATE", ck_id, live_env }?;
                    if let Some(r) = st_row {
                        let (st, exp) = row_tuple! { r => "status": String, "expires_at": Option<DateTime<Utc>> };
                        let expired_now = matches!(st.as_str(), "pending" | "open") && exp.is_some_and(|e| checkout_expired_at(e, event_at));
                        if matches!(st.as_str(), "failed" | "expired") || expired_now {
                            if expired_now {
                                q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'expired', updated_at = now() WHERE id = $1", ck_id }?;
                                release_reserved_founding_in_tx(tx, ck_id).await?;
                            }
                            true
                        } else {
                            q_exec! { &mut **tx, "UPDATE billing_checkout_sessions SET status = 'completed', waffo_order_id = $2, updated_at = now() WHERE id = $1 AND status NOT IN ('failed', 'expired')", ck_id, oid }?;
                            false
                        }
                    } else {
                        false
                    }
                } else {
                    false
                };
                if event_type == "subscription.canceled" && ctx.kind == "plan" { fail_pending_plan_change_sessions_for_origin_in_tx(tx, ws_id, live_env, oid).await?; }
                let mut effective_founding_lock = ctx.founding_lock;
                if ctx.founding_lock && next_st == "active" {
                    if checkout_terminal_denied {
                        effective_founding_lock = false;
                        record_billing_audit_in_tx(tx, ws_id, "billing.founding_lock.expired_checkout_rejected", oid, json!({
                            "provider": "waffo", "environment": live_env, "event_type": event_type,
                        })).await?;
                    } else if !claim_founding_lock_in_tx(tx, ws_id, live_env, ctx.checkout_session_id, oid, billing.founding_lock_cap).await? {
                        effective_founding_lock = false;
                        record_billing_audit_in_tx(tx, ws_id, "billing.founding_lock.cap_exceeded", oid, json!({
                            "provider": "waffo", "environment": live_env, "event_type": event_type,
                        })).await?;
                    }
                }
                q_exec! { &mut **tx, "INSERT INTO workspace_subscriptions (id, workspace_id, provider, environment, kind, plan_tier, billing_period, status, waffo_order_id, waffo_product_id, waffo_product_name, buyer_email, buyer_identity, currency, amount_display, founding_lock, storage_packs, current_period_start, current_period_end, canceled_at, last_event_at, last_event_type) VALUES ($1, $2, 'waffo', $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $21, $22) ON CONFLICT (provider, environment, waffo_order_id) DO UPDATE SET plan_tier = EXCLUDED.plan_tier, billing_period = EXCLUDED.billing_period, status = EXCLUDED.status, waffo_product_id = COALESCE(EXCLUDED.waffo_product_id, workspace_subscriptions.waffo_product_id), waffo_product_name = COALESCE(EXCLUDED.waffo_product_name, workspace_subscriptions.waffo_product_name), buyer_email = COALESCE(EXCLUDED.buyer_email, workspace_subscriptions.buyer_email), buyer_identity = COALESCE(EXCLUDED.buyer_identity, workspace_subscriptions.buyer_identity), currency = EXCLUDED.currency, amount_display = COALESCE(EXCLUDED.amount_display, workspace_subscriptions.amount_display), founding_lock = EXCLUDED.founding_lock, storage_packs = EXCLUDED.storage_packs, current_period_start = COALESCE(EXCLUDED.current_period_start, workspace_subscriptions.current_period_start), current_period_end = COALESCE(EXCLUDED.current_period_end, workspace_subscriptions.current_period_end), canceled_at = CASE WHEN $20 THEN NULL ELSE COALESCE(EXCLUDED.canceled_at, workspace_subscriptions.canceled_at) END, last_event_at = GREATEST(COALESCE(workspace_subscriptions.last_event_at, EXCLUDED.last_event_at), EXCLUDED.last_event_at), last_event_type = EXCLUDED.last_event_type, pending_plan_tier = NULL, pending_plan_effective_at = NULL, updated_at = now()", Uuid::new_v4(), ws_id, live_env, &ctx.kind, &ctx.plan_tier, &ctx.billing_period, next_st, oid, &ctx.waffo_product_id, &product_name, &buyer_email, &ctx.buyer_identity, &currency, &amount_display, effective_founding_lock, ctx.storage_packs, period_start, period_end, canceled_at, clear_cancel, event_at, event_type }?;
                if ctx.kind == "self_hosted_license"
                    && matches!(
                        event_type,
                        "subscription.activated"
                            | "subscription.renewed"
                            | "subscription.recovered"
                            | "subscription.plan_changed"
                    )
                {
                    let ws_name: String = sc_opt! { &mut **tx, "SELECT name FROM workspaces WHERE id = $1", ws_id }?.unwrap_or_default();
                    let mut effective_buyer_email: Option<String> = buyer_email
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| s.contains('@'))
                        .map(str::to_string);
                    if effective_buyer_email.is_none() {
                        effective_buyer_email = sc_opt! {
                            &mut **tx,
                            "SELECT buyer_email FROM workspace_subscriptions WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2",
                            live_env,
                            oid
                        }?
                        .and_then(|s: Option<String>| s)
                        .map(|s| s.trim().to_string())
                        .filter(|s| s.contains('@'));
                    }
                    if effective_buyer_email.is_none() {
                        effective_buyer_email = sc_opt! {
                            &mut **tx,
                            "SELECT buyer_email FROM billing_checkout_sessions
                             WHERE workspace_id = $1 AND environment = $2
                               AND (waffo_order_id = $3 OR ($4::uuid IS NOT NULL AND id = $4))
                             ORDER BY created_at DESC LIMIT 1",
                            ws_id,
                            live_env,
                            oid,
                            ctx.checkout_session_id
                        }?
                        .and_then(|s: Option<String>| s)
                        .map(|s| s.trim().to_string())
                        .filter(|s| s.contains('@'));
                    }
                    if effective_buyer_email.is_none() {
                        effective_buyer_email = sc_opt! {
                            &mut **tx,
                            "SELECT u.email FROM memberships m JOIN users u ON u.id = m.user_id
                             WHERE m.workspace_id = $1 AND m.role = 'owner'
                               AND m.deactivated_at IS NULL AND u.deactivated_at IS NULL
                             ORDER BY m.joined_at ASC LIMIT 1",
                            ws_id
                        }?
                        .map(|s: String| s.trim().to_string())
                        .filter(|s| s.contains('@'));
                    }
                    let force_rotate = matches!(
                        event_type,
                        "subscription.renewed"
                            | "subscription.recovered"
                            | "subscription.plan_changed"
                    );
                    if let Some(issued) = crate::ee::maybe_auto_issue_for_waffo_order_in_tx(
                        tx,
                        &ctx.plan_tier,
                        &ctx.billing_period,
                        oid,
                        Some(ws_id),
                        effective_buyer_email.as_deref(),
                        Some(ws_name.as_str()).filter(|s| !s.is_empty()),
                        period_end,
                        force_rotate,
                        event_at,
                    )
                    .await?
                    {
                        let _ = crate::email_tokens::enqueue_license_issued_mail_in_tx(
                            tx,
                            Some(ws_id),
                            effective_buyer_email.as_deref(),
                            &issued.tier,
                            oid,
                            &issued.expires_at,
                            &issued.license_blob,
                            app_base_url,
                            max_pending_mail,
                        )
                        .await?;
                    }
                }
                let prefer_waffo = ctx.kind == "plan" && matches!(event_type, "subscription.activated" | "subscription.plan_changed");
                let trigger = if event_type == "subscription.canceled" && ctx.kind == "plan" {
                    QuotaRecomputeTrigger::SubscriptionRevoked
                } else {
                    QuotaRecomputeTrigger::Normal
                };
                let (next_lifecycle, next_grace) = recompute_workspace_quota_with_trigger_in_tx(tx, ws_id, live_env, prefer_waffo, trigger).await?;
                if ctx.kind == "plan" && event_type == "subscription.past_due" && next_lifecycle == "grace_period" {
                    let ws_name: String = sc_opt! { &mut **tx, "SELECT name FROM workspaces WHERE id = $1", ws_id }?.unwrap_or_default();
                    let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                        tx,
                        ws_id,
                        "billing_grace_period",
                        app_base_url,
                        json!({
                            "workspace_id": ws_id,
                            "workspace_name": ws_name,
                            "grace_ends_at": next_grace,
                        }),
                        max_pending_mail,
                    ).await?;
                } else if ctx.kind == "plan" && event_type == "subscription.canceled" && next_lifecycle == "read_only_frozen" {
                    let ws_name: String = sc_opt! { &mut **tx, "SELECT name FROM workspaces WHERE id = $1", ws_id }?.unwrap_or_default();
                    let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                        tx,
                        ws_id,
                        "billing_trial_expired",
                        app_base_url,
                        json!({
                            "workspace_id": ws_id,
                            "workspace_name": ws_name,
                            "reason": "canceled",
                        }),
                        max_pending_mail,
                    ).await?;
                }
                record_billing_audit_in_tx(tx, ws_id, &format!("billing.{event_type}"), oid, json!({
                    "provider": "waffo", "environment": live_env, "kind": ctx.kind, "plan_tier": ctx.plan_tier,
                    "billing_period": ctx.billing_period, "status": next_st, "founding_lock": effective_founding_lock, "storage_packs": ctx.storage_packs,
                    "lifecycle_status": next_lifecycle,
                })).await?;
            }
        }
        Ok((Some(ws_id), "processed"))
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_refund_webhook(tx: &mut PgTx<'_>, live_env: &str, event_type: &str, event_at: DateTime<Utc>, oid: &str, billing: &BillingDomainConfig, data: &Value, app_base_url: &str, max_pending_mail: i64) -> ApiResult<(Option<Uuid>, &'static str, Vec<Uuid>, &'static str)> => {
        let is_chargeback = matches!(event_type, "chargeback.created" | "dispute.created" | "payment.chargeback");
        let partial_only = !is_chargeback && is_partial_non_revoking_refund(data);
        let refunded_amt = data.get("refundedAmount").or_else(|| data.get("amount")).cloned();
        let original_amt = data.get("originalChargedAmount").or_else(|| data.get("originalPayment").and_then(|p| p.get("total"))).or_else(|| data.get("total")).cloned();

        let unlocked_ws: Option<Uuid> = sc_opt! { &mut **tx, "SELECT workspace_id FROM workspace_subscriptions WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2", live_env, oid }?;
        let mut resolved_ctx = None;
        let locked_ws: Option<Uuid> = match unlocked_ws {
            Some(ws_id) => sc_opt! { &mut **tx, "SELECT id FROM workspaces WHERE id = $1 FOR UPDATE", ws_id }?,
            None => {
                resolved_ctx = resolve_subscription_context(tx, live_env, event_type, billing, data).await?;
                resolved_ctx.as_ref().map(|c| c.workspace_id)
            }
        };
        let existing_sub = if locked_ws.is_some() {
            q_opt! { &mut **tx, "SELECT workspace_id, kind, plan_tier, status, last_event_at, superseded_by_order_id FROM workspace_subscriptions WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2 FOR UPDATE", live_env, oid }?
        } else {
            None
        };

        let last_evt = if is_chargeback { event_type } else { "refund.succeeded" };
        let audit_action = if is_chargeback { format!("billing.{event_type}") } else { "billing.refund.succeeded".to_string() };
        let freeze_reason = if is_chargeback { "chargeback" } else { "refund" };
        let mut revoked_jtis = Vec::new();
        if !partial_only {
            revoked_jtis = crate::ee::revoke_licenses_for_order_in_tx(tx, oid, freeze_reason).await?;
        }

        if let Some(sub) = existing_sub {
            let (ws_id, sub_kind, sub_tier) = row_tuple! { sub => "workspace_id": Uuid, "kind": String, "plan_tier": String };
            if partial_only {
                record_billing_audit_in_tx(tx, ws_id, "billing.refund.partial", oid, json!({
                    "provider": "waffo", "environment": live_env, "kind": sub_kind, "plan_tier": sub_tier,
                    "revoked": false, "refunded_amount": refunded_amt, "original_amount": original_amt,
                })).await?;
            } else if is_stale_sub_row(&sub, event_at, last_evt) {
                return Ok((Some(ws_id), "ignored", revoked_jtis, freeze_reason));
            } else {
                q_exec! { &mut **tx, "UPDATE workspace_subscriptions SET status = 'canceled', canceled_at = COALESCE(canceled_at, $3), last_event_at = GREATEST(COALESCE(last_event_at, $3), $3), last_event_type = $4, pending_plan_tier = NULL, pending_plan_effective_at = NULL, updated_at = now() WHERE provider = 'waffo' AND environment = $1 AND waffo_order_id = $2", live_env, oid, event_at, last_evt }?;
                if sub_kind == "plan" { fail_pending_plan_change_sessions_for_origin_in_tx(tx, ws_id, live_env, oid).await?; }
                let trigger = if sub_kind == "plan" {
                    if is_chargeback {
                        QuotaRecomputeTrigger::Chargeback
                    } else {
                        QuotaRecomputeTrigger::SubscriptionRevoked
                    }
                } else {
                    QuotaRecomputeTrigger::Normal
                };
                let (next_lifecycle, _) = recompute_workspace_quota_with_trigger_in_tx(tx, ws_id, live_env, false, trigger).await?;
                if sub_kind == "plan" && next_lifecycle == "read_only_frozen" {
                    let ws_name: String = sc_opt! { &mut **tx, "SELECT name FROM workspaces WHERE id = $1", ws_id }?.unwrap_or_default();
                    let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                        tx,
                        ws_id,
                        "billing_trial_expired",
                        app_base_url,
                        json!({
                            "workspace_id": ws_id,
                            "workspace_name": ws_name,
                            "reason": freeze_reason,
                        }),
                        max_pending_mail,
                    ).await?;
                }
                record_billing_audit_in_tx(tx, ws_id, &audit_action, oid, json!({
                    "provider": "waffo", "environment": live_env, "kind": sub_kind, "plan_tier": sub_tier,
                    "revoked": true, "chargeback": is_chargeback, "lifecycle_status": next_lifecycle,
                    "revoked_license_jtis": revoked_jtis.iter().map(Uuid::to_string).collect::<Vec<_>>(),
                    "refunded_amount": refunded_amt, "original_amount": original_amt,
                })).await?;
            }
            return Ok((Some(ws_id), "processed", revoked_jtis, freeze_reason));
        }

        let Some(ctx) = resolved_ctx else {
            let status = if revoked_jtis.is_empty() { "ignored" } else { "processed" };
            return Ok((None, status, revoked_jtis, freeze_reason));
        };
        if !partial_only {
            let currency = raw_str(data, "currency").unwrap_or("USD").to_ascii_uppercase();
            q_exec! { &mut **tx, "INSERT INTO workspace_subscriptions (id, workspace_id, provider, environment, kind, plan_tier, billing_period, status, waffo_order_id, waffo_product_id, buyer_identity, currency, founding_lock, storage_packs, canceled_at, last_event_at, last_event_type) VALUES ($1, $2, 'waffo', $3, $4, $5, $6, 'canceled', $7, $8, $9, $10, $11, $12, $13, $13, $14) ON CONFLICT (provider, environment, waffo_order_id) DO NOTHING", Uuid::new_v4(), ctx.workspace_id, live_env, &ctx.kind, &ctx.plan_tier, &ctx.billing_period, oid, &ctx.waffo_product_id, &ctx.buyer_identity, &currency, ctx.founding_lock, ctx.storage_packs, event_at, last_evt }?;
            if ctx.kind == "plan" { fail_pending_plan_change_sessions_for_origin_in_tx(tx, ctx.workspace_id, live_env, oid).await?; }
            let trigger = if ctx.kind == "plan" {
                if is_chargeback {
                    QuotaRecomputeTrigger::Chargeback
                } else {
                    QuotaRecomputeTrigger::SubscriptionRevoked
                }
            } else {
                QuotaRecomputeTrigger::Normal
            };
            let (next_lifecycle, _) = recompute_workspace_quota_with_trigger_in_tx(tx, ctx.workspace_id, live_env, false, trigger).await?;
            if ctx.kind == "plan" && next_lifecycle == "read_only_frozen" {
                let ws_name: String = sc_opt! { &mut **tx, "SELECT name FROM workspaces WHERE id = $1", ctx.workspace_id }?.unwrap_or_default();
                let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                    tx,
                    ctx.workspace_id,
                    "billing_trial_expired",
                    app_base_url,
                    json!({
                        "workspace_id": ctx.workspace_id,
                        "workspace_name": ws_name,
                        "reason": freeze_reason,
                    }),
                    max_pending_mail,
                ).await?;
            }
        }
        Ok((Some(ctx.workspace_id), "processed", revoked_jtis, freeze_reason))
    }

    pub fn process_waffo_webhook(pool: &PgPool, raw_body: &[u8], signature_header: Option<&str>, billing: &BillingDomainConfig, use_local_key: bool, now_ms: i64) -> ApiResult<WebhookProcessOutcome> => {
        process_waffo_webhook_with_options(pool, raw_body, signature_header, billing, use_local_key, now_ms, None, 2000).await
    }

    #[allow(clippy::too_many_arguments)]
    pub fn process_waffo_webhook_with_options(pool: &PgPool, raw_body: &[u8], signature_header: Option<&str>, billing: &BillingDomainConfig, use_local_key: bool, now_ms: i64, app_base_url: Option<&str>, max_pending_mail: i64) -> ApiResult<WebhookProcessOutcome> => {
        // Step 1 (pure memory, no DB): validate signature header syntax, timestamp window,
        // base64 decoding, and RSA signature length before touching PostgreSQL.
        let sig_header = signature_header.map(str::trim).filter(|s| !s.is_empty()).ok_or(ApiError::Unauthorized)?;
        let (t_raw, sig_ts_ms, sig_bytes) = parse_waffo_webhook_signature_header(sig_header, now_ms).map_err(|reason| {
            tracing::warn!(reason, "rejected Waffo webhook with invalid signature");
            ApiError::Unauthorized
        })?;
        if !(256..=1024).contains(&sig_bytes.len()) {
            tracing::warn!(sig_len = sig_bytes.len(), "rejected Waffo webhook with invalid signature length");
            return Err(ApiError::Unauthorized);
        }
        let signed = [t_raw.as_bytes(), b".", raw_body].concat();

        // Step 2 (outside any transaction): verify RSA signature against the in-memory runtime
        // snapshot key first; only on mismatch for valid webhook JSON fall back to a bounded
        // unlocked live read of `platform_settings` so rotated keys work without ever opening
        // a DB transaction or holding `FOR SHARE` on unauthenticated traffic.
        let (snap_billing, _, _) = apply_live_billing_overrides(billing, None);
        let snap_pub_res = resolve_webhook_public_key_pkcs1(&snap_billing, use_local_key);
        if matches!(snap_pub_res, Err(ApiError::Forbidden)) {
            return Err(ApiError::Forbidden);
        }
        let snap_verified_pk = match &snap_pub_res {
            Ok(pk)
                if UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, pk)
                    .verify(&signed, &sig_bytes)
                    .is_ok() =>
            {
                Some(pk.clone())
            }
            _ => None,
        };

        let (verified_pub_pkcs1, event, event_type, event_id) = if let Some(pk) = snap_verified_pk {
            let event: Value = serde_json::from_slice(raw_body).map_err(|_| ApiError::bad_request("invalid_webhook_payload", "Webhook 请求体不是有效 JSON"))?;
            let event_type = str_at(&event, "eventType").ok_or_else(|| ApiError::bad_request("invalid_webhook_payload", "缺少 eventType"))?.to_string();
            let event_id = str_at(&event, "eventId").or_else(|| str_at(&event, "id")).ok_or_else(|| ApiError::bad_request("invalid_webhook_payload", "缺少 eventId"))?.to_string();
            (pk, event, event_type, event_id)
        } else {
            let parsed_event = serde_json::from_slice::<Value>(raw_body).ok().and_then(|event| {
                let event_type = str_at(&event, "eventType")?.to_string();
                let event_id = str_at(&event, "eventId").or_else(|| str_at(&event, "id"))?.to_string();
                Some((event, event_type, event_id))
            });
            let Some((event, event_type, event_id)) = parsed_event else {
                match snap_pub_res {
                    Ok(_) => {
                        tracing::warn!(reason = "signature_mismatch", "rejected Waffo webhook with invalid signature");
                        return Err(ApiError::Unauthorized);
                    }
                    Err(err) => return Err(err),
                }
            };
            let live_cfg_unlocked: Option<Value> = {
                let _permit = tokio::time::timeout(
                    std::time::Duration::from_millis(250),
                    shared_webhook_live_key_semaphore().clone().acquire_owned(),
                )
                .await
                .map_err(|_| ApiError::service_unavailable("billing_busy", "支付服务当前请求繁忙，请稍后重试", 5))?
                .map_err(|_| ApiError::Internal(anyhow!("waffo webhook live key semaphore closed")))?;
                sc_opt! { pool, "SELECT config_public FROM platform_settings WHERE domain = 'billing'" }?
            };
            let (fallback_billing, _, _) = apply_live_billing_overrides(billing, live_cfg_unlocked.as_ref());
            let fallback_pk = resolve_webhook_public_key_pkcs1(&fallback_billing, use_local_key)?;
            if snap_pub_res.as_deref().ok() == Some(fallback_pk.as_slice()) {
                tracing::warn!(reason = "signature_mismatch", "rejected Waffo webhook with invalid signature");
                return Err(ApiError::Unauthorized);
            }
            if UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &fallback_pk)
                .verify(&signed, &sig_bytes)
                .is_err()
            {
                tracing::warn!(reason = "signature_mismatch", "rejected Waffo webhook with invalid signature");
                return Err(ApiError::Unauthorized);
            }
            (fallback_pk, event, event_type, event_id)
        };

        let event_at = parse_waffo_datetime(raw_str(&event, "timestamp")).or_else(|| DateTime::from_timestamp_millis(sig_ts_ms)).unwrap_or_else(Utc::now);
        let store_id = str_at(&event, "storeId").unwrap_or("").to_string();
        let mode = str_at(&event, "mode").map_or_else(|| "test".into(), str::to_ascii_lowercase);

        // Step 3 (only AFTER cryptographic signature verification succeeds): open the DB
        // transaction, acquire `FOR SHARE` on the live `billing` row, and assert that live
        // `(environment, store_id, webhook_public_key, local_webhook_public_key)` still match
        // the verified key/env/store so rotations or clears take effect immediately (X-d00ea42afa).
        let mut tx = pool.begin().await?;
        let live_cfg: Option<Value> = sc_opt! { &mut *tx, "SELECT config_public FROM platform_settings WHERE domain = 'billing' FOR SHARE" }?;
        let (live_billing, live_env, live_store) = apply_live_billing_overrides(billing, live_cfg.as_ref());
        let live_pub_pkcs1 = match resolve_webhook_public_key_pkcs1(&live_billing, use_local_key) {
            Ok(pk) => pk,
            Err(ApiError::Forbidden) => return Err(ApiError::Forbidden),
            Err(_) => {
                tracing::warn!("rejected Waffo webhook because live webhook public key was cleared or invalid");
                return Err(ApiError::Unauthorized);
            }
        };
        if live_pub_pkcs1 != verified_pub_pkcs1 {
            tracing::warn!("rejected Waffo webhook because live webhook public key changed concurrently");
            return Err(ApiError::Unauthorized);
        }

        if mode != live_env || (use_local_key && live_env == "prod") || (!live_store.is_empty() && store_id != live_store) {
            tracing::warn!(mode, live_env, store_id, live_store, "rejected Waffo webhook for mismatched live env or store");
            return Err(ApiError::Forbidden);
        }

        let data = event.get("data").cloned().unwrap_or_else(|| json!({}));
        let order_id = str_at(&data, "orderId").map(str::to_owned);

        let effective_base_url: String = match app_base_url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => sc_opt! { &mut *tx, "SELECT COALESCE(config_public->>'app_base_url', '') FROM platform_settings WHERE domain = 'release'" }?
                .unwrap_or_default(),
        };

        let inbox_id: Option<i64> = sc_opt! { &mut *tx, "INSERT INTO billing_webhook_events (provider, environment, store_id, event_type, event_id, waffo_order_id, payload, status) VALUES ('waffo', $1, $2, $3, $4, $5, $6, 'processed') ON CONFLICT (provider, environment, store_id, event_type, event_id) DO NOTHING RETURNING id", &mode, &store_id, &event_type, &event_id, &order_id, &event }?;
        let Some(inbox_id) = inbox_id else {
            tx.commit().await?;
            return Ok(WebhookProcessOutcome::Duplicate { event_type, event_id });
        };

        // Acquire the founding lock advisory key before any `workspaces` row lock
        // to match `prepare_checkout_in_tx`'s canonical lock order and avoid deadlocks.
        if matches!(
            event_type.as_str(),
            "checkout.completed" | "subscription.activated" | "subscription.renewed" | "subscription.recovered" | "subscription.uncanceled" | "subscription.plan_changed"
        ) {
            q_exec! { &mut *tx, "SELECT pg_advisory_xact_lock($1)", FOUNDING_LOCK_ADVISORY_KEY }?;
        }

        let mut revoked_jtis_post_commit: Vec<Uuid> = Vec::new();
        let mut revoked_reason_post_commit: &'static str = "refund";
        let (resolved_ws_id, final_status) = match event_type.as_str() {
            "checkout.completed" | "checkout.expired" => handle_checkout_webhook(&mut tx, &live_env, &event_type, event_at, &order_id, billing, &data).await?,
            "subscription.activated" | "subscription.renewed" | "subscription.recovered" | "subscription.uncanceled"
            | "subscription.canceling" | "subscription.past_due" | "subscription.canceled" | "subscription.plan_changed"
            | "subscription.plan_change_scheduled" | "subscription.plan_change_failed" => match order_id.as_deref() {
                Some(oid) => handle_subscription_webhook(&mut tx, &live_env, &event_type, event_at, oid, billing, &data, &effective_base_url, max_pending_mail).await?,
                None => (None, "ignored"),
            },
            "refund.succeeded" | "chargeback.created" | "dispute.created" | "payment.chargeback" => match order_id.as_deref() {
                Some(oid) => {
                    let (ws, st, jtis, rsn) = handle_refund_webhook(&mut tx, &live_env, &event_type, event_at, oid, billing, &data, &effective_base_url, max_pending_mail).await?;
                    revoked_jtis_post_commit = jtis;
                    revoked_reason_post_commit = rsn;
                    (ws, st)
                }
                None => (None, "ignored"),
            },
            "subscription.payment_succeeded" | "order.completed" => {
                let ws = resolve_subscription_context(&mut tx, &live_env, &event_type, billing, &data).await?.map(|c| c.workspace_id);
                (ws, "processed")
            }
            _ => (None, "ignored"),
        };

        let relay_url_fallback: String = if !revoked_jtis_post_commit.is_empty() {
            sc_opt! { &mut *tx, "SELECT COALESCE(config_public->>'relay_url', '') FROM platform_settings WHERE domain = 'push'" }?
                .unwrap_or_default()
        } else {
            String::new()
        };

        q_exec! { &mut *tx, "UPDATE billing_webhook_events SET workspace_id = $2, status = $3, processed_at = now() WHERE id = $1", inbox_id, resolved_ws_id, final_status }?;
        tx.commit().await?;

        if !revoked_jtis_post_commit.is_empty() {
            let http = reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .unwrap_or_default();
            crate::ee::notify_relay_revocations_best_effort(
                &http,
                pool,
                &relay_url_fallback,
                &revoked_jtis_post_commit,
                revoked_reason_post_commit,
            )
            .await;
        }

        Ok(if final_status == "ignored" {
            WebhookProcessOutcome::Ignored { event_type, event_id }
        } else {
            WebhookProcessOutcome::Processed { event_type, event_id, workspace_id: resolved_ws_id }
        })
    }

    pub fn run_billing_lifecycle_sweep(
        pool: &PgPool,
        plans: &PlansDomainConfig,
        billing_env: &str,
        app_base_url: &str,
        max_pending_mail: i64,
    ) -> ApiResult<BillingLifecycleSweepOutcome> => {
        if plans.self_hosted_unrestricted {
            return Ok(BillingLifecycleSweepOutcome::default());
        }
        let live_env = norm_env(billing_env);
        let mut out = BillingLifecycleSweepOutcome::default();
        let warn_days = plans.frozen_cleanup_warn_days.clamp(1, 365);
        let purge_days = plans.frozen_cleanup_purge_days.clamp(warn_days + 1, 730);
        let max_mail = max_pending_mail.clamp(10, 100_000);

        // 1. Freeze expired 14-day trials (never touch sponsored or active paid workspaces).
        let expired_trials: Vec<Uuid> = sc_all! {
            pool,
            "SELECT workspace_id FROM workspace_quotas
             WHERE lifecycle_status = 'trialing'
               AND plan_source <> 'sponsored'
               AND trial_ends_at IS NOT NULL
               AND trial_ends_at <= now()
             ORDER BY trial_ends_at ASC
             LIMIT 200"
        }?;
        for ws_id in expired_trials {
            let mut tx = pool.begin().await?;
            let Some(ws_name): Option<String> = sc_opt! { &mut *tx, "SELECT name FROM workspaces WHERE id = $1 FOR UPDATE", ws_id }? else {
                continue;
            };
            let Some(qrow) = q_opt! {
                &mut *tx,
                "SELECT lifecycle_status, plan_source, trial_ends_at FROM workspace_quotas WHERE workspace_id = $1 FOR UPDATE",
                ws_id
            }? else {
                continue;
            };
            let (ls, ps, te) = row_tuple! { qrow => "lifecycle_status": String, "plan_source": String, "trial_ends_at": Option<DateTime<Utc>> };
            if ls != "trialing" || ps == "sponsored" || te.is_none_or(|t| t > Utc::now()) {
                continue;
            }
            let has_paid: bool = sc_one! {
                &mut *tx,
                "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling'))",
                ws_id,
                live_env
            }?;
            if has_paid {
                q_exec! { &mut *tx, "UPDATE workspace_quotas SET lifecycle_status = 'active', trial_ends_at = NULL, storage_cleaned_at = NULL, updated_at = now() WHERE workspace_id = $1", ws_id }?;
                tx.commit().await?;
                continue;
            }
            if plans.is_cloud_trial_enabled() {
                q_exec! {
                    &mut *tx,
                    "UPDATE workspace_quotas
                     SET lifecycle_status = 'read_only_frozen',
                         plan_tier = 'free',
                         plan_source = 'system',
                         extra_storage_packs = 0,
                         frozen_at = COALESCE(frozen_at, now()),
                         updated_at = now()
                     WHERE workspace_id = $1",
                    ws_id
                }?;
                cancel_active_import_jobs_for_frozen_workspace_in_tx(&mut tx, ws_id).await?;
                out.trials_frozen += 1;
            } else {
                q_exec! {
                    &mut *tx,
                    "UPDATE workspace_quotas
                     SET lifecycle_status = 'active',
                         plan_tier = 'free',
                         plan_source = 'system',
                         extra_storage_packs = 0,
                         trial_ends_at = NULL,
                         frozen_at = NULL,
                         storage_cleaned_at = NULL,
                         updated_at = now()
                     WHERE workspace_id = $1",
                    ws_id
                }?;
            }
            let _ = crate::webhooks::enforce_workspace_webhook_limit_in_tx(&mut tx, ws_id, plans).await?;
            record_billing_audit_in_tx(&mut tx, ws_id, "billing.trial_expired", &ws_id.to_string(), json!({
                "trial_ends_at": te,
                "fallback_active_free": !plans.is_cloud_trial_enabled(),
            })).await?;
            if plans.is_cloud_trial_enabled() {
                let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                    &mut tx,
                    ws_id,
                    "billing_trial_expired",
                    app_base_url,
                    json!({
                        "workspace_id": ws_id,
                        "workspace_name": ws_name,
                        "reason": "trial_expired",
                    }),
                    max_mail,
                ).await?;
            }
            tx.commit().await?;
        }

        // 2. Freeze expired 7-day grace periods.
        let expired_graces: Vec<Uuid> = sc_all! {
            pool,
            "SELECT workspace_id FROM workspace_quotas
             WHERE lifecycle_status = 'grace_period'
               AND plan_source <> 'sponsored'
               AND grace_ends_at IS NOT NULL
               AND grace_ends_at <= now()
             ORDER BY grace_ends_at ASC
             LIMIT 200"
        }?;
        for ws_id in expired_graces {
            let mut tx = pool.begin().await?;
            let Some(ws_name): Option<String> = sc_opt! { &mut *tx, "SELECT name FROM workspaces WHERE id = $1 FOR UPDATE", ws_id }? else {
                continue;
            };
            let Some(qrow) = q_opt! {
                &mut *tx,
                "SELECT lifecycle_status, plan_source, grace_ends_at FROM workspace_quotas WHERE workspace_id = $1 FOR UPDATE",
                ws_id
            }? else {
                continue;
            };
            let (ls, ps, ge) = row_tuple! { qrow => "lifecycle_status": String, "plan_source": String, "grace_ends_at": Option<DateTime<Utc>> };
            if ls != "grace_period" || ps == "sponsored" || ge.is_none_or(|t| t > Utc::now()) {
                continue;
            }
            let has_paid: bool = sc_one! {
                &mut *tx,
                "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling'))",
                ws_id,
                live_env
            }?;
            if has_paid {
                q_exec! { &mut *tx, "UPDATE workspace_quotas SET lifecycle_status = 'active', grace_ends_at = NULL, storage_cleaned_at = NULL, updated_at = now() WHERE workspace_id = $1", ws_id }?;
                tx.commit().await?;
                continue;
            }
            if plans.is_cloud_trial_enabled() {
                q_exec! {
                    &mut *tx,
                    "UPDATE workspace_quotas
                     SET lifecycle_status = 'read_only_frozen',
                         plan_tier = 'free',
                         plan_source = 'system',
                         extra_storage_packs = 0,
                         grace_ends_at = NULL,
                         frozen_at = COALESCE(frozen_at, now()),
                         updated_at = now()
                     WHERE workspace_id = $1",
                    ws_id
                }?;
                cancel_active_import_jobs_for_frozen_workspace_in_tx(&mut tx, ws_id).await?;
                out.grace_frozen += 1;
            } else {
                q_exec! {
                    &mut *tx,
                    "UPDATE workspace_quotas
                     SET lifecycle_status = 'active',
                         plan_tier = 'free',
                         plan_source = 'system',
                         extra_storage_packs = 0,
                         grace_ends_at = NULL,
                         frozen_at = NULL,
                         storage_cleaned_at = NULL,
                         updated_at = now()
                     WHERE workspace_id = $1",
                    ws_id
                }?;
            }
            let _ = crate::webhooks::enforce_workspace_webhook_limit_in_tx(&mut tx, ws_id, plans).await?;
            record_billing_audit_in_tx(&mut tx, ws_id, "billing.grace_period_expired", &ws_id.to_string(), json!({
                "grace_ends_at": ge,
                "fallback_active_free": !plans.is_cloud_trial_enabled(),
            })).await?;
            if plans.is_cloud_trial_enabled() {
                let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                    &mut tx,
                    ws_id,
                    "billing_trial_expired",
                    app_base_url,
                    json!({
                        "workspace_id": ws_id,
                        "workspace_name": ws_name,
                        "reason": "grace_expired",
                    }),
                    max_mail,
                ).await?;
            }
            tx.commit().await?;
        }

        // 3. Send 83-day pre-cleanup warning email (7 days before 90-day purge).
        let warn_candidates: Vec<Uuid> = sc_all! {
            pool,
            "SELECT workspace_id FROM workspace_quotas
             WHERE lifecycle_status = 'read_only_frozen'
               AND plan_source <> 'sponsored'
               AND frozen_at IS NOT NULL
               AND cleanup_warned_at IS NULL
               AND storage_cleaned_at IS NULL
               AND frozen_at <= now() - ($1::bigint * interval '1 day')
             ORDER BY frozen_at ASC
             LIMIT 200",
            warn_days
        }?;
        for ws_id in warn_candidates {
            let mut tx = pool.begin().await?;
            let Some(ws_name): Option<String> = sc_opt! { &mut *tx, "SELECT name FROM workspaces WHERE id = $1 FOR UPDATE", ws_id }? else {
                continue;
            };
            let Some(qrow) = q_opt! {
                &mut *tx,
                "SELECT lifecycle_status, plan_source, frozen_at, cleanup_warned_at, storage_cleaned_at FROM workspace_quotas WHERE workspace_id = $1 FOR UPDATE",
                ws_id
            }? else {
                continue;
            };
            let (ls, ps, fr, cw, sc) = row_tuple! { qrow => "lifecycle_status": String, "plan_source": String, "frozen_at": Option<DateTime<Utc>>, "cleanup_warned_at": Option<DateTime<Utc>>, "storage_cleaned_at": Option<DateTime<Utc>> };
            let Some(frozen_at) = fr else { continue; };
            if ls != "read_only_frozen"
                || ps == "sponsored"
                || cw.is_some()
                || sc.is_some()
                || frozen_at > Utc::now() - Duration::days(warn_days)
            {
                continue;
            }
            let purge_at = frozen_at + Duration::days(purge_days);
            q_exec! { &mut *tx, "UPDATE workspace_quotas SET cleanup_warned_at = now(), updated_at = now() WHERE workspace_id = $1", ws_id }?;
            let _ = crate::email_tokens::enqueue_workspace_billing_mail_in_tx(
                &mut tx,
                ws_id,
                "billing_cleanup_warning",
                app_base_url,
                json!({
                    "workspace_id": ws_id,
                    "workspace_name": ws_name,
                    "purge_at": purge_at,
                    "days_remaining": (purge_days - warn_days).max(1),
                }),
                max_mail,
            ).await?;
            record_billing_audit_in_tx(&mut tx, ws_id, "billing.cleanup_warning_sent", &ws_id.to_string(), json!({
                "frozen_at": frozen_at,
                "purge_at": purge_at,
            })).await?;
            tx.commit().await?;
            out.cleanup_warned += 1;
        }

        // 4. Clean object storage for workspaces frozen >= 90 days ONLY after the 7-day
        //    pre-cleanup warning email has been sent and elapsed (strictly `read_only_frozen` only).
        let min_warn_lead_days = (purge_days - warn_days).max(1);
        let purge_candidates: Vec<Uuid> = sc_all! {
            pool,
            "SELECT workspace_id FROM workspace_quotas
             WHERE lifecycle_status = 'read_only_frozen'
               AND plan_source <> 'sponsored'
               AND frozen_at IS NOT NULL
               AND cleanup_warned_at IS NOT NULL
               AND storage_cleaned_at IS NULL
               AND frozen_at <= now() - ($1::bigint * interval '1 day')
               AND cleanup_warned_at <= now() - (GREATEST($2::bigint, 1) * interval '1 day')
             ORDER BY frozen_at ASC
             LIMIT 100",
            purge_days,
            min_warn_lead_days
        }?;
        for ws_id in purge_candidates {
            let mut tx = pool.begin().await?;
            let Some(_ws_id): Option<Uuid> = sc_opt! { &mut *tx, "SELECT id FROM workspaces WHERE id = $1 FOR UPDATE", ws_id }? else {
                continue;
            };
            let Some(qrow) = q_opt! {
                &mut *tx,
                "SELECT lifecycle_status, plan_source, frozen_at, cleanup_warned_at, storage_cleaned_at FROM workspace_quotas WHERE workspace_id = $1 FOR UPDATE",
                ws_id
            }? else {
                continue;
            };
            let (ls, ps, fr, cw, sc) = row_tuple! { qrow => "lifecycle_status": String, "plan_source": String, "frozen_at": Option<DateTime<Utc>>, "cleanup_warned_at": Option<DateTime<Utc>>, "storage_cleaned_at": Option<DateTime<Utc>> };
            let (Some(frozen_at), Some(warned_at)) = (fr, cw) else { continue; };
            let now = Utc::now();
            if ls != "read_only_frozen"
                || ps == "sponsored"
                || sc.is_some()
                || frozen_at > now - Duration::days(purge_days)
                || warned_at > now - Duration::days(min_warn_lead_days)
            {
                continue;
            }
            let file_rows = q_all! {
                &mut *tx,
                "SELECT id, workspace_id, uploader_id, object_key, name, mime, size, checksum,
                        uploaded_at, presign_expires_at, upload_started_at, upload_lease,
                        storage_backend, storage_endpoint, storage_bucket
                 FROM files
                 WHERE workspace_id = $1
                 ORDER BY id
                 FOR UPDATE",
                ws_id
            }?;
            let file_ids: Vec<Uuid> = file_rows.iter().map(|r| r.get("id")).collect();
            if !file_ids.is_empty() {
                q_exec! { &mut *tx, "UPDATE users SET avatar_file_id = NULL WHERE avatar_file_id = ANY($1::uuid[])", &file_ids }?;
                q_exec! { &mut *tx, "UPDATE workspace_bots SET avatar_file_id = NULL WHERE avatar_file_id = ANY($1::uuid[])", &file_ids }?;
                let mut enqueued_keys = std::collections::HashSet::new();
                for r in &file_rows {
                    let stored = crate::files::file_from_row(r);
                    let dedup_key = crate::files::storage_object_ref_lock_key(&stored.object_key, &stored.storage_location);
                    if enqueued_keys.insert(dedup_key) {
                        crate::files::enqueue_deleted_storage_object(&mut tx, &stored).await?;
                    }
                }
                q_exec! { &mut *tx, "DELETE FROM files WHERE workspace_id = $1", ws_id }?;
            }
            // Acquire `notebook_notes` locks in deterministic `id ASC` order BEFORE
            // `enqueue_workspace_notebook_blobs_deletion_tx` locks `notebook_blobs`
            // so concurrent `reset_vault` / `purge_expired_trashed_notes` follow
            // the same global lock order `notebook_notes -> notebook_blobs` (W6-08).
            let _ = q_exec! {
                &mut *tx,
                "SELECT id FROM notebook_notes WHERE workspace_id = $1 ORDER BY id ASC FOR UPDATE",
                ws_id
            }?;
            let nb_blobs_deleted = crate::notebook::enqueue_workspace_notebook_blobs_deletion_tx(&mut tx, &[ws_id]).await?;
            if nb_blobs_deleted > 0 {
                q_exec! { &mut *tx, "DELETE FROM notebook_blobs WHERE workspace_id = $1", ws_id }?;
            }
            let nb_notes_deleted = q_exec! { &mut *tx, "DELETE FROM notebook_notes WHERE workspace_id = $1", ws_id }?.rows_affected() as usize;
            let sup_atts_deleted =
                crate::support::enqueue_workspace_support_attachments_deletion_tx(&mut tx, &[ws_id])
                    .await?;
            if sup_atts_deleted > 0 {
                q_exec! { &mut *tx, "DELETE FROM support_attachments WHERE workspace_id = $1", ws_id }?;
            }
            q_exec! { &mut *tx, "UPDATE workspace_quotas SET storage_cleaned_at = now(), updated_at = now() WHERE workspace_id = $1", ws_id }?;
            record_billing_audit_in_tx(&mut tx, ws_id, "billing.frozen_storage_cleaned", &ws_id.to_string(), json!({
                "frozen_at": frozen_at,
                "files_deleted": file_ids.len() + nb_blobs_deleted + sup_atts_deleted,
                "notebook_notes_deleted": nb_notes_deleted,
            })).await?;
            tx.commit().await?;
            out.storages_cleaned += 1;
            out.files_queued_for_deletion += file_ids.len() + nb_blobs_deleted + sup_atts_deleted;
        }

        Ok(out)
    }

    pub fn run_billing_lifecycle_sweep_for_state(state: &crate::state::AppState) -> ApiResult<BillingLifecycleSweepOutcome> => {
        let snap = state.runtime.load();
        if snap.plans.is_self_hosted_unrestricted(snap.billing.enabled) {
            return Ok(BillingLifecycleSweepOutcome::default());
        }
        let base_url = if snap.release.app_base_url.trim().is_empty() {
            state.app_base_url.as_str()
        } else {
            snap.release.app_base_url.as_str()
        };
        let out = run_billing_lifecycle_sweep(
            &state.db,
            &snap.plans,
            &snap.billing.environment,
            base_url,
            snap.mail.max_pending_jobs,
        )
        .await?;
        if out.files_queued_for_deletion > 0 {
            let _ = crate::files::flush_deleted_storage_objects(state, 256).await;
        }
        let mailer = crate::dynamic_config::DynamicMailer { runtime: state.runtime.clone() };
        if (out.trials_frozen + out.grace_frozen + out.cleanup_warned) > 0 && crate::email_tokens::Mailer::is_ready(&mailer) {
            let db = state.db.clone();
            let crypto = state.config_crypto.clone();
            tokio::spawn(async move {
                let _ = crate::email_tokens::process_mail_outbox_batch_with_crypto(&db, &mailer, Some(&crypto)).await;
            });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_expiry_is_judged_at_signed_event_time_not_processing_time() {
        let now = Utc::now();
        let exp = now - Duration::hours(1);
        // Paid 2h ago (before expiry), delivered late now: must NOT be treated as expired.
        assert!(!checkout_expired_at(exp, now - Duration::hours(2)));
        // Event occurred after expiry: expired.
        assert!(checkout_expired_at(exp, now - Duration::minutes(30)));
        // Future-dated event (skew) cannot expire a still-live session early.
        let live_exp = now + Duration::hours(1);
        assert!(!checkout_expired_at(live_exp, now + Duration::hours(2)));
    }

    #[test]
    fn parses_waffo_default_test_webhook_public_key_spki() {
        let pkcs1 = parse_rsa_public_key_pkcs1(WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY)
            .expect("must parse Waffo official Test SPKI public key");
        // Verify PEM-wrapped version produces identical PKCS#1 DER bytes.
        let pem = format!(
            "-----BEGIN PUBLIC KEY-----\n{}\n-----END PUBLIC KEY-----\n",
            WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY
        );
        let pkcs1_from_pem = parse_rsa_public_key_pkcs1(&pem).expect("must parse PEM public key");
        assert_eq!(pkcs1, pkcs1_from_pem);
        // Verify single-line HTML `<input>` paste (newlines collapsed by browser) parses identically.
        let single_line_pem = format!(
            "-----BEGIN PUBLIC KEY-----{}-----END PUBLIC KEY-----",
            WAFFO_DEFAULT_TEST_WEBHOOK_PUBLIC_KEY
        );
        let pkcs1_from_single = parse_rsa_public_key_pkcs1(&single_line_pem)
            .expect("must parse single-line pasted PEM public key");
        assert_eq!(pkcs1, pkcs1_from_single);
        assert!(pkcs1.len() > 256);
    }

    #[test]
    fn rsa_sign_and_webhook_signature_verification_roundtrip() {
        // Generate an ephemeral RSA-2048 key pair via openssl so no real secrets live in tests.
        let tmp = tempfile::tempdir().unwrap();
        let priv_path = tmp.path().join("priv.pem");
        let pub_path = tmp.path().join("pub.pem");
        let status = std::process::Command::new("openssl")
            .args([
                "genpkey",
                "-algorithm",
                "RSA",
                "-pkeyopt",
                "rsa_keygen_bits:2048",
                "-out",
                priv_path.to_str().unwrap(),
            ])
            .status()
            .expect("openssl genpkey");
        assert!(status.success());
        let status = std::process::Command::new("openssl")
            .args([
                "pkey",
                "-in",
                priv_path.to_str().unwrap(),
                "-pubout",
                "-out",
                pub_path.to_str().unwrap(),
            ])
            .status()
            .expect("openssl pkey -pubout");
        assert!(status.success());

        let priv_pem = std::fs::read_to_string(&priv_path).unwrap();
        let pub_pem = std::fs::read_to_string(&pub_path).unwrap();
        // Also test single-line raw base64 form (exact format Waffo Dashboard downloads).
        let priv_raw_b64: String = priv_pem
            .lines()
            .filter(|l| !l.starts_with("-----"))
            .collect();
        let priv_single_line_pem = priv_pem.replace('\n', "");

        let kp_pem = parse_rsa_private_key(&priv_pem).unwrap();
        let kp_raw = parse_rsa_private_key(&priv_raw_b64).unwrap();
        let _kp_single = parse_rsa_private_key(&priv_single_line_pem).unwrap();
        let pub_pkcs1 = parse_rsa_public_key_pkcs1(&pub_pem).unwrap();

        // 1. Outgoing API request signature verifies with the matching public key.
        let body = br#"{"productId":"PROD_123","currency":"USD"}"#;
        let ts = "1733730000";
        let sig_b64 = sign_waffo_request(
            &kp_raw,
            "POST",
            "/v1/actions/checkout/create-session",
            ts,
            body,
        )
        .unwrap();
        let body_hash = BASE64.encode(Sha256::digest(body));
        let canonical = format!("POST\n/v1/actions/checkout/create-session\n{ts}\n{body_hash}");
        let sig_bytes = BASE64.decode(sig_b64.as_bytes()).unwrap();
        UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &pub_pkcs1)
            .verify(canonical.as_bytes(), &sig_bytes)
            .expect("API request signature must verify");

        // 2. Incoming Waffo webhook `t=<ms>,v1=<b64>` verification & replay window.
        let now_ms: i64 = 1_765_260_000_000;
        let webhook_body = br#"{"eventType":"subscription.activated","eventId":"ORD_123"}"#;
        let sign_webhook = |ts_ms: i64| {
            let input = format!("{ts_ms}.{}", std::str::from_utf8(webhook_body).unwrap());
            let mut sig = vec![0u8; kp_pem.public().modulus_len()];
            kp_pem
                .sign(
                    &RSA_PKCS1_SHA256,
                    &SystemRandom::new(),
                    input.as_bytes(),
                    &mut sig,
                )
                .unwrap();
            format!("t={ts_ms},v1={}", BASE64.encode(&sig))
        };

        let fresh_hdr = sign_webhook(now_ms - 10_000);
        assert!(
            verify_waffo_webhook_signature(webhook_body, &fresh_hdr, &pub_pkcs1, now_ms).is_ok()
        );

        // 35-minute-old retry MUST still pass Waffo's 45-minute tolerance window.
        let retry_hdr = sign_webhook(now_ms - 35 * 60 * 1000);
        assert!(
            verify_waffo_webhook_signature(webhook_body, &retry_hdr, &pub_pkcs1, now_ms).is_ok()
        );

        // 50-minute-old replay MUST be rejected.
        let stale_hdr = sign_webhook(now_ms - 50 * 60 * 1000);
        assert_eq!(
            verify_waffo_webhook_signature(webhook_body, &stale_hdr, &pub_pkcs1, now_ms),
            Err("timestamp_out_of_window")
        );

        // Tampered payload MUST be rejected.
        assert_eq!(
            verify_waffo_webhook_signature(b"{}", &fresh_hdr, &pub_pkcs1, now_ms),
            Err("signature_mismatch")
        );
    }

    #[test]
    fn self_hosted_unrestricted_unlocks_quotas_and_push_relay_skus_resolve() {
        let sh_plans = PlansDomainConfig {
            self_hosted_unrestricted: true,
            ..Default::default()
        };
        assert!(sh_plans.is_self_hosted_unrestricted(false));
        assert!(!sh_plans.is_self_hosted_unrestricted(true));

        let sh_quota = effective_workspace_quota_limits(
            "free",
            "active",
            &sh_plans,
            None,
            None,
            None,
            None,
            0,
            100,
            512 * BYTES_PER_MIB,
        );
        assert_eq!(sh_quota.effective_tier, "official");
        assert_eq!(sh_quota.storage_quota_bytes, 2000 * BYTES_PER_GIB);
        assert_eq!(sh_quota.max_upload_bytes, 512 * BYTES_PER_MIB);
        assert_eq!(sh_quota.webhook_limit, 500);

        // Official Cloud default (self_hosted_unrestricted = false): Cloud Free stays 5 GB / 20 MB / 10 webhooks
        let cloud_plans = PlansDomainConfig::default();
        let cloud_free = effective_workspace_quota_limits(
            "free",
            "active",
            &cloud_plans,
            None,
            None,
            None,
            None,
            0,
            100,
            512 * BYTES_PER_MIB,
        );
        assert_eq!(cloud_free.effective_tier, "free");
        assert_eq!(cloud_free.storage_quota_bytes, 5 * BYTES_PER_GIB);
        assert_eq!(cloud_free.max_upload_bytes, 20 * BYTES_PER_MIB);
        assert_eq!(cloud_free.webhook_limit, 10);

        // Push Relay $9/mo and $90/yr SKUs resolve cleanly to dedicated `push_relay_addon` tier
        let bcfg = BillingDomainConfig {
            push_relay_monthly_product_id: "PROD_RELAY_M".into(),
            push_relay_yearly_product_id: "PROD_RELAY_Y".into(),
            ..Default::default()
        };
        let rm = resolve_offer("push_relay_monthly", &bcfg).unwrap();
        assert_eq!(rm.product_id, "PROD_RELAY_M");
        assert_eq!(rm.kind, "self_hosted_license");
        assert_eq!(rm.target_plan_tier, "push_relay_addon");
        assert_eq!(rm.billing_period, "monthly");
        let ry = resolve_offer("push_relay_yearly", &bcfg).unwrap();
        assert_eq!(ry.product_id, "PROD_RELAY_Y");
        assert_eq!(ry.target_plan_tier, "push_relay_addon");
        assert_eq!(ry.billing_period, "yearly");
        assert_eq!(
            classify_configured_product(&bcfg, "PROD_RELAY_M"),
            Some(("self_hosted_license", "push_relay_addon", "monthly", 0))
        );
        assert_eq!(
            configured_product_id_for_classification(
                &bcfg,
                "self_hosted_license",
                "push_relay_addon",
                "monthly",
                0
            ),
            Some("PROD_RELAY_M".to_string())
        );
        assert_eq!(
            infer_plan_from_product_name("Self-Hosted Official Push Relay Pack (Monthly)"),
            Some(("self_hosted_license", "push_relay_addon", "monthly", 0))
        );
    }

    #[test]
    fn canonical_plan_tier_and_entitlements_matrix() {
        assert_eq!(canonical_plan_tier("free"), "free");
        assert_eq!(canonical_plan_tier("team"), "team");
        assert_eq!(canonical_plan_tier("pro"), "team");
        assert_eq!(canonical_plan_tier("business"), "business");
        assert_eq!(canonical_plan_tier("enterprise"), "business");

        let free = entitlements_for_plan("free", None);
        assert!(free.unlimited_members);
        assert!(free.unlimited_history);
        assert!(!free.large_file_uploads);
        assert!(!free.sso_oidc_saml);

        let team = entitlements_for_plan("team", None);
        assert!(team.large_file_uploads);
        assert!(team.extra_storage_addons);
        assert!(team.single_channel_guests);
        assert!(!team.sso_oidc_saml);
        assert!(!team.custom_domain);

        let biz = entitlements_for_plan("business", None);
        assert!(biz.large_file_uploads);
        assert!(biz.sso_oidc_saml);
        assert!(biz.multi_channel_guests);
        assert!(biz.custom_domain);
        assert!(biz.audit_export_siem);
        assert!(biz.retention_policies);

        // Per-workspace JSON override wins cleanly (including SSO once enabled).
        let custom = entitlements_for_plan(
            "free",
            Some(&json!({ "custom_domain": true, "sso_oidc_saml": true })),
        );
        assert!(custom.custom_domain);
        assert!(custom.sso_oidc_saml);
    }

    #[test]
    fn is_stale_sub_state_allows_newer_reactivation_and_blocks_downgrade_ties() {
        let t0 = Utc::now();
        let t_old = t0 - chrono::Duration::seconds(10);
        let t_new = t0 + chrono::Duration::seconds(10);

        // `replaced` and superseded rows stay strictly terminal.
        assert!(is_stale_sub_state(
            "replaced",
            Some(t0),
            false,
            t_new,
            "subscription.recovered"
        ));
        assert!(is_stale_sub_state(
            "active",
            Some(t0),
            true,
            t_new,
            "subscription.renewed"
        ));

        // `canceled` rejects older/equal events and non-reactivating downgrades,
        // but allows strictly newer reactivation events.
        assert!(is_stale_sub_state(
            "canceled",
            Some(t0),
            false,
            t0,
            "subscription.recovered"
        ));
        assert!(is_stale_sub_state(
            "canceled",
            Some(t0),
            false,
            t_old,
            "subscription.uncanceled"
        ));
        assert!(is_stale_sub_state(
            "canceled",
            Some(t0),
            false,
            t_new,
            "subscription.past_due"
        ));
        assert!(!is_stale_sub_state(
            "canceled",
            Some(t0),
            false,
            t_new,
            "subscription.recovered"
        ));
        assert!(!is_stale_sub_state(
            "canceled",
            Some(t0),
            false,
            t_new,
            "subscription.uncanceled"
        ));

        // Sequential same-second webhooks after `active` (e.g. `subscription.canceling`
        // or `subscription.past_due` with `event_at == prev`) are accepted, while older
        // out-of-order events (`event_at < prev`) are rejected.
        assert!(!is_stale_sub_state(
            "active",
            Some(t0),
            false,
            t0,
            "subscription.past_due"
        ));
        assert!(!is_stale_sub_state(
            "active",
            Some(t0),
            false,
            t0,
            "subscription.canceling"
        ));
        assert!(is_stale_sub_state(
            "active",
            Some(t0),
            false,
            t_old,
            "subscription.past_due"
        ));
        assert!(!is_stale_sub_state(
            "active",
            Some(t0),
            false,
            t_new,
            "subscription.past_due"
        ));
    }
}
