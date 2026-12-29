//! OarChat Official Zero-Plaintext (ID-Only) Push Relay Service.
//!
//! Architecture & Privacy Guarantees:
//! - Strictly ID-Only (`#[serde(deny_unknown_fields)]`): accepts ONLY opaque identifiers
//!   (`instance_id`, `workspace_id`, `channel_id`, `message_id`, `platform`, `device_token`,
//!   `device_env`, `badge`, optional `.oar-license`). Message plaintext, titles, previews, and
//!   sender names are structurally rejected.
//! - Fail-closed instance authentication & anti-squatting registration:
//!   - `RelayConfig::with_defaults` requires instance authentication (`require_instance_auth: true`).
//!   - Pre-provisioned credentials (`instance_secrets` and `shared_instance_secret` HMAC) take
//!     precedence and can never be squatted or locked out by registration records.
//!   - `POST /v1/relay/register` rejects bare unauthenticated arbitrary `instance_id` claims by
//!     default; callers must present either an enrollment credential (enrollment bearer secret,
//!     pre-provisioned HMAC, or non-wildcard commercial `.oar-license`) OR an Ed25519
//!     proof-of-possession signature bound cryptographically to `inst_ed25519_<sha256(pk)>`.
//! - Quota enforcement & UTC calendar month (`YYYY-MM`):
//!   - Community instances (AGPLv3): 1,500 pushes / UTC calendar month (free), with shared per-IP
//!     and per-subnet community caps preventing fresh self-registrations from multiplying quota.
//!   - Self-Hosted Pro / Business with valid non-revoked Ed25519 `.oar-license`: 500,000 pushes / month
//!     (enforced per license `jti` across rotated `instance_id`s).
//!   - Revoked `jti` (refund / chargeback): durably persisted to disk and immediately falls back to
//!     Community 1,500 cap.
//! - Internal management APIs protected by pre-body-extraction failed-auth rate limiting and
//!   constant-time bearer verification:
//!   - `POST /internal/v1/revocations`
//!   - `GET /internal/v1/usage/{instance_id}`

use async_trait::async_trait;
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Utc};
use hmac::{Hmac, Mac};
use oarchat_license::{
    COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT, COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT,
    DEFAULT_OFFICIAL_PUBLIC_KEY_B64, LicenseTier, parse_public_key_bytes, verify_offline,
};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::str::FromStr;
use std::sync::{Arc, Mutex, RwLock};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

pub const DEFAULT_RELAY_STATE_FILE: &str = "data/oarchat-push-relay-state.json";
pub const MIN_INTERNAL_ADMIN_SECRET_LEN: usize = 32;
pub const PUBKEY_INSTANCE_ID_PREFIX: &str = "inst_ed25519_";

const REGISTRATION_SIGNING_DOMAIN: &str = "oarchat-relay-register-v1";
const PUBKEY_ID_HASH_DOMAIN: &str = "oarchat-push-relay-instance-v1:";
const REGISTRATION_TIMESTAMP_SKEW_SECS: i64 = 300;
const MAX_REGISTER_SEEN_NONCES: usize = 20_000;

const MAX_UPSTREAM_ERROR_BODY_BYTES: usize = 8 * 1024;
const MAX_PUBLIC_BODY_BYTES: usize = 32 * 1024;
const MAX_REGISTER_BODY_BYTES: usize = 8 * 1024;
const MAX_INTERNAL_BODY_BYTES: usize = 8 * 1024;
const MAX_REVOCATION_REASON_BYTES: usize = 512;

const DEFAULT_MAX_REGISTERED_INSTANCES: usize = 50_000;
const DEFAULT_MAX_TRACKED_INSTANCES_PER_MONTH: usize = 50_000;
const DEFAULT_REGISTER_IP_MAX_PER_HOUR: u32 = 5;
const DEFAULT_REGISTER_IP_MAX_PER_MONTH: u64 = 10;
const DEFAULT_REGISTER_SUBNET_MAX_PER_HOUR: u32 = 10;
const DEFAULT_REGISTER_SUBNET_MAX_PER_MONTH: u64 = 25;
const REGISTER_IP_WINDOW_SECS: i64 = 3600;
const MAX_REGISTER_IP_WINDOWS: usize = 10_000;

// Disabled by default (`0`) so idle self-registered backends do not suffer permanent
// `401 relay_unauthorized` lockouts until clients implement automatic Ed25519 re-registration.
// Operators can opt in via `PUSH_RELAY_UNUSED_REGISTRATION_TTL_SECS` /
// `PUSH_RELAY_INACTIVE_REGISTRATION_TTL_SECS`.
const DEFAULT_UNUSED_REGISTRATION_TTL_SECS: u64 = 0;
const DEFAULT_INACTIVE_REGISTRATION_TTL_SECS: u64 = 0;
const MAX_REGISTRATION_TTL_SECS: u64 = 100 * 365 * 86_400;

const DEFAULT_INTERNAL_AUTH_MAX_FAILURES: u32 = 10;
const DEFAULT_INTERNAL_AUTH_FAIL_WINDOW_SECS: i64 = 900;
const MAX_INTERNAL_AUTH_FAIL_BUCKETS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpCidr {
    V4 { network: u32, prefix_len: u8 },
    V6 { network: u128, prefix_len: u8 },
}

fn normalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(v4) => IpAddr::V4(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
    }
}

impl IpCidr {
    pub fn contains(&self, ip: IpAddr) -> bool {
        match *self {
            Self::V4 {
                network,
                prefix_len,
            } => match normalize_ip(ip) {
                IpAddr::V4(v4) => {
                    if prefix_len == 0 {
                        true
                    } else {
                        let mask = !0u32 << (32 - prefix_len);
                        (u32::from(v4) & mask) == (network & mask)
                    }
                }
                IpAddr::V6(_) => false,
            },
            Self::V6 {
                network,
                prefix_len,
            } => {
                let v6 = match ip {
                    IpAddr::V6(v6) => v6,
                    IpAddr::V4(v4) => v4.to_ipv6_mapped(),
                };
                if prefix_len == 0 {
                    true
                } else {
                    let mask = !0u128 << (128 - prefix_len);
                    (u128::from(v6) & mask) == (network & mask)
                }
            }
        }
    }
}

impl FromStr for IpCidr {
    type Err = String;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("empty CIDR entry".into());
        }
        if let Some((ip_part, prefix_part)) = trimmed.split_once('/') {
            let ip: IpAddr = ip_part
                .trim()
                .parse()
                .map_err(|_| format!("invalid IP address in CIDR `{trimmed}`"))?;
            let prefix_len: u8 = prefix_part
                .trim()
                .parse()
                .map_err(|_| format!("invalid prefix length in CIDR `{trimmed}`"))?;
            match ip {
                IpAddr::V4(v4) => {
                    if prefix_len > 32 {
                        return Err(format!("IPv4 CIDR prefix length > 32 in `{trimmed}`"));
                    }
                    let mask = if prefix_len == 0 {
                        0
                    } else {
                        !0u32 << (32 - prefix_len)
                    };
                    Ok(Self::V4 {
                        network: u32::from(v4) & mask,
                        prefix_len,
                    })
                }
                IpAddr::V6(v6) => {
                    if prefix_len > 128 {
                        return Err(format!("IPv6 CIDR prefix length > 128 in `{trimmed}`"));
                    }
                    let mask = if prefix_len == 0 {
                        0
                    } else {
                        !0u128 << (128 - prefix_len)
                    };
                    Ok(Self::V6 {
                        network: u128::from(v6) & mask,
                        prefix_len,
                    })
                }
            }
        } else {
            let ip: IpAddr = trimmed
                .parse()
                .map_err(|_| format!("invalid IP/CIDR `{trimmed}`"))?;
            match normalize_ip(ip) {
                IpAddr::V4(v4) => Ok(Self::V4 {
                    network: u32::from(v4),
                    prefix_len: 32,
                }),
                IpAddr::V6(v6) => Ok(Self::V6 {
                    network: u128::from(v6),
                    prefix_len: 128,
                }),
            }
        }
    }
}

/// Parses a comma-separated list of IP addresses or CIDRs for `trusted_proxy_cidrs`.
pub fn parse_trusted_proxy_cidrs(raw: &str) -> Result<Vec<IpCidr>, String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let t = part.trim();
        if t.is_empty() {
            continue;
        }
        out.push(IpCidr::from_str(t)?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayPushPlatform {
    Apns,
    Fcm,
}

impl RelayPushPlatform {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Apns => "apns",
            Self::Fcm => "fcm",
        }
    }
}

/// Strictly ID-Only push relay request.
/// `deny_unknown_fields` guarantees callers can never smuggle message plaintext, sender names,
/// or preview snippets into the official relay.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayPushRequest {
    pub instance_id: String,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub message_id: Uuid,
    pub platform: RelayPushPlatform,
    pub device_token: String,
    #[serde(default)]
    pub device_env: Option<String>,
    #[serde(default)]
    pub badge: Option<u32>,
    #[serde(default)]
    pub license_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayPushResponse {
    pub accepted: bool,
    pub tier: String,
    pub used: u64,
    pub limit: u64,
    pub reset_at: DateTime<Utc>,
    #[serde(default)]
    pub license_revoked: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayErrorBody {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reset_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<String>,
    #[serde(default)]
    pub license_revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevokeJtiRequest {
    pub jti: Uuid,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RevokeJtiResponse {
    pub revoked: bool,
    pub jti: Uuid,
    pub total_revoked: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceUsageResponse {
    pub instance_id: String,
    pub month: String,
    pub used: u64,
    pub community_limit: u64,
    pub commercial_limit: u64,
    pub reset_at: DateTime<Utc>,
    pub last_tier: String,
    pub revoked_jti_count: usize,
}

#[derive(Debug, Clone)]
pub struct ForwardResult {
    pub provider_message_id: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ForwardError {
    InvalidDeviceToken(String),
    Upstream(String),
}

#[async_trait]
pub trait RelayForwarder: Send + Sync {
    async fn forward(&self, req: &RelayPushRequest) -> Result<ForwardResult, ForwardError>;
}

/// Default production/dry-run forwarder.
/// When optional upstream gateway webhook URLs (`upstream_apns_url` / `upstream_fcm_url`) are
/// configured, forwards strictly ID-Only JSON payloads (zero plaintext); otherwise fails closed
/// unless `allow_dry_run_noop` is explicitly enabled for local verification.
pub struct HttpWakeupForwarder {
    http: reqwest::Client,
    upstream_apns_url: Option<String>,
    upstream_fcm_url: Option<String>,
    upstream_bearer: Option<String>,
    allow_dry_run_noop: bool,
}

fn relay_canonicalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

fn relay_is_cloud_metadata_ip(ip: IpAddr) -> bool {
    match relay_canonicalize_ip(ip) {
        IpAddr::V4(v4) => matches!(
            v4.octets(),
            [169, 254, 169, 254]
                | [169, 254, 170, 2]
                | [169, 254, 169, 253]
                | [169, 254, 169, 123]
                | [100, 100, 100, 200]
                | [192, 0, 0, 192]
        ),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd00 && s[1] == 0x0ec2
        }
    }
}

fn relay_is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || a == 0
        || a >= 240
        || (a == 100 && (64..=127).contains(&b))
        || (a == 192 && b == 0 && c == 0)
        || (a == 192 && b == 88 && c == 99)
        || (a == 198 && matches!(b, 18 | 19)))
}

fn relay_is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return relay_is_public_ipv4(v4);
    }
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let s = ip.segments();
    if (s[0] & 0xe000) != 0x2000 {
        return false;
    }
    let is_special = s[0] == 0x2002
        || (s[0] == 0x2001 && (s[1] & 0xfe00) == 0x0000)
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x3fff && (s[1] & 0xf000) == 0x0000);
    !is_special
}

fn relay_ip_allowed(ip: IpAddr, allow_local_dev: bool) -> bool {
    if relay_is_cloud_metadata_ip(ip) {
        return false;
    }
    match ip {
        IpAddr::V4(v4) => relay_is_public_ipv4(v4) || (allow_local_dev && v4.is_loopback()),
        IpAddr::V6(v6) => {
            relay_is_public_ipv6(v6)
                || (allow_local_dev && relay_canonicalize_ip(IpAddr::V6(v6)).is_loopback())
        }
    }
}

fn relay_normalize_host(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn relay_is_cloud_metadata_hostname(host: &str) -> bool {
    let h = relay_normalize_host(host);
    matches!(
        h.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
            | "metadata.azure.internal"
            | "metadata.tencentyun.com"
            | "metadata.aliyun.com"
            | "metadata.nic.internal"
            | "metadata.packet.net"
            | "metadata.platformequinix.com"
    ) || h.ends_with(".metadata.google.internal")
        || h.ends_with(".metadata.goog")
        || h.ends_with(".metadata.azure.internal")
        || h.ends_with(".instance-data.ec2.internal")
        || (h.starts_with("metadata.") && h.ends_with(".internal"))
}

fn relay_hostname_allowed(host: &str, allow_local_dev: bool) -> bool {
    let h = relay_normalize_host(host);
    if h.is_empty() || relay_is_cloud_metadata_hostname(&h) {
        return false;
    }
    let is_local_name = h == "localhost" || h.ends_with(".localhost");
    if is_local_name {
        return allow_local_dev;
    }
    ![".local", ".internal", ".home.arpa"]
        .iter()
        .any(|suffix| h.ends_with(suffix))
}

pub fn validate_upstream_wakeup_url(
    raw_url: &str,
    allow_local_dev: bool,
) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(raw_url.trim())
        .map_err(|e| format!("invalid upstream wakeup URL `{raw_url}`: {e}"))?;
    match parsed.scheme() {
        "https" => {}
        "http" if allow_local_dev => {}
        other => {
            return Err(format!(
                "upstream wakeup URL scheme `{other}` is forbidden (https required)"
            ));
        }
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("upstream wakeup URL must not embed credentials".to_string());
    }
    let raw_host = parsed
        .host_str()
        .ok_or_else(|| "upstream wakeup URL is missing host".to_string())?;
    let trimmed = raw_host.trim();
    if trimmed.starts_with('[') || trimmed.ends_with(']') {
        let inner = trimmed
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or_else(|| format!("malformed bracketed host `{trimmed}`"))?;
        let ip = inner
            .parse::<IpAddr>()
            .map_err(|_| format!("malformed IPv6 literal `{trimmed}`"))?;
        if !relay_ip_allowed(ip, allow_local_dev) {
            return Err(format!(
                "blocked non-public upstream IP literal `{ip}` by SSRF policy"
            ));
        }
        return Ok(parsed);
    }
    if let Ok(ip) = trimmed.parse::<IpAddr>() {
        if !relay_ip_allowed(ip, allow_local_dev) {
            return Err(format!(
                "blocked non-public upstream IP literal `{ip}` by SSRF policy"
            ));
        }
        return Ok(parsed);
    }
    let host_norm = relay_normalize_host(trimmed);
    if trimmed.starts_with('.')
        || trimmed.ends_with("..")
        || host_norm.is_empty()
        || host_norm.split('.').any(str::is_empty)
    {
        return Err(format!("malformed upstream hostname `{trimmed}`"));
    }
    if !relay_hostname_allowed(&host_norm, allow_local_dev) {
        return Err(format!(
            "blocked internal upstream hostname `{host_norm}` by SSRF policy"
        ));
    }
    Ok(parsed)
}

struct RelaySsrfDnsResolver {
    allow_local_dev: bool,
}

impl reqwest::dns::Resolve for RelaySsrfDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let allow_local_dev = self.allow_local_dev;
        let host = name.as_str().to_string();
        Box::pin(async move {
            let trimmed = host.trim_matches(['[', ']']);
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                if !relay_ip_allowed(ip, allow_local_dev) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("blocked non-public upstream IP `{ip}` by SSRF policy"),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                let addrs: reqwest::dns::Addrs = Box::new(std::iter::once(SocketAddr::new(ip, 0)));
                return Ok(addrs);
            }
            if !relay_hostname_allowed(trimmed, allow_local_dev) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("blocked internal upstream hostname `{trimmed}` by SSRF policy"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let resolved = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                tokio::net::lookup_host((trimmed, 0)),
            )
            .await
            .map_err(|_| {
                Box::new(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("DNS resolution timed out for `{trimmed}`"),
                )) as Box<dyn std::error::Error + Send + Sync>
            })?
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let mut safe_addrs = Vec::new();
            for addr in resolved {
                if !relay_ip_allowed(addr.ip(), allow_local_dev) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "blocked resolved non-public upstream IP `{}` for `{trimmed}` by SSRF policy",
                            addr.ip()
                        ),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                safe_addrs.push(addr);
            }
            if safe_addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("DNS returned no addresses for `{trimmed}`"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let addrs: reqwest::dns::Addrs = Box::new(safe_addrs.into_iter());
            Ok(addrs)
        })
    }
}

impl HttpWakeupForwarder {
    pub fn new(
        upstream_apns_url: Option<String>,
        upstream_fcm_url: Option<String>,
        upstream_bearer: Option<String>,
    ) -> Self {
        Self::new_with_dry_run(upstream_apns_url, upstream_fcm_url, upstream_bearer, false)
    }

    pub fn new_with_dry_run(
        upstream_apns_url: Option<String>,
        upstream_fcm_url: Option<String>,
        upstream_bearer: Option<String>,
        allow_dry_run_noop: bool,
    ) -> Self {
        Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(3))
                .timeout(std::time::Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(RelaySsrfDnsResolver {
                    allow_local_dev: allow_dry_run_noop,
                }))
                .build()
                .expect("reqwest client build"),
            upstream_apns_url: upstream_apns_url.filter(|s| !s.trim().is_empty()),
            upstream_fcm_url: upstream_fcm_url.filter(|s| !s.trim().is_empty()),
            upstream_bearer: upstream_bearer.filter(|s| !s.trim().is_empty()),
            allow_dry_run_noop,
        }
    }
}

#[async_trait]
impl RelayForwarder for HttpWakeupForwarder {
    async fn forward(&self, req: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
        let target = match req.platform {
            RelayPushPlatform::Apns => self.upstream_apns_url.as_deref(),
            RelayPushPlatform::Fcm => self.upstream_fcm_url.as_deref(),
        };
        let Some(url) = target else {
            if self.allow_dry_run_noop {
                return Ok(ForwardResult {
                    provider_message_id: Some(format!("relay-dryrun-{}", Uuid::new_v4())),
                });
            }
            return Err(ForwardError::Upstream(format!(
                "upstream {} wakeup gateway is not configured (set PUSH_RELAY_UPSTREAM_{}_URL or PUSH_RELAY_ALLOW_DRY_RUN=true for local dev)",
                req.platform.as_str(),
                req.platform.as_str().to_ascii_uppercase(),
            )));
        };

        let validated_url = validate_upstream_wakeup_url(url, self.allow_dry_run_noop)
            .map_err(ForwardError::Upstream)?;

        let payload = serde_json::json!({
            "type": "oarchat.wake",
            "id_only": true,
            "platform": req.platform.as_str(),
            "device_token": req.device_token,
            "device_env": req.device_env.as_deref().unwrap_or("production"),
            "workspace_id": req.workspace_id,
            "channel_id": req.channel_id,
            "message_id": req.message_id,
            "badge": req.badge.unwrap_or(1),
        });
        let mut builder = self.http.post(validated_url).json(&payload);
        if let Some(bearer) = self.upstream_bearer.as_deref() {
            builder = builder.bearer_auth(bearer);
        }
        let resp = builder
            .send()
            .await
            .map_err(|e| ForwardError::Upstream(format!("upstream push error: {e}")))?;
        let status = resp.status();
        if status.is_success() {
            Ok(ForwardResult {
                provider_message_id: Some(format!("upstream-{}", Uuid::new_v4())),
            })
        } else if status == StatusCode::GONE || status == StatusCode::NOT_FOUND {
            Err(ForwardError::InvalidDeviceToken(format!(
                "upstream returned {status}"
            )))
        } else {
            let mut buf = Vec::new();
            let mut resp = resp;
            while let Ok(Some(chunk)) = resp.chunk().await {
                let remaining = MAX_UPSTREAM_ERROR_BODY_BYTES.saturating_sub(buf.len());
                if remaining == 0 {
                    break;
                }
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if buf.len() >= MAX_UPSTREAM_ERROR_BODY_BYTES {
                    break;
                }
            }
            let body = String::from_utf8_lossy(&buf);
            Err(ForwardError::Upstream(format!(
                "upstream returned {status}: {}",
                body.trim()
            )))
        }
    }
}

