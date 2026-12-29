use crate::auth::{AuthSession, PUSH_SESSION_LOCK_NAMESPACE, valid_jwt_kids};
use crate::dynamic_config::RuntimeSnapshot;
use crate::error::{ApiError, ApiResult};
use crate::models::{
    MessageDto, PushDeviceDto, RegisterPushDeviceRequest, TestPushDeviceRequest,
    TestPushDeviceResponse, UnregisterPushDeviceRequest, VapidPublicKeyResponse,
};
use crate::state::AppState;
use anyhow::Result as Res;
use arc_swap::ArcSwap;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Datelike, Duration, Timelike, Utc};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row, postgres::PgRow};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration as StdDuration, Instant};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

type RtSwap = ArcSwap<RuntimeSnapshot>;
type UtcDt = DateTime<Utc>;
type PgTx<'a> = sqlx::Transaction<'a, sqlx::Postgres>;
type StrCreds<'a> = Option<(String, &'a str)>;

struct RelayAutoRegCtx {
    crypto: crate::dynamic_config::ConfigCrypto,
    app_env: String,
    fallback_jwt_secret: String,
    reload_lock: Arc<tokio::sync::Mutex<()>>,
}

const APNS_PRODUCTION_ORIGIN: &str = "https://api.push.apple.com";
const APNS_SANDBOX_ORIGIN: &str = "https://api.sandbox.push.apple.com";
const APNS_JWT_TTL_SECS: u64 = 45 * 60;
const APNS_EXPIRATION_SECS: i64 = 24 * 60 * 60;
const MAX_DEVICES_PER_USER: i64 = 20;
const PUSH_BATCH_SIZE: usize = 32;
const PUSH_MAX_CONCURRENCY: usize = if cfg!(test) { 2 } else { 8 };
const PUSH_USER_ENDPOINT_TIMEOUT: StdDuration = StdDuration::from_secs(4);
const PUSH_SLOW_ENDPOINT_THRESHOLD: StdDuration = StdDuration::from_millis(1500);
const PUSH_TIMEOUT_CIRCUIT_THRESHOLD: u32 = 3;
const PUSH_TIMEOUT_CIRCUIT_COOLDOWN: StdDuration = StdDuration::from_secs(300);
const PUSH_TIMEOUT_BREAKER_MAX_ENTRIES: usize = 4096;
const PUSH_MAX_ATTEMPTS: i32 = 5;
const PUSH_STALE_HOURS: i64 = 24;
const PUSH_CLEANUP_RETENTION_DAYS: i64 = 7;

static PUSH_TIMEOUT_BREAKER: std::sync::LazyLock<Mutex<HashMap<String, (u32, Instant)>>> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));
static PUSH_RELAY_REGISTER_LOCK: std::sync::LazyLock<tokio::sync::Mutex<()>> =
    std::sync::LazyLock::new(|| tokio::sync::Mutex::new(()));
static PUSH_NO_LOOPBACK_HTTP: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(PUSH_USER_ENDPOINT_TIMEOUT)
            .timeout(StdDuration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::new(false)))
            .build()
            .expect("build no-loopback push HTTP client")
    });

fn push_endpoint_http_client(http: &reqwest::Client, allow_loopback: bool) -> &reqwest::Client {
    if allow_loopback {
        http
    } else {
        &PUSH_NO_LOOPBACK_HTTP
    }
}

fn cache_auto_registered_relay_secret_in_runtime(
    rt: &RtSwap,
    reg_push_ver: i64,
    expected_base: &str,
    expected_initial_instance_id: &str,
    eff_inst_id: &str,
    tok: &str,
    upgraded_ed_pkcs8: Option<&str>,
) {
    let tok_trimmed = tok.trim();
    if tok_trimmed.is_empty() {
        return;
    }
    let exp_base = expected_base.trim().trim_end_matches('/');
    let exp_init_inst = expected_initial_instance_id.trim();
    let eff_inst = eff_inst_id.trim();
    let ed_key_opt = upgraded_ed_pkcs8.map(str::trim).filter(|s| !s.is_empty());

    rt.rcu(|cur| {
        let mut next = (**cur).clone();
        let cur_ver = next.domain_versions.get("push").copied().unwrap_or(0);
        let cur_base = next.push.relay_url.trim().trim_end_matches('/');
        let cur_inst = next.push.relay_instance_id.trim();
        let ver_ok = cur_ver == reg_push_ver;
        let base_ok = cur_base.eq_ignore_ascii_case(exp_base);
        let init_inst_ok = exp_init_inst.is_empty() || cur_inst == exp_init_inst;
        let secret_empty = next
            .push_relay_auth_secret
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty();
        if ver_ok && base_ok && init_inst_ok && secret_empty {
            let can_apply_ed = ed_key_opt.is_some()
                && eff_inst.starts_with(PUSH_RELAY_PUBKEY_INSTANCE_ID_PREFIX)
                && !cur_inst.starts_with(PUSH_RELAY_PUBKEY_INSTANCE_ID_PREFIX)
                && next
                    .push_relay_ed25519_pkcs8
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .is_empty();
            if can_apply_ed {
                next.push.relay_instance_id = eff_inst.to_string();
                next.push_relay_ed25519_pkcs8 = ed_key_opt.map(str::to_string);
            }
            if eff_inst.is_empty() || next.push.relay_instance_id.trim() == eff_inst {
                next.push_relay_auth_secret = Some(tok_trimmed.to_string());
            }
        }
        next
    });
}

const DEFAULT_PINNED_PUSH_RELAY_URL: &str = "https://push.oarchat.com";

fn normalized_url_origin_and_path(raw: &str) -> Option<(String, String, Option<u16>, String)> {
    let parsed = reqwest::Url::parse(raw.trim()).ok()?;
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let path = parsed.path().trim_end_matches('/').to_string();
    Some((
        parsed.scheme().to_ascii_lowercase(),
        host,
        parsed.port_or_known_default(),
        path,
    ))
}

/// Returns the env-configured `PUSH_RELAY_ENROLLMENT_SECRET` ONLY when `relay_url` strictly
/// matches the env-pinned `PUSH_RELAY_URL` (or the default official relay origin), preventing
/// dynamic `push.relay_url` changes from exfiltrating the deployment enrollment secret.
fn pinned_push_relay_enrollment_secret_with_env(
    relay_url: &str,
    env_relay_url: Option<&str>,
    env_enrollment_secret: Option<&str>,
) -> Option<String> {
    let secret = env_enrollment_secret
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let pinned_url = env_relay_url
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_PINNED_PUSH_RELAY_URL);
    let actual_key = normalized_url_origin_and_path(relay_url)?;
    let pinned_key = normalized_url_origin_and_path(pinned_url)?;
    if actual_key == pinned_key {
        Some(secret.to_string())
    } else {
        tracing::warn!(
            relay_url = %relay_url.trim(),
            pinned_url = %pinned_url,
            "refusing to send PUSH_RELAY_ENROLLMENT_SECRET to non-pinned push relay URL"
        );
        None
    }
}

fn pinned_push_relay_enrollment_secret(relay_url: &str) -> Option<String> {
    let env_url = std::env::var("PUSH_RELAY_URL").ok();
    let env_secret = std::env::var("PUSH_RELAY_ENROLLMENT_SECRET").ok();
    pinned_push_relay_enrollment_secret_with_env(
        relay_url,
        env_url.as_deref(),
        env_secret.as_deref(),
    )
}

struct PreparedOfficialRelay {
    parsed_push_url: reqwest::Url,
    eff_inst_id: String,
    bearer_secret: Option<String>,
    license_key: Option<String>,
}

struct RelayQuotaNotice {
    ym: String,
    instance_id: String,
    used: i64,
    limit: i64,
    reset_at: Option<UtcDt>,
}

const PUSH_RELAY_PUBKEY_INSTANCE_ID_PREFIX: &str = "inst_ed25519_";
const PUSH_RELAY_PUBKEY_ID_HASH_DOMAIN: &str = "oarchat-push-relay-instance-v1:";
const PUSH_RELAY_REGISTRATION_SIGNING_DOMAIN: &str = "oarchat-relay-register-v1";

/// Derives the self-certifying `inst_ed25519_<32-hex>` instance ID matching `oarchat-push-relay`.
pub fn derive_push_relay_pubkey_instance_id(public_key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(PUSH_RELAY_PUBKEY_ID_HASH_DOMAIN.as_bytes());
    hasher.update(public_key);
    let digest = hasher.finalize();
    format!(
        "{PUSH_RELAY_PUBKEY_INSTANCE_ID_PREFIX}{}",
        hex::encode(&digest[..16])
    )
}

/// Generates an Ed25519 PKCS#8 keypair for self-hosted Push Relay PoP registration, returning
/// `(pkcs8_b64url, inst_ed25519_<sha256(pk)>)`.
pub fn generate_push_relay_ed25519_keypair() -> Result<(String, String), String> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "failed to generate push relay Ed25519 keypair".to_string())?;
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|e| format!("failed to parse generated push relay Ed25519 keypair: {e}"))?;
    let pk_arr: [u8; 32] = kp
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "unexpected Ed25519 public key length".to_string())?;
    Ok((
        URL_SAFE_NO_PAD.encode(pkcs8.as_ref()),
        derive_push_relay_pubkey_instance_id(&pk_arr),
    ))
}

/// Signs an Ed25519 proof-of-possession payload for `POST /v1/relay/register`, returning
/// `(instance_id, public_key_b64url, nonce, signature_b64url)`.
pub fn build_push_relay_ed25519_registration_proof(
    pkcs8_b64: &str,
    now_ts: i64,
) -> Result<(String, String, String, String), String> {
    let trimmed = pkcs8_b64.trim();
    let raw = URL_SAFE_NO_PAD
        .decode(trimmed.as_bytes())
        .or_else(|_| base64::engine::general_purpose::STANDARD.decode(trimmed.as_bytes()))
        .map_err(|e| format!("invalid push relay Ed25519 key encoding: {e}"))?;
    let kp = Ed25519KeyPair::from_pkcs8_maybe_unchecked(&raw)
        .map_err(|e| format!("invalid push relay Ed25519 PKCS#8 key: {e}"))?;
    let pk_arr: [u8; 32] = kp
        .public_key()
        .as_ref()
        .try_into()
        .map_err(|_| "unexpected Ed25519 public key length".to_string())?;
    let instance_id = derive_push_relay_pubkey_instance_id(&pk_arr);
    let nonce = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let msg = format!("{PUSH_RELAY_REGISTRATION_SIGNING_DOMAIN}\n{instance_id}\n{now_ts}\n{nonce}");
    let sig = kp.sign(msg.as_bytes());
    Ok((
        instance_id,
        URL_SAFE_NO_PAD.encode(pk_arr),
        nonce,
        URL_SAFE_NO_PAD.encode(sig.as_ref()),
    ))
}

/// Defense-in-depth gate for loopback push endpoints (X-be2ba8864e):
/// `snap.allow_loopback_endpoints` is `false` whenever `APP_ENV` is `production`, `staging`,
/// or unset (since `parse_app_env(None)` fails closed to `production`), and operators in
/// `development`/`test` can also disable loopback push endpoints explicitly via
/// `ALLOW_LOOPBACK_PUSH_ENDPOINTS=false`.
fn allow_loopback_push_endpoints(snap: &RuntimeSnapshot) -> bool {
    if !snap.allow_loopback_endpoints {
        return false;
    }
    !std::env::var("ALLOW_LOOPBACK_PUSH_ENDPOINTS")
        .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "false" | "no"))
}

fn push_dev_breaker_key(dev_id: Uuid) -> String {
    format!("dev:{dev_id}")
}

/// Per-user normalized endpoint origin key (`user_origin:{user_id}:{scheme}://{host}:{port}`).
/// Scoping the origin breaker strictly per user prevents one tenant's 429/5xx or slow gateway
/// responses from tripping shared public push hosts (`ntfy.sh`, `fcm.googleapis.com`,
/// `web.push.apple.com`, `updates.push.services.mozilla.com`) for unrelated tenants, while still
/// blocking a single attacker rotating multiple device IDs against a slow domain.
fn push_user_origin_breaker_key(user_id: Uuid, endpoint_opt: Option<&str>) -> Option<String> {
    let ep = endpoint_opt.map(str::trim).filter(|s| !s.is_empty())?;
    let parsed = reqwest::Url::parse(ep).ok()?;
    let host = parsed
        .host_str()?
        .trim_matches(['[', ']'])
        .to_ascii_lowercase();
    let port = parsed.port_or_known_default().unwrap_or(443);
    Some(format!(
        "user_origin:{user_id}:{}://{host}:{port}",
        parsed.scheme().to_ascii_lowercase()
    ))
}

fn push_endpoint_circuit_open(user_id: Uuid, dev_id: Uuid, endpoint_opt: Option<&str>) -> bool {
    let mut g = PUSH_TIMEOUT_BREAKER
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut open = false;
    let keys = [
        Some(push_dev_breaker_key(dev_id)),
        push_user_origin_breaker_key(user_id, endpoint_opt),
    ];
    for key in keys.into_iter().flatten() {
        match g.get(&key).copied() {
            Some((cnt, ts)) if ts.elapsed() < PUSH_TIMEOUT_CIRCUIT_COOLDOWN => {
                if cnt >= PUSH_TIMEOUT_CIRCUIT_THRESHOLD {
                    open = true;
                }
            }
            Some(_) => {
                g.remove(&key);
            }
            None => {}
        }
    }
    open
}

fn record_push_endpoint_timeout_in_map(
    g: &mut HashMap<String, (u32, Instant)>,
    user_id: Uuid,
    dev_id: Uuid,
    endpoint_opt: Option<&str>,
    include_user_origin: bool,
    now: Instant,
) -> u32 {
    let mut max_cnt = 0u32;
    let keys = [
        Some(push_dev_breaker_key(dev_id)),
        include_user_origin
            .then(|| push_user_origin_breaker_key(user_id, endpoint_opt))
            .flatten(),
    ];
    for key in keys.iter().flatten() {
        if !g.contains_key(key) && g.len() >= PUSH_TIMEOUT_BREAKER_MAX_ENTRIES {
            g.retain(|_, (_, ts)| {
                now.saturating_duration_since(*ts) < PUSH_TIMEOUT_CIRCUIT_COOLDOWN
            });
            while g.len() >= PUSH_TIMEOUT_BREAKER_MAX_ENTRIES {
                let Some(old) = g
                    .iter()
                    .filter(|(k, _)| !keys.iter().flatten().any(|cur| cur.as_str() == k.as_str()))
                    .min_by_key(|(_, (_, ts))| *ts)
                    .map(|(k, _)| k.clone())
                    .or_else(|| {
                        g.iter()
                            .min_by_key(|(_, (_, ts))| *ts)
                            .map(|(k, _)| k.clone())
                    })
                else {
                    break;
                };
                g.remove(&old);
            }
        }
        let entry = g.entry(key.clone()).or_insert((0, now));
        if now.saturating_duration_since(entry.1) >= PUSH_TIMEOUT_CIRCUIT_COOLDOWN {
            entry.0 = 1;
        } else {
            entry.0 = entry.0.saturating_add(1);
        }
        entry.1 = now;
        max_cnt = max_cnt.max(entry.0);
    }
    max_cnt
}

fn record_push_endpoint_timeout(
    user_id: Uuid,
    dev_id: Uuid,
    endpoint_opt: Option<&str>,
    include_user_origin: bool,
) -> u32 {
    let mut g = PUSH_TIMEOUT_BREAKER
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    record_push_endpoint_timeout_in_map(
        &mut g,
        user_id,
        dev_id,
        endpoint_opt,
        include_user_origin,
        Instant::now(),
    )
}

/// Clears ONLY the per-device breaker entry on a fast 2xx. Deliberately leaves `user_origin`
/// intact so an attacker cannot use a decoy fast-200 device on their own slow domain to keep
/// resetting the per-user origin breaker.
fn clear_push_endpoint_timeout(dev_id: Uuid) {
    PUSH_TIMEOUT_BREAKER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&push_dev_breaker_key(dev_id));
}
const SQL_ABANDON: &str = "UPDATE push_outbox SET abandoned_at = now(), last_error = $2, claim_lease = NULL WHERE id = $1 AND claim_lease = $3";
#[cfg(test)]
const SQL_RELEASE: &str = "UPDATE push_outbox SET claim_lease = NULL, next_attempt_at = now(), attempts = GREATEST(attempts - 1, 0) WHERE id = $1 AND claim_lease = $2";
const SQL_INTENT_DONE: &str = "UPDATE push_message_intents SET processed_at = now() WHERE message_id = $1 AND processed_at IS NULL";

macro_rules! qb { ($q:expr $(, $b:expr)*) => { $q$(.bind($b))* }; }
macro_rules! qx { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.execute($e).await }; }
macro_rules! qo { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! qs1 { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_one($e).await }; }
macro_rules! qso { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qsa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! fns {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! mfns {
    ($($v:vis fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) $(-> $r:ty)? => $b:expr;)+) => {
        $($v fn $n(&$s $(, $a: $t)*) $(-> $r)? { $b })+
    };
}
macro_rules! afns {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($a:ident : $t:ty),* $(,)?) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($a: $t),*) -> $r { $b })+
    };
}
macro_rules! amfns {
    ($($v:vis async fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) -> $r:ty => $b:expr;)+) => {
        $($v async fn $n(&$s $(, $a: $t)*) -> $r { $b })+
    };
}
macro_rules! from_row {
    ($r:expr => $ty:ident { $($f:ident $(: $col:expr)?),* $(; $($ef:ident = $ev:expr),*)? }) => {
        $ty { $($f: from_row!(@g $r, $f $(, $col)?),)* $($($ef: $ev,)*)? }
    };
    (@g $r:expr, $f:ident) => { $r.get(stringify!($f)) };
    (@g $r:expr, $f:ident, $col:expr) => { $r.get($col) };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApnsEnvMode {
    Auto,
    Production,
    Sandbox,
}

impl ApnsEnvMode {
    fns! {
        pub fn parse(raw: &str) -> Option<Self> => match raw.trim().to_ascii_lowercase().as_str() { "auto" => Some(Self::Auto), "production" => Some(Self::Production), "sandbox" => Some(Self::Sandbox), _ => None };
        pub fn as_str(self: Self) -> &'static str => match self { Self::Auto => "auto", Self::Production => "production", Self::Sandbox => "sandbox" };
        pub fn origin_for_device(self: Self, dev_env: &str) -> &'static str => if self == Self::Sandbox || (self == Self::Auto && dev_env.eq_ignore_ascii_case("sandbox")) { APNS_SANDBOX_ORIGIN } else { APNS_PRODUCTION_ORIGIN };
    }
}

#[derive(Debug, Clone)]
pub struct ApnsSeed {
    pub enabled: bool,
    pub env: String,
    pub bundle_id: String,
    pub team_id: String,
    pub key_id: String,
    pub p8_key: Option<String>,
}

impl ApnsSeed {
    mfns! {
        pub fn debug_redacted(&self) -> String => format!("ApnsSeed {{ enabled: {}, env: {:?}, bundle_id: {:?}, team_id: {:?}, key_id: {:?}, p8_key: {} }}", self.enabled, self.env, self.bundle_id, self.team_id, self.key_id, if self.p8_key.is_some() { "Some(\"[REDACTED]\")" } else { "None" });
    }
}

#[derive(Serialize)]
struct ApnsJwtClaims<'a> {
    iss: &'a str,
    iat: i64,
}

struct ApnsKeySigner {
    key_id: String,
    encoding_key: EncodingKey,
    jwt_cache: Mutex<Option<(String, Instant)>>,
}

impl ApnsKeySigner {
    fn new(key_id: String, p8_pem: &str) -> Result<Self, String> {
        Ok(Self {
            key_id: key_id.trim().into(),
            encoding_key: validate_apns_p8_key(p8_pem)?,
            jwt_cache: Mutex::new(None),
        })
    }
    mfns! {
        fn provider_jwt(&self, team_id: &str) -> Result<String, String> => {
            let mut g = self.jwt_cache.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((ref tok, ts)) = *g && ts.elapsed().as_secs() < APNS_JWT_TTL_SECS { return Ok(tok.clone()); }
            let tok = sign_es256(&self.key_id, team_id, &self.encoding_key).map_err(|e| format!("生成 APNs Provider JWT 失败：{e}"))?;
            *g = Some((tok.clone(), Instant::now()));
            Ok(tok)
        };
        fn invalidate_jwt(&self) => *self.jwt_cache.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }
}

pub struct ApnsClient {
    env_mode: ApnsEnvMode,
    bundle_id: String,
    team_id: String,
    primary: Option<ApnsKeySigner>,
    sandbox_override: Option<ApnsKeySigner>,
    http: reqwest::Client,
    endpoint_override: Option<String>,
}

impl fmt::Debug for ApnsClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApnsClient")
            .field("env_mode", &self.env_mode)
            .field("bundle_id", &self.bundle_id)
            .field("team_id", &self.team_id)
            .field("key_id", &self.primary.as_ref().map(|s| s.key_id.as_str()))
            .field(
                "sandbox_key_id",
                &self.sandbox_override.as_ref().map(|s| s.key_id.as_str()),
            )
            .field("encoding_key", &"[REDACTED]")
            .field("endpoint_override", &self.endpoint_override)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct ApnsSendRequest {
    pub device_token: String,
    pub device_environment: String,
    pub device_bundle_id: String,
    pub payload: Value,
    pub collapse_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApnsDeliveryResult {
    Delivered { apns_id: Option<String> },
    InvalidToken { status: u16, reason: String },
    RetryableError { status: Option<u16>, reason: String },
    PermanentError { status: u16, reason: String },
}

#[derive(Deserialize)]
struct ApnsErrorBody {
    reason: Option<String>,
}

#[derive(Deserialize)]
struct FcmServiceAccountFile {
    project_id: Option<String>,
    client_email: String,
    private_key: String,
    #[serde(default)]
    token_uri: Option<String>,
}

#[derive(Serialize)]
struct FcmJwtClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: i64,
    exp: i64,
}

struct CachedFcmAccessToken {
    access_token: String,
    expires_at: Instant,
}

/// Pure-Rust Firebase Cloud Messaging (FCM HTTP v1) direct delivery client.
pub struct FcmClient {
    project_id: String,
    client_email: String,
    token_uri: String,
    encoding_key: EncodingKey,
    cached_token: Mutex<Option<CachedFcmAccessToken>>,
    http: reqwest::Client,
    endpoint_override: Option<String>,
}

impl fmt::Debug for FcmClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FcmClient")
            .field("project_id", &self.project_id)
            .field("client_email", &self.client_email)
            .field("token_uri", &self.token_uri)
            .field("encoding_key", &"[REDACTED]")
            .finish()
    }
}

impl FcmClient {
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn from_service_account_json(
        raw_json: &str,
        project_id_override: Option<&str>,
    ) -> Result<Self, String> {
        Self::from_service_account_json_for_env(raw_json, project_id_override, "production")
    }