pub trait RelayClock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

pub struct SystemRelayClock;

impl RelayClock for SystemRelayClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub license_public_key: [u8; 32],
    pub internal_admin_secret: String,
    pub shared_instance_secret: Option<String>,
    pub instance_secrets: HashMap<String, String>,
    /// Require authenticated instance credentials on `POST /v1/relay/push`. Defaults to `true`.
    pub require_instance_auth: bool,
    pub community_monthly_limit: u64,
    pub commercial_monthly_limit: u64,
    /// Shared monthly community push cap per client IP for unauthenticated/self-registered
    /// community instances. Defaults to `community_monthly_limit` when `None`.
    pub community_ip_monthly_limit: Option<u64>,
    /// Shared monthly community push cap per client subnet (`/24` IPv4, `/48` IPv6) for
    /// unauthenticated/self-registered community instances. Defaults to `2 * community_monthly_limit`.
    pub community_subnet_monthly_limit: Option<u64>,
    pub state_file: Option<PathBuf>,
    /// Enforced by `RelayState::try_new`: refuses to start without durable `state_file`.
    pub require_durable_state: bool,
    pub max_registered_instances: usize,
    pub max_tracked_instances_per_month: usize,
    pub register_ip_max_per_hour: u32,
    pub register_ip_max_per_month: u64,
    pub register_subnet_max_per_hour: u32,
    pub register_subnet_max_per_month: u64,
    /// Optional operator enrollment secret for registering arbitrary `instance_id`s.
    pub registration_enrollment_secret: Option<String>,
    /// Require an explicit operator enrollment credential (`registration_enrollment_secret`
    /// or `shared_instance_secret`) for `POST /v1/relay/register`, disabling commercial
    /// `.oar-license` auto-enrollment, Ed25519 self-registration, and bare TOFU. Defaults to `false`.
    pub require_enrollment_secret: bool,
    /// Allow Ed25519 self-certifying PoP registration (`inst_ed25519_<sha256(pk)>`). Defaults to `true`.
    pub allow_pubkey_self_registration: bool,
    /// Allow legacy bare unauthenticated TOFU registration without PoP or enrollment secret.
    /// Defaults to `false` (fail closed against `instance_id` squatting).
    pub allow_unverified_tofu: bool,
    /// Evict self-registered instances that have never pushed after this TTL (seconds). `0` disables.
    pub unused_registration_ttl_secs: u64,
    /// Evict self-registered instances inactive for longer than this TTL (seconds). `0` disables.
    pub inactive_registration_ttl_secs: u64,
    /// Only peers matching an explicit CIDR in this allow-list may supply forwarded IP headers.
    /// Empty by default (trust NO proxy headers unless explicitly configured).
    pub trusted_proxy_cidrs: Vec<IpCidr>,
    /// Optional header name to read from trusted proxy peers (e.g. `cf-connecting-ip`).
    pub trusted_forwarded_header: Option<String>,
    /// Max failed auth attempts per IP per window across all `/internal/v1/*` routes.
    pub internal_auth_max_failures_per_window: u32,
    /// Sliding lockout window (seconds) for `/internal/v1/*` failed auth attempts.
    pub internal_auth_fail_window_secs: i64,
}

impl RelayConfig {
    pub fn with_defaults(license_public_key: [u8; 32], internal_admin_secret: String) -> Self {
        Self {
            license_public_key,
            internal_admin_secret,
            shared_instance_secret: None,
            instance_secrets: HashMap::new(),
            require_instance_auth: true,
            community_monthly_limit: COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT,
            commercial_monthly_limit: COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT,
            community_ip_monthly_limit: None,
            community_subnet_monthly_limit: None,
            state_file: None,
            require_durable_state: true,
            max_registered_instances: DEFAULT_MAX_REGISTERED_INSTANCES,
            max_tracked_instances_per_month: DEFAULT_MAX_TRACKED_INSTANCES_PER_MONTH,
            register_ip_max_per_hour: DEFAULT_REGISTER_IP_MAX_PER_HOUR,
            register_ip_max_per_month: DEFAULT_REGISTER_IP_MAX_PER_MONTH,
            register_subnet_max_per_hour: DEFAULT_REGISTER_SUBNET_MAX_PER_HOUR,
            register_subnet_max_per_month: DEFAULT_REGISTER_SUBNET_MAX_PER_MONTH,
            registration_enrollment_secret: None,
            require_enrollment_secret: false,
            allow_pubkey_self_registration: true,
            allow_unverified_tofu: false,
            unused_registration_ttl_secs: DEFAULT_UNUSED_REGISTRATION_TTL_SECS,
            inactive_registration_ttl_secs: DEFAULT_INACTIVE_REGISTRATION_TTL_SECS,
            trusted_proxy_cidrs: Vec::new(),
            trusted_forwarded_header: None,
            internal_auth_max_failures_per_window: DEFAULT_INTERNAL_AUTH_MAX_FAILURES,
            internal_auth_fail_window_secs: DEFAULT_INTERNAL_AUTH_FAIL_WINDOW_SECS,
        }
    }

    /// Creates a fail-closed production configuration bound to a durable `state_file`.
    pub fn with_durable_defaults(
        license_public_key: [u8; 32],
        internal_admin_secret: String,
        state_file: PathBuf,
    ) -> Self {
        let mut cfg = Self::with_defaults(license_public_key, internal_admin_secret);
        cfg.state_file = Some(state_file);
        cfg.require_durable_state = true;
        cfg
    }

    pub fn effective_community_ip_monthly_limit(&self) -> u64 {
        self.community_ip_monthly_limit
            .unwrap_or(self.community_monthly_limit)
    }

    pub fn effective_community_subnet_monthly_limit(&self) -> u64 {
        self.community_subnet_monthly_limit
            .unwrap_or_else(|| self.community_monthly_limit.saturating_mul(2))
    }
}

/// Validates that an internal admin/enrollment secret meets minimum entropy and length (>= 32 chars).
pub fn validate_internal_admin_secret(secret: &str) -> Result<(), String> {
    let trimmed = secret.trim();
    if trimmed.len() < MIN_INTERNAL_ADMIN_SECRET_LEN {
        return Err(format!(
            "secret must be at least {MIN_INTERNAL_ADMIN_SECRET_LEN} characters (got {})",
            trimmed.len()
        ));
    }
    if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
        return Err("secret must not contain whitespace".into());
    }
    let distinct: HashSet<u8> = trimmed.bytes().collect();
    if distinct.len() < 6 {
        return Err("secret has insufficient character diversity (weak/repetitive value)".into());
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("changeme")
        || lower.contains("replace-me")
        || lower.contains("replace_me")
        || lower.starts_with("example")
    {
        return Err("secret appears to be a placeholder value".into());
    }
    Ok(())
}

fn parse_env_bool(raw: Option<&str>, default: bool) -> Result<bool, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(v) => match v.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(true),
            "0" | "false" | "no" => Ok(false),
            other => Err(format!("invalid boolean env value `{other}`")),
        },
    }
}

fn parse_env_ttl_secs(raw: Option<&str>, default: u64, var_name: &str) -> Result<u64, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(default),
        Some(v) => {
            let secs = v.parse::<u64>().map_err(|_| {
                format!("invalid {var_name} value `{v}` (expected non-negative integer seconds)")
            })?;
            if secs > MAX_REGISTRATION_TTL_SECS {
                return Err(format!(
                    "invalid {var_name} value `{v}` (exceeds maximum {MAX_REGISTRATION_TTL_SECS} seconds)"
                ));
            }
            Ok(secs)
        }
    }
}

/// Loads and validates `RelayConfig` from process environment variables (fail-closed startup).
pub fn build_config_from_env() -> Result<RelayConfig, String> {
    build_config_from_env_map(|key| std::env::var(key).ok())
}