    pub fn from_service_account_json_for_env(
        raw_json: &str,
        project_id_override: Option<&str>,
        app_env: &str,
    ) -> Result<Self, String> {
        let sa: FcmServiceAccountFile = serde_json::from_str(raw_json.trim())
            .map_err(|e| format!("invalid FCM service account JSON: {e}"))?;
        let project_id = project_id_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                sa.project_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .ok_or_else(|| "FCM service account JSON missing `project_id`".to_string())?
            .to_string();
        if project_id.len() > 128
            || !project_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("FCM `project_id` must match [A-Za-z0-9-]+".into());
        }
        let client_email = sa.client_email.trim().to_string();
        if client_email.is_empty() {
            return Err("FCM service account JSON missing `client_email`".into());
        }
        let pem = normalize_p8_pem(&sa.private_key);
        let encoding_key = EncodingKey::from_rsa_pem(pem.as_bytes())
            .map_err(|e| format!("invalid FCM service account RSA private key: {e}"))?;
        let raw_token_uri = sa
            .token_uri
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("https://oauth2.googleapis.com/token");
        let parsed_token_uri = reqwest::Url::parse(raw_token_uri)
            .map_err(|e| format!("invalid FCM token_uri: {e}"))?;
        let host_norm = parsed_token_uri
            .host_str()
            .map(crate::net_guard::normalize_host)
            .unwrap_or_default();
        let trusted_google_host =
            host_norm == "oauth2.googleapis.com" || host_norm.ends_with(".googleapis.com");
        if parsed_token_uri.scheme() != "https"
            || !parsed_token_uri.username().is_empty()
            || parsed_token_uri.password().is_some()
            || parsed_token_uri.port().is_some()
            || !trusted_google_host
        {
            return Err(
                "FCM token_uri must use HTTPS on a trusted *.googleapis.com host".to_string(),
            );
        }
        crate::net_guard::ensure_ssrf_safe_url(&parsed_token_uri, false)
            .map_err(|msg| format!("FCM token_uri rejected by SSRF guard: {msg}"))?;
        let token_uri = parsed_token_uri.to_string();
        let http = reqwest::Client::builder()
            .timeout(StdDuration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(
                app_env,
            )))
            .build()
            .map_err(|e| format!("failed to build FCM HTTP client: {e}"))?;
        Ok(Self {
            project_id,
            client_email,
            token_uri,
            encoding_key,
            cached_token: Mutex::new(None),
            http,
            endpoint_override: None,
        })
    }

    async fn bearer_token(&self) -> Result<String, (Option<u16>, String)> {
        if let Ok(guard) = self.cached_token.lock()
            && let Some(ref cached) = *guard
            && Instant::now() < cached.expires_at
        {
            return Ok(cached.access_token.clone());
        }
        let now = Utc::now().timestamp();
        let claims = FcmJwtClaims {
            iss: &self.client_email,
            scope: "https://www.googleapis.com/auth/firebase.messaging",
            aud: &self.token_uri,
            iat: now,
            exp: now + 3600,
        };
        let assertion =
            jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.encoding_key)
                .map_err(|e| (Some(500), format!("FCM JWT signing failed: {e}")))?;
        let resp = self
            .http
            .post(&self.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .await
            .map_err(|e| {
                (
                    None,
                    format!("FCM OAuth network error: {}", e.without_url()),
                )
            })?;
        let status = resp.status().as_u16();
        let body = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
            .await
            .unwrap_or_default();
        if status != 200 {
            return Err((
                Some(status),
                format!(
                    "FCM OAuth {status}: {}",
                    body.trim().chars().take(180).collect::<String>()
                ),
            ));
        }
        let parsed: Value = serde_json::from_str(&body).map_err(|_| {
            (
                Some(502),
                "FCM OAuth response was not valid JSON".to_string(),
            )
        })?;
        let tok = parsed
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                (
                    Some(502),
                    "FCM OAuth response missing access_token".to_string(),
                )
            })?
            .to_string();
        let expires_in = parsed
            .get("expires_in")
            .and_then(Value::as_u64)
            .unwrap_or(3600)
            .saturating_sub(120)
            .max(60);
        if let Ok(mut guard) = self.cached_token.lock() {
            *guard = Some(CachedFcmAccessToken {
                access_token: tok.clone(),
                expires_at: Instant::now() + StdDuration::from_secs(expires_in),
            });
        }
        Ok(tok)
    }

    pub fn client_email(&self) -> &str {
        &self.client_email
    }

    /// Performs a live RS256 JWT assertion + Google OAuth2 access-token exchange
    /// against `token_uri` to verify Service Account credentials without sending
    /// any notification.
    pub async fn probe_oauth_token(&self) -> Result<(), String> {
        self.bearer_token()
            .await
            .map(|_| ())
            .map_err(|(_, msg)| msg)
    }

    pub async fn prepare_bearer_token(&self) -> Result<String, ApnsDeliveryResult> {
        match self.bearer_token().await {
            Ok(t) => Ok(t),
            Err((Some(s @ (429 | 500..=599)), msg)) => Err(rerr(Some(s), msg)),
            Err((None, msg)) => Err(rerr(None, msg)),
            Err((Some(s), msg)) => Err(perr(s, msg)),
        }
    }

    pub async fn send_alert(
        &self,
        device_token: &str,
        apns_payload: &Value,
        ws_id: Uuid,
        ch_id: Uuid,
        msg_id: Uuid,
    ) -> ApnsDeliveryResult {
        let access_token = match self.prepare_bearer_token().await {
            Ok(t) => t,
            Err(res) => return res,
        };
        self.send_alert_with_token(
            &access_token,
            device_token,
            apns_payload,
            ws_id,
            ch_id,
            msg_id,
        )
        .await
    }

    pub async fn send_alert_with_token(
        &self,
        access_token: &str,
        device_token: &str,
        apns_payload: &Value,
        ws_id: Uuid,
        ch_id: Uuid,
        msg_id: Uuid,
    ) -> ApnsDeliveryResult {
        let title = apns_payload
            .pointer("/aps/alert/title")
            .and_then(Value::as_str)
            .unwrap_or("OarChat");
        let body = apns_payload
            .pointer("/aps/alert/body")
            .and_then(Value::as_str)
            .unwrap_or("你有一条新消息");
        let url = self.endpoint_override.clone().unwrap_or_else(|| {
            format!(
                "https://fcm.googleapis.com/v1/projects/{}/messages:send",
                self.project_id
            )
        });
        let fcm_body = json!({
            "message": {
                "token": device_token,
                "notification": {
                    "title": title,
                    "body": body,
                },
                "data": {
                    "workspace_id": ws_id.to_string(),
                    "channel_id": ch_id.to_string(),
                    "message_id": msg_id.to_string(),
                },
                "android": {
                    "priority": "HIGH",
                    "collapse_key": format!("msg-{msg_id}"),
                    "notification": {
                        "channel_id": "oarchat_messages",
                        "sound": "default",
                    },
                }
            }
        });
        let resp = match self
            .http
            .post(&url)
            .bearer_auth(access_token)
            .json(&fcm_body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return rerr(None, format!("FCM network error: {}", e.without_url())),
        };
        let status = resp.status().as_u16();
        let text = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
            .await
            .unwrap_or_default();
        if status == 200 {
            let msg_name = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_string));
            return ApnsDeliveryResult::Delivered { apns_id: msg_name };
        }
        if status == 401 {
            if let Ok(mut guard) = self.cached_token.lock() {
                *guard = None;
            }
            return rerr(Some(401), "FCM OAuth token expired; retrying");
        }
        let upper = text.to_ascii_uppercase();
        if status == 404
            || upper.contains("UNREGISTERED")
            || (status == 400 && upper.contains("NOT A VALID FCM REGISTRATION TOKEN"))
        {
            return ApnsDeliveryResult::InvalidToken {
                status,
                reason: text.trim().chars().take(180).collect(),
            };
        }
        if matches!(status, 429 | 500 | 502 | 503 | 504) {
            return rerr(
                Some(status),
                text.trim().chars().take(180).collect::<String>(),
            );
        }
        perr(status, text.trim().chars().take(180).collect::<String>())
    }

    pub async fn send_support_alert_with_token(
        &self,
        access_token: &str,
        device_token: &str,
        apns_payload: &Value,
        ws_id: Uuid,
        session_id: Uuid,
        msg_id: Uuid,
    ) -> ApnsDeliveryResult {
        let title = apns_payload
            .pointer("/aps/alert/title")
            .and_then(Value::as_str)
            .unwrap_or("OarChat");
        let body = apns_payload
            .pointer("/aps/alert/body")
            .and_then(Value::as_str)
            .unwrap_or("New Live Support message");
        let url = self.endpoint_override.clone().unwrap_or_else(|| {
            format!(
                "https://fcm.googleapis.com/v1/projects/{}/messages:send",
                self.project_id
            )
        });
        let fcm_body = json!({
            "message": {
                "token": device_token,
                "notification": {
                    "title": title,
                    "body": body,
                },
                "data": {
                    "target_kind": "support",
                    "workspace_id": ws_id.to_string(),
                    "support_session_id": session_id.to_string(),
                    "message_id": msg_id.to_string(),
                },
                "android": {
                    "priority": "HIGH",
                    "collapse_key": format!("support-{session_id}"),
                    "notification": {
                        "channel_id": "oarchat_messages",
                        "sound": "default",
                    },
                }
            }
        });
        let resp = match self
            .http
            .post(&url)
            .bearer_auth(access_token)
            .json(&fcm_body)
            .send()
            .await
        {
            Ok(r) => r,
            Err(e) => return rerr(None, format!("FCM network error: {}", e.without_url())),
        };
        let status = resp.status().as_u16();
        let text = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
            .await
            .unwrap_or_default();
        if status == 200 {
            let msg_name = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|v| v.get("name").and_then(Value::as_str).map(str::to_string));
            return ApnsDeliveryResult::Delivered { apns_id: msg_name };
        }
        if status == 401 {
            if let Ok(mut guard) = self.cached_token.lock() {
                *guard = None;
            }
            return rerr(Some(401), "FCM OAuth token expired; retrying");
        }
        let upper = text.to_ascii_uppercase();
        if status == 404
            || upper.contains("UNREGISTERED")
            || (status == 400 && upper.contains("NOT A VALID FCM REGISTRATION TOKEN"))
        {
            return ApnsDeliveryResult::InvalidToken {
                status,
                reason: text.trim().chars().take(180).collect(),
            };
        }
        if matches!(status, 429 | 500 | 502 | 503 | 504) {
            return rerr(
                Some(status),
                text.trim().chars().take(180).collect::<String>(),
            );
        }
        perr(status, text.trim().chars().take(180).collect::<String>())
    }
}

#[derive(Debug, Clone)]
pub struct StoredApnsDevice {
    pub id: Uuid,
    pub user_id: Uuid,
    pub token: String,
    pub environment: String,
    pub bundle_id: String,
    pub locale: String,
    pub device_name: String,
}

fns! {
    fn bad_err(c: &'static str, m: impl Into<String>) -> ApiError => ApiError::bad_request(c, m);
    fn perr(status: u16, r: impl Into<String>) -> ApnsDeliveryResult => ApnsDeliveryResult::PermanentError { status, reason: r.into() };
    fn rerr(status: Option<u16>, r: impl Into<String>) -> ApnsDeliveryResult => ApnsDeliveryResult::RetryableError { status, reason: r.into() };
    pub fn normalize_p8_pem(raw: &str) -> String => {
        let norm = raw
            .trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}')
            .replace("\r\n", "\n")
            .replace("\\r\\n", "\n")
            .replace("\\n", "\n");
        let norm = norm.trim_matches(|c: char| c.is_whitespace() || c == '\u{FEFF}');
        // Browsers collapse newlines when pasting multi-line PEM into a masked single-line
        // `<input type="password">`. Re-wrap the PKCS#8 base64 payload into canonical 64-column
        // PEM lines only when the stripped body is pure ASCII so non-ASCII corruption is never
        // silently dropped across 64-byte boundaries.
        const BEGIN: &str = "-----BEGIN PRIVATE KEY-----";
        const END: &str = "-----END PRIVATE KEY-----";
        if let Some(start) = norm.find(BEGIN) {
            let after_begin = &norm[start + BEGIN.len()..];
            if let Some(end) = after_begin.find(END) {
                let body: String = after_begin[..end]
                    .chars()
                    .filter(|&c| !c.is_whitespace() && c != '\u{FEFF}')
                    .collect();
                if !body.is_empty() && body.is_ascii() {
                    let mut out = String::with_capacity(
                        BEGIN.len() + END.len() + body.len() + body.len() / 64 + 4,
                    );
                    out.push_str(BEGIN);
                    out.push('\n');
                    for chunk in body.as_bytes().chunks(64) {
                        out.push_str(std::str::from_utf8(chunk).expect("body verified ASCII"));
                        out.push('\n');
                    }
                    out.push_str(END);
                    return out;
                }
            }
        }
        norm.to_string()
    };
    fn normalize_push_locale(raw: &str) -> &'static str => { let t = raw.trim().to_ascii_lowercase(); if t.is_empty() || t == "zh" || t.starts_with("zh-") || t.starts_with("zh_") { "zh" } else { "en" } };
    fn sanitize_label(raw: &str, max: usize) -> String => raw.trim().chars().filter(|c| !c.is_control()).take(max).collect();
    pub fn is_within_quiet_hours(now_utc: UtcDt, tz_min: i32, qh: Option<&Value>) -> bool => quiet_hours_active(now_utc, tz_min, qh, false);
    fn live_pd_sql(kp: &str) -> String => format!("((pd.session_id IS NOT NULL AND us.id IS NOT NULL AND us.revoked_at IS NULL AND us.expires_at > now() AND (us.absolute_expires_at IS NULL OR us.absolute_expires_at > now()) AND us.token_version = u.token_version AND (pd.refresh_bound OR (pd.session_expires_at IS NOT NULL AND pd.session_expires_at > now() AND pd.session_jwt_kid = ANY({kp}::text[]) AND NOT EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = pd.session_token_hash AND sr.expires_at > now())))) OR (pd.session_id IS NULL AND pd.session_token_hash IS NOT NULL AND pd.session_token_version IS NOT NULL AND pd.session_expires_at IS NOT NULL AND pd.session_expires_at > now() AND pd.session_token_version = u.token_version AND pd.session_jwt_kid = ANY({kp}::text[]) AND NOT EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = pd.session_token_hash AND sr.expires_at > now())))");
    fn sign_es256(kid: &str, iss: &str, key: &EncodingKey) -> Result<String, jsonwebtoken::errors::Error> => { let mut hdr = Header::new(Algorithm::ES256); hdr.kid = Some(kid.into()); jsonwebtoken::encode(&hdr, &ApnsJwtClaims { iss, iat: Utc::now().timestamp() }, key) };
    fn opt_signer(creds: StrCreds<'_>) -> Result<Option<ApnsKeySigner>, String> => match creds { Some((k, p)) if !k.trim().is_empty() && !p.trim().is_empty() => ApnsKeySigner::new(k, p).map(Some), _ => Ok(None) };
    fn trunc_trim(text: &str, max: usize) -> String => { let mut c = text.trim().chars(); let h: String = c.by_ref().take(max).collect(); if c.next().is_some() { format!("{h}…") } else { h } };
    pub fn validate_apns_p8_key(raw: &str) -> Result<EncodingKey, String> => {
        let pem = normalize_p8_pem(raw);
        err_if! { !pem.contains("BEGIN PRIVATE KEY") || !pem.contains("END PRIVATE KEY") => "APNs .p8 密钥格式无效：必须包含完整的 PKCS#8 PEM（-----BEGIN PRIVATE KEY----- ...）".to_string(); }
        let key = EncodingKey::from_ec_pem(pem.as_bytes()).map_err(|e| format!("APNs .p8 私钥解析失败：{e}"))?;
        sign_es256("VERIFY0001", "VERIFYTEAM", &key).map(|_| key).map_err(|e| format!("APNs .p8 私钥无法执行 ES256 签名（请确认是 Apple APNs AuthKey .p8）：{e}"))
    };
    fn normalize_device_token(provider: &str, raw: &str) -> ApiResult<String> => {
        let t = raw.trim();
        if provider == "apns" {
            let h = t.to_ascii_lowercase();
            err_if! { !((32..=512).contains(&h.len()) && h.len().is_multiple_of(2) && h.bytes().all(|b| b.is_ascii_hexdigit())) => bad_err("invalid_push_token", "APNs device token 格式无效（必须为合法十六进制字符串）"); }
            return Ok(h);
        }
        err_if! { !(16..=4096).contains(&t.len()) || t.chars().any(char::is_whitespace) => bad_err("invalid_push_token", "推送设备 token 格式无效"); }
        Ok(t.into())
    };
    pub fn generate_vapid_keypair_b64() -> Result<(String, String), String> => {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
            .map_err(|_| "failed to generate P-256 VAPID keypair".to_string())?;
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
            .map_err(|e| format!("failed to parse generated VAPID PKCS#8: {e}"))?;
        let pub_raw = kp.public_key().as_ref();
        if pub_raw.len() != 65 || pub_raw[0] != 0x04 {
            return Err("unexpected P-256 uncompressed public key length".into());
        }
        Ok((URL_SAFE_NO_PAD.encode(pkcs8.as_ref()), URL_SAFE_NO_PAD.encode(pub_raw)))
    };
    pub fn vapid_public_key_from_pkcs8_b64(priv_b64: &str) -> Result<String, String> => {
        let stripped: String = priv_b64
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("-----"))
            .collect();
        let bytes = URL_SAFE_NO_PAD
            .decode(stripped.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(stripped.as_bytes()))
            .map_err(|e| format!("invalid VAPID private key base64: {e}"))?;
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &bytes, &rng)
            .map_err(|e| format!("invalid VAPID ES256 PKCS#8 private key: {e}"))?;
        Ok(URL_SAFE_NO_PAD.encode(kp.public_key().as_ref()))
    };
    pub fn build_vapid_authorization_header(endpoint: &str, subject: &str, pkcs8_b64: &str) -> Result<String, String> => {
        let parsed = reqwest::Url::parse(endpoint.trim())
            .map_err(|e| format!("invalid webpush endpoint URL: {e}"))?;
        let host = parsed.host_str().ok_or_else(|| "webpush endpoint missing host".to_string())?;
        let aud = match parsed.port() {
            Some(p) => format!("{}://{host}:{p}", parsed.scheme()),
            None => format!("{}://{host}", parsed.scheme()),
        };
        let stripped: String = pkcs8_b64
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("-----"))
            .collect();
        let pkcs8_bytes = URL_SAFE_NO_PAD
            .decode(stripped.as_bytes())
            .or_else(|_| base64::engine::general_purpose::STANDARD.decode(stripped.as_bytes()))
            .map_err(|e| format!("invalid VAPID private key base64: {e}"))?;
        let rng = SystemRandom::new();
        let kp = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_bytes, &rng)
            .map_err(|e| format!("invalid VAPID private key: {e}"))?;
        let pub_b64 = URL_SAFE_NO_PAD.encode(kp.public_key().as_ref());
        let header_b64 = URL_SAFE_NO_PAD.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let exp = Utc::now().timestamp() + 12 * 3600;
        let claims = json!({
            "aud": aud,
            "exp": exp,
            "sub": if subject.trim().is_empty() { "mailto:admin@oarchat.com" } else { subject.trim() },
        });
        let claims_b64 = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).map_err(|e| e.to_string())?);
        let signing_input = format!("{header_b64}.{claims_b64}");
        let sig = kp
            .sign(&rng, signing_input.as_bytes())
            .map_err(|_| "VAPID ES256 sign failed".to_string())?;
        let sig_b64 = URL_SAFE_NO_PAD.encode(sig.as_ref());
        Ok(format!("vapid t={signing_input}.{sig_b64}, k={pub_b64}"))
    };
    pub fn validate_push_endpoint_url(raw: &str, allow_loopback: bool) -> ApiResult<String> => {
        let trimmed = raw.trim();
        err_if! {
            trimmed.is_empty() || trimmed.len() > 2048 => bad_err("invalid_push_endpoint", "推送端点 URL 长度必须在 1..=2048 字符之间");
        }
        let parsed = reqwest::Url::parse(trimmed)
            .map_err(|_| bad_err("invalid_push_endpoint", "推送端点必须是合法的绝对 URL"))?;
        err_if! {
            !parsed.username().is_empty() || parsed.password().is_some() => bad_err("invalid_push_endpoint", "推送端点 URL 不允许包含嵌入式凭据");
        }
        if !allow_loopback && parsed.scheme() != "https" {
            return Err(bad_err("invalid_push_endpoint", "生产环境的推送端点必须使用 https://"));
        }
        crate::net_guard::ensure_ssrf_safe_url(&parsed, allow_loopback)
            .map_err(|msg| bad_err("push_endpoint_ssrf_blocked", format!("推送端点被安全策略拦截：{msg}")))?;
        let is_loopback_host = parsed.host_str().is_some_and(|raw_host| {
            let host_norm = crate::net_guard::normalize_host(raw_host);
            let unbracketed = raw_host.trim_matches(['[', ']']);
            host_norm == "localhost"
                || host_norm.ends_with(".localhost")
                || unbracketed
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(crate::net_guard::is_loopback_ip)
        });
        let port_allowed = match parsed.port_or_known_default() {
            Some(443) => true,
            Some(80) if allow_loopback => true,
            Some(_) if allow_loopback && is_loopback_host => true,
            _ => false,
        };
        if !port_allowed {
            return Err(bad_err(
                "invalid_push_endpoint",
                "推送端点仅允许使用标准端口（HTTPS 443）",
            ));
        }
        Ok(trimmed.to_string())
    };
    pub(crate) fn has_any_push_channel_enabled(snap: &RuntimeSnapshot) -> bool => {
        let p = &snap.push;
        p.apns_enabled
            || p.fcm_enabled
            || p.vapid_enabled
            || p.unifiedpush_enabled
            || (p.delivery_mode == "relay" && !p.relay_url.trim().is_empty())
    };
    pub fn vapid_public_key_response(snap: &RuntimeSnapshot) -> VapidPublicKeyResponse => {
        if !snap.push.vapid_enabled {
            return VapidPublicKeyResponse {
                enabled: false,
                public_key: None,
                subject: snap.push.vapid_subject.clone(),
            };
        }
        let pk = (!snap.push.vapid_public_key.trim().is_empty())
            .then(|| snap.push.vapid_public_key.trim().to_string());
        VapidPublicKeyResponse {
            enabled: pk.is_some(),
            public_key: pk,
            subject: snap.push.vapid_subject.clone(),
        }
    };
    fn derive_endpoint_token(provider: &str, endpoint: &str) -> String => {
        let digest = Sha256::digest(format!("{provider}:{endpoint}").as_bytes());
        hex::encode(digest)
    };
    fn enabled_push_providers(snap: &RuntimeSnapshot) -> Vec<&'static str> => {
        let mut out = Vec::new();
        let relay_ready = snap.push.delivery_mode == "relay"
            && !snap.push.relay_url.trim().is_empty()
            && !snap.push.relay_instance_id.trim().is_empty();
        if (snap.push.delivery_mode == "direct" && snap.push.apns_enabled && snap.apns_client.is_some())
            || relay_ready
        {
            out.push("apns");
        }
        if (snap.push.delivery_mode == "direct" && snap.push.fcm_enabled && snap.fcm_client.is_some())
            || relay_ready
        {
            out.push("fcm");
        }
        if snap.push.vapid_enabled
            && !snap.push.vapid_public_key.trim().is_empty()
            && snap
                .vapid_private_key_pkcs8
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        {
            out.push("webpush");
        }
        if snap.push.unifiedpush_enabled {
            out.push("unifiedpush");
        }
        out
    };
    fn parse_schedule_minutes(raw: Option<&Value>, fb: i32) -> i32 => match raw {
        Some(Value::Number(n)) => n.as_i64().filter(|&v| (0..1440).contains(&v)).map_or(fb, |v| v as i32),
        Some(Value::String(s)) => {
            let mut p = s.split(':');
            if let (Some(h), Some(m), None) = (p.next(), p.next(), p.next()) && let (Ok(hr), Ok(mn)) = (h.trim().parse::<i32>(), m.trim().parse::<i32>()) && (0..24).contains(&hr) && (0..60).contains(&mn) { hr * 60 + mn } else { fb }
        }
        _ => fb,
    };
    fn parse_ep(obj: &Map<String, Value>, mk: &str, hk: &str, sk: &str, fb: i32) -> i32 => obj.get(mk).map_or_else(|| obj.get(hk).map_or_else(|| parse_schedule_minutes(obj.get(sk), fb), |h| h.as_i64().filter(|&v| (0..24).contains(&v)).map_or(fb, |v| (v as i32) * 60)), |m| parse_schedule_minutes(Some(m), fb));
    fn quiet_hours_active(now: UtcDt, tz_min: i32, qh: Option<&Value>, def_all: bool) -> bool => {
        let Some(obj) = qh.and_then(Value::as_object).filter(|o| o.get("enabled").and_then(Value::as_bool) == Some(true)) else { return false; };
        let (s, e) = (parse_ep(obj, "start_minute", "start_hour", "start", 1200), parse_ep(obj, "end_minute", "end_hour", "end", 540));
        if s == e { return false; }
        let all_wk = def_all || ["start_minute", "end_minute", "start_hour", "end_hour"].iter().any(|k| obj.contains_key(*k));
        let days: HashSet<u32> = match obj.get("days").and_then(Value::as_array) {
            Some(a) => a.iter().filter_map(Value::as_i64).filter(|&d| (1..=7).contains(&d)).map(|d| d as u32).collect(),
            None if all_wk => (1..=7).collect(),
            None => (1..=5).collect(),
        };
        let loc = now + Duration::minutes(tz_min.clamp(-720, 840) as i64);
        let m = (loc.hour() * 60 + loc.minute()) as i32;
        days.contains(&loc.weekday().number_from_monday()) && if s < e { m >= s && m < e } else { m >= s || m < e }
    };
    pub fn should_gate_cloud_mobile_push(billing_enabled: bool, provider: &str, native_mobile_push_entitled: bool) -> bool => {
        billing_enabled && matches!(provider, "apns" | "fcm") && !native_mobile_push_entitled
    };
    #[allow(clippy::too_many_arguments)]
    pub fn should_push_for_recipient(now: UtcDt, prefs: &Value, ch_lvl: &str, dm: bool, ment: bool, fol: bool, rqh: bool, tz: i32) -> bool => {
        let en = prefs.get("notifications_enabled").and_then(Value::as_bool).unwrap_or(true);
        let foc = prefs.get("focus_until").and_then(Value::as_str).and_then(|s| DateTime::parse_from_rfc3339(s).ok());
        let (sc, ad) = prefs.get("dnd").map_or((prefs.get("quiet_hours"), false), |d| (Some(d), true));
        if !en || foc.is_some_and(|dt| dt.with_timezone(&Utc) > now) || (rqh && quiet_hours_active(now, tz, sc, ad)) { return false; }
        let eff = match ch_lvl {
            "all" | "mentions" | "none" => ch_lvl,
            _ if dm || prefs.get("notify_level").and_then(Value::as_str) == Some("all") => "all",
            _ => "mentions",
        };
        eff != "none" && (fol || eff == "all" || (eff == "mentions" && ment))
    };
    pub fn format_push_alert(loc: &str, redact: bool, s_name: &str, ch_name: &str, dm: bool, ment: bool, body_json: &Value) -> (String, String) => {
        let en = normalize_push_locale(loc) == "en";
        let pick = |e: &'static str, z: &'static str| if en { e } else { z };
        if redact { return ("OarChat".into(), pick("You have a new message", "你有一条新消息").into()); }
        let (sn, cn) = (s_name.trim(), ch_name.trim());
        let sender = if sn.is_empty() { pick("Someone", "有人") } else { sn };
        let ch = if !cn.is_empty() { cn } else if dm { pick("Direct message", "私信") } else { pick("channel", "频道") };
        let title = match (ment, dm, en) {
            (true, _, true) => format!("{sender} mentioned you"),
            (true, _, false) => format!("{sender} 提到了你"),
            (false, true, _) if ch != sender && !sn.is_empty() => format!("{sender} · {ch}"),
            (false, true, _) => ch.into(),
            (false, false, true) => format!("{sender} in #{ch}"),
            (false, false, false) => format!("{sender} · #{ch}"),
        };
        let txt = body_json.get("text").and_then(Value::as_str).map_or("", str::trim);
        let body = if !txt.is_empty() {
            trunc_trim(txt, 120)
        } else if body_json.get("notebook_card").is_some() {
            pick("Shared an encrypted note", "分享了一篇加密笔记").into()
        } else if body_json.get("attachments").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
            pick("[Attachment]", "[附件]").into()
        } else {
            pick("Sent a message", "发来一条消息").into()
        };
        (trunc_trim(&title, 96), body)
    };
    pub fn build_apns_payload(t: &str, b: &str, badge: Option<i64>, ws: Uuid, ch: Uuid, msg: Uuid) -> Value => {
        let mut aps = Map::from_iter([("alert".into(), json!({ "title": t, "body": b })), ("sound".into(), json!("default")), ("thread-id".into(), json!(ch.to_string()))]);
        if let Some(c) = badge.filter(|&c| c > 0) { aps.insert("badge".into(), json!(c.clamp(1, 9999))); }
        json!({ "aps": Value::Object(aps), "workspace_id": ws.to_string(), "channel_id": ch.to_string(), "message_id": msg.to_string() })
    };
    pub fn build_support_apns_payload(t: &str, b: &str, badge: Option<i64>, ws: Uuid, session_id: Uuid, msg: Uuid) -> Value => {
        let mut aps = Map::from_iter([
            ("alert".into(), json!({ "title": t, "body": b })),
            ("sound".into(), json!("default")),
            ("thread-id".into(), json!(format!("support-{session_id}"))),
        ]);
        if let Some(c) = badge.filter(|&c| c > 0) {
            aps.insert("badge".into(), json!(c.clamp(1, 9999)));
        }
        json!({
            "aps": Value::Object(aps),
            "target_kind": "support",
            "workspace_id": ws.to_string(),
            "support_session_id": session_id.to_string(),
            "message_id": msg.to_string(),
        })
    };
    pub fn spawn_push_worker(pool: PgPool, rt: Arc<RtSwap>, wakeup: Arc<Notify>, sd: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> => tokio::spawn(async move {
        let (mut sd, mut poll) = (sd, tokio::time::interval(StdDuration::from_secs(2)));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;
        let mut last_gc = Instant::now();
        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut sd) => break,
                _ = wakeup.notified() => {}
                _ = poll.tick() => {}
            }
            // Fairly interleave intent expansion and outbox delivery on every cycle while checking
            // shutdown between batches so slow/503 outbox floods can never starve push intents.
            loop {
                if *sd.borrow() {
                    return;
                }
                let intents_full = process_push_intents_batch(&pool, &rt)
                    .await
                    .is_ok_and(|(n, _)| n >= PUSH_BATCH_SIZE);
                if *sd.borrow() {
                    return;
                }
                let outbox_full = process_push_outbox_batch_inner(&pool, &rt, None, None)
                    .await
                    .is_ok_and(|n| n >= PUSH_BATCH_SIZE);
                if last_gc.elapsed() >= StdDuration::from_secs(3600) {
                    last_gc = Instant::now();
                    let _ = cleanup_old_push_outbox(&pool, &rt).await;
                }
                if !intents_full && !outbox_full {
                    break;
                }
            }
        }
    });
    pub fn spawn_push_worker_for_state(state: AppState, sd: watch::Receiver<bool>) -> tokio::task::JoinHandle<()> => tokio::spawn(async move {
        let (mut sd, mut poll) = (sd, tokio::time::interval(StdDuration::from_secs(2)));
        poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        poll.tick().await;
        let mut last_gc = Instant::now();
        let persist_ctx = RelayAutoRegCtx {
            crypto: state.config_crypto.clone(),
            app_env: state.app_env.clone(),
            fallback_jwt_secret: (*state.jwt_secret).clone(),
            reload_lock: state.config_reload_lock.clone(),
        };
        loop {
            tokio::select! {
                () = crate::state::wait_for_shutdown(&mut sd) => break,
                _ = state.push_wakeup.notified() => {}
                _ = poll.tick() => {}
            }
            // Fairly interleave intent expansion and outbox delivery on every cycle while checking
            // shutdown between batches so slow/503 outbox floods can never starve push intents.
            loop {
                if *sd.borrow() {
                    return;
                }
                let intents_full = process_push_intents_batch(&state.db, &state.runtime)
                    .await
                    .is_ok_and(|(n, _)| n >= PUSH_BATCH_SIZE);
                if *sd.borrow() {
                    return;
                }
                let outbox_full = process_push_outbox_batch_inner(
                    &state.db,
                    &state.runtime,
                    None,
                    Some(&persist_ctx),
                )
                .await
                .is_ok_and(|n| n >= PUSH_BATCH_SIZE);
                if last_gc.elapsed() >= StdDuration::from_secs(3600) {
                    last_gc = Instant::now();
                    let _ = cleanup_old_push_outbox(&state.db, &state.runtime).await;
                }
                if !intents_full && !outbox_full {
                    break;
                }
            }
        }
    });
}

impl ApnsClient {
    fns! {
        pub fn new(e: ApnsEnvMode, b: String, t: String, k: String, p: &str) -> Result<Self, String> => Self::new_with_optional_sandbox(e, b, t, Some((k, p)), None);
        pub fn with_endpoint(ep: String, e: ApnsEnvMode, b: String, t: String, k: String, p: &str) -> Result<Self, String> => Self::new(e, b, t, k, p).map(|mut c| { c.endpoint_override = Some(ep.trim_end_matches('/').into()); c });
        pub fn new_with_optional_sandbox(env_mode: ApnsEnvMode, bid: String, tid: String, pri: StrCreds<'_>, sbx: StrCreds<'_>) -> Result<Self, String> => {
            let (primary, sandbox_override) = (opt_signer(pri)?, opt_signer(sbx)?);
            err_if! { primary.is_none() && sandbox_override.is_none() => "至少需要配置一组有效的 APNs Key ID 与 .p8 私钥".to_string(); }
            let http = reqwest::Client::builder()
                .timeout(StdDuration::from_secs(10))
                .pool_idle_timeout(StdDuration::from_secs(60))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .build()
                .map_err(|e| format!("构建 APNs HTTP/2 客户端失败：{e}"))?;
            Ok(Self { env_mode, bundle_id: bid.trim().into(), team_id: tid.trim().into(), primary, sandbox_override, http, endpoint_override: None })
        };
    }

    mfns! {
        pub fn env_mode(&self) -> ApnsEnvMode => self.env_mode;
        pub fn bundle_id(&self) -> &str => &self.bundle_id;
        pub fn team_id(&self) -> &str => &self.team_id;
        pub fn key_id(&self) -> &str => self.primary.as_ref().or(self.sandbox_override.as_ref()).map_or("", |s| &s.key_id);
        pub fn is_sandbox_target(&self, dev_env: &str) -> bool => self.env_mode == ApnsEnvMode::Sandbox || (self.env_mode == ApnsEnvMode::Auto && dev_env.eq_ignore_ascii_case("sandbox"));
        pub fn provider_jwt(&self) -> Result<String, String> => self.signer(self.env_mode == ApnsEnvMode::Sandbox || self.primary.is_none())?.provider_jwt(&self.team_id);
        pub fn provider_jwt_for_device(&self, dev_env: &str) -> Result<String, String> => self.signer(self.is_sandbox_target(dev_env))?.provider_jwt(&self.team_id);
        pub fn target_origin(&self, dev_env: &str) -> String => self.endpoint_override.clone().unwrap_or_else(|| self.env_mode.origin_for_device(dev_env).into());
        pub fn should_prune_invalid_token_device(&self, dev_env: &str, dev_bid: &str) -> bool => self.is_sandbox_target(dev_env) == dev_env.eq_ignore_ascii_case("sandbox") && (dev_bid.trim().is_empty() || self.bundle_id.trim().is_empty() || self.bundle_id.trim().eq_ignore_ascii_case(dev_bid.trim()));
        fn signer(&self, sbx: bool) -> Result<&ApnsKeySigner, String> => (if sbx { self.sandbox_override.as_ref().or(self.primary.as_ref()) } else { self.primary.as_ref() }).ok_or_else(|| format!("缺少可用的 APNs {} 签名密钥", if sbx { "Sandbox" } else { "Production" }));
        pub fn invalidate_jwt(&self) => [&self.primary, &self.sandbox_override].into_iter().flatten().for_each(ApnsKeySigner::invalidate_jwt);
    }

    pub fn effective_topic<'a>(&'a self, dev_bid: &'a str) -> &'a str {
        if self.bundle_id.is_empty() {
            dev_bid
        } else {
            &self.bundle_id
        }
    }

    amfns! {
        pub async fn send_alert(&self, req: &ApnsSendRequest) -> ApnsDeliveryResult => match self.send_once(req).await {
            Some(res) => res,
            None => { self.invalidate_jwt(); self.send_once(req).await.unwrap_or_else(|| perr(403, "ExpiredProviderToken")) }
        };
        async fn send_once(&self, req: &ApnsSendRequest) -> Option<ApnsDeliveryResult> => {
            let jwt = match self.provider_jwt_for_device(&req.device_environment) { Ok(j) => j, Err(r) => return Some(perr(0, r)) };
            let topic = self.effective_topic(&req.device_bundle_id);
            if topic.is_empty() { return Some(perr(400, "MissingTopic")); }
            let mut rb = self.http.post(format!("{}/3/device/{}", self.target_origin(&req.device_environment), req.device_token)).header("authorization", format!("bearer {jwt}")).header("apns-topic", topic).header("apns-push-type", "alert").header("apns-priority", "10").header("apns-expiration", (Utc::now().timestamp() + APNS_EXPIRATION_SECS).to_string()).json(&req.payload);
            if let Some(cid) = req.collapse_id.as_deref().filter(|c| !c.is_empty() && c.len() <= 64) { rb = rb.header("apns-collapse-id", cid); }
            let resp = match rb.send().await { Ok(r) => r, Err(e) => return Some(rerr(None, format!("APNs network error: {}", e.without_url()))) };
            let status = resp.status().as_u16();
            if status == 200 { return Some(ApnsDeliveryResult::Delivered { apns_id: resp.headers().get("apns-id").and_then(|v| v.to_str().ok()).map(Into::into) }); }
            let body = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
                .await
                .unwrap_or_default();
            let reason = serde_json::from_str::<ApnsErrorBody>(&body).ok().and_then(|p| p.reason).filter(|s| !s.trim().is_empty()).unwrap_or_else(|| if body.trim().is_empty() { format!("HTTP {status}") } else { body.trim().chars().take(200).collect() });
            match (status, reason.as_str()) {
                (403, "ExpiredProviderToken") => None,
                (410, _) | (400, "BadDeviceToken" | "Unregistered") => Some(ApnsDeliveryResult::InvalidToken { status, reason }),
                (429 | 500 | 502 | 503 | 504, _) => Some(rerr(Some(status), reason)),
                _ => Some(perr(status, reason)),
            }
        };
    }
}

pub(crate) async fn compute_actionable_badge_counts<'e, E: sqlx::PgExecutor<'e>>(
    exec: E,
    uids: &[Uuid],
) -> Res<HashMap<Uuid, i64>> {
    if uids.is_empty() {
        return Ok(HashMap::new());
    }
    let sql = "WITH target_users AS (SELECT u.id AS user_id FROM users u WHERE u.id = ANY($1::uuid[]) AND u.deactivated_at IS NULL), active_channels AS (SELECT cm.user_id, c.id AS channel_id, c.kind, wm.role AS ws_role, cm.notify_level, cm.last_read_seq, cm.cleared_before_seq FROM target_users tu JOIN channel_members cm ON cm.user_id = tu.user_id JOIN channels c ON c.id = cm.channel_id JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id JOIN workspaces w ON w.id = c.workspace_id WHERE wm.deactivated_at IS NULL AND w.suspended_at IS NULL AND cm.notify_level <> 'none'), badge_messages AS (SELECT ac.user_id, m.id AS message_id FROM active_channels ac JOIN messages m ON m.channel_id = ac.channel_id LEFT JOIN thread_reads tr ON tr.user_id = ac.user_id AND tr.root_message_id = m.parent_id WHERE m.seq > GREATEST(ac.last_read_seq, ac.cleared_before_seq, CASE WHEN m.parent_id IS NOT NULL THEN COALESCE(tr.last_read_seq, 0) ELSE 0 END) AND m.deleted_at IS NULL AND NOT (m.body @> '{\"imported_silent\":true}'::jsonb) AND (ac.ws_role <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = ac.user_id::text) AND ((m.parent_id IS NULL AND (ac.kind = 'direct' OR ac.notify_level <> 'mentions') AND (m.sender_id <> ac.user_id OR (m.body ? 'sender_name'))) OR ((m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > ac.cleared_before_seq AND (ac.ws_role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = ac.user_id::text))) AND EXISTS (SELECT 1 FROM mentions mn WHERE mn.message_id = m.id AND mn.user_id = ac.user_id)) OR (m.parent_id IS NOT NULL AND (m.sender_id <> ac.user_id OR (m.body ? 'sender_name')) AND EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > ac.cleared_before_seq AND (ac.ws_role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = ac.user_id::text)) AND EXISTS (SELECT 1 FROM thread_follows tf WHERE tf.user_id = ac.user_id AND tf.root_message_id = m.parent_id)))) SELECT tu.user_id, COUNT(DISTINCT bm.message_id)::bigint AS badge_count FROM target_users tu LEFT JOIN badge_messages bm ON bm.user_id = tu.user_id GROUP BY tu.user_id";
    Ok(sqlx::query_as::<_, (Uuid, i64)>(sql)
        .bind(uids)
        .fetch_all(exec)
        .await?
        .into_iter()
        .collect())
}

async fn expand_message_intent_tx(
    tx: &mut PgTx<'_>,
    snap: &RuntimeSnapshot,
    msg_id: Uuid,
) -> Res<usize> {
    let providers = enabled_push_providers(snap);
    if providers.is_empty() {
        return mark_intent_done(tx, msg_id).await;
    }
    let q_msg = "SELECT m.channel_id, m.parent_id, m.sender_id, (m.body ? 'sender_name') AS webhook, m.created_at, m.deleted_at, c.workspace_id, c.kind, w.suspended_at, (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL)) AS parent_alive, (COALESCE((m.body ->> 'internal_only')::boolean, false) OR COALESCE((pm_parent.body ->> 'internal_only')::boolean, false)) AS internal_only, COALESCE(m.body ->> 'only_visible_to_user_id', pm_parent.body ->> 'only_visible_to_user_id') AS only_visible_to_user_id FROM messages m JOIN channels c ON c.id = m.channel_id JOIN workspaces w ON w.id = c.workspace_id LEFT JOIN messages pm_parent ON pm_parent.id = m.parent_id WHERE m.id = $1";
    let Some(mr) = qo!(&mut **tx, q_msg, msg_id)? else {
        return mark_intent_done(tx, msg_id).await;
    };
    let (now, created) = (Utc::now(), mr.get::<UtcDt, _>("created_at"));
    if mr.get::<Option<UtcDt>, _>("deleted_at").is_some()
        || mr.get::<Option<UtcDt>, _>("suspended_at").is_some()
        || !mr.get::<bool, _>("parent_alive")
        || created < now - Duration::hours(PUSH_STALE_HOURS)
    {
        return mark_intent_done(tx, msg_id).await;
    }
    let (ch_id, parent_id, sender_id): (Uuid, Option<Uuid>, Uuid) =
        (mr.get(0), mr.get(1), mr.get(2));
    let (wh, ws_id, dm, internal_only, only_visible_to_uid_text) = (
        mr.get::<bool, _>(3),
        mr.get::<Uuid, _>(6),
        mr.get::<String, _>(7) == "direct",
        mr.get::<bool, _>("internal_only"),
        mr.get::<Option<String>, _>("only_visible_to_user_id"),
    );
    // P2: Gate Cloud Free native mobile push (APNs/FCM) BEFORE enqueuing into `push_outbox`
    // so Cloud Free workspaces never trigger dead-letter outbox churn or 11-table delivery joins.
    let mut provider_strings: Vec<String> = providers.into_iter().map(str::to_string).collect();
    if snap.billing.enabled {
        let q_row = qo!(
            &mut **tx,
            "SELECT plan_tier, lifecycle_status, entitlements_override FROM workspace_quotas WHERE workspace_id = $1",
            ws_id
        )?;
        let (raw_tier, ls, ent_ov) = match q_row {
            Some(r) => (
                r.get::<String, _>("plan_tier"),
                r.get::<String, _>("lifecycle_status"),
                r.get::<Option<Value>, _>("entitlements_override"),
            ),
            None => ("free".into(), "active".into(), None),
        };
        let eff_tier = match ls.as_str() {
            "trialing" => "team",
            "sponsored" if oarchat_protocol::billing::plan_tier_rank(&raw_tier) < 1 => "team",
            _ => raw_tier.as_str(),
        };
        let ent = oarchat_protocol::billing::entitlements_for_plan(eff_tier, ent_ov.as_ref());
        if !ent.native_mobile_push {
            provider_strings.retain(|p| !matches!(p.as_str(), "apns" | "fcm"));
            if provider_strings.is_empty() {
                return mark_intent_done(tx, msg_id).await;
            }
        }
    }
    let mentions: HashSet<Uuid> = qsa!(
        &mut **tx,
        "SELECT user_id FROM mentions WHERE message_id = $1",
        msg_id
    )?
    .into_iter()
    .collect();
    let q_rec = format!(
        "SELECT pd.id AS device_id, cm.user_id, pd.timezone_offset_minutes, cm.notify_level, COALESCE(up.data, '{{}}'::jsonb) AS preferences_data, CASE WHEN $3::uuid IS NOT NULL THEN EXISTS (SELECT 1 FROM thread_follows tf WHERE tf.user_id = cm.user_id AND tf.root_message_id = $3) ELSE false END AS followed_thread, pd.environment, pd.bundle_id, pd.provider FROM channel_members cm JOIN channels c ON c.id = cm.channel_id JOIN workspaces w ON w.id = c.workspace_id JOIN users u ON u.id = cm.user_id JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = cm.user_id JOIN push_devices pd ON pd.user_id = cm.user_id AND pd.provider = ANY($6::text[]) LEFT JOIN user_sessions us ON us.id = pd.session_id LEFT JOIN user_preferences up ON up.user_id = cm.user_id WHERE cm.channel_id = $1 AND w.suspended_at IS NULL AND u.deactivated_at IS NULL AND wm.deactivated_at IS NULL AND (NOT $7::bool OR wm.role <> 'guest') AND ($8::text IS NULL OR cm.user_id::text = $8) AND {} AND ($4::bool OR cm.user_id <> $2) AND (SELECT count(*) FROM push_outbox po WHERE po.device_id = pd.id AND po.sent_at IS NULL AND po.abandoned_at IS NULL) < 100",
        live_pd_sql("$5")
    );
    let rows = qa!(
        &mut **tx,
        sqlx::AssertSqlSafe(q_rec),
        ch_id,
        sender_id,
        parent_id,
        wh,
        &valid_jwt_kids(snap),
        &provider_strings,
        internal_only,
        only_visible_to_uid_text
    )?;
    let stub = json!({ "workspace_id": ws_id.to_string(), "channel_id": ch_id.to_string(), "message_id": msg_id.to_string() });
    let (q_out, rqh, mut enq) = (
        "INSERT INTO push_outbox (device_id, user_id, channel_id, message_id, payload, created_at) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (device_id, message_id) DO NOTHING",
        snap.push.respect_quiet_hours,
        0usize,
    );
    let direct_apns_mode = snap.push.delivery_mode != "relay";
    for r in rows {
        let (dev_id, uid, tz, lvl, prefs, fol, dev_env, dev_bid, provider): (
            Uuid,
            Uuid,
            i32,
            String,
            Value,
            bool,
            String,
            String,
            String,
        ) = (
            r.get(0),
            r.get(1),
            r.get(2),
            r.get(3),
            r.get(4),
            r.get(5),
            r.get(6),
            r.get(7),
            r.get(8),
        );
        if provider == "apns"
            && direct_apns_mode
            && let Some(ref apns) = snap.apns_client
            && !apns.should_prune_invalid_token_device(&dev_env, &dev_bid)
        {
            continue;
        }
        if should_push_for_recipient(now, &prefs, &lvl, dm, mentions.contains(&uid), fol, rqh, tz) {
            enq += usize::from(
                qx!(&mut **tx, q_out, dev_id, uid, ch_id, msg_id, &stub, created)?.rows_affected()
                    > 0,
            );
        }
    }
    mark_intent_done(tx, msg_id).await?;
    Ok(enq)
}