/// Testable environment loader for service startup validation (`C-1-g012`, `X-5e0eb11458`,
/// `F-f612f50bc5`, `F-dfabacbf4f`, `F-1ca25eb70b`).
pub fn build_config_from_env_map<F>(get_env: F) -> Result<RelayConfig, String>
where
    F: Fn(&str) -> Option<String>,
{
    let non_empty = |k: &str| {
        get_env(k)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };

    let relay_env = non_empty("PUSH_RELAY_ENV")
        .or_else(|| non_empty("APP_ENV"))
        .unwrap_or_else(|| "production".to_string());
    if !matches!(
        relay_env.as_str(),
        "production" | "staging" | "development" | "test"
    ) {
        return Err(format!(
            "invalid PUSH_RELAY_ENV/APP_ENV `{relay_env}` (expected production, staging, development, or test)"
        ));
    }
    let is_deployed = matches!(relay_env.as_str(), "production" | "staging");
    let is_test = relay_env == "test";

    let pub_b64 = non_empty("OARCHAT_LICENSE_PUBLIC_KEY")
        .unwrap_or_else(|| DEFAULT_OFFICIAL_PUBLIC_KEY_B64.to_string());
    let license_public_key = parse_public_key_bytes(&pub_b64)
        .map_err(|e| format!("invalid OARCHAT_LICENSE_PUBLIC_KEY: {e}"))?;

    let disable_internal_api = parse_env_bool(
        non_empty("PUSH_RELAY_DISABLE_INTERNAL_API").as_deref(),
        false,
    )?;
    let internal_admin_secret = non_empty("PUSH_RELAY_INTERNAL_SECRET").unwrap_or_default();
    if !is_test {
        if !internal_admin_secret.is_empty() {
            validate_internal_admin_secret(&internal_admin_secret)
                .map_err(|e| format!("invalid PUSH_RELAY_INTERNAL_SECRET: {e}"))?;
        } else if is_deployed && !disable_internal_api {
            return Err(
                "PUSH_RELAY_INTERNAL_SECRET is required (>= 32 chars) in production/staging unless PUSH_RELAY_DISABLE_INTERNAL_API=true"
                    .into(),
            );
        }
    }

    let enrollment_secret = non_empty("PUSH_RELAY_ENROLLMENT_SECRET");
    if !is_test && let Some(ref sec) = enrollment_secret {
        validate_internal_admin_secret(sec)
            .map_err(|e| format!("invalid PUSH_RELAY_ENROLLMENT_SECRET: {e}"))?;
    }

    let shared_instance_secret = non_empty("PUSH_RELAY_SHARED_SECRET");
    if !is_test
        && let Some(ref sec) = shared_instance_secret
        && sec.len() < MIN_INTERNAL_ADMIN_SECRET_LEN
    {
        tracing::warn!(
            len = sec.len(),
            "PUSH_RELAY_SHARED_SECRET is shorter than 32 characters; rotate to a strong random secret"
        );
    }

    let mut cfg = RelayConfig::with_defaults(
        license_public_key,
        if disable_internal_api {
            String::new()
        } else {
            internal_admin_secret
        },
    );

    cfg.require_instance_auth = parse_env_bool(
        non_empty("PUSH_RELAY_REQUIRE_INSTANCE_AUTH").as_deref(),
        true,
    )?;
    if is_deployed && !cfg.require_instance_auth {
        return Err(
            "PUSH_RELAY_REQUIRE_INSTANCE_AUTH=false is forbidden in production/staging".into(),
        );
    }

    cfg.shared_instance_secret = shared_instance_secret;
    cfg.registration_enrollment_secret = enrollment_secret;

    let require_enrollment_secret = parse_env_bool(
        non_empty("PUSH_RELAY_REQUIRE_ENROLLMENT_SECRET").as_deref(),
        false,
    )?;
    cfg.require_enrollment_secret = require_enrollment_secret;
    cfg.allow_pubkey_self_registration = parse_env_bool(
        non_empty("PUSH_RELAY_ALLOW_PUBKEY_SELF_REGISTRATION").as_deref(),
        !require_enrollment_secret,
    )?;
    if require_enrollment_secret {
        cfg.allow_pubkey_self_registration = false;
        if cfg.registration_enrollment_secret.is_none() && cfg.shared_instance_secret.is_none() {
            return Err(
                "PUSH_RELAY_REQUIRE_ENROLLMENT_SECRET=true requires PUSH_RELAY_ENROLLMENT_SECRET or PUSH_RELAY_SHARED_SECRET"
                    .into(),
            );
        }
    }

    cfg.allow_unverified_tofu = parse_env_bool(
        non_empty("PUSH_RELAY_ALLOW_UNVERIFIED_TOFU").as_deref(),
        false,
    )?;
    if is_deployed && cfg.allow_unverified_tofu {
        return Err(
            "PUSH_RELAY_ALLOW_UNVERIFIED_TOFU=true is forbidden in production/staging".into(),
        );
    }
    if require_enrollment_secret && cfg.allow_unverified_tofu {
        return Err(
            "PUSH_RELAY_ALLOW_UNVERIFIED_TOFU=true is forbidden when PUSH_RELAY_REQUIRE_ENROLLMENT_SECRET=true"
                .into(),
        );
    }

    cfg.unused_registration_ttl_secs = parse_env_ttl_secs(
        non_empty("PUSH_RELAY_UNUSED_REGISTRATION_TTL_SECS").as_deref(),
        DEFAULT_UNUSED_REGISTRATION_TTL_SECS,
        "PUSH_RELAY_UNUSED_REGISTRATION_TTL_SECS",
    )?;
    cfg.inactive_registration_ttl_secs = parse_env_ttl_secs(
        non_empty("PUSH_RELAY_INACTIVE_REGISTRATION_TTL_SECS").as_deref(),
        DEFAULT_INACTIVE_REGISTRATION_TTL_SECS,
        "PUSH_RELAY_INACTIVE_REGISTRATION_TTL_SECS",
    )?;

    if let Some(raw_cidrs) = non_empty("PUSH_RELAY_TRUSTED_PROXY_CIDRS") {
        cfg.trusted_proxy_cidrs = parse_trusted_proxy_cidrs(&raw_cidrs)
            .map_err(|e| format!("invalid PUSH_RELAY_TRUSTED_PROXY_CIDRS: {e}"))?;
    }
    cfg.trusted_forwarded_header =
        non_empty("PUSH_RELAY_TRUST_FORWARDED_HEADER").map(|s| s.to_ascii_lowercase());
    if cfg.trusted_forwarded_header.is_some() && cfg.trusted_proxy_cidrs.is_empty() {
        return Err(
            "PUSH_RELAY_TRUST_FORWARDED_HEADER requires PUSH_RELAY_TRUSTED_PROXY_CIDRS to be configured"
                .into(),
        );
    }

    let allow_volatile = parse_env_bool(
        non_empty("PUSH_RELAY_ALLOW_VOLATILE_STATE").as_deref(),
        false,
    )?;
    if let Some(path) = non_empty("PUSH_RELAY_STATE_FILE") {
        cfg.state_file = Some(PathBuf::from(path));
        cfg.require_durable_state = true;
    } else if let Some(dir) = non_empty("PUSH_RELAY_STATE_DIR") {
        cfg.state_file = Some(PathBuf::from(dir).join("relay-state.json"));
        cfg.require_durable_state = true;
    } else if allow_volatile {
        if is_deployed {
            return Err(
                "PUSH_RELAY_ALLOW_VOLATILE_STATE=true is forbidden in production/staging; set PUSH_RELAY_STATE_FILE or PUSH_RELAY_STATE_DIR"
                    .into(),
            );
        }
        cfg.state_file = None;
        cfg.require_durable_state = false;
    } else {
        cfg.state_file = Some(PathBuf::from(DEFAULT_RELAY_STATE_FILE));
        cfg.require_durable_state = true;
    }

    Ok(cfg)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrollmentKind {
    /// Registered via operator enrollment secret, pre-provisioned HMAC, or bound commercial license.
    Enrolled,
    /// Self-registered via Ed25519 proof-of-possession bound to `inst_ed25519_<sha256(pk)>`.
    PubkeyBound,
    /// Legacy bare TOFU registration (disabled by default; loaded for migration compatibility).
    #[default]
    LegacyTofu,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RegisteredInstanceRecord {
    token_hash: String,
    #[serde(default)]
    enrollment_kind: EnrollmentKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    public_key_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registered_ip: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registered_subnet: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    registered_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_push_at: Option<DateTime<Utc>>,
}

#[derive(Default)]
struct RelayStore {
    /// `(bucket_key, YYYY-MM)` -> monthly count.
    /// Internal buckets contain `:` (`lic:<jti>`, `cip:<ip>`, `csub:<subnet>`, `regip:<ip>`, `regsub:<subnet>`).
    usage: HashMap<(String, String), u64>,
    last_tier: HashMap<String, String>,
    revoked_jtis: HashSet<Uuid>,
    revocation_reasons: HashMap<Uuid, String>,
    /// Registered instance credentials + enrollment/origin metadata.
    registered_instances: HashMap<String, RegisteredInstanceRecord>,
    /// In-memory per-IP hourly registration rate-limit windows: `ip` -> `(window_start, count)`
    register_ip_windows: HashMap<String, (DateTime<Utc>, u32)>,
    /// In-memory per-subnet hourly registration rate-limit windows: `subnet` -> `(window_start, count)`
    register_subnet_windows: HashMap<String, (DateTime<Utc>, u32)>,
    /// Short-lived replay cache for Ed25519 PoP registration nonces: `sha256(id:nonce)` -> `seen_at`
    register_seen_nonces: HashMap<String, DateTime<Utc>>,
    /// In-memory per-IP failed-authentication windows for `/internal/v1/*`: `ip` -> `(window_start, failures)`
    internal_auth_failures: HashMap<String, (DateTime<Utc>, u32)>,
}

#[derive(Debug, Serialize, Deserialize)]
struct PersistedUsageEntry {
    instance_id: String,
    month: String,
    count: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedRelayState {
    #[serde(default)]
    usage: Vec<PersistedUsageEntry>,
    #[serde(default)]
    last_tier: HashMap<String, String>,
    #[serde(default)]
    revoked_jtis: Vec<Uuid>,
    #[serde(default)]
    revocation_reasons: HashMap<Uuid, String>,
    /// Legacy v1 map retained for seamless read-upgrade of older state files.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    registered_instance_token_hashes: HashMap<String, String>,
    /// v2 registered instance map with enrollment metadata and expiry timestamps.
    #[serde(default)]
    registered_instances: HashMap<String, RegisteredInstanceRecord>,
}

fn is_internal_usage_bucket(key: &str) -> bool {
    key.contains(':')
}

fn prev_utc_month_key(now: DateTime<Utc>) -> String {
    let (year, month) = if now.month() == 1 {
        (now.year() - 1, 12)
    } else {
        (now.year(), now.month() - 1)
    };
    format!("{year:04}-{month:02}")
}

fn prune_old_months(store: &mut RelayStore, now: DateTime<Utc>) {
    let min_keep = prev_utc_month_key(now);
    store
        .usage
        .retain(|(_, month), _| month.as_str() >= min_keep.as_str());
    let active_instances: HashSet<&str> = store
        .usage
        .keys()
        .filter(|(inst, _)| !is_internal_usage_bucket(inst))
        .map(|(inst, _)| inst.as_str())
        .collect();
    store
        .last_tier
        .retain(|inst, _| active_instances.contains(inst.as_str()));
}

fn prune_stale_registrations(store: &mut RelayStore, config: &RelayConfig, now: DateTime<Utc>) {
    let unused_cutoff = (config.unused_registration_ttl_secs > 0).then(|| {
        now - ChronoDuration::seconds(
            config
                .unused_registration_ttl_secs
                .min(MAX_REGISTRATION_TTL_SECS) as i64,
        )
    });
    let inactive_cutoff = (config.inactive_registration_ttl_secs > 0).then(|| {
        now - ChronoDuration::seconds(
            config
                .inactive_registration_ttl_secs
                .min(MAX_REGISTRATION_TTL_SECS) as i64,
        )
    });
    if unused_cutoff.is_none() && inactive_cutoff.is_none() {
        return;
    }
    store.registered_instances.retain(|_, rec| {
        if rec.enrollment_kind == EnrollmentKind::Enrolled {
            return true;
        }
        match rec.last_push_at {
            None => match (unused_cutoff, rec.registered_at) {
                (Some(cutoff), Some(reg_at)) => reg_at > cutoff,
                _ => true,
            },
            Some(last_push) => match inactive_cutoff {
                Some(cutoff) => last_push > cutoff,
                None => true,
            },
        }
    });
}

fn load_store_from_file_strict(path: &FsPath) -> Result<RelayStore, String> {
    if !path.exists() {
        return Ok(RelayStore::default());
    }
    let bytes = std::fs::read(path).map_err(|err| {
        format!(
            "failed to read push relay state file `{}`: {err}",
            path.display()
        )
    })?;
    let parsed: PersistedRelayState = serde_json::from_slice(&bytes).map_err(|err| {
        format!(
            "failed to parse push relay state file `{}` (refusing to start with empty revocation set): {err}",
            path.display()
        )
    })?;
    let mut registered_instances = parsed.registered_instances;
    for (inst_id, token_hash) in parsed.registered_instance_token_hashes {
        registered_instances
            .entry(inst_id)
            .or_insert_with(|| RegisteredInstanceRecord {
                token_hash,
                enrollment_kind: EnrollmentKind::LegacyTofu,
                public_key_b64: None,
                registered_ip: None,
                registered_subnet: None,
                registered_at: None,
                last_push_at: None,
            });
    }
    let mut store = RelayStore {
        usage: HashMap::with_capacity(parsed.usage.len()),
        last_tier: parsed.last_tier,
        revoked_jtis: parsed.revoked_jtis.into_iter().collect(),
        revocation_reasons: parsed.revocation_reasons,
        registered_instances,
        register_ip_windows: HashMap::new(),
        register_subnet_windows: HashMap::new(),
        register_seen_nonces: HashMap::new(),
        internal_auth_failures: HashMap::new(),
    };
    for entry in parsed.usage {
        store
            .usage
            .insert((entry.instance_id, entry.month), entry.count);
    }
    Ok(store)
}

fn create_private_file(path: &FsPath) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

fn write_state_atomic(path: &FsPath, snapshot: &PersistedRelayState) -> std::io::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let payload = serde_json::to_vec(snapshot)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("relay-state.json");
    let tmp_path = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{}",
        std::process::id(),
        Uuid::new_v4()
    ));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = create_private_file(&tmp_path)?;
        f.write_all(&payload)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Ok(dir) = std::fs::File::open(parent)
    {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[derive(Clone)]
pub struct RelayState {
    pub config: Arc<RelayConfig>,
    store: Arc<RwLock<RelayStore>>,
    persist_lock: Arc<Mutex<()>>,
    forwarder: Arc<dyn RelayForwarder>,
    clock: Arc<dyn RelayClock>,
}

impl RelayState {
    /// Strict constructor for deployed/production services (`X-5e0eb11458`).
    /// Refuses to start if durable persistence is required and `state_file` is missing,
    /// corrupt, unreadable, or unwritable.
    pub fn try_new(
        config: RelayConfig,
        forwarder: Arc<dyn RelayForwarder>,
        clock: Arc<dyn RelayClock>,
    ) -> Result<Self, String> {
        if config.require_durable_state && config.state_file.is_none() {
            return Err(
                "durable state_file is required when require_durable_state is enabled".into(),
            );
        }
        let mut initial = match config.state_file.as_deref() {
            Some(path) => load_store_from_file_strict(path)?,
            None => {
                tracing::warn!(
                    "RelayState::try_new started in volatile mode (state_file=None); revoked JTIs will NOT persist across restarts"
                );
                RelayStore::default()
            }
        };
        let now = clock.now();
        prune_old_months(&mut initial, now);
        prune_stale_registrations(&mut initial, &config, now);
        let state = Self {
            config: Arc::new(config),
            store: Arc::new(RwLock::new(initial)),
            persist_lock: Arc::new(Mutex::new(())),
            forwarder,
            clock,
        };
        if let Some(ref path) = state.config.state_file {
            state.persist_sync_to(path).map_err(|err| {
                format!(
                    "push relay durable state file `{}` is not writable: {err}",
                    path.display()
                )
            })?;
        }
        Ok(state)
    }

    /// Embedded/test-friendly constructor. Fails closed (panics) if an explicit `state_file`
    /// exists and is corrupt/unreadable; logs a warning when running without `state_file`.
    pub fn new(
        config: RelayConfig,
        forwarder: Arc<dyn RelayForwarder>,
        clock: Arc<dyn RelayClock>,
    ) -> Self {
        let mut initial = match config.state_file.as_deref() {
            Some(path) => load_store_from_file_strict(path)
                .unwrap_or_else(|err| panic!("push relay state load failed: {err}")),
            None => {
                tracing::warn!(
                    "RelayState::new started without state_file; revoked JTIs will NOT persist across restarts — configure state_file and use RelayState::try_new in production"
                );
                RelayStore::default()
            }
        };
        let now = clock.now();
        prune_old_months(&mut initial, now);
        prune_stale_registrations(&mut initial, &config, now);
        Self {
            config: Arc::new(config),
            store: Arc::new(RwLock::new(initial)),
            persist_lock: Arc::new(Mutex::new(())),
            forwarder,
            clock,
        }
    }

    fn snapshot_store_locked(
        store: &mut RelayStore,
        config: &RelayConfig,
        now: DateTime<Utc>,
    ) -> PersistedRelayState {
        prune_old_months(store, now);
        prune_stale_registrations(store, config, now);
        let mut usage: Vec<PersistedUsageEntry> = store
            .usage
            .iter()
            .map(|((instance_id, month), &count)| PersistedUsageEntry {
                instance_id: instance_id.clone(),
                month: month.clone(),
                count,
            })
            .collect();
        usage.sort_by(|a, b| {
            a.instance_id
                .cmp(&b.instance_id)
                .then_with(|| a.month.cmp(&b.month))
        });
        let mut revoked_jtis: Vec<Uuid> = store.revoked_jtis.iter().copied().collect();
        revoked_jtis.sort();
        PersistedRelayState {
            usage,
            last_tier: store.last_tier.clone(),
            revoked_jtis,
            revocation_reasons: store.revocation_reasons.clone(),
            registered_instance_token_hashes: HashMap::new(),
            registered_instances: store.registered_instances.clone(),
        }
    }

    fn build_persist_snapshot(&self) -> PersistedRelayState {
        let mut guard = self.store.write().expect("relay store lock");
        let now = self.clock.now();
        Self::snapshot_store_locked(&mut guard, &self.config, now)
    }

    /// Atomically checks nonce/monthly-cap/duplicate/capacity invariants, inserts the new
    /// registration, snapshots and writes `state_file` (when configured), and rolls back on
    /// persistence failure — all under `persist_lock` so HTTP cancellation or concurrent
    /// persists can never leak or flush a failed registration (#59).
    #[allow(clippy::too_many_arguments)]
    fn commit_registration_blocking(
        &self,
        instance_id: &str,
        proof: RegistrationProof,
        client_ip: &str,
        client_subnet: &str,
        month: &str,
        now: DateTime<Utc>,
        month_reset_at: DateTime<Utc>,
    ) -> Result<String, Box<(StatusCode, RelayErrorBody)>> {
        let reg_ip_bucket = (format!("regip:{client_ip}"), month.to_string());
        let reg_sub_bucket = (format!("regsub:{client_subnet}"), month.to_string());
        let _io_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());

        let (auth_token, incremented_monthly_reg, snapshot_opt) = {
            let mut store = self.store.write().expect("relay store lock");
            prune_stale_registrations(&mut store, &self.config, now);

            // Enforce nonce replay protection atomically under write lock.
            if let RegistrationProof::PubkeyBound { ref nonce_key, .. } = proof {
                let nonce_cutoff =
                    now - ChronoDuration::seconds(REGISTRATION_TIMESTAMP_SKEW_SECS * 2);
                store
                    .register_seen_nonces
                    .retain(|_, seen_at| *seen_at > nonce_cutoff);
                if store.register_seen_nonces.contains_key(nonce_key) {
                    return Err(Box::new((
                        StatusCode::UNAUTHORIZED,
                        RelayErrorBody {
                            code: "registration_nonce_replayed".into(),
                            message: "Registration proof nonce has already been used".into(),
                            used: None,
                            limit: None,
                            reset_at: None,
                            tier: None,
                            license_revoked: false,
                        },
                    )));
                }
            }

            // Re-check monthly registration caps atomically to prevent concurrent TOCTOU races.
            if !matches!(proof, RegistrationProof::Enrolled) {
                let reg_ip_cur = *store.usage.get(&reg_ip_bucket).unwrap_or(&0);
                if reg_ip_cur >= self.config.register_ip_max_per_month.max(1) {
                    return Err(Box::new((
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorBody {
                            code: "relay_register_monthly_limit_reached".into(),
                            message: "Monthly instance registration limit reached for this IP"
                                .into(),
                            used: Some(reg_ip_cur),
                            limit: Some(self.config.register_ip_max_per_month.max(1)),
                            reset_at: Some(month_reset_at),
                            tier: None,
                            license_revoked: false,
                        },
                    )));
                }
                let reg_sub_cur = *store.usage.get(&reg_sub_bucket).unwrap_or(&0);
                if reg_sub_cur >= self.config.register_subnet_max_per_month.max(1) {
                    return Err(Box::new((
                        StatusCode::TOO_MANY_REQUESTS,
                        RelayErrorBody {
                            code: "relay_register_monthly_limit_reached".into(),
                            message: "Monthly instance registration limit reached for this network"
                                .into(),
                            used: Some(reg_sub_cur),
                            limit: Some(self.config.register_subnet_max_per_month.max(1)),
                            reset_at: Some(month_reset_at),
                            tier: None,
                            license_revoked: false,
                        },
                    )));
                }
            }

            // Reject re-registration for any already-claimed or pre-provisioned instance_id
            // (checked case-insensitively to prevent ASCII case-variant squatting/quota splitting).
            if store.registered_instances.contains_key(instance_id)
                || self.config.instance_secrets.contains_key(instance_id)
                || store
                    .registered_instances
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case(instance_id))
                || self
                    .config
                    .instance_secrets
                    .keys()
                    .any(|k| k.eq_ignore_ascii_case(instance_id))
            {
                return Err(Box::new((
                    StatusCode::CONFLICT,
                    RelayErrorBody {
                        code: "instance_already_registered".into(),
                        message: "instance_id is already registered".into(),
                        used: None,
                        limit: None,
                        reset_at: None,
                        tier: None,
                        license_revoked: false,
                    },
                )));
            }
            if store.registered_instances.len() >= self.config.max_registered_instances {
                return Err(Box::new((
                    StatusCode::SERVICE_UNAVAILABLE,
                    RelayErrorBody {
                        code: "relay_registration_capacity_reached".into(),
                        message: "Push relay instance registration capacity reached".into(),
                        used: None,
                        limit: Some(self.config.max_registered_instances as u64),
                        reset_at: None,
                        tier: None,
                        license_revoked: false,
                    },
                )));
            }

            if let RegistrationProof::PubkeyBound { ref nonce_key, .. } = proof {
                if store.register_seen_nonces.len() >= MAX_REGISTER_SEEN_NONCES
                    && let Some(oldest) = store
                        .register_seen_nonces
                        .iter()
                        .min_by_key(|(_, seen)| *seen)
                        .map(|(k, _)| k.clone())
                {
                    store.register_seen_nonces.remove(&oldest);
                }
                store.register_seen_nonces.insert(nonce_key.clone(), now);
            }

            let tok = generate_instance_auth_token();
            let tok_hash = sha256_hex(&tok);
            let (enrollment_kind, public_key_b64, inc_monthly) = match proof {
                RegistrationProof::Enrolled => (EnrollmentKind::Enrolled, None, false),
                RegistrationProof::PubkeyBound { public_key_b64, .. } => {
                    (EnrollmentKind::PubkeyBound, Some(public_key_b64), true)
                }
                RegistrationProof::LegacyTofu => (EnrollmentKind::LegacyTofu, None, true),
            };
            store.registered_instances.insert(
                instance_id.to_string(),
                RegisteredInstanceRecord {
                    token_hash: tok_hash,
                    enrollment_kind,
                    public_key_b64,
                    registered_ip: inc_monthly.then(|| client_ip.to_string()),
                    registered_subnet: inc_monthly.then(|| client_subnet.to_string()),
                    registered_at: Some(now),
                    last_push_at: None,
                },
            );
            if inc_monthly {
                *store.usage.entry(reg_ip_bucket.clone()).or_insert(0) += 1;
                *store.usage.entry(reg_sub_bucket.clone()).or_insert(0) += 1;
            }
            let snapshot_opt = self
                .config
                .state_file
                .is_some()
                .then(|| Self::snapshot_store_locked(&mut store, &self.config, now));
            (tok, inc_monthly, snapshot_opt)
        };

        if let (Some(path), Some(snapshot)) =
            (self.config.state_file.as_deref(), snapshot_opt.as_ref())
            && let Err(err) = write_state_atomic(path, snapshot)
        {
            // Roll back in-memory registration BEFORE releasing `_io_guard` so neither HTTP
            // cancellation nor a concurrent persist can observe or flush the failed registration.
            let mut store = self.store.write().expect("relay store lock");
            store.registered_instances.remove(instance_id);
            if incremented_monthly_reg {
                decrement_or_remove_usage(&mut store.usage, &reg_ip_bucket);
                decrement_or_remove_usage(&mut store.usage, &reg_sub_bucket);
            }
            tracing::error!(
                instance_id = %instance_id,
                path = %path.display(),
                error = %err,
                "rolling back registration after state persistence failure"
            );
            return Err(Box::new((
                StatusCode::SERVICE_UNAVAILABLE,
                RelayErrorBody {
                    code: "relay_state_persistence_failed".into(),
                    message: "Failed to durably persist instance registration".into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            )));
        }

        Ok(auth_token)
    }

    fn persist_sync_to(&self, path: &FsPath) -> std::io::Result<()> {
        let _io_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = self.build_persist_snapshot();
        write_state_atomic(path, &snapshot)
    }

    fn persist_if_configured(&self) -> Result<(), String> {
        let Some(ref path) = self.config.state_file else {
            return Ok(());
        };
        self.persist_sync_to(path).map_err(|err| {
            tracing::error!(path = %path.display(), error = %err, "failed to atomically persist push relay state");
            err.to_string()
        })
    }

    /// Offloads atomic file write + `fsync` to Tokio's blocking pool so async HTTP workers
    /// never stall on disk I/O while preserving immediate durability before responding.
    async fn persist_if_configured_async(&self) -> Result<(), String> {
        let Some(path) = self.config.state_file.clone() else {
            return Ok(());
        };
        let this = self.clone();
        tokio::task::spawn_blocking(move || {
            this.persist_sync_to(&path).map_err(|err| {
                tracing::error!(path = %path.display(), error = %err, "failed to atomically persist push relay state");
                err.to_string()
            })
        })
        .await
        .map_err(|err| format!("persist task join error: {err}"))?
    }

    pub fn is_jti_revoked(&self, jti: Uuid) -> bool {
        self.store
            .read()
            .expect("relay store lock")
            .revoked_jtis
            .contains(&jti)
    }

    pub fn try_revoke_jti(&self, jti: Uuid, reason: Option<String>) -> Result<usize, String> {
        let total = self.revoke_jti_in_memory(jti, reason);
        self.persist_if_configured()?;
        Ok(total)
    }

    pub fn revoke_jti(&self, jti: Uuid, reason: Option<String>) -> usize {
        let total = self.revoke_jti_in_memory(jti, reason);
        let _ = self.persist_if_configured();
        total
    }

    fn revoke_jti_in_memory(&self, jti: Uuid, reason: Option<String>) -> usize {
        let mut guard = self.store.write().expect("relay store lock");
        guard.revoked_jtis.insert(jti);
        if let Some(reason) = reason
            .map(|r| r.trim().to_string())
            .filter(|r| !r.is_empty())
        {
            let truncated: String = reason.chars().take(MAX_REVOCATION_REASON_BYTES).collect();
            guard.revocation_reasons.insert(jti, truncated);
        }
        guard.revoked_jtis.len()
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRelayInstanceRequest {
    pub instance_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nonce: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license_key: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct RegisterRelayInstanceResponse {
    pub instance_id: String,
    pub auth_token: String,
    pub community_monthly_limit: u64,
}

/// Derives a cryptographically self-certifying `instance_id` bound to a 32-byte Ed25519 public key:
/// `inst_ed25519_<32-hex-chars>`.
pub fn derive_pubkey_instance_id(public_key: &[u8; 32]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(PUBKEY_ID_HASH_DOMAIN.as_bytes());
    hasher.update(public_key);
    let digest = hasher.finalize();
    format!("{PUBKEY_INSTANCE_ID_PREFIX}{}", hex::encode(&digest[..16]))
}

/// Canonical domain-separated message signed during Ed25519 proof-of-possession registration.
pub fn registration_signing_message(instance_id: &str, timestamp: i64, nonce: &str) -> String {
    format!("{REGISTRATION_SIGNING_DOMAIN}\n{instance_id}\n{timestamp}\n{nonce}")
}

/// Constructs a signed Ed25519 proof-of-possession registration request for `POST /v1/relay/register`.
pub fn build_signed_registration_request(
    signing_key: &Ed25519KeyPair,
    now: DateTime<Utc>,
) -> RegisterRelayInstanceRequest {
    let pk_bytes: [u8; 32] = signing_key
        .public_key()
        .as_ref()
        .try_into()
        .expect("Ed25519 public key is 32 bytes");
    let instance_id = derive_pubkey_instance_id(&pk_bytes);
    let timestamp = now.timestamp();
    let nonce = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let msg = registration_signing_message(&instance_id, timestamp, &nonce);
    let sig = signing_key.sign(msg.as_bytes());
    RegisterRelayInstanceRequest {
        instance_id,
        public_key: Some(URL_SAFE_NO_PAD.encode(pk_bytes)),
        timestamp: Some(timestamp),
        nonce: Some(nonce),
        signature: Some(URL_SAFE_NO_PAD.encode(sig.as_ref())),
        license_key: None,
    }
}

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn generate_instance_auth_token() -> String {
    let rng = SystemRandom::new();
    let mut bytes = [0u8; 32];
    rng.fill(&mut bytes).expect("OS CSPRNG fill failed");
    hex::encode(bytes)
}

fn decode_key_or_sig_bytes(raw: &str, expected_len: usize) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty value".into());
    }
    if trimmed.len() == expected_len * 2
        && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
        && let Ok(bytes) = hex::decode(trimmed)
        && bytes.len() == expected_len
    {
        return Ok(bytes);
    }
    let decoded = URL_SAFE_NO_PAD
        .decode(trimmed.as_bytes())
        .or_else(|_| URL_SAFE.decode(trimmed.as_bytes()))
        .or_else(|_| STANDARD_NO_PAD.decode(trimmed.as_bytes()))
        .or_else(|_| STANDARD.decode(trimmed.as_bytes()))
        .map_err(|_| "invalid base64/hex encoding".to_string())?;
    if decoded.len() != expected_len {
        return Err(format!(
            "expected {expected_len} bytes, got {}",
            decoded.len()
        ));
    }
    Ok(decoded)
}

struct OptionalPeerIp(Option<IpAddr>);

impl<S: Send + Sync> FromRequestParts<S> for OptionalPeerIp {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|ci| ci.0.ip());
        Ok(Self(ip))
    }
}