afns! {
    #[allow(dead_code)]
    pub async fn delete_device_by_id(p: &PgPool, id: Uuid) -> Res<()> => qx!(p, "DELETE FROM push_devices WHERE id = $1", id).map(|_| ()).map_err(Into::into);
    async fn mark_intent_done(tx: &mut PgTx<'_>, mid: Uuid) -> Res<usize> => qx!(&mut **tx, SQL_INTENT_DONE, mid).map(|_| 0).map_err(Into::into);
    async fn abandon_push_job(p: &PgPool, jid: Uuid, l: Uuid, r: &str) -> Res<()> => qx!(p, SQL_ABANDON, jid, r, l).map(|_| ()).map_err(Into::into);
    #[cfg(test)]
    pub(crate) async fn release_claimed_push_job(p: &PgPool, jid: Uuid, l: Uuid) -> Res<u64> => Ok(qx!(p, SQL_RELEASE, jid, l)?.rows_affected());
    pub async fn process_push_outbox_batch(p: &PgPool, c: &ApnsClient, rt: &RtSwap) -> Res<usize> => process_push_outbox_batch_inner(p, rt, Some(c), None).await;
    async fn delete_device_if_unchanged(pool: &PgPool, j: &PgRow) -> bool => qb!(sqlx::query("DELETE FROM push_devices WHERE id = $1 AND user_id = $2 AND token = $3 AND environment = $4 AND bundle_id = $5 AND updated_at = $6"), j.get::<Uuid, _>(1), j.get::<Uuid, _>(2), j.get::<String, _>(9), j.get::<String, _>(10), j.get::<String, _>(11), j.get::<UtcDt, _>(12)).execute(pool).await.is_ok_and(|r| r.rows_affected() > 0);
    pub async fn list_user_apns_devices(p: &PgPool, uid: Uuid, kids: &[String]) -> ApiResult<Vec<StoredApnsDevice>> => Ok(qa!(p, sqlx::AssertSqlSafe(format!("SELECT pd.id, pd.user_id, pd.token, pd.environment, pd.bundle_id, pd.locale, pd.device_name FROM push_devices pd JOIN users u ON u.id = pd.user_id LEFT JOIN user_sessions us ON us.id = pd.session_id WHERE pd.user_id = $1 AND pd.provider = 'apns' AND u.deactivated_at IS NULL AND {} ORDER BY pd.last_seen_at DESC", live_pd_sql("$2"))), uid, kids)?.into_iter().map(|r| from_row!(r => StoredApnsDevice { id: 0, user_id: 1, token: 2, environment: 3, bundle_id: 4, locale: 5, device_name: 6 })).collect());
    pub async fn list_user_fcm_devices(p: &PgPool, uid: Uuid, kids: &[String]) -> ApiResult<Vec<StoredApnsDevice>> => Ok(qa!(p, sqlx::AssertSqlSafe(format!("SELECT pd.id, pd.user_id, pd.token, pd.environment, pd.bundle_id, pd.locale, pd.device_name FROM push_devices pd JOIN users u ON u.id = pd.user_id LEFT JOIN user_sessions us ON us.id = pd.session_id WHERE pd.user_id = $1 AND pd.provider = 'fcm' AND u.deactivated_at IS NULL AND {} ORDER BY pd.last_seen_at DESC", live_pd_sql("$2"))), uid, kids)?.into_iter().map(|r| from_row!(r => StoredApnsDevice { id: 0, user_id: 1, token: 2, environment: 3, bundle_id: 4, locale: 5, device_name: 6 })).collect());
    pub async fn list_user_push_devices(p: &PgPool, uid: Uuid, kids: &[String]) -> ApiResult<Vec<PushDeviceDto>> => Ok(qa!(p, sqlx::AssertSqlSafe(format!("SELECT pd.id, pd.platform, pd.provider, pd.environment, pd.locale, pd.updated_at, pd.endpoint FROM push_devices pd JOIN users u ON u.id = pd.user_id LEFT JOIN user_sessions us ON us.id = pd.session_id WHERE pd.user_id = $1 AND u.deactivated_at IS NULL AND {} ORDER BY pd.last_seen_at DESC", live_pd_sql("$2"))), uid, kids)?.into_iter().map(|r| from_row!(r => PushDeviceDto { id: 0, platform: 1, provider: 2, environment: 3, locale: 4, updated_at: 5, endpoint: 6 })).collect());
    pub async fn test_push_device(state: &AppState, sess: &AuthSession, req: &TestPushDeviceRequest) -> ApiResult<TestPushDeviceResponse> => {
        let snap = state.runtime.load();
        let allow_loopback = allow_loopback_push_endpoints(&snap);
        let requested_provider = req.provider.as_deref().map(|s| s.trim().to_ascii_lowercase());
        let (provider, endpoint) = if let Some(ep) = req.endpoint.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let prov = requested_provider.unwrap_or_else(|| "unifiedpush".into());
            err_if! { !matches!(prov.as_str(), "unifiedpush" | "webpush") => bad_err("invalid_push_provider", "测试推送仅支持 unifiedpush 或 webpush"); }
            (prov, validate_push_endpoint_url(ep, allow_loopback)?)
        } else {
            let kids = valid_jwt_kids(&snap);
            let devices = list_user_push_devices(&state.db, sess.user_id, &kids).await?;
            let found = devices.into_iter().find(|d| {
                let prov_ok = requested_provider.as_deref().is_none_or(|p| d.provider == p);
                let ep_ok = d.endpoint.as_deref().is_some_and(|e| !e.trim().is_empty());
                prov_ok && ep_ok && matches!(d.provider.as_str(), "unifiedpush" | "webpush")
            }).ok_or_else(|| bad_err("push_device_not_found", "尚未注册可测试的 UnifiedPush 或 Web Push 推送端点"))?;
            let ep = validate_push_endpoint_url(found.endpoint.as_deref().unwrap_or(""), allow_loopback)?;
            (found.provider, ep)
        };
        let test_id = Uuid::new_v4();
        let res = if provider == "webpush" {
            let priv_b64 = snap.vapid_private_key_pkcs8.as_deref()
                .ok_or_else(|| bad_err("vapid_not_configured", "服务端尚未就绪 VAPID 密钥"))?;
            deliver_webpush_vapid(&snap.push_http, &endpoint, &snap.push.vapid_subject, priv_b64, allow_loopback).await
        } else {
            deliver_unifiedpush_wake(&snap.push_http, &endpoint, test_id, test_id, test_id, allow_loopback).await
        };
        match res {
            Ok(status) => Ok(TestPushDeviceResponse { ok: true, provider, status, detail: "ok".into() }),
            Err((Some(status), _)) => Ok(TestPushDeviceResponse {
                ok: false,
                provider,
                status,
                detail: format!("upstream returned HTTP {status}"),
            }),
            Err((None, _)) => Ok(TestPushDeviceResponse {
                ok: false,
                provider,
                status: 0,
                detail: "upstream push endpoint unreachable".into(),
            }),
        }
    };
    pub async fn unregister_device(p: &PgPool, s: &AuthSession, r: &UnregisterPushDeviceRequest) -> ApiResult<bool> => {
        let prov = r.provider.trim().to_ascii_lowercase();
        err_if! { !matches!(prov.as_str(), "apns" | "fcm" | "webpush" | "unifiedpush") => bad_err("invalid_push_provider", "推送通道仅支持 apns、fcm、webpush 或 unifiedpush"); }
        let tok = if matches!(prov.as_str(), "webpush" | "unifiedpush") && (r.token.trim().starts_with("http://") || r.token.trim().starts_with("https://")) {
            derive_endpoint_token(&prov, r.token.trim())
        } else {
            normalize_device_token(&prov, &r.token)?
        };
        Ok(qb!(sqlx::query("DELETE FROM push_devices WHERE user_id = $1 AND provider = $2 AND token = $3 AND (session_token_hash IS NULL OR session_token_hash = $4 OR ($5::uuid IS NOT NULL AND session_id = $5))"), s.user_id, &prov, &tok, &s.token_hash, s.session_id).execute(p).await?.rows_affected() > 0)
    };
    pub async fn register_device(p: &PgPool, rt: &RtSwap, s: &AuthSession, req: &RegisterPushDeviceRequest) -> ApiResult<PushDeviceDto> => {
        let (uid, plat, prov, env) = (s.user_id, req.platform.trim().to_ascii_lowercase(), req.provider.trim().to_ascii_lowercase(), req.environment.trim().to_ascii_lowercase());
        let valid_pair = matches!(
            (plat.as_str(), prov.as_str()),
            ("ios", "apns")
                | ("android", "fcm")
                | ("android", "unifiedpush")
                | ("web", "webpush")
        );
        err_if! {
            !matches!(plat.as_str(), "ios" | "android" | "web") => bad_err("invalid_push_platform", "推送平台仅支持 ios、android 或 web");
            !valid_pair => bad_err("invalid_push_provider", format!("平台 `{plat}` 不支持 `{prov}` 推送通道"));
            !matches!(env.as_str(), "production" | "sandbox") => bad_err("invalid_push_environment", "推送环境仅支持 production 或 sandbox");
        }
        let snap = rt.load();
        let allow_loopback = allow_loopback_push_endpoints(&snap);
        let (endpoint_opt, p256dh_opt, auth_secret_opt, tok) = if matches!(prov.as_str(), "webpush" | "unifiedpush") {
            let raw_ep = req.endpoint.as_deref().map(str::trim).filter(|v| !v.is_empty())
                .or_else(|| {
                    let t = req.token.trim();
                    (t.starts_with("https://") || t.starts_with("http://")).then_some(t)
                })
                .ok_or_else(|| bad_err("invalid_push_endpoint", "Web Push / UnifiedPush 必须提供有效的 HTTPS 推送端点 URL"))?;
            let valid_ep = validate_push_endpoint_url(raw_ep, allow_loopback)?;
            // F-dc5e52ae68: Always derive WebPush/UnifiedPush tokens from the validated endpoint
            // and reject mismatched client-supplied tokens.
            let expected_derived = derive_endpoint_token(&prov, &valid_ep);
            let raw_tok = req.token.trim();
            if !raw_tok.is_empty()
                && raw_tok != raw_ep
                && raw_tok != valid_ep
                && raw_tok != expected_derived
            {
                return Err(bad_err(
                    "invalid_push_token",
                    "Web Push / UnifiedPush 设备令牌与推送端点不匹配",
                ));
            }
            let derived = expected_derived;
            let p256dh = req.p256dh.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(|v| sanitize_label(v, 512));
            let auth_sec = req.auth_secret.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(|v| sanitize_label(v, 256));
            (Some(valid_ep), p256dh, auth_sec, derived)
        } else {
            (None, None, None, normalize_device_token(&prov, &req.token)?)
        };
        let (loc, tz) = (normalize_push_locale(&req.locale), req.timezone_offset_minutes.clamp(-720, 840));
        let (mut bid, dname, ver) = (sanitize_label(&req.bundle_id, 128), sanitize_label(&req.device_name, 128), sanitize_label(&req.app_version, 64));
        if prov == "apns" {
            let cfg_bid = snap.push.apns_bundle_id.trim();
            if !cfg_bid.is_empty() {
                if !bid.is_empty() && !bid.eq_ignore_ascii_case(cfg_bid) {
                    return Err(bad_err("invalid_push_bundle_id", "推送应用包名与服务端配置不匹配"));
                }
                bid = cfg_bid.to_string();
            }
            let cfg_env = snap.push.apns_env.trim();
            if (cfg_env.eq_ignore_ascii_case("production") && env != "production")
                || (cfg_env.eq_ignore_ascii_case("sandbox") && env != "sandbox")
            {
                return Err(bad_err("invalid_push_environment", "推送环境与服务端配置不匹配"));
            }
        }
        let mut tx = p.begin().await?;
        qx!(&mut *tx, "SELECT pg_advisory_xact_lock(hashtext($1), $2)", &s.token_hash, PUSH_SESSION_LOCK_NAMESPACE)?;
        let kids = valid_jwt_kids(&snap);
        err_if! { s.expires_at <= Utc::now() || !kids.contains(&s.jwt_kid) => ApiError::Unauthorized; }
        let urow: Option<(i32, Option<UtcDt>)> = sqlx::query_as("SELECT token_version, deactivated_at FROM users WHERE id = $1 FOR SHARE").bind(uid).fetch_optional(&mut *tx).await?;
        err_if! { !matches!(urow, Some((v, None)) if v == s.token_version) || qs1!(&mut *tx, "SELECT EXISTS (SELECT 1 FROM session_revocations WHERE token_hash = $1 AND expires_at > now())", &s.token_hash)? => ApiError::Unauthorized; }
        let mut refresh_bound = false;
        let eff_exp = if let Some(sid) = s.session_id {
            type ManagedSessionRow = (i32, UtcDt, Option<UtcDt>, Option<UtcDt>, String, Option<String>, Option<UtcDt>);
            let ms: Option<ManagedSessionRow> = sqlx::query_as("SELECT token_version, expires_at, absolute_expires_at, revoked_at, refresh_token_hash, previous_refresh_token_hash, previous_rotated_at FROM user_sessions WHERE id = $1 AND user_id = $2 FOR SHARE").bind(sid).bind(uid).fetch_optional(&mut *tx).await?;
            let now = Utc::now();
            match ms {
                Some((tv, exp, abs, None, rt_hash, prev_rt_hash, prev_rot_at)) if tv == s.token_version && exp > now && abs.is_none_or(|a| a > now) => {
                    if let Some(raw_rt) = req.refresh_token.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
                        let cand_hash = crate::auth::token_sha256(raw_rt);
                        let matched_current = cand_hash == rt_hash;
                        let matched_grace = !matched_current
                            && prev_rt_hash.as_deref() == Some(cand_hash.as_str())
                            && prev_rot_at.is_some_and(|t| {
                                let elapsed = now - t;
                                elapsed >= Duration::zero() && elapsed <= Duration::seconds(15)
                            });
                        if !matched_current && !matched_grace {
                            return Err(ApiError::Unauthorized);
                        }
                        refresh_bound = true;
                        exp
                    } else {
                        // Without refresh-token ownership proof, cap device expiry to the access JWT TTL.
                        s.expires_at.min(exp)
                    }
                }
                _ => return Err(ApiError::Unauthorized),
            }
        } else {
            if req.refresh_token.as_deref().map(str::trim).is_some_and(|v| !v.is_empty()) {
                return Err(ApiError::Unauthorized);
            }
            s.expires_at
        };
        // F-dc5e52ae68: Never allow another user's newer session to overwrite an active device
        // binding; live updates require `push_devices.user_id = EXCLUDED.user_id`, while cross-user
        // reassignment is permitted only after the previous binding is expired, revoked, or deactivated.
        let q_ins = "INSERT INTO push_devices (user_id, platform, provider, token, environment, bundle_id, locale, timezone_offset_minutes, device_name, app_version, session_token_hash, session_token_version, session_expires_at, session_jwt_kid, session_issued_at, session_id, refresh_bound, endpoint, p256dh, auth_secret, updated_at, last_seen_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $18, $19, $20, $21, now(), now()) ON CONFLICT (provider, token) DO UPDATE SET user_id = EXCLUDED.user_id, platform = EXCLUDED.platform, environment = EXCLUDED.environment, bundle_id = EXCLUDED.bundle_id, locale = EXCLUDED.locale, timezone_offset_minutes = EXCLUDED.timezone_offset_minutes, device_name = EXCLUDED.device_name, app_version = EXCLUDED.app_version, session_token_hash = EXCLUDED.session_token_hash, session_token_version = EXCLUDED.session_token_version, session_expires_at = EXCLUDED.session_expires_at, session_jwt_kid = EXCLUDED.session_jwt_kid, session_issued_at = EXCLUDED.session_issued_at, session_id = EXCLUDED.session_id, refresh_bound = EXCLUDED.refresh_bound, endpoint = EXCLUDED.endpoint, p256dh = EXCLUDED.p256dh, auth_secret = EXCLUDED.auth_secret, updated_at = now(), last_seen_at = now() WHERE (push_devices.user_id = EXCLUDED.user_id AND ((push_devices.session_token_hash = EXCLUDED.session_token_hash AND (EXCLUDED.refresh_bound OR NOT push_devices.refresh_bound)) OR ((EXCLUDED.refresh_bound OR NOT push_devices.refresh_bound) AND ((push_devices.session_id IS NOT NULL AND push_devices.session_id = EXCLUDED.session_id) OR push_devices.session_issued_at IS NULL OR EXCLUDED.session_issued_at >= push_devices.session_issued_at)))) OR push_devices.session_expires_at IS NULL OR push_devices.session_expires_at <= now() OR (push_devices.session_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM user_sessions prev_s WHERE prev_s.id = push_devices.session_id AND prev_s.revoked_at IS NULL AND prev_s.expires_at > now() AND (prev_s.absolute_expires_at IS NULL OR prev_s.absolute_expires_at > now()))) OR ((push_devices.session_id IS NULL OR NOT push_devices.refresh_bound) AND (push_devices.session_jwt_kid IS NULL OR NOT (push_devices.session_jwt_kid = ANY($17::text[])))) OR EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = push_devices.session_token_hash AND sr.expires_at > now()) OR EXISTS (SELECT 1 FROM users prev_u WHERE prev_u.id = push_devices.user_id AND (prev_u.deactivated_at IS NOT NULL OR (push_devices.session_token_version IS NOT NULL AND prev_u.token_version <> push_devices.session_token_version))) RETURNING id, platform, provider, environment, locale, updated_at, endpoint";
        let Some(row) = qb!(sqlx::query(q_ins), uid, &plat, &prov, &tok, &env, &bid, loc, tz, &dname, &ver, &s.token_hash, s.token_version, eff_exp, &s.jwt_kid, s.issued_at, s.session_id, &kids, refresh_bound, &endpoint_opt, &p256dh_opt, &auth_secret_opt).fetch_optional(&mut *tx).await? else {
            tx.rollback().await?;
            return Err(ApiError::conflict("session_expired", "当前设备已绑定更新的登录会话"));
        };
        let dev_id: Uuid = row.get("id");
        qx!(&mut *tx, "DELETE FROM push_outbox WHERE device_id = $1 AND user_id <> $2", dev_id, uid)?;
        if refresh_bound && let Some(sid) = s.session_id { qx!(&mut *tx, "DELETE FROM push_devices WHERE user_id = $1 AND provider = $2 AND session_id = $3 AND id <> $4", uid, &prov, sid, dev_id)?; }
        qx!(&mut *tx, "DELETE FROM push_devices WHERE user_id = $1 AND id NOT IN (SELECT id FROM push_devices WHERE user_id = $1 ORDER BY refresh_bound DESC, last_seen_at DESC, updated_at DESC LIMIT $2)", uid, MAX_DEVICES_PER_USER)?;
        tx.commit().await?;
        Ok(from_row!(row => PushDeviceDto { platform, provider, environment, locale, updated_at, endpoint; id = dev_id }))
    };
    pub async fn process_push_intents_batch(pool: &PgPool, rt: &RtSwap) -> Res<(usize, usize)> => {
        let (mut proc_n, mut total) = (0usize, 0usize);
        for _ in 0..PUSH_BATCH_SIZE {
            let mut tx = pool.begin().await?;
            let Some(msg_id): Option<Uuid> = qso!(&mut *tx, "SELECT message_id FROM push_message_intents WHERE processed_at IS NULL ORDER BY created_at ASC LIMIT 1 FOR UPDATE SKIP LOCKED")? else { tx.rollback().await?; break; };
            let enq = expand_message_intent_tx(&mut tx, &rt.load(), msg_id).await?;
            tx.commit().await?;
            proc_n += 1;
            total += enq;
        }
        Ok((proc_n, total))
    };
    #[allow(dead_code)]
    pub async fn enqueue_message_pushes(state: &AppState, message: &MessageDto) -> Res<usize> => {
        let mut tx = state.db.begin().await?;
        let enq = expand_message_intent_tx(&mut tx, &state.runtime.load(), message.id).await?;
        tx.commit().await?;
        if enq > 0 { state.push_wakeup.notify_one(); }
        Ok(enq)
    };
    #[allow(clippy::too_many_arguments)]
    async fn verify_and_lock_support_push_device_for_send_in_tx(
        tx: &mut PgTx<'_>,
        workspace_id: Uuid,
        session_id: Uuid,
        dev_id: Uuid,
        uid: Uuid,
        tok: &str,
        env: &str,
        bid: &str,
        provider: &str,
        endpoint_opt: Option<&str>,
        claimed_session_id: Option<Uuid>,
        include_mentioned_non_agents: bool,
        snap: &RuntimeSnapshot,
    ) -> Res<bool> => {
        let now = Utc::now();
        let kids = valid_jwt_kids(snap);

        let ws_ok: bool = qs1!(
            &mut **tx,
            "SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = $1 AND suspended_at IS NULL FOR SHARE)",
            workspace_id
        )?;
        if !ws_ok {
            return Ok(false);
        }
        let mem_ok: bool = qs1!(
            &mut **tx,
            "SELECT EXISTS(
                 SELECT 1 FROM memberships
                 WHERE workspace_id = $1 AND user_id = $2
                   AND deactivated_at IS NULL AND role <> 'guest'
                 FOR SHARE
             )",
            workspace_id,
            uid
        )?;
        if !mem_ok {
            return Ok(false);
        }
        let sess_exists: Option<i32> = qso!(
            &mut **tx,
            "SELECT 1 FROM support_sessions WHERE id = $1 AND workspace_id = $2 FOR SHARE",
            session_id,
            workspace_id
        )?;
        if sess_exists.is_none() {
            return Ok(false);
        }
        if !include_mentioned_non_agents {
            let duty_ok: Option<i32> = qso!(
                &mut **tx,
                "SELECT 1 FROM workspace_support_agents
                 WHERE workspace_id = $1 AND user_id = $2 AND duty_online = TRUE
                 FOR SHARE",
                workspace_id,
                uid
            )?;
            if duty_ok.is_none() {
                return Ok(false);
            }
        }

        let urow: Option<(i32, Option<UtcDt>)> = sqlx::query_as(
            "SELECT token_version, deactivated_at FROM users WHERE id = $1 FOR SHARE",
        )
        .bind(uid)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((user_tv, None)) = urow else {
            return Ok(false);
        };

        if let Some(sid) = claimed_session_id {
            let srow: Option<(i32, UtcDt, Option<UtcDt>, Option<UtcDt>)> = sqlx::query_as(
                "SELECT token_version, expires_at, absolute_expires_at, revoked_at
                 FROM user_sessions
                 WHERE id = $1 AND user_id = $2
                 FOR SHARE",
            )
            .bind(sid)
            .bind(uid)
            .fetch_optional(&mut **tx)
            .await?;
            let valid_sess = matches!(
                srow,
                Some((tv, exp, abs, None))
                    if tv == user_tv && exp > now && abs.is_none_or(|a| a > now)
            );
            if !valid_sess {
                return Ok(false);
            }
        }

        let Some(pd_row) = qo!(
            &mut **tx,
            "SELECT user_id, token, environment, bundle_id, provider, endpoint,
                    session_id, refresh_bound, session_expires_at, session_token_version,
                    session_jwt_kid, session_token_hash
             FROM push_devices
             WHERE id = $1
             FOR SHARE",
            dev_id
        )?
        else {
            return Ok(false);
        };
        let pd_uid: Uuid = pd_row.get("user_id");
        let pd_tok: String = pd_row.get("token");
        let pd_env: String = pd_row.get("environment");
        let pd_bid: String = pd_row.get("bundle_id");
        let pd_prov: String = pd_row.get("provider");
        let pd_ep: Option<String> = pd_row.get("endpoint");
        let pd_sid: Option<Uuid> = pd_row.get("session_id");
        let pd_refresh_bound: bool = pd_row.get("refresh_bound");
        let pd_sess_exp: Option<UtcDt> = pd_row.get("session_expires_at");
        let pd_sess_tv: Option<i32> = pd_row.get("session_token_version");
        let pd_kid: Option<String> = pd_row.get("session_jwt_kid");
        let pd_tok_hash: Option<String> = pd_row.get("session_token_hash");

        if pd_uid != uid
            || pd_tok != tok
            || pd_env != env
            || pd_bid != bid
            || pd_prov != provider
            || pd_ep.as_deref() != endpoint_opt
            || pd_sid != claimed_session_id
        {
            return Ok(false);
        }
        if pd_sid.is_none() || !pd_refresh_bound {
            if pd_sess_exp.is_none_or(|e| e <= now) {
                return Ok(false);
            }
            if pd_sid.is_none() && pd_sess_tv != Some(user_tv) {
                return Ok(false);
            }
            if pd_kid.as_deref().is_none_or(|k| !kids.iter().any(|vk| vk == k)) {
                return Ok(false);
            }
            let Some(ref th) = pd_tok_hash else {
                return Ok(false);
            };
            let revoked: bool = qs1!(
                &mut **tx,
                "SELECT EXISTS(SELECT 1 FROM revoked_tokens WHERE token_hash = $1 AND expires_at > now())",
                th
            )?;
            if revoked {
                return Ok(false);
            }
        }
        Ok(true)
    };
    /// Sends immediate wake/alert pushes for a Live Support visitor message or internal
    /// `@mention` to active devices owned by designated on-duty agents (or `@mentioned`
    /// workspace teammates when `include_mentioned_non_agents` is true), honoring APNs,
    /// FCM, Official Push Relay (`delivery_mode == "relay"`), WebPush, and UnifiedPush.
    #[allow(clippy::too_many_arguments)]
    pub async fn send_support_visitor_push(
        state: &AppState,
        workspace_id: Uuid,
        session_id: Uuid,
        message_id: Uuid,
        visitor_name: &str,
        body_preview: &str,
        target_user_ids: &[Uuid],
        include_mentioned_non_agents: bool,
    ) -> Res<usize> => {
        if target_user_ids.is_empty() {
            return Ok(0);
        }
        let snap = state.runtime.load();
        let use_official_relay =
            snap.push.delivery_mode == "relay" && !snap.push.relay_url.trim().is_empty();
        if !(snap.push.apns_enabled
            || snap.fcm_client.is_some()
            || snap.push.vapid_enabled
            || snap.push.unifiedpush_enabled
            || use_official_relay)
        {
            return Ok(0);
        }
        let native_mobile_push_entitled = if snap.billing.enabled {
            crate::billing::workspace_entitlements(&state.db, workspace_id)
                .await
                .map(|ent| ent.native_mobile_push)
                .unwrap_or(false)
        } else {
            true
        };
        let kids = valid_jwt_kids(&snap);
        let q_devices = format!(
            "SELECT pd.id, pd.user_id, pd.token, pd.environment, pd.bundle_id, pd.provider, pd.endpoint,
                    pd.updated_at AS device_updated_at,
                    pd.session_id AS device_session_id,
                    COALESCE(pd.locale, 'zh') AS locale,
                    pd.timezone_offset_minutes,
                    COALESCE(up.data, '{{}}'::jsonb) AS preferences_data
             FROM push_devices pd
             JOIN workspaces w ON w.id = $1 AND w.suspended_at IS NULL
             JOIN users u ON u.id = pd.user_id AND u.deactivated_at IS NULL
             JOIN memberships wm ON wm.workspace_id = $1
                                AND wm.user_id = pd.user_id
                                AND wm.deactivated_at IS NULL
                                AND wm.role <> 'guest'
             LEFT JOIN workspace_support_agents a ON a.workspace_id = $1 AND a.user_id = pd.user_id
             LEFT JOIN user_sessions us ON us.id = pd.session_id
             LEFT JOIN user_preferences up ON up.user_id = pd.user_id
             WHERE pd.user_id = ANY($2::uuid[])
               AND ($3 OR COALESCE(a.duty_online, FALSE) = TRUE)
               AND {}
             ORDER BY pd.last_seen_at DESC
             LIMIT 40",
            live_pd_sql("$4")
        );
        let devices = sqlx::query(sqlx::AssertSqlSafe(q_devices))
            .bind(workspace_id)
            .bind(target_user_ids)
            .bind(include_mentioned_non_agents)
            .bind(&kids)
            .fetch_all(&state.db)
            .await?;
        if devices.is_empty() {
            return Ok(0);
        }

        let has_mobile_device = devices.iter().any(|r| {
            let p: String = r.get("provider");
            matches!(p.as_str(), "apns" | "fcm")
        });
        let persist_ctx = RelayAutoRegCtx {
            crypto: state.config_crypto.clone(),
            app_env: state.app_env.clone(),
            fallback_jwt_secret: (*state.jwt_secret).clone(),
            reload_lock: state.config_reload_lock.clone(),
        };
        let prepared_relay = if use_official_relay && has_mobile_device {
            match prepare_official_relay_delivery(&state.db, &state.runtime, Some(&persist_ctx))
                .await
            {
                Ok(p) => Some(p),
                Err(err) => {
                    tracing::warn!(%workspace_id, %session_id, ?err, "support push relay preparation failed");
                    None
                }
            }
        } else {
            None
        };
        let send_snap = state.runtime.load();
        let allow_loopback = allow_loopback_push_endpoints(&send_snap);
        let needs_direct_fcm = !use_official_relay
            && devices
                .iter()
                .any(|r| r.get::<String, _>("provider") == "fcm");
        let mut fcm_bearer: Option<String> = if needs_direct_fcm {
            if let Some(ref c) = send_snap.fcm_client {
                c.prepare_bearer_token().await.ok()
            } else {
                None
            }
        } else {
            None
        };

        let now_utc = Utc::now();
        let respect_quiet_hours = send_snap.push.respect_quiet_hours;
        let mut sent = 0usize;
        for row in devices {
            let dev_id: Uuid = row.get("id");
            let uid: Uuid = row.get("user_id");
            let provider: String = row.get("provider");
            let token: String = row.get("token");
            let env: String = row.get("environment");
            let bundle_id: String = row.get("bundle_id");
            let endpoint_opt: Option<String> = row.get("endpoint");
            let device_updated_at: UtcDt = row.get("device_updated_at");
            let device_session_id: Option<Uuid> = row.get("device_session_id");
            let locale: String = row.get("locale");
            let tz_min: i32 = row.get("timezone_offset_minutes");
            let prefs: Value = row.get("preferences_data");

            if should_gate_cloud_mobile_push(
                send_snap.billing.enabled,
                &provider,
                native_mobile_push_entitled,
            ) {
                continue;
            }
            if !should_push_for_recipient(
                now_utc,
                &prefs,
                "all",
                true,
                include_mentioned_non_agents,
                false,
                respect_quiet_hours,
                tz_min,
            ) {
                continue;
            }
            if matches!(provider.as_str(), "webpush" | "unifiedpush")
                && push_endpoint_circuit_open(uid, dev_id, endpoint_opt.as_deref())
            {
                continue;
            }

            let is_zh = locale.to_ascii_lowercase().starts_with("zh");
            let vlabel = if visitor_name.trim().is_empty() {
                if is_zh { "官网访客" } else { "Website Visitor" }
            } else {
                visitor_name.trim()
            };
            let title = if send_snap.push.privacy_redact_lockscreen {
                "OarChat".to_string()
            } else if include_mentioned_non_agents {
                if is_zh {
                    trunc_trim(&format!("客服内部协作 @提及 · {vlabel}"), 80)
                } else {
                    trunc_trim(&format!("Support Note @Mention · {vlabel}"), 80)
                }
            } else if is_zh {
                trunc_trim(&format!("在线客服 · {vlabel}"), 80)
            } else {
                trunc_trim(&format!("Live Support · {vlabel}"), 80)
            };
            let alert = if send_snap.push.privacy_redact_lockscreen {
                if is_zh {
                    "收到一条新消息".to_string()
                } else {
                    "You have a new message".to_string()
                }
            } else {
                trunc_trim(body_preview, 180)
            };
            let payload =
                build_support_apns_payload(&title, &alert, None, workspace_id, session_id, message_id);

            let hold_lock_across_plaintext_send =
                matches!(provider.as_str(), "apns" | "fcm") && !use_official_relay;
            let mut held_lock_tx = Some(state.db.begin().await?);
            let device_still_valid = verify_and_lock_support_push_device_for_send_in_tx(
                held_lock_tx.as_mut().unwrap(),
                workspace_id,
                session_id,
                dev_id,
                uid,
                &token,
                &env,
                &bundle_id,
                &provider,
                endpoint_opt.as_deref(),
                device_session_id,
                include_mentioned_non_agents,
                &send_snap,
            )
            .await?;
            if !device_still_valid {
                let _ = held_lock_tx.take().unwrap().rollback().await;
                continue;
            }
            if !hold_lock_across_plaintext_send {
                let _ = held_lock_tx.take().unwrap().commit().await;
            }

            let outcome: ApnsDeliveryResult = match provider.as_str() {
                "webpush" => {
                    if let (true, Some(ep), Some(priv_b64)) = (
                        send_snap.push.vapid_enabled,
                        endpoint_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                        send_snap.vapid_private_key_pkcs8.as_deref(),
                    ) {
                        let started = Instant::now();
                        let res = deliver_webpush_vapid(
                            &send_snap.push_http,
                            ep,
                            &send_snap.push.vapid_subject,
                            priv_b64,
                            allow_loopback,
                        )
                        .await;
                        let slow = started.elapsed() >= PUSH_SLOW_ENDPOINT_THRESHOLD;
                        match res {
                            Ok(_) => {
                                if slow {
                                    let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                } else {
                                    clear_push_endpoint_timeout(dev_id);
                                }
                                ApnsDeliveryResult::Delivered { apns_id: None }
                            }
                            Err((Some(404 | 410), msg)) => {
                                ApnsDeliveryResult::InvalidToken { status: 410, reason: msg }
                            }
                            Err((s, msg)) => {
                                let _ = record_push_endpoint_timeout(
                                    uid,
                                    dev_id,
                                    Some(ep),
                                    slow || s.is_none() || msg.contains("timeout"),
                                );
                                rerr(s, msg)
                            }
                        }
                    } else {
                        rerr(None, "webpush_unconfigured")
                    }
                }
                "unifiedpush" => {
                    if let (true, Some(ep)) = (
                        send_snap.push.unifiedpush_enabled,
                        endpoint_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()),
                    ) {
                        let started = Instant::now();
                        let res = deliver_unifiedpush_wake(
                            &send_snap.push_http,
                            ep,
                            workspace_id,
                            session_id,
                            message_id,
                            allow_loopback,
                        )
                        .await;
                        let slow = started.elapsed() >= PUSH_SLOW_ENDPOINT_THRESHOLD;
                        match res {
                            Ok(_) => {
                                if slow {
                                    let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                } else {
                                    clear_push_endpoint_timeout(dev_id);
                                }
                                ApnsDeliveryResult::Delivered { apns_id: None }
                            }
                            Err((Some(404 | 410), msg)) => {
                                ApnsDeliveryResult::InvalidToken { status: 410, reason: msg }
                            }
                            Err((s, msg)) => {
                                let _ = record_push_endpoint_timeout(
                                    uid,
                                    dev_id,
                                    Some(ep),
                                    slow || s.is_none() || msg.contains("timeout"),
                                );
                                rerr(s, msg)
                            }
                        }
                    } else {
                        rerr(None, "unifiedpush_unconfigured")
                    }
                }
                "apns" | "fcm" if use_official_relay => {
                    if let Some(ref prep) = prepared_relay {
                        let (res, notice) = send_via_official_relay_http(
                            &send_snap,
                            prep,
                            &provider,
                            &token,
                            &env,
                            workspace_id,
                            session_id,
                            message_id,
                            None,
                        )
                        .await;
                        if let Some(n) = notice
                            && let Err(e) =
                                crate::email_tokens::enqueue_push_relay_quota_notice_once_per_month(
                                    &state.db,
                                    &n.ym,
                                    &n.instance_id,
                                    n.used,
                                    n.limit,
                                    n.reset_at,
                                    &send_snap.release.app_base_url,
                                    send_snap.mail.max_pending_jobs,
                                )
                                .await
                        {
                            tracing::warn!(error = %e, "failed to enqueue push relay quota notice");
                        }
                        res
                    } else {
                        rerr(None, "push_relay_unconfigured")
                    }
                }
                "apns" => {
                    if send_snap.push.apns_enabled
                        && let Some(ref c) = send_snap.apns_client
                    {
                        let res = c
                            .send_alert(&ApnsSendRequest {
                                device_token: token.clone(),
                                device_environment: env.clone(),
                                device_bundle_id: bundle_id.clone(),
                                payload,
                                collapse_id: Some(format!("support-{session_id}")),
                            })
                            .await;
                        if let ApnsDeliveryResult::InvalidToken { .. } = &res
                            && !c.should_prune_invalid_token_device(&env, &bundle_id)
                        {
                            perr(400, "apns_env_topic_mismatch")
                        } else {
                            res
                        }
                    } else {
                        rerr(None, "apns_unconfigured")
                    }
                }
                "fcm" => {
                    if let Some(ref c) = send_snap.fcm_client {
                        if let Some(ref access_token) = fcm_bearer {
                            let first = c
                                .send_support_alert_with_token(
                                    access_token,
                                    &token,
                                    &payload,
                                    workspace_id,
                                    session_id,
                                    message_id,
                                )
                                .await;
                            if matches!(
                                first,
                                ApnsDeliveryResult::RetryableError { status: Some(401), .. }
                            ) {
                                if let Ok(refreshed) = c.prepare_bearer_token().await {
                                    fcm_bearer = Some(refreshed.clone());
                                    c.send_support_alert_with_token(
                                        &refreshed,
                                        &token,
                                        &payload,
                                        workspace_id,
                                        session_id,
                                        message_id,
                                    )
                                    .await
                                } else {
                                    first
                                }
                            } else {
                                first
                            }
                        } else {
                            rerr(None, "fcm_token_unavailable")
                        }
                    } else {
                        rerr(None, "fcm_unconfigured")
                    }
                }
                _ => perr(400, "unsupported_provider"),
            };

            if let Some(lock_tx) = held_lock_tx.take() {
                let _ = lock_tx.commit().await;
            }

            match outcome {
                ApnsDeliveryResult::Delivered { .. } => {
                    sent += 1;
                }
                ApnsDeliveryResult::InvalidToken { .. } => {
                    if let Err(e) = sqlx::query(
                        "DELETE FROM push_devices WHERE id = $1 AND user_id = $2 AND token = $3 AND updated_at = $4",
                    )
                    .bind(dev_id)
                    .bind(uid)
                    .bind(&token)
                    .bind(device_updated_at)
                    .execute(&state.db)
                    .await
                    {
                        tracing::warn!(%dev_id, error = %e, "failed to prune invalid support push device");
                    }
                }
                ApnsDeliveryResult::RetryableError { status, reason } => {
                    tracing::warn!(%dev_id, %provider, ?status, %reason, "support push retryable failure");
                }
                ApnsDeliveryResult::PermanentError { status, reason } => {
                    tracing::warn!(%dev_id, %provider, status, %reason, "support push permanent failure");
                }
            }
        }
        Ok(sent)
    };
    async fn deliver_webpush_vapid(
        http: &reqwest::Client,
        endpoint: &str,
        subject: &str,
        priv_b64: &str,
        allow_loopback: bool,
    ) -> Result<u16, (Option<u16>, String)> => {
        let valid_ep = validate_push_endpoint_url(endpoint, allow_loopback)
            .map_err(|_| (Some(403), "push_endpoint_blocked".into()))?;
        let parsed = reqwest::Url::parse(&valid_ep).map_err(|e| (Some(400), e.to_string()))?;
        let auth = build_vapid_authorization_header(&valid_ep, subject, priv_b64)
            .map_err(|msg| (Some(500), msg))?;
        let client = push_endpoint_http_client(http, allow_loopback);
        let fut = async {
            let resp = client
                .post(parsed)
                .timeout(PUSH_USER_ENDPOINT_TIMEOUT)
                .header("authorization", auth)
                .header("ttl", "86400")
                .header("urgency", "high")
                .header("content-length", "0")
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        (None, "WebPush timeout".into())
                    } else {
                        (None, format!("WebPush network error: {}", e.without_url()))
                    }
                })?;
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                Ok(status)
            } else {
                let body = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
                    .await
                    .unwrap_or_default();
                Err((
                    Some(status),
                    format!(
                        "WebPush {status}: {}",
                        body.trim().chars().take(180).collect::<String>()
                    ),
                ))
            }
        };
        tokio::time::timeout(PUSH_USER_ENDPOINT_TIMEOUT, fut)
            .await
            .unwrap_or_else(|_| Err((None, "WebPush timeout".into())))
    };
    async fn deliver_unifiedpush_wake(
        http: &reqwest::Client,
        endpoint: &str,
        ws_id: Uuid,
        ch_id: Uuid,
        msg_id: Uuid,
        allow_loopback: bool,
    ) -> Result<u16, (Option<u16>, String)> => {
        let valid_ep = validate_push_endpoint_url(endpoint, allow_loopback)
            .map_err(|_| (Some(403), "push_endpoint_blocked".into()))?;
        let parsed = reqwest::Url::parse(&valid_ep).map_err(|e| (Some(400), e.to_string()))?;
        let payload = json!({
            "type": "oarchat.wake",
            "workspace_id": ws_id.to_string(),
            "channel_id": ch_id.to_string(),
            "message_id": msg_id.to_string(),
        });
        let client = push_endpoint_http_client(http, allow_loopback);
        let fut = async {
            let resp = client
                .post(parsed)
                .timeout(PUSH_USER_ENDPOINT_TIMEOUT)
                .header("content-type", "application/json")
                .json(&payload)
                .send()
                .await
                .map_err(|e| {
                    if e.is_timeout() {
                        (None, "UnifiedPush timeout".into())
                    } else {
                        (
                            None,
                            format!("UnifiedPush network error: {}", e.without_url()),
                        )
                    }
                })?;
            let status = resp.status().as_u16();
            if (200..300).contains(&status) {
                Ok(status)
            } else {
                let body = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
                    .await
                    .unwrap_or_default();
                Err((
                    Some(status),
                    format!(
                        "UnifiedPush {status}: {}",
                        body.trim().chars().take(180).collect::<String>()
                    ),
                ))
            }
        };
        tokio::time::timeout(PUSH_USER_ENDPOINT_TIMEOUT, fut)
            .await
            .unwrap_or_else(|_| Err((None, "UnifiedPush timeout".into())))
    };
    /// Prepares official Push Relay delivery credentials, license blob, and one-time
    /// singleflight registration BEFORE opening `lock_tx` so we never borrow nested `PgPool`
    /// connections while holding `FOR SHARE` row locks.
    async fn prepare_official_relay_delivery(
        pool: &PgPool,
        rt: &RtSwap,
        persist_ctx: Option<&RelayAutoRegCtx>,
    ) -> Result<PreparedOfficialRelay, ApnsDeliveryResult> => {
        let mut snap = rt.load();
        let mut base = snap.push.relay_url.trim().trim_end_matches('/').to_string();
        let mut eff_inst_id = snap.push.relay_instance_id.trim().to_string();
        if base.is_empty() || eff_inst_id.is_empty() {
            return Err(perr(400, "push_relay_unconfigured"));
        }
        let target = format!("{base}/v1/relay/push");
        let parsed_push_url = match reqwest::Url::parse(&target) {
            Ok(u) => u,
            Err(e) => return Err(perr(400, format!("invalid relay URL: {e}"))),
        };
        if let Err(msg) = crate::net_guard::ensure_ssrf_safe_url(&parsed_push_url, snap.allow_loopback_endpoints) {
            return Err(perr(403, msg));
        }
        let license_key = crate::ee::load_active_raw_license_blob(pool)
            .await
            .ok()
            .flatten()
            .map(|(blob, _, _, _)| blob);

        // Self-hosted instances without a stored `relay_auth_secret` perform singleflight
        // authenticated registration with `POST {relay_url}/v1/relay/register` using Ed25519
        // proof-of-possession (`inst_ed25519_<sha256(pk)>`), bound commercial `.oar-license`,
        // or origin-pinned operator enrollment bearer secret, and persist the returned bearer token.
        let mut bearer_secret = snap
            .push_relay_auth_secret
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        if bearer_secret.is_none() {
            let _reg_guard = PUSH_RELAY_REGISTER_LOCK.lock().await;
            // Re-check runtime after acquiring singleflight lock in case a sibling task registered.
            snap = rt.load();
            base = snap.push.relay_url.trim().trim_end_matches('/').to_string();
            eff_inst_id = snap.push.relay_instance_id.trim().to_string();
            if base.is_empty() || eff_inst_id.is_empty() {
                return Err(perr(400, "push_relay_unconfigured"));
            }
            bearer_secret = snap
                .push_relay_auth_secret
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            if bearer_secret.is_none() {
                let reg_push_ver = snap.domain_versions.get("push").copied().unwrap_or(0);
                let initial_inst_id = eff_inst_id.clone();
                let reg_target = format!("{base}/v1/relay/register");
                let enrollment_bearer = pinned_push_relay_enrollment_secret(&base);
                let mut upgraded_ed_pkcs8: Option<String> = None;

                let build_reg_body = |inst: &str, ed_key: Option<&str>, lic: Option<&str>| -> Value {
                    let now_ts = Utc::now().timestamp();
                    if let Some(pkcs8) = ed_key
                        && let Ok((derived_id, pub_b64, nonce, sig_b64)) =
                            build_push_relay_ed25519_registration_proof(pkcs8, now_ts)
                        && derived_id == inst
                    {
                        let mut body = json!({
                            "instance_id": inst,
                            "public_key": pub_b64,
                            "timestamp": now_ts,
                            "nonce": nonce,
                            "signature": sig_b64,
                        });
                        if let Some(l) = lic {
                            body["license_key"] = json!(l);
                        }
                        return body;
                    }
                    let mut body = json!({ "instance_id": inst });
                    if let Some(l) = lic {
                        body["license_key"] = json!(l);
                    }
                    body
                };

                if let Ok(reg_url) = reqwest::Url::parse(&reg_target)
                    && crate::net_guard::ensure_ssrf_safe_url(&reg_url, snap.allow_loopback_endpoints).is_ok()
                {
                    let initial_ed = snap.push_relay_ed25519_pkcs8.as_deref();
                    let mut reg_body =
                        build_reg_body(&eff_inst_id, initial_ed, license_key.as_deref());
                    let mut req_builder = snap.push_http.post(reg_url.clone()).json(&reg_body);
                    if let Some(ref enroll) = enrollment_bearer {
                        req_builder = req_builder.bearer_auth(enroll);
                    }
                    let mut reg_resp_opt = req_builder.send().await.ok();

                    // If an upgraded/unmigrated instance still held a legacy bare `inst_<uuid>`
                    // without an Ed25519 keypair and the hardened relay rejected bare TOFU (401),
                    // mint an Ed25519 self-certifying identity and register with PoP unless an
                    // operator explicitly pinned `PUSH_RELAY_INSTANCE_ID` or a bound commercial license.
                    let env_inst_pinned = std::env::var("PUSH_RELAY_INSTANCE_ID")
                        .ok()
                        .is_some_and(|s| !s.trim().is_empty());
                    if let Some(ref resp) = reg_resp_opt
                        && resp.status() == reqwest::StatusCode::UNAUTHORIZED
                        && initial_ed.is_none()
                        && enrollment_bearer.is_none()
                        && !env_inst_pinned
                        && !eff_inst_id.starts_with(PUSH_RELAY_PUBKEY_INSTANCE_ID_PREFIX)
                        && license_key.as_deref().is_none_or(|b| {
                            crate::ee::parse_license_instance_id_hint(b)
                                .is_none_or(|lid| lid != eff_inst_id)
                        })
                        && let Ok((pkcs8_b64, ed_inst_id)) = generate_push_relay_ed25519_keypair()
                    {
                        eff_inst_id = ed_inst_id;
                        reg_body =
                            build_reg_body(&eff_inst_id, Some(&pkcs8_b64), license_key.as_deref());
                        upgraded_ed_pkcs8 = Some(pkcs8_b64);
                        reg_resp_opt = snap.push_http.post(reg_url).json(&reg_body).send().await.ok();
                    }

                    if let Some(reg_resp) = reg_resp_opt {
                        if reg_resp.status().is_success() {
                            let reg_text = crate::net_guard::read_bounded_response_text(reg_resp, 16 * 1024)
                                .await
                                .unwrap_or_default();
                            if let Ok(reg_json) = serde_json::from_str::<Value>(&reg_text)
                                && let Some(tok) = reg_json
                                    .get("auth_token")
                                    .and_then(Value::as_str)
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                            {
                                let tok_owned = tok.to_string();
                                if let Some(ctx) = persist_ctx {
                                    // Persist to PostgreSQL FIRST before touching in-memory runtime
                                    // so DB truth is authoritative; on conflict `persist_push_relay_auth_secret`
                                    // reloads DB state into `rt`.
                                    match crate::dynamic_config::persist_push_relay_auth_secret(
                                        pool,
                                        &ctx.crypto,
                                        &ctx.app_env,
                                        &ctx.fallback_jwt_secret,
                                        rt,
                                        &ctx.reload_lock,
                                        reg_push_ver,
                                        &base,
                                        &initial_inst_id,
                                        &eff_inst_id,
                                        &tok_owned,
                                        upgraded_ed_pkcs8.as_deref(),
                                    )
                                    .await
                                    {
                                        Ok(true) => {
                                            bearer_secret = Some(tok_owned);
                                        }
                                        Ok(false) => {
                                            let reloaded = rt.load();
                                            let reloaded_base =
                                                reloaded.push.relay_url.trim().trim_end_matches('/');
                                            if !reloaded_base.eq_ignore_ascii_case(&base) {
                                                return Err(rerr(
                                                    Some(409),
                                                    "PushRelay URL changed concurrently during registration; retrying",
                                                ));
                                            }
                                            bearer_secret = reloaded
                                                .push_relay_auth_secret
                                                .as_deref()
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(str::to_string);
                                            if !reloaded.push.relay_instance_id.trim().is_empty() {
                                                eff_inst_id = reloaded
                                                    .push
                                                    .relay_instance_id
                                                    .trim()
                                                    .to_string();
                                            }
                                            if bearer_secret.is_none() {
                                                return Err(rerr(
                                                    Some(409),
                                                    "PushRelay config changed concurrently during registration; retrying",
                                                ));
                                            }
                                        }
                                        Err(err) => {
                                            tracing::warn!(%err, "failed to persist auto-registered push relay bearer token; caching in memory");
                                            cache_auto_registered_relay_secret_in_runtime(
                                                rt,
                                                reg_push_ver,
                                                &base,
                                                &initial_inst_id,
                                                &eff_inst_id,
                                                &tok_owned,
                                                upgraded_ed_pkcs8.as_deref(),
                                            );
                                            bearer_secret = Some(tok_owned);
                                        }
                                    }
                                } else {
                                    // Test/ephemeral mode without DB persistence context: update in-memory runtime.
                                    cache_auto_registered_relay_secret_in_runtime(
                                        rt,
                                        reg_push_ver,
                                        &base,
                                        &initial_inst_id,
                                        &eff_inst_id,
                                        &tok_owned,
                                        upgraded_ed_pkcs8.as_deref(),
                                    );
                                    bearer_secret = Some(tok_owned);
                                }
                            }
                        } else if reg_resp.status() == reqwest::StatusCode::CONFLICT {
                            // Multi-replica race (P1-2 / P1-3): a sibling replica may have just
                            // received 200 OK from `/v1/relay/register` and still be committing
                            // `relay_auth_secret` to PostgreSQL. Retry reloading with bounded backoff
                            // so we pick up the committed secret instead of hitting a permanent 401.
                            if let Some(ctx) = persist_ctx {
                                for attempt in 0..=4 {
                                    if attempt > 0 {
                                        tokio::time::sleep(std::time::Duration::from_millis(80)).await;
                                    }
                                    let _ = crate::dynamic_config::reload_runtime_serialized(
                                        pool,
                                        &ctx.crypto,
                                        &ctx.app_env,
                                        &ctx.fallback_jwt_secret,
                                        rt,
                                        &ctx.reload_lock,
                                    )
                                    .await;
                                    let reloaded = rt.load();
                                    let reloaded_base = reloaded.push.relay_url.trim().trim_end_matches('/');
                                    if !reloaded_base.eq_ignore_ascii_case(&base) {
                                        // REG-push-relay-autoreg: Operator switched `relay_url`
                                        // concurrently; abort this delivery attempt cleanly so we
                                        // NEVER transmit the new relay's bearer token to old `base`.
                                        return Err(rerr(
                                            Some(409),
                                            "PushRelay URL changed concurrently during registration; retrying",
                                        ));
                                    }
                                    bearer_secret = reloaded
                                        .push_relay_auth_secret
                                        .as_deref()
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(str::to_string);
                                    if !reloaded.push.relay_instance_id.trim().is_empty() {
                                        eff_inst_id = reloaded.push.relay_instance_id.trim().to_string();
                                    }
                                    if bearer_secret.is_some() {
                                        break;
                                    }
                                }
                            }
                            if bearer_secret.is_none() {
                                return Err(rerr(
                                    Some(409),
                                    "PushRelay registration secret commit pending on sibling replica; retrying",
                                ));
                            }
                        }
                    }
                }
            }
        }

        // Re-parse push URL in case `base` changed after lock re-read.
        let final_target = format!("{base}/v1/relay/push");
        let final_url = match reqwest::Url::parse(&final_target) {
            Ok(u) => u,
            Err(e) => return Err(perr(400, format!("invalid relay URL: {e}"))),
        };
        if let Err(msg) = crate::net_guard::ensure_ssrf_safe_url(&final_url, snap.allow_loopback_endpoints) {
            return Err(perr(403, msg));
        }

        Ok(PreparedOfficialRelay {
            parsed_push_url: final_url,
            eff_inst_id,
            bearer_secret,
            license_key,
        })
    };
    /// Pure-HTTP push relay send executed while `lock_tx` holds `FOR SHARE` row locks (zero DB borrows).
    #[allow(clippy::too_many_arguments)]
    async fn send_via_official_relay_http(
        snap: &RuntimeSnapshot,
        prepared: &PreparedOfficialRelay,
        provider: &str,
        device_token: &str,
        device_env: &str,
        ws_id: Uuid,
        ch_id: Uuid,
        msg_id: Uuid,
        badge: Option<i64>,
    ) -> (ApnsDeliveryResult, Option<RelayQuotaNotice>) => {
        let body = json!({
            "instance_id": prepared.eff_inst_id,
            "workspace_id": ws_id,
            "channel_id": ch_id,
            "message_id": msg_id,
            "platform": provider,
            "device_token": device_token,
            "device_env": device_env,
            "badge": badge.map(|b| b.clamp(1, 9999) as u32),
            "license_key": prepared.license_key,
        });
        let mut rb = snap.push_http.post(prepared.parsed_push_url.clone()).json(&body);
        if let Some(ref secret) = prepared.bearer_secret {
            rb = rb.bearer_auth(secret.as_str());
        }
        let resp = match rb.send().await {
            Ok(r) => r,
            Err(e) => return (rerr(None, format!("PushRelay network error: {}", e.without_url())), None),
        };
        let status = resp.status().as_u16();
        if status == 200 {
            return (ApnsDeliveryResult::Delivered { apns_id: None }, None);
        }
        let text = crate::net_guard::read_bounded_response_text(resp, 32 * 1024)
            .await
            .unwrap_or_default();
        let parsed_body: Value = serde_json::from_str(&text).unwrap_or_else(|_| json!({}));
        let code = parsed_body.get("code").and_then(Value::as_str).unwrap_or("");
        if status == 429 && code == "push_relay_quota_exceeded" {
            let now = Utc::now();
            let ym = format!("{:04}-{:02}", now.year(), now.month());
            let used = parsed_body.get("used").and_then(Value::as_i64).unwrap_or(1500);
            let limit = parsed_body.get("limit").and_then(Value::as_i64).unwrap_or(1500);
            let reset_at = parsed_body
                .get("reset_at")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc));
            return (
                perr(429, "push_relay_quota_exceeded"),
                Some(RelayQuotaNotice {
                    ym,
                    instance_id: prepared.eff_inst_id.clone(),
                    used,
                    limit,
                    reset_at,
                }),
            );
        }
        let res = match status {
            401 if prepared.bearer_secret.is_none() => rerr(
                Some(status),
                "PushRelay 401 before TOFU bearer token available; retrying",
            ),
            410 => ApnsDeliveryResult::InvalidToken { status, reason: "push_device_token_invalid".into() },
            429 | 500 | 502 | 503 | 504 => rerr(Some(status), format!("PushRelay {status}: {code}")),
            _ => perr(status, format!("PushRelay {status}: {}", text.trim().chars().take(180).collect::<String>())),
        };
        (res, None)
    };
    async fn prepare_authorized_delivery(p: &PgPool, job: &PgRow, snap: &RuntimeSnapshot) -> Res<Result<(Value, Uuid, Option<i64>), (&'static str, bool)>> => {
        let (dev_id, uid, ch_id, msg_id): (Uuid, Uuid, Uuid, Uuid) = (job.get(1), job.get(2), job.get(3), job.get(4));
        let sql = format!("SELECT (pd.id IS NOT NULL AND pd.user_id = $2) AS device_ok, COALESCE(pd.locale, 'zh') AS device_locale, COALESCE(pd.timezone_offset_minutes, 480) AS timezone_offset_minutes, (u.id IS NOT NULL AND u.deactivated_at IS NULL) AS user_active, ((pd.session_id IS NOT NULL AND us.id IS NOT NULL AND us.expires_at > now() AND (us.absolute_expires_at IS NULL OR us.absolute_expires_at > now()) AND (pd.refresh_bound OR (pd.session_expires_at IS NOT NULL AND pd.session_expires_at > now()))) OR (pd.session_id IS NULL AND pd.session_expires_at IS NOT NULL AND pd.session_expires_at > now())) AS session_unexpired, ((pd.session_id IS NOT NULL AND us.id IS NOT NULL AND us.token_version = u.token_version) OR (pd.session_id IS NULL AND pd.session_token_version IS NOT NULL AND pd.session_token_version = u.token_version)) AS token_version_ok, ((pd.session_id IS NOT NULL AND pd.refresh_bound) OR COALESCE(pd.session_jwt_kid = ANY($5::text[]), FALSE)) AS session_kid_valid, ((pd.session_id IS NOT NULL AND us.id IS NOT NULL AND us.revoked_at IS NULL AND (pd.refresh_bound OR (pd.session_token_hash IS NOT NULL AND NOT EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = pd.session_token_hash AND sr.expires_at > now())))) OR (pd.session_id IS NULL AND pd.session_token_hash IS NOT NULL AND NOT EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = pd.session_token_hash AND sr.expires_at > now()))) AS session_not_revoked, (m.id IS NOT NULL AND m.deleted_at IS NULL AND m.seq > COALESCE(cm.cleared_before_seq, 0) AND (COALESCE(wm.role, 'guest') <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $2::text)) AS message_alive, (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > COALESCE(cm.cleared_before_seq, 0) AND (COALESCE(wm.role, 'guest') <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $2::text))) AS parent_alive, m.body AS message_body, COALESCE(NULLIF(m.body ->> 'sender_name', ''), sender.display_name, '') AS sender_name, c.workspace_id, COALESCE(c.kind, 'public') AS channel_kind, COALESCE({}, '') AS channel_display_name, (w.id IS NOT NULL AND w.suspended_at IS NULL) AS workspace_active, (wm.user_id IS NOT NULL AND wm.deactivated_at IS NULL) AS workspace_member_active, (cm.user_id IS NOT NULL) AS channel_member_active, COALESCE(cm.notify_level, 'none') AS notify_level, COALESCE(up.data, '{{}}'::jsonb) AS preferences_data, EXISTS (SELECT 1 FROM mentions mn WHERE mn.message_id = $3 AND mn.user_id = $2) AS mentioned, (m.parent_id IS NOT NULL AND EXISTS (SELECT 1 FROM thread_follows tf WHERE tf.user_id = $2 AND tf.root_message_id = m.parent_id)) AS followed_thread FROM (SELECT 1) AS anchor LEFT JOIN push_devices pd ON pd.id = $1 LEFT JOIN user_sessions us ON us.id = pd.session_id LEFT JOIN users u ON u.id = $2 LEFT JOIN messages m ON m.id = $3 AND m.channel_id = $4 LEFT JOIN users sender ON sender.id = m.sender_id LEFT JOIN channels c ON c.id = $4 LEFT JOIN workspaces w ON w.id = c.workspace_id LEFT JOIN memberships wm ON wm.workspace_id = c.workspace_id AND wm.user_id = $2 LEFT JOIN channel_members cm ON cm.channel_id = $4 AND cm.user_id = $2 LEFT JOIN user_preferences up ON up.user_id = $2", crate::db::channel_display_name_sql("c", "$2"));
        let r = qb!(sqlx::query(sqlx::AssertSqlSafe(sql)), dev_id, uid, msg_id, ch_id, &valid_jwt_kids(snap)).fetch_one(p).await?;
        let gb = |k: &str| r.get::<bool, _>(k);
        let sess_ok = gb("session_unexpired") && gb("token_version_ok") && gb("session_kid_valid") && gb("session_not_revoked");
        let (dm, ment, fol, tz, prefs, lvl) = (r.get::<String, _>("channel_kind") == "direct", gb("mentioned"), gb("followed_thread"), r.get::<i32, _>("timezone_offset_minutes"), r.get::<Value, _>("preferences_data"), r.get::<String, _>("notify_level"));
        for (cond, reason, prune) in [(!gb("device_ok"), "device_unregistered", false), (!gb("user_active"), "user_deactivated", true), (!gb("session_kid_valid"), "session_jwt_key_retired", true), (!sess_ok, "session_revoked_or_expired", true), (!gb("workspace_active"), "workspace_suspended", false), (!gb("workspace_member_active") || !gb("channel_member_active"), "membership_revoked", false), (!gb("message_alive") || !gb("parent_alive"), "message_deleted", false), (!should_push_for_recipient(Utc::now(), &prefs, &lvl, dm, ment, fol, snap.push.respect_quiet_hours, tz), "suppressed_by_preferences", false)] {
            if cond { return Ok(Err((reason, prune))); }
        }
        let Some(ws_id): Option<Uuid> = r.get("workspace_id") else { return Ok(Err(("workspace_missing", false))); };
        let Some(body): Option<Value> = r.get("message_body") else { return Ok(Err(("message_deleted", false))); };
        let badge = compute_actionable_badge_counts(p, &[uid]).await?.get(&uid).copied().filter(|&c| c > 0);
        let (t, a) = format_push_alert(&r.get::<String, _>("device_locale"), snap.push.privacy_redact_lockscreen, &r.get::<String, _>("sender_name"), &r.get::<String, _>("channel_display_name"), dm, ment, &body);
        Ok(Ok((build_apns_payload(&t, &a, badge, ws_id, ch_id, msg_id), ws_id, badge)))
    };
    /// X-5e512c9839: Immediately before sending to a push provider, lock `users`, `user_sessions`,
    /// and `push_devices` with `FOR SHARE` in canonical lock order (`users -> user_sessions -> push_devices`)
    /// and re-verify that the device binding, owner, token/endpoint, environment, session, and message
    /// are still live and unchanged. Holding the transaction across the provider send serializes
    /// concurrent device rebinding / logout / unregistration against in-flight delivery.
    async fn verify_and_lock_push_device_for_send_in_tx(
        tx: &mut PgTx<'_>,
        job: &PgRow,
        snap: &RuntimeSnapshot,
    ) -> Res<Result<(), (&'static str, bool)>> => {
        let dev_id: Uuid = job.get(1);
        let uid: Uuid = job.get(2);
        let msg_id: Uuid = job.get(4);
        let tok: String = job.get(9);
        let env: String = job.get(10);
        let bid: String = job.get(11);
        let dev_updated_at: UtcDt = job.get(12);
        let provider: String = job.get(13);
        let endpoint_opt: Option<String> = job.get(14);
        let claimed_session_id: Option<Uuid> = job.get(15);
        let now = Utc::now();
        let kids = valid_jwt_kids(snap);

        let urow: Option<(i32, Option<UtcDt>)> = sqlx::query_as(
            "SELECT token_version, deactivated_at FROM users WHERE id = $1 FOR SHARE",
        )
        .bind(uid)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((user_tv, None)) = urow else {
            return Ok(Err(("user_deactivated", true)));
        };

        if let Some(sid) = claimed_session_id {
            let srow: Option<(i32, UtcDt, Option<UtcDt>, Option<UtcDt>)> = sqlx::query_as(
                "SELECT token_version, expires_at, absolute_expires_at, revoked_at
                 FROM user_sessions
                 WHERE id = $1 AND user_id = $2
                 FOR SHARE",
            )
            .bind(sid)
            .bind(uid)
            .fetch_optional(&mut **tx)
            .await?;
            let valid_sess = matches!(
                srow,
                Some((tv, exp, abs, None))
                    if tv == user_tv && exp > now && abs.is_none_or(|a| a > now)
            );
            if !valid_sess {
                return Ok(Err(("session_revoked_or_expired", true)));
            }
        }

        let Some(pd_row) = qo!(
            &mut **tx,
            "SELECT user_id, token, environment, bundle_id, provider, endpoint, updated_at,
                    session_id, refresh_bound, session_expires_at, session_token_version,
                    session_jwt_kid, session_token_hash
             FROM push_devices
             WHERE id = $1
             FOR SHARE",
            dev_id
        )?
        else {
            return Ok(Err(("device_unregistered", false)));
        };
        let pd_uid: Uuid = pd_row.get("user_id");
        let pd_tok: String = pd_row.get("token");
        let pd_env: String = pd_row.get("environment");
        let pd_bid: String = pd_row.get("bundle_id");
        let pd_prov: String = pd_row.get("provider");
        let pd_ep: Option<String> = pd_row.get("endpoint");
        let pd_sid: Option<Uuid> = pd_row.get("session_id");
        let pd_refresh_bound: bool = pd_row.get("refresh_bound");
        let pd_sess_exp: Option<UtcDt> = pd_row.get("session_expires_at");
        let pd_sess_tv: Option<i32> = pd_row.get("session_token_version");
        let pd_kid: Option<String> = pd_row.get("session_jwt_kid");
        let pd_tok_hash: Option<String> = pd_row.get("session_token_hash");

        // Do not reject routine same-session heartbeat refreshes (`updated_at` bump) when the
        // owner, token, environment, bundle_id, provider, endpoint, and session_id are unchanged.
        let _ = dev_updated_at;
        if pd_uid != uid
            || pd_tok != tok
            || pd_env != env
            || pd_bid != bid
            || pd_prov != provider
            || pd_ep != endpoint_opt
            || pd_sid != claimed_session_id
        {
            return Ok(Err(("device_rebound_before_send", false)));
        }
        if pd_sid.is_none() || !pd_refresh_bound {
            if pd_sess_exp.is_none_or(|e| e <= now) {
                return Ok(Err(("session_revoked_or_expired", true)));
            }
            if pd_sid.is_none() && pd_sess_tv != Some(user_tv) {
                return Ok(Err(("session_revoked_or_expired", true)));
            }
            if pd_kid.as_deref().is_none_or(|k| !kids.iter().any(|vk| vk == k)) {
                return Ok(Err(("session_jwt_key_retired", true)));
            }
            let Some(ref th) = pd_tok_hash else {
                return Ok(Err(("session_revoked_or_expired", true)));
            };
            let revoked: bool = qs1!(
                &mut **tx,
                "SELECT EXISTS(SELECT 1 FROM session_revocations WHERE token_hash = $1 AND expires_at > now())",
                th
            )?;
            if revoked {
                return Ok(Err(("session_revoked_or_expired", true)));
            }
        }
        let msg_alive: bool = qs1!(
            &mut **tx,
            "SELECT EXISTS(SELECT 1 FROM messages WHERE id = $1 AND deleted_at IS NULL)",
            msg_id
        )?;
        if !msg_alive {
            return Ok(Err(("message_deleted", false)));
        }
        Ok(Ok(()))
    };
    async fn deliver_single_claimed_push_job(
        p: &PgPool,
        rt: &RtSwap,
        ovr: Option<&ApnsClient>,
        persist_ctx: Option<&RelayAutoRegCtx>,
        job: PgRow,
    ) -> Res<()> => {
        let cap = |s: String| -> String { s.chars().take(500).collect() };
        let (jid, dev_id, uid, ch_id, msg_id, att, lease, created, m_created): (Uuid, Uuid, Uuid, Uuid, Uuid, i32, Uuid, UtcDt, Option<UtcDt>) =
            (job.get(0), job.get(1), job.get(2), job.get(3), job.get(4), job.get(5), job.get(6), job.get(7), job.get(8));
        let (tok, env, bid, provider, endpoint_opt): (String, String, String, String, Option<String>) =
            (job.get(9), job.get(10), job.get(11), job.get(13), job.get(14));
        let snap = rt.load();
        if m_created.map_or(created, |t| t.min(created)) < Utc::now() - Duration::hours(PUSH_STALE_HOURS) {
            abandon_push_job(p, jid, lease, "expired_before_delivery").await?;
            return Ok(());
        }
        if matches!(provider.as_str(), "webpush" | "unifiedpush")
            && push_endpoint_circuit_open(uid, dev_id, endpoint_opt.as_deref())
        {
            if att >= PUSH_MAX_ATTEMPTS {
                abandon_push_job(p, jid, lease, "push_endpoint_timeout_circuit_open").await?;
            } else {
                qx!(
                    p,
                    "UPDATE push_outbox SET next_attempt_at = now() + interval '5 minutes', last_error = $2, claim_lease = NULL WHERE id = $1 AND claim_lease = $3",
                    jid,
                    "push_endpoint_timeout_circuit_open",
                    lease
                )?;
            }
            return Ok(());
        }
        let (payload, ws_id, badge) = match prepare_authorized_delivery(p, &job, &snap).await? {
            Ok(pl) => pl,
            Err((reason, prune)) => {
                if !prune || !delete_device_if_unchanged(p, &job).await { abandon_push_job(p, jid, lease, reason).await?; }
                return Ok(());
            }
        };
        if snap.billing.enabled && matches!(provider.as_str(), "apns" | "fcm") {
            let ent = crate::billing::workspace_entitlements(p, ws_id).await?;
            if should_gate_cloud_mobile_push(snap.billing.enabled, &provider, ent.native_mobile_push) {
                abandon_push_job(p, jid, lease, "mobile_push_requires_team_plan").await?;
                return Ok(());
            }
        }

        // Prepare official relay credentials OR pre-fetch FCM OAuth bearer token BEFORE opening
        // `lock_tx` so we never borrow nested `PgPool` connections or hold DB locks across a
        // 10-second Google OAuth token exchange.
        let use_official_relay = matches!(provider.as_str(), "apns" | "fcm")
            && rt.load().push.delivery_mode == "relay"
            && ovr.is_none();
        let prepared_relay = if use_official_relay {
            Some(prepare_official_relay_delivery(p, rt, persist_ctx).await)
        } else {
            None
        };

        let send_snap = rt.load();
        let allow_loopback = allow_loopback_push_endpoints(&send_snap);
        let prepared_fcm_token: Option<Result<String, ApnsDeliveryResult>> =
            if provider == "fcm" && !use_official_relay {
                match send_snap.fcm_client.clone() {
                    Some(client) => Some(client.prepare_bearer_token().await),
                    None => Some(Err(rerr(None, "fcm_client_not_ready"))),
                }
            } else {
                None
            };

        // X-5e512c9839 & F-8a89d5187f:
        // - For plaintext direct mobile pushes (`apns`/`fcm` direct, talking ONLY to trusted Apple/
        //   Google push gateways with OAuth already pre-fetched), hold `FOR SHARE` row locks on
        //   `users -> user_sessions -> push_devices` across the send so concurrent logout/unbind/
        //   cross-user rebind cannot race plaintext delivery.
        // - For wake-only/ID-only channels (`webpush`, `unifiedpush`, `relay`), commit `lock_tx`
        //   immediately after verification BEFORE external HTTP I/O so slow untrusted endpoints
        //   never pin DB connections or row locks.
        let hold_lock_across_plaintext_send =
            matches!(provider.as_str(), "apns" | "fcm") && !use_official_relay;
        let mut held_lock_tx = Some(p.begin().await?);
        if let Err((reason, prune)) = verify_and_lock_push_device_for_send_in_tx(
            held_lock_tx.as_mut().unwrap(),
            &job,
            &send_snap,
        )
        .await?
        {
            let _ = held_lock_tx.take().unwrap().rollback().await;
            if !prune || !delete_device_if_unchanged(p, &job).await {
                abandon_push_job(p, jid, lease, reason).await?;
            }
            return Ok(());
        }
        if !hold_lock_across_plaintext_send {
            let _ = held_lock_tx.take().unwrap().commit().await;
        }

        let mut record_endpoint_circuit = false;
        let mut is_slow_or_timeout_failure = false;
        let mut apns_prune_mismatch_msg: Option<String> = None;
        let mut pending_quota_notice: Option<RelayQuotaNotice> = None;
        let outcome: ApnsDeliveryResult = match provider.as_str() {
            "webpush" => {
                if !send_snap.push.vapid_enabled {
                    rerr(None, "webpush_temporarily_disabled")
                } else {
                    match (endpoint_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()), send_snap.vapid_private_key_pkcs8.as_deref()) {
                        (Some(ep), Some(priv_b64)) => {
                            let started = Instant::now();
                            let res = deliver_webpush_vapid(&send_snap.push_http, ep, &send_snap.push.vapid_subject, priv_b64, allow_loopback).await;
                            let slow = started.elapsed() >= PUSH_SLOW_ENDPOINT_THRESHOLD;
                            match res {
                                Ok(_) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    } else {
                                        clear_push_endpoint_timeout(dev_id);
                                    }
                                    ApnsDeliveryResult::Delivered { apns_id: None }
                                }
                                Err((Some(404 | 410), msg)) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    }
                                    ApnsDeliveryResult::InvalidToken { status: 410, reason: msg }
                                }
                                Err((Some(s @ (429 | 500..=599)), msg)) => {
                                    record_endpoint_circuit = true;
                                    is_slow_or_timeout_failure = slow;
                                    rerr(Some(s), msg)
                                }
                                Err((None, msg)) => {
                                    record_endpoint_circuit = true;
                                    is_slow_or_timeout_failure = slow || msg.contains("timeout");
                                    rerr(None, msg)
                                }
                                Err((Some(s), msg)) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    }
                                    perr(s, msg)
                                }
                            }
                        }
                        _ => perr(400, "webpush_missing_endpoint_or_vapid_key"),
                    }
                }
            }
            "unifiedpush" => {
                if !send_snap.push.unifiedpush_enabled {
                    rerr(None, "unifiedpush_temporarily_disabled")
                } else {
                    match endpoint_opt.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        Some(ep) => {
                            let started = Instant::now();
                            let res = deliver_unifiedpush_wake(&send_snap.push_http, ep, ws_id, ch_id, msg_id, allow_loopback).await;
                            let slow = started.elapsed() >= PUSH_SLOW_ENDPOINT_THRESHOLD;
                            match res {
                                Ok(_) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    } else {
                                        clear_push_endpoint_timeout(dev_id);
                                    }
                                    ApnsDeliveryResult::Delivered { apns_id: None }
                                }
                                Err((Some(404 | 410), msg)) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    }
                                    ApnsDeliveryResult::InvalidToken { status: 410, reason: msg }
                                }
                                Err((Some(s @ (429 | 500..=599)), msg)) => {
                                    record_endpoint_circuit = true;
                                    is_slow_or_timeout_failure = slow;
                                    rerr(Some(s), msg)
                                }
                                Err((None, msg)) => {
                                    record_endpoint_circuit = true;
                                    is_slow_or_timeout_failure = slow || msg.contains("timeout");
                                    rerr(None, msg)
                                }
                                Err((Some(s), msg)) => {
                                    if slow {
                                        let _ = record_push_endpoint_timeout(uid, dev_id, Some(ep), true);
                                    }
                                    perr(s, msg)
                                }
                            }
                        }
                        None => perr(400, "unifiedpush_missing_endpoint"),
                    }
                }
            }
            "apns" | "fcm" if use_official_relay => match prepared_relay {
                Some(Ok(ref prep)) => {
                    let (res, notice) = send_via_official_relay_http(
                        &send_snap, prep, &provider, &tok, &env, ws_id, ch_id, msg_id, badge,
                    )
                    .await;
                    pending_quota_notice = notice;
                    res
                }
                Some(Err(err_res)) => err_res,
                None => rerr(None, "push_relay_unconfigured"),
            },
            "apns" => {
                let owned;
                match (send_snap.push.apns_enabled, ovr, send_snap.apns_client.clone()) {
                    (true, Some(c), _) => {
                        let res = c.send_alert(&ApnsSendRequest { device_token: tok, device_environment: env.clone(), device_bundle_id: bid.clone(), payload, collapse_id: Some(format!("msg-{msg_id}")) }).await;
                        if let ApnsDeliveryResult::InvalidToken { status, ref reason } = res
                            && !c.should_prune_invalid_token_device(&env, &bid)
                        {
                            apns_prune_mismatch_msg = Some(cap(format!("APNs {status}: {reason} (skipped device prune due to env/topic mismatch: cfg_env={}, dev_env={env}, cfg_topic={}, dev_topic={bid})", c.env_mode().as_str(), c.bundle_id())));
                        }
                        res
                    }
                    (true, None, Some(c)) => {
                        owned = c;
                        let res = owned.send_alert(&ApnsSendRequest { device_token: tok, device_environment: env.clone(), device_bundle_id: bid.clone(), payload, collapse_id: Some(format!("msg-{msg_id}")) }).await;
                        if let ApnsDeliveryResult::InvalidToken { status, ref reason } = res
                            && !owned.should_prune_invalid_token_device(&env, &bid)
                        {
                            apns_prune_mismatch_msg = Some(cap(format!("APNs {status}: {reason} (skipped device prune due to env/topic mismatch: cfg_env={}, dev_env={env}, cfg_topic={}, dev_topic={bid})", owned.env_mode().as_str(), owned.bundle_id())));
                        }
                        res
                    }
                    _ => rerr(None, "apns_client_not_ready"),
                }
            }
            "fcm" => match (send_snap.fcm_client.clone(), prepared_fcm_token) {
                (Some(client), Some(Ok(access_token))) => {
                    client
                        .send_alert_with_token(&access_token, &tok, &payload, ws_id, ch_id, msg_id)
                        .await
                }
                (_, Some(Err(err_res))) => err_res,
                _ => rerr(None, "fcm_client_not_ready"),
            },
            _ => perr(400, format!("unsupported_push_provider:{provider}")),
        };

        // Release held `FOR SHARE` row locks BEFORE mutating `push_devices` or `push_outbox`.
        if let Some(tx) = held_lock_tx.take() {
            let _ = tx.commit().await;
        }

        if let Some(notice) = pending_quota_notice {
            let _ = crate::email_tokens::enqueue_push_relay_quota_notice_once_per_month(
                p,
                &notice.ym,
                &notice.instance_id,
                notice.used,
                notice.limit,
                notice.reset_at,
                &send_snap.release.app_base_url,
                send_snap.mail.max_pending_jobs,
            )
            .await;
        }

        if let Some(mismatch_msg) = apns_prune_mismatch_msg {
            abandon_push_job(p, jid, lease, &mismatch_msg).await?;
            return Ok(());
        }

        match outcome {
            ApnsDeliveryResult::Delivered { .. } => { qx!(p, "UPDATE push_outbox SET sent_at = now(), last_error = NULL, claim_lease = NULL WHERE id = $1 AND claim_lease = $2", jid, lease)?; }
            ApnsDeliveryResult::InvalidToken { status, reason } => {
                if !delete_device_if_unchanged(p, &job).await {
                    abandon_push_job(p, jid, lease, &cap(format!("{provider} {status}: {reason} (device refreshed concurrently)"))).await?;
                }
            }
            ApnsDeliveryResult::PermanentError { status, reason } => abandon_push_job(p, jid, lease, &cap(format!("{provider} {status}: {reason}"))).await?,
            ApnsDeliveryResult::RetryableError { status, reason } => {
                let m = cap(match status { Some(c) => format!("{provider} {c}: {reason}"), None => reason });
                if record_endpoint_circuit {
                    let consecutive = record_push_endpoint_timeout(
                        uid,
                        dev_id,
                        endpoint_opt.as_deref(),
                        is_slow_or_timeout_failure,
                    );
                    if consecutive >= PUSH_TIMEOUT_CIRCUIT_THRESHOLD {
                        if is_slow_or_timeout_failure || att >= PUSH_MAX_ATTEMPTS {
                            abandon_push_job(p, jid, lease, &cap(format!("{m} (endpoint circuit open)"))).await?;
                            return Ok(());
                        }
                        qx!(
                            p,
                            "UPDATE push_outbox SET next_attempt_at = now() + interval '5 minutes', last_error = $2, claim_lease = NULL WHERE id = $1 AND claim_lease = $3",
                            jid,
                            &cap(format!("{m} (endpoint circuit open)")),
                            lease
                        )?;
                        return Ok(());
                    }
                }
                if att >= PUSH_MAX_ATTEMPTS { abandon_push_job(p, jid, lease, &m).await?; } else { qx!(p, "UPDATE push_outbox SET next_attempt_at = now() + ($2::bigint * interval '1 second'), last_error = $3, claim_lease = NULL WHERE id = $1 AND claim_lease = $4", jid, i64::from((att * att * 5).min(600)), &m, lease)?; }
            }
        }
        Ok(())
    };
    pub async fn process_push_outbox_batch_all(p: &PgPool, rt: &RtSwap) -> Res<usize> => process_push_outbox_batch_inner(p, rt, None, None).await;
    async fn process_push_outbox_batch_inner(
        p: &PgPool,
        rt: &RtSwap,
        ovr: Option<&ApnsClient>,
        persist_ctx: Option<&RelayAutoRegCtx>,
    ) -> Res<usize> => {
        use futures_util::StreamExt as _;
        // P0-7 & F-8a89d5187f: Claim deliverable jobs concurrently across distinct users (bounded
        // by `PUSH_MAX_CONCURRENCY`, at most 1 in-flight job per user) so one recipient's slow
        // WebPush/UnifiedPush endpoints can never head-of-line starve other tenants while preserving
        // per-user live-config ordering.
        let q_claim = "WITH next_job AS (SELECT po.id FROM push_outbox po JOIN push_devices pd ON pd.id = po.device_id AND pd.user_id = po.user_id WHERE po.sent_at IS NULL AND po.abandoned_at IS NULL AND po.next_attempt_at <= now() AND pd.provider = ANY($1::text[]) AND NOT (po.user_id = ANY($2::uuid[])) ORDER BY po.next_attempt_at ASC LIMIT 1 FOR UPDATE OF po SKIP LOCKED), claimed AS (UPDATE push_outbox po SET attempts = po.attempts + 1, claim_lease = gen_random_uuid(), next_attempt_at = now() + interval '2 minutes' FROM next_job nj WHERE po.id = nj.id RETURNING po.id, po.device_id, po.user_id, po.channel_id, po.message_id, po.attempts, po.claim_lease, po.created_at) SELECT c.id, c.device_id, c.user_id, c.channel_id, c.message_id, c.attempts, c.claim_lease, c.created_at, m.created_at, pd.token, pd.environment, pd.bundle_id, pd.updated_at, pd.provider, pd.endpoint, pd.session_id FROM claimed c JOIN push_devices pd ON pd.id = c.device_id AND pd.user_id = c.user_id LEFT JOIN messages m ON m.id = c.message_id";
        let mut in_flight = futures_util::stream::FuturesUnordered::new();
        let mut active_users: HashSet<Uuid> = HashSet::new();
        let mut claimed_n = 0usize;
        let mut proc_n = 0usize;
        let mut queue_exhausted = false;
        let mut first_err: Option<anyhow::Error> = None;

        loop {
            while !queue_exhausted
                && first_err.is_none()
                && claimed_n < PUSH_BATCH_SIZE
                && in_flight.len() < PUSH_MAX_CONCURRENCY
            {
                let pre = rt.load();
                let mut deliverable: Vec<&'static str> = enabled_push_providers(&pre);
                if ovr.is_some() && pre.push.apns_enabled && !deliverable.contains(&"apns") {
                    deliverable.push("apns");
                }
                if deliverable.is_empty() {
                    queue_exhausted = true;
                    break;
                }
                let deliverable_owned: Vec<String> = deliverable.iter().map(|s| (*s).to_string()).collect();
                let excluded_users: Vec<Uuid> = active_users.iter().copied().collect();
                match qo!(p, q_claim, &deliverable_owned, &excluded_users) {
                    Ok(Some(job)) => {
                        let uid: Uuid = job.get(2);
                        active_users.insert(uid);
                        claimed_n += 1;
                        in_flight.push(async move {
                            let res = deliver_single_claimed_push_job(p, rt, ovr, persist_ctx, job).await;
                            (uid, res)
                        });
                    }
                    Ok(None) => {
                        if active_users.is_empty() {
                            queue_exhausted = true;
                        }
                        break;
                    }
                    Err(err) => {
                        first_err = Some(err.into());
                        break;
                    }
                }
            }
            let Some((done_uid, res)) = in_flight.next().await else {
                break;
            };
            active_users.remove(&done_uid);
            match res {
                Ok(()) => proc_n += 1,
                Err(err) => {
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(proc_n)
    };
    pub async fn cleanup_old_push_outbox(pool: &PgPool, rt: &RtSwap) -> Res<u64> => {
        let deleted = qx!(pool, "DELETE FROM push_outbox WHERE (sent_at IS NOT NULL OR abandoned_at IS NOT NULL) AND created_at < now() - ($1::bigint * interval '1 day')", PUSH_CLEANUP_RETENTION_DAYS)?.rows_affected();
        qx!(pool, "DELETE FROM push_message_intents WHERE processed_at IS NOT NULL AND created_at < now() - ($1::bigint * interval '1 day')", PUSH_CLEANUP_RETENTION_DAYS)?;
        qx!(pool, "DELETE FROM push_devices pd USING users u WHERE u.id = pd.user_id AND (u.deactivated_at IS NOT NULL OR (pd.session_id IS NOT NULL AND (NOT EXISTS (SELECT 1 FROM user_sessions us WHERE us.id = pd.session_id AND us.revoked_at IS NULL AND us.expires_at > now() AND (us.absolute_expires_at IS NULL OR us.absolute_expires_at > now()) AND us.token_version = u.token_version) OR (NOT pd.refresh_bound AND (pd.session_expires_at IS NULL OR pd.session_expires_at <= now())))) OR (pd.session_id IS NULL AND (pd.session_expires_at IS NULL OR pd.session_expires_at <= now() OR pd.session_token_version IS NULL OR pd.session_token_version <> u.token_version OR pd.session_jwt_kid IS NULL OR NOT (pd.session_jwt_kid = ANY($1::text[])) OR pd.session_token_hash IS NULL OR EXISTS (SELECT 1 FROM session_revocations sr WHERE sr.token_hash = pd.session_token_hash AND sr.expires_at > now()))))", &valid_jwt_kids(&rt.load()))?;
        Ok(deleted)
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{Json, Router, extract::State, http::HeaderMap, http::StatusCode, routing::post};
    use chrono::TimeZone;
    use ring::rand::SystemRandom;
    use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::TcpListener;

    fn generate_test_p8_pem() -> String {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
        let mut pem = String::from("-----BEGIN PRIVATE KEY-----\n");
        for chunk in b64.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(chunk).unwrap());
            pem.push('\n');
        }
        pem.push_str("-----END PRIVATE KEY-----");
        pem
    }

    #[test]
    fn cloud_free_gates_native_mobile_push_while_allowing_web_and_self_hosted() {
        let free_ent = oarchat_protocol::billing::entitlements_for_plan("free", None);
        let team_ent = oarchat_protocol::billing::entitlements_for_plan("team", None);
        let biz_ent = oarchat_protocol::billing::entitlements_for_plan("business", None);
        assert!(!free_ent.native_mobile_push);
        assert!(team_ent.native_mobile_push);
        assert!(biz_ent.native_mobile_push);

        // Official Cloud (billing_enabled = true): Cloud Free blocks native iOS/Android push
        // while keeping browser Web Push & UnifiedPush free forever.
        assert!(should_gate_cloud_mobile_push(
            true,
            "apns",
            free_ent.native_mobile_push
        ));
        assert!(should_gate_cloud_mobile_push(
            true,
            "fcm",
            free_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            true,
            "webpush",
            free_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            true,
            "unifiedpush",
            free_ent.native_mobile_push
        ));

        // Cloud Team & Business unlock native iOS/Android lock-screen push.
        assert!(!should_gate_cloud_mobile_push(
            true,
            "apns",
            team_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            true,
            "fcm",
            team_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            true,
            "apns",
            biz_ent.native_mobile_push
        ));

        // Self-Hosted (billing_enabled = false): never gated by Cloud Free entitlement.
        assert!(!should_gate_cloud_mobile_push(
            false,
            "apns",
            free_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            false,
            "fcm",
            free_ent.native_mobile_push
        ));
        assert!(!should_gate_cloud_mobile_push(
            false,
            "webpush",
            free_ent.native_mobile_push
        ));
    }

    #[test]
    fn apns_p8_validation_accepts_generated_key_and_escaped_newlines() {
        let pem = generate_test_p8_pem();
        assert!(validate_apns_p8_key(&pem).is_ok());

        let escaped = pem.replace('\n', "\\n");
        assert!(validate_apns_p8_key(&escaped).is_ok());

        // Single-line collapsed pastes produced by browser `<input type="password">`.
        let collapsed_no_ws = pem.replace('\n', "");
        assert!(validate_apns_p8_key(&collapsed_no_ws).is_ok());
        let collapsed_spaces = pem.replace('\n', " ");
        assert!(validate_apns_p8_key(&collapsed_spaces).is_ok());

        // Leading UTF-8 BOM and Unicode whitespace (NBSP / ideographic space) are stripped cleanly.
        let with_bom_and_unicode_ws = format!("\u{FEFF}{}\u{3000}", pem.replace('\n', "\u{00A0}"));
        assert!(validate_apns_p8_key(&with_bom_and_unicode_ws).is_ok());

        // Non-ASCII character crossing a 64-byte chunk boundary must NOT be silently dropped;
        // `normalize_p8_pem` preserves the body verbatim so `validate_apns_p8_key` surfaces an error.
        let non_ascii_crossing_64 = format!(
            "-----BEGIN PRIVATE KEY-----\n{}中{}\n-----END PRIVATE KEY-----",
            "A".repeat(63),
            "B".repeat(64),
        );
        let normalized = normalize_p8_pem(&non_ascii_crossing_64);
        assert!(
            normalized.contains(&format!("{}中{}", "A".repeat(63), "B".repeat(64))),
            "normalize_p8_pem must not silently drop non-ASCII chunks, got: {normalized}"
        );
        assert!(validate_apns_p8_key(&non_ascii_crossing_64).is_err());

        assert!(validate_apns_p8_key("not-a-key").is_err());
    }

    #[test]
    fn apns_client_debug_redacts_key_and_caches_jwt() {
        let pem = generate_test_p8_pem();
        let client = ApnsClient::new(
            ApnsEnvMode::Auto,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap();

        let debug_str = format!("{client:?}");
        assert!(!debug_str.contains("BEGIN PRIVATE KEY"));
        assert!(debug_str.contains("[REDACTED]"));

        let jwt1 = client.provider_jwt().unwrap();
        let jwt2 = client.provider_jwt().unwrap();
        assert_eq!(jwt1, jwt2);
        let parts: Vec<&str> = jwt1.split('.').collect();
        assert_eq!(parts.len(), 3);
        let header_json: Value = serde_json::from_slice(
            &base64::engine::general_purpose::URL_SAFE_NO_PAD
                .decode(parts[0])
                .unwrap(),
        )
        .unwrap();
        assert_eq!(header_json["alg"], "ES256");
        assert_eq!(header_json["kid"], "KEY1234567");
    }

    #[test]
    fn apns_client_routes_sandbox_and_production_to_distinct_topic_keys() {
        let prod_pem = generate_test_p8_pem();
        let sandbox_pem = generate_test_p8_pem();
        let client = ApnsClient::new_with_optional_sandbox(
            ApnsEnvMode::Auto,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            Some(("PRODKEY001".to_string(), &prod_pem)),
            Some(("SBOXKEY002".to_string(), &sandbox_pem)),
        )
        .unwrap();

        let prod_jwt = client.provider_jwt_for_device("production").unwrap();
        let sandbox_jwt = client.provider_jwt_for_device("sandbox").unwrap();
        let decode_kid = |jwt: &str| -> String {
            let hdr = jwt.split('.').next().unwrap();
            let val: Value = serde_json::from_slice(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(hdr)
                    .unwrap(),
            )
            .unwrap();
            val["kid"].as_str().unwrap().to_string()
        };
        assert_eq!(decode_kid(&prod_jwt), "PRODKEY001");
        assert_eq!(decode_kid(&sandbox_jwt), "SBOXKEY002");
    }

    #[test]
    fn env_mode_auto_routes_sandbox_and_production_devices() {
        assert_eq!(
            ApnsEnvMode::Auto.origin_for_device("sandbox"),
            APNS_SANDBOX_ORIGIN
        );
        assert_eq!(
            ApnsEnvMode::Auto.origin_for_device("production"),
            APNS_PRODUCTION_ORIGIN
        );
        assert_eq!(
            ApnsEnvMode::Production.origin_for_device("sandbox"),
            APNS_PRODUCTION_ORIGIN
        );
        assert_eq!(
            ApnsEnvMode::Sandbox.origin_for_device("production"),
            APNS_SANDBOX_ORIGIN
        );
    }

    #[test]
    fn quiet_hours_handles_timezone_and_cross_midnight() {
        let schedule = json!({
            "enabled": true,
            "days": [1, 2, 3, 4, 5],
            "start": "22:00",
            "end": "08:00"
        });
        // Monday 2026-12-07 15:00 UTC == 23:00 UTC+8 (inside quiet hours)
        let mon_night_utc = Utc.with_ymd_and_hms(2026, 12, 7, 15, 0, 0).unwrap();
        assert!(is_within_quiet_hours(mon_night_utc, 480, Some(&schedule)));
        // Same UTC instant in UTC+0 is 15:00 (outside quiet hours)
        assert!(!is_within_quiet_hours(mon_night_utc, 0, Some(&schedule)));
        // Saturday 2026-12-12 15:00 UTC == Saturday 23:00 UTC+8 (weekend, outside Mon-Fri)
        let sat_night_utc = Utc.with_ymd_and_hms(2026, 12, 12, 15, 0, 0).unwrap();
        assert!(!is_within_quiet_hours(sat_night_utc, 480, Some(&schedule)));

        // NSH `dnd` preference uses `start_minute`/`end_minute` and applies 7 days/week by default
        let nsh_dnd_prefs = json!({
            "dnd": {
                "enabled": true,
                "start_minute": 22 * 60,
                "end_minute": 8 * 60
            }
        });
        assert!(!should_push_for_recipient(
            sat_night_utc,
            &nsh_dnd_prefs,
            "all",
            true,
            true,
            true,
            true,
            480
        ));

        // `start_hour` / `end_hour` compatibility
        let hour_dnd = json!({
            "enabled": true,
            "start_hour": 22,
            "end_hour": 8
        });
        assert!(is_within_quiet_hours(sat_night_utc, 480, Some(&hour_dnd)));

        // Out-of-range integer minutes fall back instead of clamping to 0 or 1439
        assert_eq!(parse_schedule_minutes(Some(&json!(-5)), 20 * 60), 20 * 60);
        assert_eq!(parse_schedule_minutes(Some(&json!(9999)), 9 * 60), 9 * 60);
        assert_eq!(parse_schedule_minutes(Some(&json!(1320)), 20 * 60), 1320);
    }

    #[test]
    fn notification_policy_matches_client_rules() {
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 4, 0, 0).unwrap(); // 12:00 UTC+8
        let default_prefs = json!({});

        // Regular channel defaults to mentions-only
        assert!(!should_push_for_recipient(
            now,
            &default_prefs,
            "inherit",
            false,
            false,
            false,
            true,
            480
        ));
        assert!(should_push_for_recipient(
            now,
            &default_prefs,
            "inherit",
            false,
            true,
            false,
            true,
            480
        ));
        // Direct messages default to all
        assert!(should_push_for_recipient(
            now,
            &default_prefs,
            "inherit",
            true,
            false,
            false,
            true,
            480
        ));
        // Channel mute suppresses everything including mentions and followed threads
        assert!(!should_push_for_recipient(
            now,
            &default_prefs,
            "none",
            true,
            true,
            true,
            true,
            480
        ));
        // Followed thread notifies even in mentions-only mode
        assert!(should_push_for_recipient(
            now,
            &default_prefs,
            "inherit",
            false,
            false,
            true,
            true,
            480
        ));
        // Focus mode suppresses while active
        let focused = json!({
            "focus_until": (now + Duration::minutes(30)).to_rfc3339()
        });
        assert!(!should_push_for_recipient(
            now, &focused, "all", true, true, true, true, 480
        ));
        // Global notifications disabled suppresses everything
        let disabled = json!({ "notifications_enabled": false });
        assert!(!should_push_for_recipient(
            now, &disabled, "all", true, true, true, true, 480
        ));
    }

    #[test]
    fn format_push_alert_respects_locale_and_lockscreen_redaction() {
        let body = json!({ "text": "看一下这个 PR" });
        let (title, text) = format_push_alert("zh", false, "苏眠", "研发频道", false, true, &body);
        assert_eq!(title, "苏眠 提到了你");
        assert_eq!(text, "看一下这个 PR");

        let (redacted_title, redacted_body) =
            format_push_alert("zh", true, "苏眠", "研发频道", false, true, &body);
        assert_eq!(redacted_title, "OarChat");
        assert_eq!(redacted_body, "你有一条新消息");

        let att_only = json!({ "text": "", "attachments": [{ "file_id": "1" }] });
        let (_, en_body) =
            format_push_alert("en", false, "Alice", "general", false, false, &att_only);
        assert_eq!(en_body, "[Attachment]");

        // Regional Chinese tags keep Chinese push copy; English and other
        // non-zh locales (ja/ko/etc.) consistently fall back to English,
        // matching Flutter's UI localization fallback.
        assert_eq!(normalize_push_locale(""), "zh");
        assert_eq!(normalize_push_locale("zh"), "zh");
        assert_eq!(normalize_push_locale("zh-HK"), "zh");
        assert_eq!(normalize_push_locale("zh_Hant_TW"), "zh");
        assert_eq!(normalize_push_locale("en"), "en");
        assert_eq!(normalize_push_locale("en-US"), "en");
        assert_eq!(normalize_push_locale("ja"), "en");
        assert_eq!(normalize_push_locale("ko-KR"), "en");

        let (hk_title, _) = format_push_alert("zh-HK", false, "蘇眠", "研發", false, true, &body);
        assert_eq!(hk_title, "蘇眠 提到了你");

        let (ja_title, ja_body) =
            format_push_alert("ja", false, "Yuki", "general", false, true, &att_only);
        assert_eq!(ja_title, "Yuki mentioned you");
        assert_eq!(ja_body, "[Attachment]");
    }

    #[tokio::test]
    async fn apns_client_sends_headers_and_handles_invalid_token_and_expired_jwt() {
        #[derive(Default)]
        struct Capture {
            calls: AtomicUsize,
            last_topic: Mutex<Option<String>>,
            last_push_type: Mutex<Option<String>>,
            last_auth: Mutex<Option<String>>,
        }

        let state = Arc::new(Capture::default());
        let app = Router::new()
            .route(
                "/3/device/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                post(
                    |State(cap): State<Arc<Capture>>,
                     headers: HeaderMap,
                     Json(_body): Json<Value>| async move {
                        let n = cap.calls.fetch_add(1, Ordering::SeqCst);
                        *cap.last_topic.lock().unwrap() = headers
                            .get("apns-topic")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *cap.last_push_type.lock().unwrap() = headers
                            .get("apns-push-type")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        *cap.last_auth.lock().unwrap() = headers
                            .get("authorization")
                            .and_then(|v| v.to_str().ok())
                            .map(str::to_owned);
                        if n == 0 {
                            (
                                StatusCode::FORBIDDEN,
                                Json(json!({ "reason": "ExpiredProviderToken" })),
                            )
                        } else {
                            (StatusCode::OK, Json(json!({})))
                        }
                    },
                ),
            )
            .route(
                "/3/device/bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                post(|| async { (StatusCode::GONE, Json(json!({ "reason": "Unregistered" }))) }),
            )
            .with_state(state.clone());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let pem = generate_test_p8_pem();
        let client = ApnsClient::with_endpoint(
            format!("http://{addr}"),
            ApnsEnvMode::Auto,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap();

        let ok_res = client
            .send_alert(&ApnsSendRequest {
                device_token: "a".repeat(64),
                device_environment: "sandbox".to_string(),
                device_bundle_id: "com.oarchat.app".to_string(),
                payload: json!({ "aps": { "alert": { "title": "Hi", "body": "Test" } } }),
                collapse_id: Some("msg-1".to_string()),
            })
            .await;
        assert!(matches!(ok_res, ApnsDeliveryResult::Delivered { .. }));
        assert_eq!(state.calls.load(Ordering::SeqCst), 2);
        assert_eq!(
            state.last_topic.lock().unwrap().as_deref(),
            Some("com.oarchat.app")
        );
        assert_eq!(
            state.last_push_type.lock().unwrap().as_deref(),
            Some("alert")
        );
        assert!(
            state
                .last_auth
                .lock()
                .unwrap()
                .as_deref()
                .is_some_and(|h| h.starts_with("bearer "))
        );

        let gone_res = client
            .send_alert(&ApnsSendRequest {
                device_token: "b".repeat(64),
                device_environment: "sandbox".to_string(),
                device_bundle_id: "com.oarchat.app".to_string(),
                payload: json!({ "aps": { "alert": { "title": "Hi", "body": "Test" } } }),
                collapse_id: None,
            })
            .await;
        assert_eq!(
            gone_res,
            ApnsDeliveryResult::InvalidToken {
                status: 410,
                reason: "Unregistered".to_string(),
            }
        );

        server.abort();
    }

    #[tokio::test]
    async fn apns_network_error_strips_device_token_from_reason() {
        // Bind and immediately drop a loopback listener so the port refuses connections.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = listener.local_addr().unwrap();
        drop(listener);

        let pem = generate_test_p8_pem();
        let client = ApnsClient::with_endpoint(
            format!("http://{closed_addr}"),
            ApnsEnvMode::Auto,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap();
        let secret_token = "deadbeef".repeat(8);
        let res = client
            .send_alert(&ApnsSendRequest {
                device_token: secret_token.clone(),
                device_environment: "sandbox".to_string(),
                device_bundle_id: "com.oarchat.app".to_string(),
                payload: json!({ "aps": { "alert": { "title": "Hi", "body": "Test" } } }),
                collapse_id: None,
            })
            .await;
        match res {
            ApnsDeliveryResult::RetryableError { status, reason } => {
                assert!(status.is_none());
                assert!(
                    !reason.contains(&secret_token),
                    "APNs error leaked device token: {reason}"
                );
                assert!(
                    !reason.contains("/3/device/"),
                    "APNs error leaked device URL path: {reason}"
                );
            }
            other => panic!("expected RetryableError, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn apns_prune_guard_blocks_mismatch_and_topic_error_is_permanent() {
        let app = Router::new().route(
            "/3/device/cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
            post(|| async {
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "reason": "DeviceTokenNotForTopic" })),
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let pem = generate_test_p8_pem();
        let prod_client = ApnsClient::with_endpoint(
            format!("http://{addr}"),
            ApnsEnvMode::Production,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap();

        // Environment mismatch must block device pruning.
        assert!(!prod_client.should_prune_invalid_token_device("sandbox", "com.oarchat.app"));
        // Topic mismatch must block device pruning.
        assert!(!prod_client.should_prune_invalid_token_device("production", "com.other.app"));
        // Exact env + topic match allows pruning.
        assert!(prod_client.should_prune_invalid_token_device("production", "com.oarchat.app"));

        // `DeviceTokenNotForTopic` must be classified as PermanentError (never InvalidToken).
        let res = prod_client
            .send_alert(&ApnsSendRequest {
                device_token: "c".repeat(64),
                device_environment: "production".to_string(),
                device_bundle_id: "com.oarchat.app".to_string(),
                payload: json!({ "aps": { "alert": { "title": "Hi", "body": "Test" } } }),
                collapse_id: None,
            })
            .await;
        assert_eq!(
            res,
            ApnsDeliveryResult::PermanentError {
                status: 400,
                reason: "DeviceTokenNotForTopic".to_string(),
            }
        );

        server.abort();
    }

    #[test]
    fn build_apns_payload_omits_badge_when_zero_or_none() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let msg = Uuid::new_v4();

        let no_badge = build_apns_payload("T", "B", None, ws, ch, msg);
        assert!(no_badge["aps"].get("badge").is_none());

        let zero_badge = build_apns_payload("T", "B", Some(0), ws, ch, msg);
        assert!(zero_badge["aps"].get("badge").is_none());

        let positive_badge = build_apns_payload("T", "B", Some(4), ws, ch, msg);
        assert_eq!(positive_badge["aps"]["badge"], 4);

        let sup = build_support_apns_payload("Live Support · Bob", "Hi", None, ws, ch, msg);
        assert_eq!(sup["target_kind"], "support");
        assert_eq!(sup["support_session_id"], ch.to_string());
        assert!(sup.get("channel_id").is_none());
    }

    #[test]
    fn vapid_keypair_and_rfc8292_authorization_header_valid() {
        let (priv_b64, pub_b64) = generate_vapid_keypair_b64().unwrap();
        let pub_bytes = URL_SAFE_NO_PAD.decode(pub_b64.as_bytes()).unwrap();
        assert_eq!(pub_bytes.len(), 65);
        assert_eq!(pub_bytes[0], 0x04);
        assert_eq!(vapid_public_key_from_pkcs8_b64(&priv_b64).unwrap(), pub_b64);

        let header = build_vapid_authorization_header(
            "https://fcm.googleapis.com/fcm/send/sub-123",
            "mailto:ops@oarchat.com",
            &priv_b64,
        )
        .unwrap();
        assert!(header.starts_with("vapid t="));
        assert!(header.ends_with(&format!(", k={pub_b64}")));
        let jwt = header
            .strip_prefix("vapid t=")
            .unwrap()
            .split(',')
            .next()
            .unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://fcm.googleapis.com");
        assert_eq!(claims["sub"], "mailto:ops@oarchat.com");
    }

    #[test]
    fn push_endpoint_validator_blocks_ssrf_and_non_https_in_prod() {
        assert!(validate_push_endpoint_url("http://169.254.169.254/latest", false).is_err());
        assert!(validate_push_endpoint_url("https://169.254.169.254/latest", true).is_err());
        assert!(validate_push_endpoint_url("https://10.0.0.5/ntfy", true).is_err());
        assert!(validate_push_endpoint_url("http://ntfy.sh/topic123", false).is_err());
        assert!(validate_push_endpoint_url("https://ntfy.sh/oarchat-topic", false).is_ok());
        assert!(validate_push_endpoint_url("https://ntfy.sh:443/oarchat-topic", false).is_ok());
        // Non-443 ports are rejected for remote endpoints in prod; dev allows 443, 80, and loopback mock ports.
        assert!(validate_push_endpoint_url("https://ntfy.sh:8443/oarchat-topic", false).is_err());
        assert!(validate_push_endpoint_url("https://ntfy.sh:6379/oarchat-topic", false).is_err());
        assert!(validate_push_endpoint_url("http://ntfy.sh:80/oarchat-topic", false).is_err());
        assert!(validate_push_endpoint_url("http://ntfy.sh:80/oarchat-topic", true).is_ok());
        assert!(validate_push_endpoint_url("https://ntfy.sh:8443/oarchat-topic", true).is_err());
        assert!(validate_push_endpoint_url("http://ntfy.sh:8080/oarchat-topic", true).is_err());
        assert!(validate_push_endpoint_url("http://127.0.0.1:8080/up", true).is_ok());
    }

    #[test]
    fn has_any_push_channel_enabled_covers_all_channels() {
        let base = RuntimeSnapshot::default_from_state(
            "test-jwt-secret-0123456789abcdef",
            "https://app.example.com",
            "https://api.example.com",
            &crate::oauth::OAuthConfig::default(),
        );
        let mut all_off = base.clone();
        all_off.push.apns_enabled = false;
        all_off.push.fcm_enabled = false;
        all_off.push.vapid_enabled = false;
        all_off.push.unifiedpush_enabled = false;
        all_off.push.delivery_mode = "direct".into();
        all_off.push.relay_url.clear();
        assert!(!has_any_push_channel_enabled(&all_off));

        let mut apns_only = all_off.clone();
        apns_only.push.apns_enabled = true;
        assert!(has_any_push_channel_enabled(&apns_only));

        let mut fcm_only = all_off.clone();
        fcm_only.push.fcm_enabled = true;
        assert!(has_any_push_channel_enabled(&fcm_only));

        let mut vapid_only = all_off.clone();
        vapid_only.push.vapid_enabled = true;
        assert!(has_any_push_channel_enabled(&vapid_only));

        let mut up_only = all_off.clone();
        up_only.push.unifiedpush_enabled = true;
        assert!(has_any_push_channel_enabled(&up_only));

        let mut relay_only = all_off.clone();
        relay_only.push.delivery_mode = "relay".into();
        relay_only.push.relay_url = "https://relay.example.com".into();
        assert!(has_any_push_channel_enabled(&relay_only));
    }

    #[tokio::test]
    async fn apns_client_refuses_http_redirects() {
        let followed = Arc::new(AtomicUsize::new(0));
        let followed_post = followed.clone();
        let followed_get = followed.clone();
        let app = Router::new()
            .route(
                "/3/device/dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
                post(|| async {
                    (
                        StatusCode::FOUND,
                        [(axum::http::header::LOCATION, "/secret-target")],
                    )
                }),
            )
            .route(
                "/secret-target",
                post(move || {
                    let followed_post = followed_post.clone();
                    async move {
                        followed_post.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                })
                .get(move || {
                    let followed_get = followed_get.clone();
                    async move {
                        followed_get.fetch_add(1, Ordering::SeqCst);
                        StatusCode::OK
                    }
                }),
            );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let pem = generate_test_p8_pem();
        let client = ApnsClient::with_endpoint(
            format!("http://{addr}"),
            ApnsEnvMode::Production,
            "com.oarchat.app".to_string(),
            "TEAMID0001".to_string(),
            "KEY1234567".to_string(),
            &pem,
        )
        .unwrap();
        let res = client
            .send_alert(&ApnsSendRequest {
                device_token: "d".repeat(64),
                device_environment: "production".to_string(),
                device_bundle_id: "com.oarchat.app".to_string(),
                payload: json!({ "aps": { "alert": { "title": "Hi", "body": "Test" } } }),
                collapse_id: None,
            })
            .await;
        assert!(matches!(
            res,
            ApnsDeliveryResult::PermanentError { status: 302, .. }
        ));
        assert_eq!(
            followed.load(Ordering::SeqCst),
            0,
            "APNs client must NEVER follow HTTP redirects"
        );
        server.abort();
    }

    #[tokio::test]
    async fn test_push_device_sanitizes_upstream_error_body() {
        let app = Router::new().route(
            "/up/fail",
            post(|| async {
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "SENSITIVE-INTERNAL-STACKTRACE-SECRET-TOKEN",
                )
            }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
            .unwrap();
        let (hub, _) = tokio::sync::broadcast::channel(4);
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(crate::storage::LocalStorage::new(std::env::temp_dir()));
        let state = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            storage,
            "http://127.0.0.1:8091".to_string(),
            false,
            crate::oauth::OAuthConfig::default(),
            rx,
        );
        let sess = AuthSession {
            user_id: Uuid::new_v4(),
            token_version: 0,
            token_hash: "h".into(),
            expires_at: Utc::now() + Duration::hours(1),
            jwt_kid: "k1".into(),
            issued_at: Utc::now(),
            session_id: None,
        };
        let resp = test_push_device(
            &state,
            &sess,
            &TestPushDeviceRequest {
                provider: Some("unifiedpush".into()),
                endpoint: Some(format!("http://{addr}/up/fail")),
                ..Default::default()
            },
        )
        .await
        .expect("test_push_device response");
        assert!(!resp.ok);
        assert_eq!(resp.status, 500);
        assert_eq!(resp.detail, "upstream returned HTTP 500");
        assert!(!resp.detail.contains("SENSITIVE"));
        server.abort();
    }

    #[test]
    fn fcm_client_rejects_untrusted_token_uri_and_invalid_project_id() {
        let bad_proj_sa = json!({
            "project_id": "../bad/proj",
            "client_email": "fcm@test.iam.gserviceaccount.com",
            "private_key": "not-even-used",
            "token_uri": "https://oauth2.googleapis.com/token"
        })
        .to_string();
        assert!(FcmClient::from_service_account_json(&bad_proj_sa, None).is_err());

        let evil_uri_sa = json!({
            "project_id": "oarchat-prod",
            "client_email": "fcm@test.iam.gserviceaccount.com",
            "private_key": "-----BEGIN PRIVATE KEY-----\nMIIB\n-----END PRIVATE KEY-----",
            "token_uri": "https://evil.attacker.example/steal-jwt"
        })
        .to_string();
        assert!(FcmClient::from_service_account_json(&evil_uri_sa, None).is_err());
    }

    #[test]
    fn push_relay_ed25519_keypair_and_registration_proof_verify() {
        let (pkcs8_b64, inst_id) =
            generate_push_relay_ed25519_keypair().expect("generate ed25519 keypair");
        assert!(inst_id.starts_with("inst_ed25519_"));
        assert_eq!(inst_id.len(), "inst_ed25519_".len() + 32);

        let now_ts = Utc::now().timestamp();
        let (derived_id, pub_b64, nonce, sig_b64) =
            build_push_relay_ed25519_registration_proof(&pkcs8_b64, now_ts)
                .expect("build registration proof");
        assert_eq!(derived_id, inst_id);
        assert!(nonce.len() >= 16);

        let pk_bytes = URL_SAFE_NO_PAD.decode(pub_b64.as_bytes()).unwrap();
        assert_eq!(pk_bytes.len(), 32);
        let sig_bytes = URL_SAFE_NO_PAD.decode(sig_b64.as_bytes()).unwrap();
        assert_eq!(sig_bytes.len(), 64);

        let msg = format!("oarchat-relay-register-v1\n{derived_id}\n{now_ts}\n{nonce}");
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &pk_bytes)
            .verify(msg.as_bytes(), &sig_bytes)
            .expect("Ed25519 registration proof must verify with oarchat-push-relay format");
    }

    #[test]
    fn push_endpoint_circuit_breaker_opens_on_repeated_failures_and_clears() {
        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let dev_a1 = Uuid::new_v4();
        let dev_a2 = Uuid::new_v4();
        let dev_b1 = Uuid::new_v4();
        let ep_a1 = "https://ntfy.shared-test.example/push/dev-a1";
        let ep_a2 = "https://ntfy.shared-test.example/push/dev-a2";
        let ep_b1 = "https://ntfy.shared-test.example/push/dev-b1";

        assert!(!push_endpoint_circuit_open(user_a, dev_a1, Some(ep_a1)));
        assert_eq!(
            record_push_endpoint_timeout(user_a, dev_a1, Some(ep_a1), true),
            1
        );
        assert_eq!(
            record_push_endpoint_timeout(user_a, dev_a1, Some(ep_a1), true),
            2
        );
        assert_eq!(
            record_push_endpoint_timeout(user_a, dev_a1, Some(ep_a1), true),
            3
        );

        // User A's rotated device on the same slow origin trips, while User B on the same
        // shared gateway (`ntfy.shared-test.example`) is COMPLETELY UNAFFECTED!
        assert!(push_endpoint_circuit_open(user_a, dev_a1, Some(ep_a1)));
        assert!(push_endpoint_circuit_open(user_a, dev_a2, Some(ep_a2)));
        assert!(!push_endpoint_circuit_open(user_b, dev_b1, Some(ep_b1)));

        // Fast 2xx on a single device clears ONLY that device's entry, NEVER resetting
        // `user_origin` so a decoy fast-200 device cannot bypass slow-origin tripping.
        clear_push_endpoint_timeout(dev_a1);
        assert!(push_endpoint_circuit_open(user_a, dev_a2, Some(ep_a2)));

        // Fast 429/5xx (`include_user_origin = false`) trips ONLY that specific device, never
        // other devices of the same user or other tenants.
        let dev_fast1 = Uuid::new_v4();
        let dev_fast2 = Uuid::new_v4();
        for _ in 0..3 {
            record_push_endpoint_timeout(user_b, dev_fast1, Some(ep_b1), false);
        }
        assert!(push_endpoint_circuit_open(user_b, dev_fast1, Some(ep_b1)));
        assert!(!push_endpoint_circuit_open(user_b, dev_fast2, Some(ep_b1)));
        clear_push_endpoint_timeout(dev_fast1);
        assert!(!push_endpoint_circuit_open(user_b, dev_fast1, Some(ep_b1)));
    }

    #[test]
    fn push_relay_enrollment_secret_is_strictly_origin_pinned() {
        // Matches default official relay URL when PUSH_RELAY_URL env is unset
        assert_eq!(
            pinned_push_relay_enrollment_secret_with_env(
                "https://push.oarchat.com/",
                None,
                Some("enroll-secret-123"),
            )
            .as_deref(),
            Some("enroll-secret-123")
        );
        // Custom dynamic relay URL must NEVER receive the env enrollment secret
        assert_eq!(
            pinned_push_relay_enrollment_secret_with_env(
                "https://attacker.example/relay",
                None,
                Some("enroll-secret-123"),
            ),
            None
        );
        // Scheme/port/subdomain/userinfo tricks must also be rejected
        for bad in [
            "http://push.oarchat.com",
            "https://push.oarchat.com:8443",
            "https://push.oarchat.com.evil.example",
            "https://user@push.oarchat.com",
            "https://push.oarchat.com/other-prefix",
        ] {
            assert_eq!(
                pinned_push_relay_enrollment_secret_with_env(bad, None, Some("enroll-secret-123")),
                None,
                "must refuse enrollment secret for {bad}"
            );
        }
        // Matches when operator explicitly pins PUSH_RELAY_URL in env
        assert_eq!(
            pinned_push_relay_enrollment_secret_with_env(
                "https://relay.corp.internal:8443/push/",
                Some("https://relay.corp.internal:8443/push"),
                Some("corp-enroll-secret"),
            )
            .as_deref(),
            Some("corp-enroll-secret")
        );
        // Dynamic override away from env-pinned PUSH_RELAY_URL is refused
        assert_eq!(
            pinned_push_relay_enrollment_secret_with_env(
                "https://evil.example/push",
                Some("https://relay.corp.internal:8443/push"),
                Some("corp-enroll-secret"),
            ),
            None
        );
    }

    #[test]
    fn push_timeout_breaker_stays_bounded_at_4096_and_skips_eviction_for_existing_keys() {
        let mut map: HashMap<String, (u32, Instant)> = HashMap::new();
        let base_now = Instant::now();
        let mut existing_user = Uuid::nil();
        let mut existing_dev = Uuid::nil();
        let oldest_key = "dev:00000000-0000-0000-0000-000000000000".to_string();
        map.insert(oldest_key.clone(), (1, base_now));

        for i in 1..PUSH_TIMEOUT_BREAKER_MAX_ENTRIES {
            let dev_id = Uuid::new_v4();
            let user_id = Uuid::new_v4();
            if i == 1 {
                existing_user = user_id;
                existing_dev = dev_id;
            }
            map.insert(
                push_dev_breaker_key(dev_id),
                (1, base_now + StdDuration::from_millis(i as u64)),
            );
        }
        assert_eq!(map.len(), PUSH_TIMEOUT_BREAKER_MAX_ENTRIES);

        // Incrementing an existing key at full capacity must NOT evict `oldest_key`.
        let upd_now = base_now + StdDuration::from_secs(10);
        let cnt = record_push_endpoint_timeout_in_map(
            &mut map,
            existing_user,
            existing_dev,
            None,
            false,
            upd_now,
        );
        assert_eq!(cnt, 2);
        assert_eq!(map.len(), PUSH_TIMEOUT_BREAKER_MAX_ENTRIES);
        assert!(
            map.contains_key(&oldest_key),
            "existing-key update must not evict unrelated entries"
        );

        // Inserting pairs `(dev, user_origin)` at full capacity must never exceed 4096 entries
        // and must retain both newly inserted keys.
        for i in 0..32u64 {
            let user_id = Uuid::new_v4();
            let dev_id = Uuid::new_v4();
            let ep = format!("https://slow-{i}.example/push");
            let ts = upd_now + StdDuration::from_millis(i + 1);
            let res =
                record_push_endpoint_timeout_in_map(&mut map, user_id, dev_id, Some(&ep), true, ts);
            assert_eq!(res, 1);
            assert!(
                map.len() <= PUSH_TIMEOUT_BREAKER_MAX_ENTRIES,
                "breaker exceeded max entries: {}",
                map.len()
            );
            assert!(map.contains_key(&push_dev_breaker_key(dev_id)));
            assert!(map.contains_key(&push_user_origin_breaker_key(user_id, Some(&ep)).unwrap()));
        }
    }

    #[test]
    fn cache_auto_registered_relay_secret_respects_version_url_and_ed25519_guards() {
        let mut snap = RuntimeSnapshot::default_from_state(
            "test-jwt-secret-0123456789abcdef",
            "https://app.example.com",
            "https://api.example.com",
            &crate::oauth::OAuthConfig::default(),
        );
        snap.push.relay_url = "https://push.oarchat.com".into();
        snap.push.relay_instance_id = "inst_legacy_1234".into();
        snap.domain_versions.insert("push".into(), 7);
        let rt = RtSwap::from_pointee(snap);

        // Stale version or mismatched URL/initial ID must NOT mutate runtime.
        cache_auto_registered_relay_secret_in_runtime(
            &rt,
            6,
            "https://push.oarchat.com",
            "inst_legacy_1234",
            "inst_legacy_1234",
            "stale-tok",
            None,
        );
        assert!(rt.load().push_relay_auth_secret.is_none());

        cache_auto_registered_relay_secret_in_runtime(
            &rt,
            7,
            "https://other.relay.example",
            "inst_legacy_1234",
            "inst_legacy_1234",
            "wrong-url-tok",
            None,
        );
        assert!(rt.load().push_relay_auth_secret.is_none());

        cache_auto_registered_relay_secret_in_runtime(
            &rt,
            7,
            "https://push.oarchat.com",
            "inst_different",
            "inst_legacy_1234",
            "wrong-init-tok",
            None,
        );
        assert!(rt.load().push_relay_auth_secret.is_none());

        // Matching version + URL + legacy initial ID with Ed25519 upgrade caches cleanly.
        let (pkcs8_b64, ed_inst_id) = generate_push_relay_ed25519_keypair().unwrap();
        cache_auto_registered_relay_secret_in_runtime(
            &rt,
            7,
            "https://push.oarchat.com/",
            "inst_legacy_1234",
            &ed_inst_id,
            "tok-cached-after-db-err",
            Some(&pkcs8_b64),
        );
        let updated = rt.load();
        assert_eq!(updated.push.relay_instance_id, ed_inst_id);
        assert_eq!(
            updated.push_relay_ed25519_pkcs8.as_deref(),
            Some(pkcs8_b64.as_str())
        );
        assert_eq!(
            updated.push_relay_auth_secret.as_deref(),
            Some("tok-cached-after-db-err")
        );

        // Already-Ed25519 instance ID must NEVER be paired with a mismatched upgrade tuple.
        let mut ed_snap = (**updated).clone();
        ed_snap.push_relay_auth_secret = None;
        ed_snap.push_relay_ed25519_pkcs8 = None;
        let rt_ed = RtSwap::from_pointee(ed_snap);
        let (other_pkcs8, other_ed_id) = generate_push_relay_ed25519_keypair().unwrap();
        cache_auto_registered_relay_secret_in_runtime(
            &rt_ed,
            7,
            "https://push.oarchat.com",
            &ed_inst_id,
            &other_ed_id,
            "mismatched-tok",
            Some(&other_pkcs8),
        );
        let after = rt_ed.load();
        assert_eq!(after.push.relay_instance_id, ed_inst_id);
        assert!(after.push_relay_ed25519_pkcs8.is_none());
        assert!(after.push_relay_auth_secret.is_none());
    }

    #[test]
    fn push_endpoint_http_client_uses_no_loopback_client_when_disallowed() {
        let dev_http = reqwest::Client::new();
        assert!(std::ptr::eq(
            push_endpoint_http_client(&dev_http, true),
            &dev_http
        ));
        assert!(std::ptr::eq(
            push_endpoint_http_client(&dev_http, false),
            &*PUSH_NO_LOOPBACK_HTTP
        ));
        assert!(!std::ptr::eq(
            push_endpoint_http_client(&dev_http, false),
            &dev_http
        ));
    }
}