fn is_valid_instance_id(instance_id: &str) -> bool {
    instance_id.len() >= 8
        && instance_id.len() <= 128
        && instance_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_valid_registration_nonce(nonce: &str) -> bool {
    nonce.len() >= 16
        && nonce.len() <= 128
        && nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn is_trusted_proxy_peer(config: &RelayConfig, peer: IpAddr) -> bool {
    !config.trusted_proxy_cidrs.is_empty()
        && config
            .trusted_proxy_cidrs
            .iter()
            .any(|cidr| cidr.contains(peer))
}

fn extract_rightmost_untrusted_xff(config: &RelayConfig, headers: &HeaderMap) -> Option<String> {
    let mut last_valid: Option<IpAddr> = None;
    for hdr_val in headers.get_all("x-forwarded-for").iter().rev() {
        let Ok(raw) = hdr_val.to_str() else {
            break;
        };
        for hop in raw.rsplit(',') {
            let trimmed = hop.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(parsed) = trimmed.parse::<IpAddr>() else {
                // Fail safe on malformed rightmost hop: never fall through to spoofed leftmost hops.
                return last_valid.map(|ip| ip.to_string());
            };
            let norm = normalize_ip(parsed);
            last_valid = Some(norm);
            if !is_trusted_proxy_peer(config, norm) {
                return Some(norm.to_string());
            }
        }
    }
    last_valid.map(|ip| ip.to_string())
}

/// Extracts client IP strictly failing closed (`F-f612f50bc5`):
/// - An absent `ConnectInfo` peer is ALWAYS untrusted (`"unknown"`), never inspecting headers.
/// - Forwarded headers are honored ONLY when the immediate TCP peer matches an explicitly
///   configured CIDR in `config.trusted_proxy_cidrs`.
fn extract_client_ip(config: &RelayConfig, headers: &HeaderMap, peer: Option<IpAddr>) -> String {
    let Some(raw_peer) = peer else {
        return "unknown".to_string();
    };
    let peer_ip = normalize_ip(raw_peer);
    if !is_trusted_proxy_peer(config, peer_ip) {
        return peer_ip.to_string();
    }

    if let Some(ref hdr_name) = config.trusted_forwarded_header {
        let hdr_lower = hdr_name.trim().to_ascii_lowercase();
        if hdr_lower == "x-forwarded-for" {
            if let Some(ip) = extract_rightmost_untrusted_xff(config, headers) {
                return ip;
            }
        } else if let Some(raw) = headers
            .get_all(hdr_lower.as_str())
            .iter()
            .next_back()
            .and_then(|v| v.to_str().ok())
            && let Ok(parsed) = raw.trim().parse::<IpAddr>()
        {
            return normalize_ip(parsed).to_string();
        }
    } else if let Some(ip) = extract_rightmost_untrusted_xff(config, headers) {
        return ip;
    }

    peer_ip.to_string()
}

fn client_subnet_key(client_ip: &str) -> String {
    let Ok(parsed) = client_ip.parse::<IpAddr>() else {
        return "unknown".to_string();
    };
    match normalize_ip(parsed) {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            format!("{}/24", Ipv4Addr::new(a, b, c, 0))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{}/48", Ipv6Addr::new(s[0], s[1], s[2], 0, 0, 0, 0, 0))
        }
    }
}

fn check_and_increment_hourly_window(
    windows: &mut HashMap<String, (DateTime<Utc>, u32)>,
    key: &str,
    now: DateTime<Utc>,
    max_per_hour: u32,
) -> Result<(), DateTime<Utc>> {
    let window_cutoff = now - ChronoDuration::seconds(REGISTER_IP_WINDOW_SECS);
    if !windows.contains_key(key) && windows.len() >= MAX_REGISTER_IP_WINDOWS {
        windows.retain(|_, (started, _)| *started > window_cutoff);
        if windows.len() >= MAX_REGISTER_IP_WINDOWS
            && let Some(oldest_key) = windows
                .iter()
                .min_by_key(|(_, (started, _))| *started)
                .map(|(k, _)| k.clone())
        {
            windows.remove(&oldest_key);
        }
    }
    let cap = max_per_hour.max(1);
    let entry = windows.entry(key.to_string()).or_insert((now, 0));
    if entry.0 <= window_cutoff {
        *entry = (now, 0);
    }
    if entry.1 >= cap {
        return Err(entry.0 + ChronoDuration::seconds(REGISTER_IP_WINDOW_SECS));
    }
    entry.1 = entry.1.saturating_add(1);
    Ok(())
}

fn is_operator_enrolled_registration(
    state: &RelayState,
    headers: &HeaderMap,
    req: &RegisterRelayInstanceRequest,
    instance_id: &str,
    now: DateTime<Utc>,
) -> bool {
    if let Some(bearer) = extract_bearer(headers) {
        if let Some(ref secret) = state.config.registration_enrollment_secret
            && !secret.trim().is_empty()
            && constant_time_eq(bearer, secret.trim())
        {
            return true;
        }
        if let Some(ref shared) = state.config.shared_instance_secret
            && !shared.trim().is_empty()
        {
            let derived = derive_instance_hmac_token(shared, instance_id);
            if constant_time_eq(bearer, &derived) || constant_time_eq(bearer, shared) {
                return true;
            }
        }
    }
    if !state.config.require_enrollment_secret
        && let Some(blob) = req
            .license_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        && let Ok(verified) = verify_offline(
            blob,
            &state.config.license_public_key,
            Some(instance_id),
            now,
        )
        && verified.effective_tier.is_commercial()
        && !state.is_jti_revoked(verified.payload.jti)
        // Strict case-sensitive match against the signed license `instance_id` so a single
        // commercial license can never register multiple ASCII case variants (`inst_a` vs `INST_A`)
        // as distinct `Enrolled` instances with independent community quotas.
        && verified.payload.instance_id.trim() == instance_id
        && verified.payload.instance_id.trim() != "*"
    {
        return true;
    }
    false
}

enum RegistrationProof {
    Enrolled,
    PubkeyBound {
        public_key_b64: String,
        nonce_key: String,
    },
    LegacyTofu,
}

async fn handle_register_instance(
    State(state): State<RelayState>,
    OptionalPeerIp(peer_ip): OptionalPeerIp,
    headers: HeaderMap,
    Json(req): Json<RegisterRelayInstanceRequest>,
) -> Response {
    let instance_id = req.instance_id.trim();
    if !is_valid_instance_id(instance_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            RelayErrorBody {
                code: "invalid_instance_id".into(),
                message: "instance_id must be 8..=128 URL-safe characters".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }

    let now = state.clock.now();
    let month = utc_month_key(now);
    let month_reset_at = next_utc_month_start(now);
    let client_ip = extract_client_ip(&state.config, &headers, peer_ip);
    let client_subnet = client_subnet_key(&client_ip);

    let is_enrolled = is_operator_enrolled_registration(&state, &headers, &req, instance_id, now);

    // Rate-limit ALL non-enrolled registration attempts (both per-IP and per-subnet) BEFORE
    // signature verification or conflict probing.
    if !is_enrolled {
        let mut store = state.store.write().expect("relay store lock");
        if let Err(reset_at) = check_and_increment_hourly_window(
            &mut store.register_ip_windows,
            &client_ip,
            now,
            state.config.register_ip_max_per_hour,
        ) {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "relay_register_rate_limited".into(),
                    message: "Too many instance registrations from this IP; retry later".into(),
                    used: None,
                    limit: Some(u64::from(state.config.register_ip_max_per_hour.max(1))),
                    reset_at: Some(reset_at),
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        if let Err(reset_at) = check_and_increment_hourly_window(
            &mut store.register_subnet_windows,
            &client_subnet,
            now,
            state.config.register_subnet_max_per_hour,
        ) {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "relay_register_rate_limited".into(),
                    message: "Too many instance registrations from this network; retry later"
                        .into(),
                    used: None,
                    limit: Some(u64::from(state.config.register_subnet_max_per_hour.max(1))),
                    reset_at: Some(reset_at),
                    tier: None,
                    license_revoked: false,
                },
            );
        }

        let reg_ip_cur = *store
            .usage
            .get(&(format!("regip:{client_ip}"), month.clone()))
            .unwrap_or(&0);
        if reg_ip_cur >= state.config.register_ip_max_per_month.max(1) {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "relay_register_monthly_limit_reached".into(),
                    message: "Monthly instance registration limit reached for this IP".into(),
                    used: Some(reg_ip_cur),
                    limit: Some(state.config.register_ip_max_per_month.max(1)),
                    reset_at: Some(month_reset_at),
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let reg_sub_cur = *store
            .usage
            .get(&(format!("regsub:{client_subnet}"), month.clone()))
            .unwrap_or(&0);
        if reg_sub_cur >= state.config.register_subnet_max_per_month.max(1) {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "relay_register_monthly_limit_reached".into(),
                    message: "Monthly instance registration limit reached for this network".into(),
                    used: Some(reg_sub_cur),
                    limit: Some(state.config.register_subnet_max_per_month.max(1)),
                    reset_at: Some(month_reset_at),
                    tier: None,
                    license_revoked: false,
                },
            );
        }
    }

    let proof = if is_enrolled {
        RegistrationProof::Enrolled
    } else if req.public_key.is_some()
        || req.timestamp.is_some()
        || req.nonce.is_some()
        || req.signature.is_some()
    {
        if state.config.require_enrollment_secret || !state.config.allow_pubkey_self_registration {
            return error_response(
                StatusCode::UNAUTHORIZED,
                RelayErrorBody {
                    code: "relay_enrollment_required".into(),
                    message: "Self-registration is disabled; an operator enrollment credential is required"
                        .into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let (Some(pk_raw), Some(ts), Some(nonce_raw), Some(sig_raw)) = (
            req.public_key.as_deref(),
            req.timestamp,
            req.nonce.as_deref(),
            req.signature.as_deref(),
        ) else {
            return error_response(
                StatusCode::BAD_REQUEST,
                RelayErrorBody {
                    code: "incomplete_registration_proof".into(),
                    message:
                        "Ed25519 self-registration requires public_key, timestamp, nonce, and signature"
                            .into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        };
        if now.timestamp().abs_diff(ts) > REGISTRATION_TIMESTAMP_SKEW_SECS.unsigned_abs() {
            return error_response(
                StatusCode::UNAUTHORIZED,
                RelayErrorBody {
                    code: "registration_timestamp_expired".into(),
                    message: "Registration proof timestamp is outside allowed clock skew window"
                        .into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let nonce = nonce_raw.trim();
        if !is_valid_registration_nonce(nonce) {
            return error_response(
                StatusCode::BAD_REQUEST,
                RelayErrorBody {
                    code: "invalid_registration_nonce".into(),
                    message: "nonce must be 16..=128 URL-safe characters".into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let pk_vec = match decode_key_or_sig_bytes(pk_raw, 32) {
            Ok(v) => v,
            Err(_) => {
                return error_response(
                    StatusCode::BAD_REQUEST,
                    RelayErrorBody {
                        code: "invalid_public_key".into(),
                        message: "public_key must be a valid 32-byte Ed25519 key".into(),
                        used: None,
                        limit: None,
                        reset_at: None,
                        tier: None,
                        license_revoked: false,
                    },
                );
            }
        };
        let pk_arr: [u8; 32] = pk_vec.try_into().expect("checked length 32");
        let expected_id = derive_pubkey_instance_id(&pk_arr);
        if !constant_time_eq(instance_id, &expected_id) {
            return error_response(
                StatusCode::BAD_REQUEST,
                RelayErrorBody {
                    code: "instance_id_pubkey_mismatch".into(),
                    message: "instance_id must match Ed25519 public key fingerprint (inst_ed25519_<sha256>)"
                        .into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let sig_bytes = match decode_key_or_sig_bytes(sig_raw, 64) {
            Ok(v) => v,
            Err(_) => {
                return error_response(
                    StatusCode::UNAUTHORIZED,
                    RelayErrorBody {
                        code: "invalid_registration_signature".into(),
                        message: "signature must be a valid 64-byte Ed25519 signature".into(),
                        used: None,
                        limit: None,
                        reset_at: None,
                        tier: None,
                        license_revoked: false,
                    },
                );
            }
        };
        let msg = registration_signing_message(instance_id, ts, nonce);
        if UnparsedPublicKey::new(&ED25519, &pk_arr)
            .verify(msg.as_bytes(), &sig_bytes)
            .is_err()
        {
            return error_response(
                StatusCode::UNAUTHORIZED,
                RelayErrorBody {
                    code: "invalid_registration_signature".into(),
                    message:
                        "Ed25519 registration proof-of-possession signature verification failed"
                            .into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        RegistrationProof::PubkeyBound {
            public_key_b64: URL_SAFE_NO_PAD.encode(pk_arr),
            nonce_key: sha256_hex(&format!("{instance_id}:{nonce}")),
        }
    } else if !state.config.require_enrollment_secret && state.config.allow_unverified_tofu {
        RegistrationProof::LegacyTofu
    } else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            RelayErrorBody {
                code: "relay_registration_auth_required".into(),
                message: "Unauthenticated arbitrary instance_id registration is disabled; provide an enrollment credential or Ed25519 proof-of-possession"
                    .into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    };

    let commit_res = if state.config.state_file.is_some() {
        let state_bg = state.clone();
        let inst_bg = instance_id.to_string();
        let ip_bg = client_ip.clone();
        let sub_bg = client_subnet.clone();
        let month_bg = month.clone();
        match tokio::task::spawn_blocking(move || {
            state_bg.commit_registration_blocking(
                &inst_bg,
                proof,
                &ip_bg,
                &sub_bg,
                &month_bg,
                now,
                month_reset_at,
            )
        })
        .await
        {
            Ok(res) => res,
            Err(err) => {
                tracing::error!(instance_id = %instance_id, error = %err, "registration commit task join error");
                Err(Box::new((
                    StatusCode::SERVICE_UNAVAILABLE,
                    RelayErrorBody {
                        code: "relay_state_persistence_failed".into(),
                        message: "Failed to durably persist instance registration".into(),
                        used: None,
                        limit: None,
                        reset_at: None,
                        tier: None,
                        license_revoked: false,
                    },
                )))
            }
        }
    } else {
        state.commit_registration_blocking(
            instance_id,
            proof,
            &client_ip,
            &client_subnet,
            &month,
            now,
            month_reset_at,
        )
    };

    let auth_token = match commit_res {
        Ok(tok) => tok,
        Err(err) => {
            let (status, body) = *err;
            return error_response(status, body);
        }
    };

    (
        StatusCode::OK,
        Json(RegisterRelayInstanceResponse {
            instance_id: instance_id.to_string(),
            auth_token,
            community_monthly_limit: state.config.community_monthly_limit,
        }),
    )
        .into_response()
}

/// Public router exposing health, registration, and ID-Only push endpoints only
/// (useful when isolating `/internal/v1/*` onto a separate private listener).
pub fn public_router(state: RelayState) -> Router {
    let register_route = Router::new()
        .route("/v1/relay/register", post(handle_register_instance))
        .layer(DefaultBodyLimit::max(MAX_REGISTER_BODY_BYTES));
    let push_route = Router::new()
        .route("/v1/relay/push", post(handle_relay_push))
        .layer(DefaultBodyLimit::max(MAX_PUBLIC_BODY_BYTES));

    Router::new()
        .route("/healthz", get(healthz))
        .merge(register_route)
        .merge(push_route)
        .with_state(state)
}

/// Internal management router exposing `/internal/v1/*` behind pre-body-extraction
/// failed-authentication rate limiting, constant-time bearer verification, and strict body limits.
pub fn internal_router(state: RelayState) -> Router {
    Router::new()
        .route("/internal/v1/revocations", post(handle_revoke_jti))
        .route("/internal/v1/usage/{instance_id}", get(handle_get_usage))
        .layer(DefaultBodyLimit::max(MAX_INTERNAL_BODY_BYTES))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            require_internal_auth_middleware,
        ))
        .with_state(state)
}

/// Combined single-listener router serving both public and rate-limited internal endpoints.
pub fn router(state: RelayState) -> Router {
    public_router(state.clone()).merge(internal_router(state))
}

pub fn utc_month_key(now: DateTime<Utc>) -> String {
    format!("{:04}-{:02}", now.year(), now.month())
}

pub fn next_utc_month_start(now: DateTime<Utc>) -> DateTime<Utc> {
    let (year, month) = if now.month() == 12 {
        (now.year() + 1, 1)
    } else {
        (now.year(), now.month() + 1)
    };
    Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0)
        .single()
        .expect("valid first of UTC month")
}

/// Computes an instance HMAC token (`hex(HMAC-SHA256(shared_secret, instance_id))`).
pub fn derive_instance_hmac_token(shared_secret: &str, instance_id: &str) -> String {
    let mut mac =
        HmacSha256::new_from_slice(shared_secret.as_bytes()).expect("HMAC accepts any key size");
    mac.update(instance_id.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

/// Constant-time string comparison via HMAC-SHA256 digests (`hmac::Mac::verify_slice`
/// uses `subtle::ConstantTimeEq` internally and prevents secret-length side channels).
fn constant_time_eq(a: &str, b: &str) -> bool {
    const CT_EQ_KEY: &[u8] = b"oarchat-push-relay-ct-eq-v1";
    let mut mac_a = HmacSha256::new_from_slice(CT_EQ_KEY).expect("HMAC accepts any key size");
    mac_a.update(a.as_bytes());
    let tag_a = mac_a.finalize().into_bytes();

    let mut mac_b = HmacSha256::new_from_slice(CT_EQ_KEY).expect("HMAC accepts any key size");
    mac_b.update(b.as_bytes());
    mac_b.verify_slice(&tag_a).is_ok()
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum InstanceAuthKind {
    PreProvisioned,
    Enrolled,
    SelfRegistered {
        registered_ip: Option<String>,
        registered_subnet: Option<String>,
    },
    Unauthenticated,
}

fn authorize_instance(
    state: &RelayState,
    headers: &HeaderMap,
    instance_id: &str,
) -> Option<InstanceAuthKind> {
    let bearer = extract_bearer(headers);
    // 1. Exact per-instance configured secrets are authoritative and cannot be overridden.
    if let Some(expected) = state.config.instance_secrets.get(instance_id) {
        return bearer
            .is_some_and(|tok| constant_time_eq(tok, expected))
            .then_some(InstanceAuthKind::PreProvisioned);
    }
    // 2. Pre-provisioned shared-secret HMAC credentials ALWAYS succeed before checking
    //    self-registered/TOFU records so an unverified record can never lock out an ops credential.
    if let Some(shared) = state.config.shared_instance_secret.as_deref()
        && !shared.trim().is_empty()
        && let Some(tok) = bearer
    {
        let derived = derive_instance_hmac_token(shared, instance_id);
        if constant_time_eq(tok, &derived) || constant_time_eq(tok, shared) {
            return Some(InstanceAuthKind::PreProvisioned);
        }
    }
    // 3. Registered instances (Enrolled or Ed25519 PubkeyBound / legacy TOFU).
    if let Some(rec) = state
        .store
        .read()
        .expect("relay store lock")
        .registered_instances
        .get(instance_id)
        .cloned()
    {
        if bearer.is_some_and(|tok| constant_time_eq(&sha256_hex(tok), &rec.token_hash)) {
            return Some(match rec.enrollment_kind {
                EnrollmentKind::Enrolled => InstanceAuthKind::Enrolled,
                EnrollmentKind::PubkeyBound | EnrollmentKind::LegacyTofu => {
                    InstanceAuthKind::SelfRegistered {
                        registered_ip: rec.registered_ip,
                        registered_subnet: rec.registered_subnet,
                    }
                }
            });
        }
        return None;
    }
    // 4. Unauthenticated fallback ONLY when caller explicitly opted out of `require_instance_auth`.
    (!state.config.require_instance_auth).then_some(InstanceAuthKind::Unauthenticated)
}

fn authorize_internal(config: &RelayConfig, headers: &HeaderMap) -> bool {
    let expected = config.internal_admin_secret.trim();
    if expected.is_empty() {
        return false;
    }
    extract_bearer(headers).is_some_and(|tok| constant_time_eq(tok, expected))
}

/// Pre-body-extraction middleware enforcing per-IP failed-authentication rate limiting
/// and constant-time bearer verification on ALL `/internal/v1/*` routes (`X-00d9e39da1`,
/// `X-6051305fb0`, `C-1-g012`).
async fn require_internal_auth_middleware(
    State(state): State<RelayState>,
    OptionalPeerIp(peer_ip): OptionalPeerIp,
    req: Request,
    next: Next,
) -> Response {
    let now = state.clock.now();
    let client_ip = extract_client_ip(&state.config, req.headers(), peer_ip);
    let window_secs = state.config.internal_auth_fail_window_secs.max(1);
    let max_failures = state.config.internal_auth_max_failures_per_window.max(1);
    let window_cutoff = now - ChronoDuration::seconds(window_secs);

    // Atomically check lockout state, verify the internal bearer secret, and update or clear
    // failure counters under a single write lock so concurrent requests cannot race past
    // `max_failures` (#42). Drop the write lock before invoking `next.run(req)`.
    let auth_rejection: Option<Response> = {
        let mut store = state.store.write().expect("relay store lock");
        if let Some(&(started, failures)) = store.internal_auth_failures.get(&client_ip)
            && started > window_cutoff
            && failures >= max_failures
        {
            let reset_at = started + ChronoDuration::seconds(window_secs);
            let retry_after = (reset_at - now).num_seconds().max(1);
            let mut resp = error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "internal_auth_rate_limited".into(),
                    message: "Too many failed internal authentication attempts; retry later".into(),
                    used: Some(u64::from(failures)),
                    limit: Some(u64::from(max_failures)),
                    reset_at: Some(reset_at),
                    tier: None,
                    license_revoked: false,
                },
            );
            if let Ok(val) = HeaderValue::from_str(&retry_after.to_string()) {
                resp.headers_mut().insert(http::header::RETRY_AFTER, val);
            }
            Some(resp)
        } else if !authorize_internal(&state.config, req.headers()) {
            if !store.internal_auth_failures.contains_key(&client_ip)
                && store.internal_auth_failures.len() >= MAX_INTERNAL_AUTH_FAIL_BUCKETS
            {
                store
                    .internal_auth_failures
                    .retain(|_, (started, _)| *started > window_cutoff);
                if store.internal_auth_failures.len() >= MAX_INTERNAL_AUTH_FAIL_BUCKETS
                    && let Some(oldest_key) = store
                        .internal_auth_failures
                        .iter()
                        .min_by_key(|(_, (started, _))| *started)
                        .map(|(k, _)| k.clone())
                {
                    store.internal_auth_failures.remove(&oldest_key);
                }
            }
            let entry = store
                .internal_auth_failures
                .entry(client_ip)
                .or_insert((now, 0));
            if entry.0 <= window_cutoff {
                *entry = (now, 0);
            }
            entry.1 = entry.1.saturating_add(1);

            Some(error_response(
                StatusCode::UNAUTHORIZED,
                RelayErrorBody {
                    code: "internal_unauthorized".into(),
                    message: "Invalid internal admin bearer secret".into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            ))
        } else {
            // Clear prior failed attempts from this IP after successful authentication.
            store.internal_auth_failures.remove(&client_ip);
            None
        }
    };

    if let Some(resp) = auth_rejection {
        return resp;
    }

    next.run(req).await
}

async fn healthz() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok", "service": "oarchat-push-relay" }))
}

fn error_response(status: StatusCode, body: RelayErrorBody) -> Response {
    (status, Json(body)).into_response()
}

fn decrement_or_remove_usage(usage: &mut HashMap<(String, String), u64>, key: &(String, String)) {
    if let Some(v) = usage.get_mut(key) {
        if *v <= 1 {
            usage.remove(key);
        } else {
            *v -= 1;
        }
    }
}

async fn handle_relay_push(
    State(state): State<RelayState>,
    OptionalPeerIp(peer_ip): OptionalPeerIp,
    headers: HeaderMap,
    Json(req): Json<RelayPushRequest>,
) -> Response {
    let instance_id = req.instance_id.trim();
    if !is_valid_instance_id(instance_id) {
        return error_response(
            StatusCode::BAD_REQUEST,
            RelayErrorBody {
                code: "invalid_instance_id".into(),
                message: "instance_id must be 8..=128 URL-safe characters (no `:`)".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }
    if req.device_token.trim().is_empty() || req.device_token.len() > 512 {
        return error_response(
            StatusCode::BAD_REQUEST,
            RelayErrorBody {
                code: "invalid_device_token".into(),
                message: "device_token must be non-empty".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }

    let Some(auth_kind) = authorize_instance(&state, &headers, instance_id) else {
        return error_response(
            StatusCode::UNAUTHORIZED,
            RelayErrorBody {
                code: "relay_unauthorized".into(),
                message: "Invalid or missing instance relay credentials".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    };

    let now = state.clock.now();
    let month = utc_month_key(now);
    let reset_at = next_utc_month_start(now);
    let caller_ip = extract_client_ip(&state.config, &headers, peer_ip);
    let caller_subnet = client_subnet_key(&caller_ip);

    let (effective_tier, limit, license_revoked, active_license_jti) = match req
        .license_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(blob) => match verify_offline(
            blob,
            &state.config.license_public_key,
            Some(instance_id),
            now,
        ) {
            Ok(verified) if verified.effective_tier.is_commercial() => {
                if state.is_jti_revoked(verified.payload.jti) {
                    tracing::warn!(
                        instance_id = %instance_id,
                        jti = %verified.payload.jti,
                        "revoked .oar-license presented to push relay; falling back to community cap"
                    );
                    (
                        LicenseTier::Community,
                        state.config.community_monthly_limit,
                        true,
                        None,
                    )
                } else {
                    (
                        verified.effective_tier,
                        state.config.commercial_monthly_limit,
                        false,
                        Some(verified.payload.jti),
                    )
                }
            }
            Ok(_) => (
                LicenseTier::Community,
                state.config.community_monthly_limit,
                false,
                None,
            ),
            Err(err) => {
                tracing::debug!(
                    instance_id = %instance_id,
                    error = %err,
                    "invalid .oar-license presented to push relay; applying community quota"
                );
                (
                    LicenseTier::Community,
                    state.config.community_monthly_limit,
                    false,
                    None,
                )
            }
        },
        None => (
            LicenseTier::Community,
            state.config.community_monthly_limit,
            false,
            None,
        ),
    };

    // Build all quota buckets enforced atomically for this push:
    // - Always: `(instance_id, YYYY-MM)` <= `limit`
    // - Commercial license: `(lic:<jti>, YYYY-MM)` <= `commercial_monthly_limit`
    // - Self-registered / unauthenticated community push (`F-241a9fbee6`):
    //   shared per-IP (`cip:<ip>`) and per-subnet (`csub:<subnet>`) buckets for BOTH the
    //   registration origin principal and the push caller IP/subnet so registering multiple
    //   fresh instance_ids never multiplies the monthly free quota.
    let inst_key = (instance_id.to_string(), month.clone());
    let mut extra_buckets: Vec<((String, String), u64)> = Vec::new();
    if let Some(jti) = active_license_jti {
        extra_buckets.push(((format!("lic:{jti}"), month.clone()), limit));
    } else if matches!(
        auth_kind,
        InstanceAuthKind::SelfRegistered { .. } | InstanceAuthKind::Unauthenticated
    ) {
        let ip_cap = state.config.effective_community_ip_monthly_limit();
        let subnet_cap = state.config.effective_community_subnet_monthly_limit();
        let mut ip_keys: Vec<String> = Vec::new();
        let mut sub_keys: Vec<String> = Vec::new();
        if let InstanceAuthKind::SelfRegistered {
            ref registered_ip,
            ref registered_subnet,
        } = auth_kind
        {
            if let Some(rip) = registered_ip {
                ip_keys.push(rip.clone());
            }
            if let Some(rsub) = registered_subnet {
                sub_keys.push(rsub.clone());
            }
        }
        if !ip_keys.iter().any(|k| k == &caller_ip) {
            ip_keys.push(caller_ip.clone());
        }
        if !sub_keys.iter().any(|k| k == &caller_subnet) {
            sub_keys.push(caller_subnet.clone());
        }
        for ip_k in ip_keys {
            extra_buckets.push(((format!("cip:{ip_k}"), month.clone()), ip_cap));
        }
        for sub_k in sub_keys {
            extra_buckets.push(((format!("csub:{sub_k}"), month.clone()), subnet_cap));
        }
    }

    let reserved_count = {
        let mut store = state.store.write().expect("relay store lock");
        if !store.usage.contains_key(&inst_key) {
            let tracked_in_month = store
                .usage
                .keys()
                .filter(|(k, m)| m == &month && !is_internal_usage_bucket(k))
                .count();
            if tracked_in_month >= state.config.max_tracked_instances_per_month {
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    RelayErrorBody {
                        code: "relay_capacity_exceeded".into(),
                        message: "Monthly tracked instance capacity reached".into(),
                        used: None,
                        limit: Some(state.config.max_tracked_instances_per_month as u64),
                        reset_at: Some(reset_at),
                        tier: None,
                        license_revoked: false,
                    },
                );
            }
        }

        // Enforce capacity on newly-created internal community buckets to prevent memory exhaustion.
        let needs_new_community_bucket = extra_buckets.iter().any(|(k, _)| {
            (k.0.starts_with("cip:") || k.0.starts_with("csub:")) && !store.usage.contains_key(k)
        });
        if needs_new_community_bucket {
            let tracked_comm_buckets = store
                .usage
                .keys()
                .filter(|(k, m)| m == &month && (k.starts_with("cip:") || k.starts_with("csub:")))
                .count();
            let comm_cap = state
                .config
                .max_tracked_instances_per_month
                .saturating_mul(2);
            if tracked_comm_buckets >= comm_cap {
                return error_response(
                    StatusCode::SERVICE_UNAVAILABLE,
                    RelayErrorBody {
                        code: "relay_capacity_exceeded".into(),
                        message: "Monthly community origin quota capacity reached".into(),
                        used: None,
                        limit: Some(comm_cap as u64),
                        reset_at: Some(reset_at),
                        tier: None,
                        license_revoked: false,
                    },
                );
            }
        }

        let inst_cur = *store.usage.get(&inst_key).unwrap_or(&0);
        if inst_cur >= limit {
            if store.usage.contains_key(&inst_key) {
                store
                    .last_tier
                    .insert(instance_id.to_string(), effective_tier.as_str().to_string());
            }
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "push_relay_quota_exceeded".into(),
                    message: format!(
                        "Monthly ID-Only push relay quota ({limit}) reached for {month}; resets at {reset_at}"
                    ),
                    used: Some(inst_cur),
                    limit: Some(limit),
                    reset_at: Some(reset_at),
                    tier: Some(effective_tier.as_str().to_string()),
                    license_revoked,
                },
            );
        }
        for (bucket_key, bucket_limit) in &extra_buckets {
            let cur = *store.usage.get(bucket_key).unwrap_or(&0);
            if cur >= *bucket_limit {
                if store.usage.contains_key(&inst_key) {
                    store
                        .last_tier
                        .insert(instance_id.to_string(), effective_tier.as_str().to_string());
                }
                return error_response(
                    StatusCode::TOO_MANY_REQUESTS,
                    RelayErrorBody {
                        code: "push_relay_quota_exceeded".into(),
                        message: format!(
                            "Monthly ID-Only push relay quota ({bucket_limit}) reached for {month}; resets at {reset_at}"
                        ),
                        used: Some(cur),
                        limit: Some(*bucket_limit),
                        reset_at: Some(reset_at),
                        tier: Some(effective_tier.as_str().to_string()),
                        license_revoked,
                    },
                );
            }
        }

        // All buckets are within limits — reserve atomically.
        let inst_next = inst_cur + 1;
        store.usage.insert(inst_key.clone(), inst_next);
        let mut reported_used = inst_next;
        for (bucket_key, _) in &extra_buckets {
            let next_val = *store.usage.get(bucket_key).unwrap_or(&0) + 1;
            store.usage.insert(bucket_key.clone(), next_val);
            if bucket_key.0.starts_with("lic:") {
                reported_used = reported_used.max(next_val);
            }
        }
        store
            .last_tier
            .insert(instance_id.to_string(), effective_tier.as_str().to_string());
        if let Some(rec) = store.registered_instances.get_mut(instance_id) {
            rec.last_push_at = Some(now);
        }
        reported_used
    };
    let _ = state.persist_if_configured_async().await;

    match state.forwarder.forward(&req).await {
        Ok(res) => (
            StatusCode::OK,
            Json(RelayPushResponse {
                accepted: true,
                tier: effective_tier.as_str().to_string(),
                used: reserved_count,
                limit,
                reset_at,
                license_revoked,
                provider_message_id: res.provider_message_id,
            }),
        )
            .into_response(),
        Err(ForwardError::InvalidDeviceToken(msg)) => error_response(
            StatusCode::GONE,
            RelayErrorBody {
                code: "push_device_token_invalid".into(),
                message: msg,
                used: Some(reserved_count),
                limit: Some(limit),
                reset_at: Some(reset_at),
                tier: Some(effective_tier.as_str().to_string()),
                license_revoked,
            },
        ),
        Err(ForwardError::Upstream(msg)) => {
            // Roll back all reserved counts on transient upstream error so customer is not charged,
            // and prune newly-created zero-usage entries so failed pushes never bloat memory.
            {
                let mut store = state.store.write().expect("relay store lock");
                decrement_or_remove_usage(&mut store.usage, &inst_key);
                if !store.usage.keys().any(|(inst, _)| inst == instance_id) {
                    store.last_tier.remove(instance_id);
                }
                for (bucket_key, _) in &extra_buckets {
                    decrement_or_remove_usage(&mut store.usage, bucket_key);
                }
            }
            let _ = state.persist_if_configured_async().await;
            error_response(
                StatusCode::BAD_GATEWAY,
                RelayErrorBody {
                    code: "push_relay_upstream_failed".into(),
                    message: msg,
                    used: None,
                    limit: Some(limit),
                    reset_at: Some(reset_at),
                    tier: Some(effective_tier.as_str().to_string()),
                    license_revoked,
                },
            )
        }
    }
}

async fn handle_revoke_jti(
    State(state): State<RelayState>,
    headers: HeaderMap,
    Json(req): Json<RevokeJtiRequest>,
) -> Response {
    // Defense-in-depth (middleware already enforces rate limit + auth before body extraction).
    if !authorize_internal(&state.config, &headers) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            RelayErrorBody {
                code: "internal_unauthorized".into(),
                message: "Invalid internal admin bearer secret".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }
    if let Some(ref reason) = req.reason
        && reason.len() > MAX_REVOCATION_REASON_BYTES
    {
        return error_response(
            StatusCode::BAD_REQUEST,
            RelayErrorBody {
                code: "invalid_revocation_reason".into(),
                message: format!("reason must be at most {MAX_REVOCATION_REASON_BYTES} bytes"),
                used: None,
                limit: Some(MAX_REVOCATION_REASON_BYTES as u64),
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }
    let total = state.revoke_jti_in_memory(req.jti, req.reason);
    if let Err(err) = state.persist_if_configured_async().await {
        // Keep the JTI revoked in memory (fail closed), but return 503 so callers do not mark
        // the revocation as durably synced and retry once storage recovers.
        tracing::error!(jti = %req.jti, error = %err, "revocation kept in memory but durable persistence failed");
        return error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            RelayErrorBody {
                code: "revocation_persistence_failed".into(),
                message: "Revocation applied in memory but failed to persist durably".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: true,
            },
        );
    }
    (
        StatusCode::OK,
        Json(RevokeJtiResponse {
            revoked: true,
            jti: req.jti,
            total_revoked: total,
        }),
    )
        .into_response()
}

async fn handle_get_usage(
    State(state): State<RelayState>,
    headers: HeaderMap,
    Path(instance_id): Path<String>,
) -> Response {
    // Defense-in-depth (middleware already enforces rate limit + auth before handler runs).
    if !authorize_internal(&state.config, &headers) {
        return error_response(
            StatusCode::UNAUTHORIZED,
            RelayErrorBody {
                code: "internal_unauthorized".into(),
                message: "Invalid internal admin bearer secret".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }
    let trimmed = instance_id.trim();
    if trimmed.is_empty() || trimmed.len() > 128 || trimmed.contains(':') {
        return error_response(
            StatusCode::BAD_REQUEST,
            RelayErrorBody {
                code: "invalid_instance_id".into(),
                message: "instance_id must be 1..=128 characters without `:`".into(),
                used: None,
                limit: None,
                reset_at: None,
                tier: None,
                license_revoked: false,
            },
        );
    }

    let now = state.clock.now();
    let month = utc_month_key(now);
    let reset_at = next_utc_month_start(now);
    let store = state.store.read().expect("relay store lock");
    let used = *store
        .usage
        .get(&(trimmed.to_string(), month.clone()))
        .unwrap_or(&0);
    let last_tier = store
        .last_tier
        .get(trimmed)
        .cloned()
        .unwrap_or_else(|| LicenseTier::Community.as_str().to_string());
    let revoked_jti_count = store.revoked_jtis.len();

    (
        StatusCode::OK,
        Json(InstanceUsageResponse {
            instance_id: trimmed.to_string(),
            month,
            used,
            community_limit: state.config.community_monthly_limit,
            commercial_limit: state.config.commercial_monthly_limit,
            reset_at,
            last_tier,
            revoked_jti_count,
        }),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use chrono::Duration;
    use oarchat_license::{
        LicensePayload, generate_keypair_b64, parse_public_key_bytes, parse_signing_key,
        sign_license,
    };
    use std::sync::Mutex;
    use tower::ServiceExt;

    struct FixedClock(Mutex<DateTime<Utc>>);
    impl FixedClock {
        fn new(ts: DateTime<Utc>) -> Self {
            Self(Mutex::new(ts))
        }
        fn set(&self, ts: DateTime<Utc>) {
            *self.0.lock().unwrap() = ts;
        }
    }
    impl RelayClock for FixedClock {
        fn now(&self) -> DateTime<Utc> {
            *self.0.lock().unwrap()
        }
    }

    #[derive(Default)]
    struct RecordingForwarder {
        sent: Mutex<Vec<RelayPushRequest>>,
    }
    #[async_trait]
    impl RelayForwarder for RecordingForwarder {
        async fn forward(&self, req: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
            self.sent.lock().unwrap().push(req.clone());
            Ok(ForwardResult {
                provider_message_id: Some("rec-1".into()),
            })
        }
    }

    async fn json_body(resp: Response) -> serde_json::Value {
        let bytes = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    fn with_peer(mut req: Request<Body>, ip: IpAddr) -> Request<Body> {
        req.extensions_mut()
            .insert(ConnectInfo(SocketAddr::new(ip, 41234)));
        req
    }

    fn make_ed25519_keypair() -> Ed25519KeyPair {
        let (priv_b64, _) = generate_keypair_b64().unwrap();
        parse_signing_key(&priv_b64).unwrap()
    }

    #[tokio::test]
    async fn defaults_fail_closed_requiring_instance_auth_and_durable_state() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let cfg = RelayConfig::with_defaults(pk, "admin-secret".into());
        // F-1ca25eb70b: require_instance_auth must default to true.
        assert!(cfg.require_instance_auth);
        // F-f612f50bc5: trusted_proxy_cidrs must default to empty.
        assert!(cfg.trusted_proxy_cidrs.is_empty());
        // F-dfabacbf4f: unverified bare TOFU must default to false.
        assert!(!cfg.allow_unverified_tofu);
        // X-5e0eb11458: require_durable_state must default to true and try_new rejects state_file=None.
        assert!(cfg.require_durable_state);
        assert!(
            RelayState::try_new(
                cfg.clone(),
                Arc::new(RecordingForwarder::default()),
                Arc::new(SystemRelayClock),
            )
            .is_err()
        );

        let app = router(RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(SystemRelayClock),
        ));
        let valid_push = serde_json::json!({
            "instance_id": "inst-unauth-default",
            "workspace_id": Uuid::new_v4(),
            "channel_id": Uuid::new_v4(),
            "message_id": Uuid::new_v4(),
            "platform": "apns",
            "device_token": "tok-123"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(valid_push.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn rejects_plaintext_fields_and_enforces_id_only_contract() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let cfg = RelayConfig::with_defaults(pk, "admin-secret".into());
        let app = router(RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(SystemRelayClock),
        ));

        let bad_payload = serde_json::json!({
            "instance_id": "inst-12345678",
            "workspace_id": Uuid::new_v4(),
            "channel_id": Uuid::new_v4(),
            "message_id": Uuid::new_v4(),
            "platform": "apns",
            "device_token": "tok-123",
            "body": "SECRET PLAINTEXT MUST BE REJECTED"
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(bad_payload.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNPROCESSABLE_ENTITY);
    }

    #[tokio::test]
    async fn community_quota_utc_month_reset_commercial_upgrade_and_revocation() {
        let (priv_b64, pub_b64) = generate_keypair_b64().unwrap();
        let kp = parse_signing_key(&priv_b64).unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();

        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 4, 30, 23, 59, 0).unwrap(),
        ));
        let forwarder = Arc::new(RecordingForwarder::default());
        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.shared_instance_secret = Some("relay-shared-secret".into());
        cfg.require_instance_auth = true;
        cfg.community_monthly_limit = 2;
        cfg.commercial_monthly_limit = 10;

        let state = RelayState::new(cfg, forwarder.clone(), clock.clone());
        let app = router(state);
        let inst_token = derive_instance_hmac_token("relay-shared-secret", "inst-eu-1");

        let make_req = |license_key: Option<String>| {
            let body = RelayPushRequest {
                instance_id: "inst-eu-1".into(),
                workspace_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                message_id: Uuid::new_v4(),
                platform: RelayPushPlatform::Fcm,
                device_token: "fcm-tok-1".into(),
                device_env: Some("production".into()),
                badge: Some(1),
                license_key,
            };
            Request::builder()
                .method("POST")
                .uri("/v1/relay/push")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {inst_token}"))
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap()
        };

        // 1. Missing auth rejected with 401
        let unauth_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&RelayPushRequest {
                            instance_id: "inst-eu-1".into(),
                            workspace_id: Uuid::new_v4(),
                            channel_id: Uuid::new_v4(),
                            message_id: Uuid::new_v4(),
                            platform: RelayPushPlatform::Apns,
                            device_token: "apns-1".into(),
                            device_env: None,
                            badge: None,
                            license_key: None,
                        })
                        .unwrap(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // 2. Community pushes 1 & 2 succeed; 3rd returns 429 push_relay_quota_exceeded
        assert_eq!(
            app.clone().oneshot(make_req(None)).await.unwrap().status(),
            StatusCode::OK
        );
        assert_eq!(
            app.clone().oneshot(make_req(None)).await.unwrap().status(),
            StatusCode::OK
        );
        let third = app.clone().oneshot(make_req(None)).await.unwrap();
        assert_eq!(third.status(), StatusCode::TOO_MANY_REQUESTS);
        let third_body = json_body(third).await;
        assert_eq!(third_body["code"], "push_relay_quota_exceeded");
        assert_eq!(third_body["used"], 2);
        assert_eq!(third_body["limit"], 2);
        assert_eq!(third_body["reset_at"], "2026-05-01T00:00:00Z");

        // 3. Attaching valid SelfHostedPro .oar-license immediately unlocks commercial cap!
        let pro_jti = Uuid::new_v4();
        let pro_blob = sign_license(
            &LicensePayload {
                jti: pro_jti,
                tier: LicenseTier::SelfHostedPro,
                instance_id: "inst-eu-1".into(),
                customer_name: "Acme".into(),
                customer_email: "ops@acme.dev".into(),
                issued_at: clock.now() - Duration::days(1),
                expires_at: clock.now() + Duration::days(364),
                grace_days: 14,
                air_gapped: false,
                order_id: Some("ord-pro-1".into()),
            },
            &kp,
        )
        .unwrap();

        let pro_resp = app
            .clone()
            .oneshot(make_req(Some(pro_blob.clone())))
            .await
            .unwrap();
        assert_eq!(pro_resp.status(), StatusCode::OK);
        let pro_body = json_body(pro_resp).await;
        assert_eq!(pro_body["tier"], "self_hosted_pro");
        assert_eq!(pro_body["used"], 3);
        assert_eq!(pro_body["limit"], 10);

        // 4. Revoke JTI via internal API (refund/chargeback) -> immediately drops back to community cap
        let revoke_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/internal/v1/revocations")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer internal-secret")
                    .body(Body::from(
                        serde_json::json!({ "jti": pro_jti, "reason": "chargeback" }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(revoke_resp.status(), StatusCode::OK);

        let after_revoke = app.clone().oneshot(make_req(Some(pro_blob))).await.unwrap();
        assert_eq!(after_revoke.status(), StatusCode::TOO_MANY_REQUESTS);
        let after_revoke_body = json_body(after_revoke).await;
        assert_eq!(after_revoke_body["code"], "push_relay_quota_exceeded");
        assert_eq!(after_revoke_body["license_revoked"], true);
        assert_eq!(after_revoke_body["limit"], 2);

        // 5. Internal usage endpoint reports accurate April count
        let usage_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-eu-1")
                    .header("authorization", "Bearer internal-secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(usage_resp.status(), StatusCode::OK);
        let usage_body = json_body(usage_resp).await;
        assert_eq!(usage_body["month"], "2026-04");
        assert_eq!(usage_body["used"], 3);
        assert_eq!(usage_body["revoked_jti_count"], 1);

        // 6. Roll clock to 2026-05-01T00:00:01Z -> UTC calendar month quota resets cleanly!
        clock.set(Utc.with_ymd_and_hms(2026, 5, 1, 0, 0, 1).unwrap());
        let may_resp = app.clone().oneshot(make_req(None)).await.unwrap();
        assert_eq!(may_resp.status(), StatusCode::OK);
        let may_body = json_body(may_resp).await;
        assert_eq!(may_body["used"], 1);
        assert_eq!(may_body["reset_at"], "2026-06-01T00:00:00Z");
        assert_eq!(forwarder.sent.lock().unwrap().len(), 4);
    }

    #[tokio::test]
    async fn atomic_state_file_persists_usage_and_revoked_jtis_across_restart_and_rejects_corrupt()
    {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let tmp_dir = std::env::temp_dir().join(format!("oarchat-relay-test-{}", Uuid::new_v4()));
        let state_path = tmp_dir.join("relay-state.json");

        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 4, 15, 12, 0, 0).unwrap(),
        ));
        let mut cfg =
            RelayConfig::with_durable_defaults(pk, "internal-secret".into(), state_path.clone());
        cfg.require_instance_auth = false;
        cfg.community_monthly_limit = 5;

        let state1 = RelayState::try_new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        )
        .expect("durable try_new should initialize state file");
        assert!(state_path.exists());
        let app1 = router(state1.clone());

        let send_push = |app: Router| async move {
            let body = RelayPushRequest {
                instance_id: "inst-persist-1".into(),
                workspace_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                message_id: Uuid::new_v4(),
                platform: RelayPushPlatform::Apns,
                device_token: "apns-tok-persist".into(),
                device_env: Some("production".into()),
                badge: Some(1),
                license_key: None,
            };
            app.oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&body).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap()
        };

        assert_eq!(send_push(app1.clone()).await.status(), StatusCode::OK);
        assert_eq!(send_push(app1.clone()).await.status(), StatusCode::OK);
        let revoked_jti = Uuid::new_v4();
        assert_eq!(
            state1
                .try_revoke_jti(revoked_jti, Some("full_refund".into()))
                .unwrap(),
            1
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&state_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "state file should be written with 0600 perms");
        }

        // Rebuild a fresh RelayState via try_new (simulating restart/deploy)
        let state2 = RelayState::try_new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        )
        .expect("reload state file");
        assert!(
            state2.is_jti_revoked(revoked_jti),
            "revoked JTI must survive restart"
        );
        let app2 = router(state2.clone());
        let usage_resp = app2
            .clone()
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-persist-1")
                    .header("authorization", "Bearer internal-secret")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(usage_resp.status(), StatusCode::OK);
        let usage_body = json_body(usage_resp).await;
        assert_eq!(usage_body["month"], "2026-04");
        assert_eq!(usage_body["used"], 2);
        assert_eq!(usage_body["revoked_jti_count"], 1);

        // Advance clock by 3 months to 2026-07 -> persisting prunes 2026-04 (older than last 2 months)
        clock.set(Utc.with_ymd_and_hms(2026, 7, 2, 0, 0, 0).unwrap());
        assert_eq!(send_push(app2.clone()).await.status(), StatusCode::OK);
        let persisted_raw = std::fs::read_to_string(&state_path).unwrap();
        assert!(
            !persisted_raw.contains("2026-04"),
            "months older than latest 2 months must be pruned"
        );
        assert!(persisted_raw.contains("2026-07"));
        assert!(persisted_raw.contains(&revoked_jti.to_string()));

        // X-5e0eb11458: Corrupt state file must fail closed on startup instead of wiping revocations.
        std::fs::write(&state_path, b"{not valid json").unwrap();
        assert!(RelayState::try_new(cfg, Arc::new(RecordingForwarder::default()), clock,).is_err());

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn wildcard_license_quota_is_shared_by_jti_across_rotated_instance_ids() {
        let (sk_b64, pk_b64) = generate_keypair_b64().unwrap();
        let sk = parse_signing_key(&sk_b64).unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap();
        let lic = sign_license(
            &LicensePayload {
                jti: Uuid::new_v4(),
                tier: LicenseTier::PushRelayAddon,
                instance_id: "*".into(),
                customer_name: "Relay Addon Buyer".into(),
                customer_email: "ops@buyer.dev".into(),
                issued_at: now - Duration::days(1),
                expires_at: now + Duration::days(30),
                grace_days: 14,
                air_gapped: false,
                order_id: Some("ORD-WILD-1".into()),
            },
            &sk,
        )
        .unwrap();

        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.require_instance_auth = false;
        cfg.community_monthly_limit = 1;
        cfg.commercial_monthly_limit = 2;
        let state = RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(FixedClock::new(now)),
        );
        let app = router(state);

        let push_as = |app: Router, inst: &str, blob: &str| {
            let inst = inst.to_string();
            let blob = blob.to_string();
            async move {
                app.oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/push")
                        .header("content-type", "application/json")
                        .body(Body::from(
                            serde_json::json!({
                                "instance_id": inst,
                                "platform": "apns",
                                "device_token": "tok-1234567890",
                                "message_id": Uuid::new_v4(),
                                "channel_id": Uuid::new_v4(),
                                "workspace_id": Uuid::new_v4(),
                                "badge": 1,
                                "license_key": blob
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                )
                .await
                .unwrap()
            }
        };

        assert_eq!(
            push_as(app.clone(), "inst-rot-1", &lic).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push_as(app.clone(), "inst-rot-2", &lic).await.status(),
            StatusCode::OK
        );
        let r3 = push_as(app.clone(), "inst-rot-3", &lic).await;
        assert_eq!(r3.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn registration_prevents_tofu_squatting_and_enforces_ed25519_pop_and_enrollment() {
        let forwarder = HttpWakeupForwarder::new_with_dry_run(None, None, None, false);
        let err = forwarder
            .forward(&RelayPushRequest {
                instance_id: "inst-12345678".into(),
                platform: RelayPushPlatform::Apns,
                device_token: "tok-1234567890".into(),
                device_env: None,
                message_id: Uuid::new_v4(),
                channel_id: Uuid::new_v4(),
                workspace_id: Uuid::new_v4(),
                badge: Some(1),
                license_key: None,
            })
            .await
            .unwrap_err();
        match err {
            ForwardError::Upstream(msg) => assert!(msg.contains("not configured")),
            other => panic!("expected Upstream error, got {other:?}"),
        }

        let (lic_sk_b64, pk_b64) = generate_keypair_b64().unwrap();
        let lic_sk = parse_signing_key(&lic_sk_b64).unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let tmp_dir =
            std::env::temp_dir().join(format!("oarchat-relay-pop-test-{}", Uuid::new_v4()));
        let state_path = tmp_dir.join("relay-state.json");
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap(),
        ));

        let mut cfg =
            RelayConfig::with_durable_defaults(pk, "internal-secret".into(), state_path.clone());
        cfg.community_monthly_limit = 5;
        cfg.commercial_monthly_limit = 50;
        cfg.shared_instance_secret = Some("relay-hmac-master-secret".into());
        cfg.registration_enrollment_secret =
            Some("enroll-secret-0123456789abcdef0123456789".into());
        cfg.register_ip_max_per_hour = 20;
        cfg.register_subnet_max_per_hour = 20;
        let state = RelayState::try_new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        )
        .unwrap();
        let app = router(state.clone());
        let client_ip: IpAddr = "198.51.100.20".parse().unwrap();

        // 1. F-dfabacbf4f: Bare unauthenticated TOFU claim for arbitrary victim ID MUST fail with 401!
        let bare_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"instance_id":"inst-victim-corp"}"#))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(bare_resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(bare_resp).await["code"],
            "relay_registration_auth_required"
        );

        // 2. Ed25519 PoP with mismatched victim instance_id MUST fail with 400!
        let inst_kp = make_ed25519_keypair();
        let mut forged_id_req = build_signed_registration_request(&inst_kp, clock.now());
        forged_id_req.instance_id = "inst-victim-corp".into();
        let mismatch_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&forged_id_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(mismatch_resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(mismatch_resp).await["code"],
            "instance_id_pubkey_mismatch"
        );

        // 3. Ed25519 PoP with invalid signature MUST fail with 401!
        let mut bad_sig_req = build_signed_registration_request(&inst_kp, clock.now());
        bad_sig_req.signature = Some(URL_SAFE_NO_PAD.encode([0u8; 64]));
        let bad_sig_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&bad_sig_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(bad_sig_resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(bad_sig_resp).await["code"],
            "invalid_registration_signature"
        );

        // 4. Stale timestamp (> 300s skew) MUST fail with 401!
        let stale_req =
            build_signed_registration_request(&inst_kp, clock.now() - Duration::seconds(600));
        let stale_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&stale_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(stale_resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(stale_resp).await["code"],
            "registration_timestamp_expired"
        );

        // 5. Valid Ed25519 PoP succeeds, returns 64-hex token, and survives restart!
        let valid_req = build_signed_registration_request(&inst_kp, clock.now());
        let expected_id = valid_req.instance_id.clone();
        assert!(expected_id.starts_with(PUBKEY_INSTANCE_ID_PREFIX));
        let ok_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&valid_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        let ok_body = json_body(ok_resp).await;
        let tok = ok_body["auth_token"].as_str().unwrap().to_string();
        assert_eq!(tok.len(), 64);

        // 6. Replaying the exact signed registration request MUST be rejected with 401 (nonce replay)!
        let replay_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&valid_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(replay_resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(replay_resp).await["code"],
            "registration_nonce_replayed"
        );

        // 7. Re-registering the same pubkey ID with a fresh nonce returns 409 Conflict.
        let dup_req = build_signed_registration_request(&inst_kp, clock.now());
        let dup_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&dup_req).unwrap()))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), StatusCode::CONFLICT);

        // 8. Pre-provisioned HMAC token STILL works even if a registration record exists for that ID
        //    (F-dfabacbf4f: registration records can never lock out pre-provisioned credentials).
        let hmac_for_id = derive_instance_hmac_token("relay-hmac-master-secret", &expected_id);
        let push_with = |app: Router, inst: &str, bearer: &str, ip: IpAddr| {
            let inst = inst.to_string();
            let bearer = bearer.to_string();
            async move {
                app.oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/push")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {bearer}"))
                        .body(Body::from(
                            serde_json::json!({
                                "instance_id": inst,
                                "platform": "apns",
                                "device_token": "tok-1234567890",
                                "message_id": Uuid::new_v4(),
                                "channel_id": Uuid::new_v4(),
                                "workspace_id": Uuid::new_v4(),
                                "badge": 1
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                    ip,
                ))
                .await
                .unwrap()
            }
        };
        assert_eq!(
            push_with(app.clone(), &expected_id, &tok, client_ip)
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            push_with(app.clone(), &expected_id, &hmac_for_id, client_ip)
                .await
                .status(),
            StatusCode::OK
        );

        // 9. Operator enrollment via enrollment secret allows registering custom instance_id.
        let enroll_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header(
                        "authorization",
                        "Bearer enroll-secret-0123456789abcdef0123456789",
                    )
                    .body(Body::from(r#"{"instance_id":"inst-corp-enrolled-1"}"#))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(enroll_resp.status(), StatusCode::OK);
        let enroll_tok = json_body(enroll_resp).await["auth_token"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(
            push_with(app.clone(), "inst-corp-enrolled-1", &enroll_tok, client_ip)
                .await
                .status(),
            StatusCode::OK
        );

        // 10. Wildcard commercial license CANNOT enroll an arbitrary instance_id, but an
        //     instance-bound commercial license CAN.
        let wild_lic = sign_license(
            &LicensePayload {
                jti: Uuid::new_v4(),
                tier: LicenseTier::SelfHostedPro,
                instance_id: "*".into(),
                customer_name: "Wild".into(),
                customer_email: "w@acme.dev".into(),
                issued_at: clock.now() - Duration::days(1),
                expires_at: clock.now() + Duration::days(30),
                grace_days: 14,
                air_gapped: false,
                order_id: None,
            },
            &lic_sk,
        )
        .unwrap();
        let wild_reg = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "inst-wild-denied",
                            "license_key": wild_lic
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(wild_reg.status(), StatusCode::UNAUTHORIZED);

        let bound_lic = sign_license(
            &LicensePayload {
                jti: Uuid::new_v4(),
                tier: LicenseTier::SelfHostedPro,
                instance_id: "inst-lic-bound-1".into(),
                customer_name: "Bound".into(),
                customer_email: "b@acme.dev".into(),
                issued_at: clock.now() - Duration::days(1),
                expires_at: clock.now() + Duration::days(30),
                grace_days: 14,
                air_gapped: false,
                order_id: None,
            },
            &lic_sk,
        )
        .unwrap();
        let bound_reg = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "inst-lic-bound-1",
                            "license_key": bound_lic
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(bound_reg.status(), StatusCode::OK);

        // 11. Registered token hash survives restart from state_file.
        let reloaded =
            RelayState::try_new(cfg, Arc::new(RecordingForwarder::default()), clock).unwrap();
        assert_eq!(
            push_with(router(reloaded), &expected_id, &tok, client_ip)
                .await
                .status(),
            StatusCode::OK
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn self_registered_instances_cannot_multiply_monthly_community_quota_by_ip_or_subnet() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 9, 5, 10, 0, 0).unwrap(),
        ));

        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.community_monthly_limit = 2;
        cfg.community_ip_monthly_limit = Some(2);
        cfg.community_subnet_monthly_limit = Some(3);
        cfg.register_ip_max_per_hour = 3;
        cfg.register_ip_max_per_month = 4;
        cfg.register_subnet_max_per_hour = 4;
        cfg.register_subnet_max_per_month = 5;
        cfg.unused_registration_ttl_secs = 3600;

        let state = RelayState::new(cfg, Arc::new(RecordingForwarder::default()), clock.clone());
        let app = router(state.clone());

        let register_new = |app: Router, ip: IpAddr, ts: DateTime<Utc>| async move {
            let kp = make_ed25519_keypair();
            let req_body = build_signed_registration_request(&kp, ts);
            let resp = app
                .oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/register")
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&req_body).unwrap()))
                        .unwrap(),
                    ip,
                ))
                .await
                .unwrap();
            let status = resp.status();
            let body = json_body(resp).await;
            (status, req_body.instance_id, body)
        };

        let push = |app: Router, inst: &str, tok: &str, ip: IpAddr| {
            let inst = inst.to_string();
            let tok = tok.to_string();
            async move {
                app.oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/push")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {tok}"))
                        .body(Body::from(
                            serde_json::json!({
                                "instance_id": inst,
                                "platform": "apns",
                                "device_token": "tok-1234567890",
                                "message_id": Uuid::new_v4(),
                                "channel_id": Uuid::new_v4(),
                                "workspace_id": Uuid::new_v4(),
                                "badge": 1
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                    ip,
                ))
                .await
                .unwrap()
            }
        };

        let ip_a: IpAddr = "203.0.113.10".parse().unwrap();
        let ip_b: IpAddr = "203.0.113.11".parse().unwrap(); // same /24 subnet as ip_a
        let ip_c: IpAddr = "198.51.100.99".parse().unwrap(); // unrelated network

        // Register 2 distinct Ed25519 instances from ip_a
        let (s1, id1, b1) = register_new(app.clone(), ip_a, clock.now()).await;
        assert_eq!(s1, StatusCode::OK);
        let tok1 = b1["auth_token"].as_str().unwrap().to_string();

        let (s2, id2, b2) = register_new(app.clone(), ip_a, clock.now()).await;
        assert_eq!(s2, StatusCode::OK);
        let tok2 = b2["auth_token"].as_str().unwrap().to_string();

        // Exhaust the 2-push community cap via id1
        assert_eq!(
            push(app.clone(), &id1, &tok1, ip_a).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push(app.clone(), &id1, &tok1, ip_a).await.status(),
            StatusCode::OK
        );

        // F-241a9fbee6: Switching to freshly registered id2 from ip_a (OR even pushing from ip_c!)
        // MUST STILL hit 429 because id2 shares ip_a's registration-origin community quota!
        let r_same_ip = push(app.clone(), &id2, &tok2, ip_a).await;
        assert_eq!(r_same_ip.status(), StatusCode::TOO_MANY_REQUESTS);
        let r_diff_ip = push(app.clone(), &id2, &tok2, ip_c).await;
        assert_eq!(r_diff_ip.status(), StatusCode::TOO_MANY_REQUESTS);

        // Register id3 from sibling IP ip_b in the SAME /24 subnet:
        // Subnet cap is 3 (2 already spent by ip_a), so id3 gets 1 push and 2nd push hits 429!
        let (s3, id3, b3) = register_new(app.clone(), ip_b, clock.now()).await;
        assert_eq!(s3, StatusCode::OK);
        let tok3 = b3["auth_token"].as_str().unwrap().to_string();
        assert_eq!(
            push(app.clone(), &id3, &tok3, ip_b).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push(app.clone(), &id3, &tok3, ip_b).await.status(),
            StatusCode::TOO_MANY_REQUESTS
        );

        // Per-IP hourly registration limit (3/hr on ip_a): 3rd succeeds, 4th returns 429!
        let (s_a3, id_unused, _) = register_new(app.clone(), ip_a, clock.now()).await;
        assert_eq!(s_a3, StatusCode::OK);
        let (s_a4, _, _) = register_new(app.clone(), ip_a, clock.now()).await;
        assert_eq!(s_a4, StatusCode::TOO_MANY_REQUESTS);

        // Per-subnet hourly registration limit (4/hr on 203.0.113.0/24: 3 from ip_a + 1 from ip_b = 4):
        // Another IP in the same /24 MUST be rate limited!
        let ip_d: IpAddr = "203.0.113.44".parse().unwrap();
        let (s_sub, _, _) = register_new(app.clone(), ip_d, clock.now()).await;
        assert_eq!(s_sub, StatusCode::TOO_MANY_REQUESTS);

        // IPv6 /48 subnet aggregation prevents rotating addresses within a single /48 allocation!
        let v6_a: IpAddr = "2001:db8:abcd:1::1".parse().unwrap();
        let v6_b: IpAddr = "2001:db8:abcd:9999::2".parse().unwrap(); // same /48
        let (sv1, v6_id1, vb1) = register_new(app.clone(), v6_a, clock.now()).await;
        assert_eq!(sv1, StatusCode::OK);
        let v6_tok1 = vb1["auth_token"].as_str().unwrap().to_string();
        let (sv2, v6_id2, vb2) = register_new(app.clone(), v6_b, clock.now()).await;
        assert_eq!(sv2, StatusCode::OK);
        let v6_tok2 = vb2["auth_token"].as_str().unwrap().to_string();
        assert_eq!(
            push(app.clone(), &v6_id1, &v6_tok1, v6_a).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push(app.clone(), &v6_id1, &v6_tok1, v6_a).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push(app.clone(), &v6_id2, &v6_tok2, v6_b).await.status(),
            StatusCode::OK
        );
        // 4th push across the /48 exceeds community_subnet_monthly_limit (3)!
        assert_eq!(
            push(app.clone(), &v6_id2, &v6_tok2, v6_b).await.status(),
            StatusCode::TOO_MANY_REQUESTS
        );

        // Unused self-registration (`id_unused`) is evicted after `unused_registration_ttl_secs`!
        assert!(
            state
                .store
                .read()
                .unwrap()
                .registered_instances
                .contains_key(&id_unused)
        );
        clock.set(clock.now() + Duration::seconds(3601));
        {
            let mut guard = state.store.write().unwrap();
            prune_stale_registrations(&mut guard, &state.config, clock.now());
            assert!(!guard.registered_instances.contains_key(&id_unused));
            assert!(
                guard.registered_instances.contains_key(&id1),
                "active instance that pushed should not be evicted as unused"
            );
        }
    }

    #[tokio::test]
    async fn client_ip_extraction_never_trusts_unconfigured_private_or_absent_peers() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let cfg = RelayConfig::with_defaults(pk, "admin-secret".into());

        let mut hdrs = HeaderMap::new();
        hdrs.insert("cf-connecting-ip", "1.2.3.4".parse().unwrap());
        hdrs.insert("x-forwarded-for", "1.1.1.1, 198.51.100.7".parse().unwrap());

        // F-f612f50bc5: Absent peer MUST NOT trust X-Forwarded-For or cf-connecting-ip.
        assert_eq!(extract_client_ip(&cfg, &hdrs, None), "unknown");

        // F-f612f50bc5: Private, loopback, and link-local peers MUST NOT be trusted by default.
        for untrusted in [
            "127.0.0.1",
            "::1",
            "10.0.0.5",
            "172.16.1.2",
            "192.168.1.9",
            "169.254.1.1",
            "fe80::1",
            "203.0.113.55",
        ] {
            let peer: IpAddr = untrusted.parse().unwrap();
            assert_eq!(
                extract_client_ip(&cfg, &hdrs, Some(peer)),
                peer.to_string(),
                "unconfigured peer {untrusted} must not be trusted for forwarded headers"
            );
        }

        // Only explicitly configured `trusted_proxy_cidrs` honor forwarded headers.
        let mut proxy_cfg = cfg.clone();
        proxy_cfg.trusted_proxy_cidrs = parse_trusted_proxy_cidrs("10.0.0.0/24, ::1/128").unwrap();
        let trusted_peer: IpAddr = "10.0.0.10".parse().unwrap();
        let untrusted_private: IpAddr = "10.0.1.10".parse().unwrap();
        assert_eq!(
            extract_client_ip(&proxy_cfg, &hdrs, Some(trusted_peer)),
            "198.51.100.7"
        );
        assert_eq!(
            extract_client_ip(&proxy_cfg, &hdrs, Some(untrusted_private)),
            "10.0.1.10"
        );
        // IPv4-mapped IPv6 peer matches IPv4 CIDR cleanly.
        let mapped_peer: IpAddr = "::ffff:10.0.0.10".parse().unwrap();
        assert_eq!(
            extract_client_ip(&proxy_cfg, &hdrs, Some(mapped_peer)),
            "198.51.100.7"
        );
        // Rightmost-to-leftmost walk skips chained trusted proxies and stops at malformed entries.
        let mut chained = HeaderMap::new();
        chained.insert(
            "x-forwarded-for",
            "8.8.8.8, 198.51.100.42, 10.0.0.2".parse().unwrap(),
        );
        assert_eq!(
            extract_client_ip(&proxy_cfg, &chained, Some(trusted_peer)),
            "198.51.100.42"
        );
        let mut malformed = HeaderMap::new();
        malformed.insert("x-forwarded-for", "8.8.8.8, not-an-ip".parse().unwrap());
        assert_eq!(
            extract_client_ip(&proxy_cfg, &malformed, Some(trusted_peer)),
            "10.0.0.10"
        );

        // Explicit `trusted_forwarded_header` honored ONLY when peer is in `trusted_proxy_cidrs`.
        proxy_cfg.trusted_forwarded_header = Some("cf-connecting-ip".into());
        assert_eq!(
            extract_client_ip(&proxy_cfg, &hdrs, Some(trusted_peer)),
            "1.2.3.4"
        );
        assert_eq!(extract_client_ip(&proxy_cfg, &hdrs, None), "unknown");
        assert_eq!(
            extract_client_ip(&proxy_cfg, &hdrs, Some(untrusted_private)),
            "10.0.1.10"
        );
    }

    #[tokio::test]
    async fn internal_routes_enforce_pre_body_failed_auth_rate_limit_and_reason_cap() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 10, 1, 8, 0, 0).unwrap(),
        ));
        let mut cfg =
            RelayConfig::with_defaults(pk, "super-strong-internal-secret-0123456789abcdef".into());
        cfg.internal_auth_max_failures_per_window = 3;
        cfg.internal_auth_fail_window_secs = 600;
        let state = RelayState::new(cfg, Arc::new(RecordingForwarder::default()), clock.clone());
        let app = router(state.clone());
        let attacker_ip: IpAddr = "198.51.100.77".parse().unwrap();
        let other_ip: IpAddr = "198.51.100.88".parse().unwrap();

        // 1. Malformed JSON + bad token on POST /internal/v1/revocations MUST return 401
        //    (middleware rejects BEFORE Json body extraction, never 400/422!).
        let r1 = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/internal/v1/revocations")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer wrong-guess-1")
                    .body(Body::from("{invalid-json"))
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::UNAUTHORIZED);

        // 2. Failed auth on GET /internal/v1/usage/{id} shares the same per-IP limiter!
        let r2 = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-target-1")
                    .header("authorization", "Bearer wrong-guess-2")
                    .body(Body::empty())
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::UNAUTHORIZED);

        let r3 = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/internal/v1/revocations")
                    .header("content-type", "application/json")
                    .header("authorization", "Bearer wrong-guess-3")
                    .body(Body::from("{}"))
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::UNAUTHORIZED);

        // 3. 4th attempt from attacker_ip is locked out with 429 on BOTH internal endpoints!
        let r4_rev = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/internal/v1/revocations")
                    .header("content-type", "application/json")
                    .header(
                        "authorization",
                        "Bearer super-strong-internal-secret-0123456789abcdef",
                    )
                    .body(Body::from(
                        serde_json::json!({ "jti": Uuid::new_v4(), "reason": "test" }).to_string(),
                    ))
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(r4_rev.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(r4_rev.headers().contains_key(http::header::RETRY_AFTER));
        assert_eq!(
            json_body(r4_rev).await["code"],
            "internal_auth_rate_limited"
        );

        let r4_use = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-target-1")
                    .header("authorization", "Bearer wrong-guess-4")
                    .body(Body::empty())
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(r4_use.status(), StatusCode::TOO_MANY_REQUESTS);

        // 4. Legitimate caller from a different IP still succeeds, and oversized reason is rejected.
        let huge_reason = "x".repeat(MAX_REVOCATION_REASON_BYTES + 1);
        let bad_reason = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/internal/v1/revocations")
                    .header("content-type", "application/json")
                    .header(
                        "authorization",
                        "Bearer super-strong-internal-secret-0123456789abcdef",
                    )
                    .body(Body::from(
                        serde_json::json!({ "jti": Uuid::new_v4(), "reason": huge_reason })
                            .to_string(),
                    ))
                    .unwrap(),
                other_ip,
            ))
            .await
            .unwrap();
        assert_eq!(bad_reason.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            json_body(bad_reason).await["code"],
            "invalid_revocation_reason"
        );

        // 5. After window expires, valid request from attacker_ip succeeds again.
        clock.set(clock.now() + Duration::seconds(601));
        let recovered = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-target-1")
                    .header(
                        "authorization",
                        "Bearer super-strong-internal-secret-0123456789abcdef",
                    )
                    .body(Body::empty())
                    .unwrap(),
                attacker_ip,
            ))
            .await
            .unwrap();
        assert_eq!(recovered.status(), StatusCode::OK);

        // 6. Spoofing X-Forwarded-For from an untrusted private peer CANNOT bypass internal auth lockout.
        let untrusted_priv: IpAddr = "10.0.0.5".parse().unwrap();
        for i in 1..=3 {
            let r = app
                .clone()
                .oneshot(with_peer(
                    Request::builder()
                        .method("GET")
                        .uri("/internal/v1/usage/inst-target-1")
                        .header("x-forwarded-for", format!("198.51.100.{i}"))
                        .header("authorization", "Bearer bad-secret")
                        .body(Body::empty())
                        .unwrap(),
                    untrusted_priv,
                ))
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        }
        let r_locked = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-target-1")
                    .header("x-forwarded-for", "198.51.100.200")
                    .header("authorization", "Bearer bad-secret")
                    .body(Body::empty())
                    .unwrap(),
                untrusted_priv,
            ))
            .await
            .unwrap();
        assert_eq!(r_locked.status(), StatusCode::TOO_MANY_REQUESTS);

        // 7. public_router isolates /internal/v1/* completely when deployed on a separate listener.
        let pub_only = public_router(state);
        let isolated = pub_only
            .oneshot(
                Request::builder()
                    .method("GET")
                    .uri("/internal/v1/usage/inst-target-1")
                    .header(
                        "authorization",
                        "Bearer super-strong-internal-secret-0123456789abcdef",
                    )
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(isolated.status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn startup_env_validation_enforces_secret_strength_durable_state_and_proxy_cidrs() {
        let map_from = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            move |k: &str| map.get(k).cloned()
        };

        // C-1-g012: Short secret (< 32 chars) MUST be rejected in non-test startup (production & development).
        let short_prod = build_config_from_env_map(map_from(&[(
            "PUSH_RELAY_INTERNAL_SECRET",
            "too-short-secret",
        )]));
        assert!(short_prod.is_err());

        let short_dev = build_config_from_env_map(map_from(&[
            ("PUSH_RELAY_ENV", "development"),
            ("PUSH_RELAY_INTERNAL_SECRET", "short-dev-secret"),
        ]));
        assert!(short_dev.is_err());

        // Low-entropy repetitive 32-char secret rejected.
        let weak_rep = build_config_from_env_map(map_from(&[(
            "PUSH_RELAY_INTERNAL_SECRET",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        )]));
        assert!(weak_rep.is_err());

        // Missing internal secret in default production env rejected unless explicitly disabled.
        assert!(build_config_from_env_map(map_from(&[])).is_err());

        // Strong 32+ char secret in production defaults to durable state file & empty trusted_proxy_cidrs!
        let strong = "k9P2mX7qL4vR8nW1zB5cD0fG3hJ6tY9u";
        let ok_prod =
            build_config_from_env_map(map_from(&[("PUSH_RELAY_INTERNAL_SECRET", strong)]))
                .expect("strong production config should succeed");
        assert_eq!(
            ok_prod.state_file,
            Some(PathBuf::from(DEFAULT_RELAY_STATE_FILE))
        );
        assert!(ok_prod.require_durable_state);
        assert!(ok_prod.require_instance_auth);
        assert!(ok_prod.trusted_proxy_cidrs.is_empty());
        assert!(!ok_prod.allow_unverified_tofu);

        // X-5e0eb11458: Volatile state forbidden in production/staging.
        assert!(
            build_config_from_env_map(map_from(&[
                ("PUSH_RELAY_INTERNAL_SECRET", strong),
                ("PUSH_RELAY_ALLOW_VOLATILE_STATE", "true"),
            ]))
            .is_err()
        );

        // F-f612f50bc5: Forwarded header without trusted proxy CIDRs rejected.
        assert!(
            build_config_from_env_map(map_from(&[
                ("PUSH_RELAY_INTERNAL_SECRET", strong),
                ("PUSH_RELAY_TRUST_FORWARDED_HEADER", "cf-connecting-ip"),
            ]))
            .is_err()
        );
        let with_proxy = build_config_from_env_map(map_from(&[
            ("PUSH_RELAY_INTERNAL_SECRET", strong),
            (
                "PUSH_RELAY_TRUSTED_PROXY_CIDRS",
                "10.0.0.1/32, 127.0.0.1/32",
            ),
            ("PUSH_RELAY_TRUST_FORWARDED_HEADER", "x-real-ip"),
        ]))
        .expect("valid proxy CIDRs + forwarded header");
        assert_eq!(with_proxy.trusted_proxy_cidrs.len(), 2);

        // Test environment allows short test secret & volatile opt-in.
        let ok_test = build_config_from_env_map(map_from(&[
            ("PUSH_RELAY_ENV", "test"),
            ("PUSH_RELAY_INTERNAL_SECRET", "test-secret"),
            ("PUSH_RELAY_ALLOW_VOLATILE_STATE", "true"),
        ]))
        .expect("test env config");
        assert!(!ok_test.require_durable_state);
        assert!(ok_test.state_file.is_none());
    }

    #[tokio::test]
    async fn rejects_colon_instance_id_and_rolls_back_upstream_failures() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let mut cfg = RelayConfig::with_defaults(pk, "admin-secret".into());
        cfg.require_instance_auth = false;
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap(),
        ));
        let app = router(RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        ));

        let bad_push = serde_json::json!({
            "instance_id": "lic:00000000-0000-0000-0000-000000000001",
            "platform": "apns",
            "device_token": "tok-1",
            "workspace_id": Uuid::new_v4(),
            "channel_id": Uuid::new_v4(),
            "message_id": Uuid::new_v4()
        });
        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(bad_push.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert_eq!(json_body(resp).await["code"], "invalid_instance_id");

        // Upstream failure rolls back usage (including community cip:/csub: buckets) cleanly.
        struct AlwaysFailForwarder;
        #[async_trait]
        impl RelayForwarder for AlwaysFailForwarder {
            async fn forward(&self, _: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
                Err(ForwardError::Upstream("mock upstream 502".into()))
            }
        }
        let fail_state = RelayState::new(cfg, Arc::new(AlwaysFailForwarder), clock);
        let fail_app = router(fail_state.clone());
        let fail_resp = fail_app
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/push")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "inst-rollback-zero",
                            "platform": "apns",
                            "device_token": "tok-1234567890",
                            "workspace_id": Uuid::new_v4(),
                            "channel_id": Uuid::new_v4(),
                            "message_id": Uuid::new_v4()
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                "198.51.100.5".parse().unwrap(),
            ))
            .await
            .unwrap();
        assert_eq!(fail_resp.status(), StatusCode::BAD_GATEWAY);
        let guard = fail_state.store.read().unwrap();
        assert!(
            guard.usage.is_empty(),
            "all zero-usage buckets (instance + cip/csub) must be removed after upstream rollback"
        );
        assert!(guard.last_tier.is_empty());
    }

    #[tokio::test]
    async fn legacy_v1_state_file_migrates_and_never_locks_out_preprovisioned_hmac() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let tmp_dir = std::env::temp_dir().join(format!("oarchat-relay-v1-mig-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let state_path = tmp_dir.join("relay-state.json");
        let legacy_tok = "legacy-tofu-secret-token-value";
        let revoked_jti = Uuid::new_v4();
        let v1_json = serde_json::json!({
            "usage": [],
            "last_tier": {},
            "revoked_jtis": [revoked_jti],
            "revocation_reasons": {},
            "registered_instance_token_hashes": {
                "inst-legacy-sq": sha256_hex(legacy_tok)
            }
        });
        std::fs::write(&state_path, serde_json::to_vec(&v1_json).unwrap()).unwrap();

        let mut cfg =
            RelayConfig::with_durable_defaults(pk, "internal-secret".into(), state_path.clone());
        cfg.shared_instance_secret = Some("ops-shared-master-secret".into());
        let state = RelayState::try_new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(SystemRelayClock),
        )
        .unwrap();
        assert!(state.is_jti_revoked(revoked_jti));
        let app = router(state);
        let peer: IpAddr = "198.51.100.33".parse().unwrap();

        // Both the migrated legacy TOFU token AND the pre-provisioned HMAC token authenticate cleanly!
        let hmac_tok = derive_instance_hmac_token("ops-shared-master-secret", "inst-legacy-sq");
        for tok in [legacy_tok, hmac_tok.as_str()] {
            let resp = app
                .clone()
                .oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/push")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {tok}"))
                        .body(Body::from(
                            serde_json::json!({
                                "instance_id": "inst-legacy-sq",
                                "platform": "apns",
                                "device_token": "tok-1234567890",
                                "message_id": Uuid::new_v4(),
                                "channel_id": Uuid::new_v4(),
                                "workspace_id": Uuid::new_v4(),
                                "badge": 1
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                    peer,
                ))
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn commercial_license_registration_rejects_case_variant_quota_splitting() {
        let (sk_b64, pk_b64) = generate_keypair_b64().unwrap();
        let sk = parse_signing_key(&sk_b64).unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 6, 15, 12, 0, 0).unwrap();
        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.registration_enrollment_secret = Some("enroll-secret-0123456789abcdef012345".into());
        let state = RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(FixedClock::new(now)),
        );
        let app = router(state);
        let client_ip: IpAddr = "198.51.100.77".parse().unwrap();

        let lic = sign_license(
            &LicensePayload {
                jti: Uuid::new_v4(),
                tier: LicenseTier::SelfHostedPro,
                instance_id: "inst-case-bound-1".into(),
                customer_name: "Acme Corp".into(),
                customer_email: "ops@acme.example".into(),
                issued_at: now - ChronoDuration::days(1),
                expires_at: now + ChronoDuration::days(365),
                grace_days: 14,
                air_gapped: false,
                order_id: None,
            },
            &sk,
        )
        .unwrap();

        // Case-mutated instance_id MUST be rejected (cannot mint extra Enrolled instances).
        let bad_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "INST-CASE-BOUND-1",
                            "license_key": lic
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::UNAUTHORIZED);

        // Exact-case instance_id succeeds once.
        let ok_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "inst-case-bound-1",
                            "license_key": lic
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);

        // Case-variant re-registration even with operator enrollment secret must conflict (409).
        let conflict_resp = app
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header(
                        "authorization",
                        "Bearer enroll-secret-0123456789abcdef012345",
                    )
                    .body(Body::from(
                        serde_json::json!({
                            "instance_id": "Inst-Case-Bound-1"
                        })
                        .to_string(),
                    ))
                    .unwrap(),
                client_ip,
            ))
            .await
            .unwrap();
        assert_eq!(conflict_resp.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn default_config_disables_idle_eviction_and_env_configures_registration_ttls() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap(),
        ));
        let cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        assert_eq!(cfg.unused_registration_ttl_secs, 0);
        assert_eq!(cfg.inactive_registration_ttl_secs, 0);

        let state = RelayState::new(cfg, Arc::new(RecordingForwarder::default()), clock.clone());
        let app = router(state.clone());
        let peer: IpAddr = "198.51.100.12".parse().unwrap();

        // Register two Ed25519 PubkeyBound instances: one never pushes, one pushes once.
        let kp_unused = make_ed25519_keypair();
        let req_unused = build_signed_registration_request(&kp_unused, clock.now());
        let id_unused = req_unused.instance_id.clone();
        let resp1 = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&req_unused).unwrap()))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        let tok_unused = json_body(resp1).await["auth_token"]
            .as_str()
            .unwrap()
            .to_string();

        let kp_idle = make_ed25519_keypair();
        let req_idle = build_signed_registration_request(&kp_idle, clock.now());
        let id_idle = req_idle.instance_id.clone();
        let resp2 = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&req_idle).unwrap()))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        let tok_idle = json_body(resp2).await["auth_token"]
            .as_str()
            .unwrap()
            .to_string();

        let push_once = |app: Router, inst: &str, tok: &str| {
            let inst = inst.to_string();
            let tok = tok.to_string();
            async move {
                app.oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/push")
                        .header("content-type", "application/json")
                        .header("authorization", format!("Bearer {tok}"))
                        .body(Body::from(
                            serde_json::json!({
                                "instance_id": inst,
                                "platform": "apns",
                                "device_token": "tok-1234567890",
                                "message_id": Uuid::new_v4(),
                                "channel_id": Uuid::new_v4(),
                                "workspace_id": Uuid::new_v4(),
                                "badge": 1
                            })
                            .to_string(),
                        ))
                        .unwrap(),
                    peer,
                ))
                .await
                .unwrap()
            }
        };
        assert_eq!(
            push_once(app.clone(), &id_idle, &tok_idle).await.status(),
            StatusCode::OK
        );

        // Advance clock by 180 days: default TTL=0 must keep BOTH registrations intact.
        clock.set(clock.now() + Duration::days(180));
        {
            let mut guard = state.store.write().unwrap();
            prune_stale_registrations(&mut guard, &state.config, clock.now());
            assert!(guard.registered_instances.contains_key(&id_unused));
            assert!(guard.registered_instances.contains_key(&id_idle));
        }
        assert_eq!(
            push_once(app.clone(), &id_unused, &tok_unused)
                .await
                .status(),
            StatusCode::OK
        );
        assert_eq!(
            push_once(app.clone(), &id_idle, &tok_idle).await.status(),
            StatusCode::OK
        );

        // Env parsing exposes both TTL knobs and rejects invalid values.
        let map_from = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, String> = pairs
                .iter()
                .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
                .collect();
            move |k: &str| map.get(k).cloned()
        };
        let strong = "k9P2mX7qL4vR8nW1zB5cD0fG3hJ6tY9u";
        let default_env_cfg =
            build_config_from_env_map(map_from(&[("PUSH_RELAY_INTERNAL_SECRET", strong)])).unwrap();
        assert_eq!(default_env_cfg.unused_registration_ttl_secs, 0);
        assert_eq!(default_env_cfg.inactive_registration_ttl_secs, 0);

        let custom_env_cfg = build_config_from_env_map(map_from(&[
            ("PUSH_RELAY_INTERNAL_SECRET", strong),
            ("PUSH_RELAY_UNUSED_REGISTRATION_TTL_SECS", "604800"),
            ("PUSH_RELAY_INACTIVE_REGISTRATION_TTL_SECS", "7776000"),
        ]))
        .unwrap();
        assert_eq!(custom_env_cfg.unused_registration_ttl_secs, 604_800);
        assert_eq!(custom_env_cfg.inactive_registration_ttl_secs, 7_776_000);

        assert!(
            build_config_from_env_map(map_from(&[
                ("PUSH_RELAY_INTERNAL_SECRET", strong),
                ("PUSH_RELAY_UNUSED_REGISTRATION_TTL_SECS", "not-a-number"),
            ]))
            .is_err()
        );
        assert!(
            build_config_from_env_map(map_from(&[
                ("PUSH_RELAY_INTERNAL_SECRET", strong),
                (
                    "PUSH_RELAY_INACTIVE_REGISTRATION_TTL_SECS",
                    "18446744073709551615",
                ),
            ]))
            .is_err()
        );
    }

    #[tokio::test]
    async fn registration_timestamp_skew_rejects_extreme_i64_values_without_panic_or_wrap() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let now = Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap();
        let cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        let state = RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(FixedClock::new(now)),
        );
        let app = router(state);
        let peer: IpAddr = "198.51.100.41".parse().unwrap();
        let kp = make_ed25519_keypair();
        let pk_arr: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
        let inst_id = derive_pubkey_instance_id(&pk_arr);

        let wrap_bypass_ts = now.timestamp().wrapping_sub(i64::MIN);
        for extreme_ts in [i64::MIN, i64::MAX, wrap_bypass_ts] {
            let nonce = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
            let msg = registration_signing_message(&inst_id, extreme_ts, &nonce);
            let sig = kp.sign(msg.as_bytes());
            let req_body = RegisterRelayInstanceRequest {
                instance_id: inst_id.clone(),
                public_key: Some(URL_SAFE_NO_PAD.encode(pk_arr)),
                timestamp: Some(extreme_ts),
                nonce: Some(nonce),
                signature: Some(URL_SAFE_NO_PAD.encode(sig.as_ref())),
                license_key: None,
            };
            let resp = app
                .clone()
                .oneshot(with_peer(
                    Request::builder()
                        .method("POST")
                        .uri("/v1/relay/register")
                        .header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&req_body).unwrap()))
                        .unwrap(),
                    peer,
                ))
                .await
                .unwrap();
            assert_eq!(
                resp.status(),
                StatusCode::UNAUTHORIZED,
                "extreme timestamp {extreme_ts} must be rejected without panic or wrap bypass"
            );
            assert_eq!(
                json_body(resp).await["code"],
                "registration_timestamp_expired"
            );
        }
    }

    #[tokio::test]
    async fn internal_auth_rate_limit_is_atomic_under_concurrent_burst() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let mut cfg =
            RelayConfig::with_defaults(pk, "super-strong-internal-secret-0123456789abcdef".into());
        cfg.internal_auth_max_failures_per_window = 3;
        cfg.internal_auth_fail_window_secs = 600;
        let state = RelayState::new(
            cfg,
            Arc::new(RecordingForwarder::default()),
            Arc::new(SystemRelayClock),
        );
        let app = router(state);
        let attacker_ip: IpAddr = "198.51.100.91".parse().unwrap();

        let mut handles = Vec::new();
        for i in 0..20usize {
            let app_c = app.clone();
            handles.push(tokio::spawn(async move {
                app_c
                    .oneshot(with_peer(
                        Request::builder()
                            .method("GET")
                            .uri("/internal/v1/usage/inst-burst-test")
                            .header("authorization", format!("Bearer wrong-guess-{i}"))
                            .body(Body::empty())
                            .unwrap(),
                        attacker_ip,
                    ))
                    .await
                    .unwrap()
                    .status()
            }));
        }

        let mut unauthorized = 0usize;
        let mut rate_limited = 0usize;
        for h in handles {
            match h.await.unwrap() {
                StatusCode::UNAUTHORIZED => unauthorized += 1,
                StatusCode::TOO_MANY_REQUESTS => rate_limited += 1,
                other => panic!("unexpected status in concurrent burst: {other}"),
            }
        }
        assert_eq!(
            unauthorized, 3,
            "exactly max_failures concurrent requests may reach auth check"
        );
        assert_eq!(
            rate_limited, 17,
            "remaining concurrent requests must be locked out with 429"
        );
    }

    #[tokio::test]
    async fn registration_persistence_failure_rolls_back_atomically_and_allows_retry() {
        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let tmp_dir =
            std::env::temp_dir().join(format!("oarchat-relay-rollback-test-{}", Uuid::new_v4()));
        let state_path = tmp_dir.join("relay-state.json");
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 9, 1, 12, 0, 0).unwrap(),
        ));
        let cfg =
            RelayConfig::with_durable_defaults(pk, "internal-secret".into(), state_path.clone());
        let state =
            RelayState::try_new(cfg, Arc::new(RecordingForwarder::default()), clock.clone())
                .unwrap();
        let app = router(state.clone());
        let peer: IpAddr = "198.51.100.66".parse().unwrap();

        // Replace `state_path` with a directory so `std::fs::rename` fails deterministically
        // with EISDIR (even when tests run as root).
        std::fs::remove_file(&state_path).unwrap();
        std::fs::create_dir(&state_path).unwrap();

        let kp = make_ed25519_keypair();
        let failing_req = build_signed_registration_request(&kp, clock.now());
        let inst_id = failing_req.instance_id.clone();

        let resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&failing_req).unwrap()))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            json_body(resp).await["code"],
            "relay_state_persistence_failed"
        );

        // Both registered_instances and monthly regip/regsub counters must be rolled back.
        {
            let guard = state.store.read().unwrap();
            assert!(!guard.registered_instances.contains_key(&inst_id));
            assert!(
                guard.usage.is_empty(),
                "monthly registration usage buckets must be rolled back on persist failure"
            );
        }

        // Restore writable file target: retry with the SAME Ed25519 keypair (fresh nonce)
        // must succeed with 200 OK (not 409 from a leaked registration).
        std::fs::remove_dir(&state_path).unwrap();
        let retry_req = build_signed_registration_request(&kp, clock.now());
        let retry_resp = app
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&retry_req).unwrap()))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(retry_resp.status(), StatusCode::OK);
        assert!(
            state
                .store
                .read()
                .unwrap()
                .registered_instances
                .contains_key(&inst_id)
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn require_enrollment_secret_blocks_commercial_license_pubkey_and_tofu_bypasses() {
        let (sk_b64, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 10, 1, 12, 0, 0).unwrap(),
        ));
        let enroll_secret = "operator-enrollment-secret-strong-32chars";
        let admin_secret = "internal-admin-secret-strong-32chars-xyz";

        // 1. Env parsing persists `require_enrollment_secret` and rejects `ALLOW_UNVERIFIED_TOFU=true`
        //    even in `development`.
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("APP_ENV".into(), "development".into());
        env.insert("OARCHAT_LICENSE_PUBLIC_KEY".into(), pk_b64.clone());
        env.insert("PUSH_RELAY_INTERNAL_SECRET".into(), admin_secret.into());
        env.insert("PUSH_RELAY_ENROLLMENT_SECRET".into(), enroll_secret.into());
        env.insert("PUSH_RELAY_REQUIRE_ENROLLMENT_SECRET".into(), "true".into());
        env.insert("PUSH_RELAY_ALLOW_VOLATILE_STATE".into(), "true".into());
        let parsed_cfg =
            build_config_from_env_map(|k| env.get(k).cloned()).expect("valid enrollment-gated env");
        assert!(parsed_cfg.require_enrollment_secret);
        assert!(!parsed_cfg.allow_pubkey_self_registration);
        assert!(!parsed_cfg.allow_unverified_tofu);

        let mut env_tofu = env.clone();
        env_tofu.insert("PUSH_RELAY_ALLOW_UNVERIFIED_TOFU".into(), "true".into());
        let tofu_err = build_config_from_env_map(|k| env_tofu.get(k).cloned())
            .expect_err("ALLOW_UNVERIFIED_TOFU=true must fail when REQUIRE_ENROLLMENT_SECRET=true");
        assert!(tofu_err.contains("PUSH_RELAY_ALLOW_UNVERIFIED_TOFU"));

        // 2. Runtime enforcement (even if programmatic config left pubkey/TOFU enabled):
        let mut cfg = RelayConfig::with_defaults(pk, admin_secret.into());
        cfg.require_durable_state = false;
        cfg.registration_enrollment_secret = Some(enroll_secret.into());
        cfg.require_enrollment_secret = true;
        cfg.allow_pubkey_self_registration = true;
        cfg.allow_unverified_tofu = true;

        let state =
            RelayState::try_new(cfg, Arc::new(RecordingForwarder::default()), clock.clone())
                .unwrap();
        let app = router(state.clone());
        let peer: IpAddr = "198.51.100.77".parse().unwrap();

        // Valid instance-bound commercial `.oar-license` MUST NOT bypass `require_enrollment_secret`.
        let sk = parse_signing_key(&sk_b64).unwrap();
        let lic = sign_license(
            &LicensePayload {
                jti: Uuid::new_v4(),
                tier: LicenseTier::SelfHostedPro,
                instance_id: "inst-commercial-bypass".into(),
                customer_name: "External".into(),
                customer_email: "ext@example.test".into(),
                issued_at: clock.now() - Duration::days(1),
                expires_at: clock.now() + Duration::days(364),
                grace_days: 14,
                air_gapped: false,
                order_id: Some("ord-ext-1".into()),
            },
            &sk,
        )
        .unwrap();
        let lic_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({
                            "instance_id": "inst-commercial-bypass",
                            "license_key": lic,
                        }))
                        .unwrap(),
                    ))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(lic_resp.status(), StatusCode::UNAUTHORIZED);

        // Ed25519 self-registration without enrollment bearer MUST fail with 401.
        let kp = make_ed25519_keypair();
        let pop_req = build_signed_registration_request(&kp, clock.now());
        let pop_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&pop_req).unwrap()))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(pop_resp.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(
            json_body(pop_resp).await["code"],
            "relay_enrollment_required"
        );

        // Bare TOFU without enrollment bearer MUST fail with 401.
        let tofu_resp = app
            .clone()
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::to_vec(&serde_json::json!({ "instance_id": "inst-bare-tofu" }))
                            .unwrap(),
                    ))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(tofu_resp.status(), StatusCode::UNAUTHORIZED);

        // Valid enrollment bearer succeeds with 200 OK.
        let ok_resp = app
            .oneshot(with_peer(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header("authorization", format!("Bearer {enroll_secret}"))
                    .body(Body::from(
                        serde_json::to_vec(
                            &serde_json::json!({ "instance_id": "inst-enrolled-ok" }),
                        )
                        .unwrap(),
                    ))
                    .unwrap(),
                peer,
            ))
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
    }

    #[test]
    fn validate_upstream_wakeup_url_blocks_non_https_and_ssrf_targets() {
        // Production mode (`allow_local_dev = false`) requires https and public hosts.
        assert!(validate_upstream_wakeup_url("https://gateway.example.com/wake", false).is_ok());
        assert!(validate_upstream_wakeup_url("http://gateway.example.com/wake", false).is_err());
        assert!(validate_upstream_wakeup_url("https://127.0.0.1/wake", false).is_err());
        assert!(validate_upstream_wakeup_url("https://[::1]/wake", false).is_err());
        assert!(validate_upstream_wakeup_url("https://10.0.0.5/wake", false).is_err());
        assert!(validate_upstream_wakeup_url("https://169.254.169.254/latest", false).is_err());
        assert!(
            validate_upstream_wakeup_url("https://metadata.google.internal/v1", false).is_err()
        );
        assert!(validate_upstream_wakeup_url("https://localhost:8443/wake", false).is_err());

        // Local dev dry-run mode allows loopback HTTP, but STILL blocks cloud metadata & private LAN.
        assert!(validate_upstream_wakeup_url("http://127.0.0.1:9999/wake", true).is_ok());
        assert!(validate_upstream_wakeup_url("http://localhost:9999/wake", true).is_ok());
        assert!(validate_upstream_wakeup_url("http://169.254.169.254/latest", true).is_err());
        assert!(validate_upstream_wakeup_url("https://10.0.0.5/wake", true).is_err());
    }
}
