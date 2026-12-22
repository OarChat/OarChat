//! OarChat Official Zero-Plaintext (ID-Only) Push Relay Service.
//!
//! Architecture & Privacy Guarantees:
//! - Strictly ID-Only (`#[serde(deny_unknown_fields)]`): accepts ONLY opaque identifiers
//!   (`instance_id`, `workspace_id`, `channel_id`, `message_id`, `platform`, `device_token`,
//!   `device_env`, `badge`, optional `.oar-license`). Message plaintext, titles, previews, and
//!   sender names are structurally rejected.
//! - Instance authentication + UTC calendar month (`YYYY-MM`) quota enforcement:
//!   - Community instances (AGPLv3): 1,500 pushes / UTC calendar month (free).
//!   - Self-Hosted Pro / Business with valid non-revoked Ed25519 `.oar-license`: 500,000 pushes / month.
//!   - Revoked `jti` (refund / chargeback): commercial tier immediately rejected, falls back to Community 1,500 cap.
//! - Internal management APIs protected by bearer secret:
//!   - `POST /internal/v1/revocations`
//!   - `GET /internal/v1/usage/{instance_id}`

use async_trait::async_trait;
use axum::extract::{ConnectInfo, FromRequestParts, Path, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Utc};
use hmac::{Hmac, Mac};
use oarchat_license::{
    COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT, COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT, LicenseTier,
    verify_offline,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const MAX_UPSTREAM_ERROR_BODY_BYTES: usize = 8 * 1024;
const DEFAULT_MAX_REGISTERED_INSTANCES: usize = 50_000;
const DEFAULT_MAX_TRACKED_INSTANCES_PER_MONTH: usize = 50_000;
const DEFAULT_REGISTER_IP_MAX_PER_HOUR: u32 = 20;
const REGISTER_IP_WINDOW_SECS: i64 = 3600;
const MAX_REGISTER_IP_WINDOWS: usize = 10_000;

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
/// configured, forwards strictly ID-Only JSON payloads (zero plaintext); otherwise acts as a
/// silent wake-up sink suitable for staging/local verification.
pub struct HttpWakeupForwarder {
    http: reqwest::Client,
    upstream_apns_url: Option<String>,
    upstream_fcm_url: Option<String>,
    upstream_bearer: Option<String>,
    allow_dry_run_noop: bool,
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
                .timeout(std::time::Duration::from_secs(10))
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
        let mut builder = self.http.post(url).json(&payload);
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
    pub require_instance_auth: bool,
    pub community_monthly_limit: u64,
    pub commercial_monthly_limit: u64,
    pub state_file: Option<PathBuf>,
    pub max_registered_instances: usize,
    pub max_tracked_instances_per_month: usize,
    pub register_ip_max_per_hour: u32,
    pub trusted_forwarded_header: Option<String>,
}

impl RelayConfig {
    pub fn with_defaults(license_public_key: [u8; 32], internal_admin_secret: String) -> Self {
        Self {
            license_public_key,
            internal_admin_secret,
            shared_instance_secret: None,
            instance_secrets: HashMap::new(),
            require_instance_auth: false,
            community_monthly_limit: COMMUNITY_PUSH_RELAY_MONTHLY_LIMIT,
            commercial_monthly_limit: COMMERCIAL_PUSH_RELAY_MONTHLY_LIMIT,
            state_file: None,
            max_registered_instances: DEFAULT_MAX_REGISTERED_INSTANCES,
            max_tracked_instances_per_month: DEFAULT_MAX_TRACKED_INSTANCES_PER_MONTH,
            register_ip_max_per_hour: DEFAULT_REGISTER_IP_MAX_PER_HOUR,
            trusted_forwarded_header: None,
        }
    }
}

#[derive(Default)]
struct RelayStore {
    /// `(instance_id, YYYY-MM)` -> monthly count
    usage: HashMap<(String, String), u64>,
    last_tier: HashMap<String, String>,
    revoked_jtis: HashSet<Uuid>,
    revocation_reasons: HashMap<Uuid, String>,
    /// TOFU first-registration binding: `instance_id` -> `hex(SHA-256(auth_token))`
    registered_instance_token_hashes: HashMap<String, String>,
    /// In-memory per-IP registration rate-limit windows: `ip` -> `(window_start, count)`
    register_ip_windows: HashMap<String, (DateTime<Utc>, u32)>,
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
    #[serde(default)]
    registered_instance_token_hashes: HashMap<String, String>,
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
    // Prevent unbounded `last_tier` growth from ephemeral/spoofed instance IDs
    let active_instances: HashSet<&str> =
        store.usage.keys().map(|(inst, _)| inst.as_str()).collect();
    store
        .last_tier
        .retain(|inst, _| active_instances.contains(inst.as_str()));
}

fn load_store_from_file(path: &FsPath) -> RelayStore {
    if !path.exists() {
        return RelayStore::default();
    }
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            tracing::error!(path = %path.display(), error = %err, "failed to read push relay state file; starting empty");
            return RelayStore::default();
        }
    };
    let parsed: PersistedRelayState = match serde_json::from_slice(&bytes) {
        Ok(p) => p,
        Err(err) => {
            tracing::error!(path = %path.display(), error = %err, "failed to parse push relay state file; starting empty");
            return RelayStore::default();
        }
    };
    let mut store = RelayStore {
        usage: HashMap::with_capacity(parsed.usage.len()),
        last_tier: parsed.last_tier,
        revoked_jtis: parsed.revoked_jtis.into_iter().collect(),
        revocation_reasons: parsed.revocation_reasons,
        registered_instance_token_hashes: parsed.registered_instance_token_hashes,
        register_ip_windows: HashMap::new(),
    };
    for entry in parsed.usage {
        store
            .usage
            .insert((entry.instance_id, entry.month), entry.count);
    }
    store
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
        let mut f = std::fs::File::create(&tmp_path)?;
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
    pub fn new(
        config: RelayConfig,
        forwarder: Arc<dyn RelayForwarder>,
        clock: Arc<dyn RelayClock>,
    ) -> Self {
        let mut initial = config
            .state_file
            .as_deref()
            .map(load_store_from_file)
            .unwrap_or_default();
        prune_old_months(&mut initial, clock.now());
        Self {
            config: Arc::new(config),
            store: Arc::new(RwLock::new(initial)),
            persist_lock: Arc::new(Mutex::new(())),
            forwarder,
            clock,
        }
    }

    fn build_persist_snapshot(&self) -> PersistedRelayState {
        let mut guard = self.store.write().expect("relay store lock");
        prune_old_months(&mut guard, self.clock.now());
        let mut usage: Vec<PersistedUsageEntry> = guard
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
        let mut revoked_jtis: Vec<Uuid> = guard.revoked_jtis.iter().copied().collect();
        revoked_jtis.sort();
        PersistedRelayState {
            usage,
            last_tier: guard.last_tier.clone(),
            revoked_jtis,
            revocation_reasons: guard.revocation_reasons.clone(),
            registered_instance_token_hashes: guard.registered_instance_token_hashes.clone(),
        }
    }

    fn persist_if_configured(&self) {
        let Some(ref path) = self.config.state_file else {
            return;
        };
        let _io_guard = self.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
        let snapshot = self.build_persist_snapshot();
        if let Err(err) = write_state_atomic(path, &snapshot) {
            tracing::error!(path = %path.display(), error = %err, "failed to atomically persist push relay state");
        }
    }

    /// Offloads atomic file write + `fsync` to Tokio's blocking pool so async HTTP workers
    /// never stall on disk I/O while preserving immediate durability before responding.
    async fn persist_if_configured_async(&self) {
        let Some(path) = self.config.state_file.clone() else {
            return;
        };
        let this = self.clone();
        let _ = tokio::task::spawn_blocking(move || {
            let _io_guard = this.persist_lock.lock().unwrap_or_else(|e| e.into_inner());
            let snapshot = this.build_persist_snapshot();
            if let Err(err) = write_state_atomic(&path, &snapshot) {
                tracing::error!(path = %path.display(), error = %err, "failed to atomically persist push relay state");
            }
        })
        .await;
    }

    pub fn is_jti_revoked(&self, jti: Uuid) -> bool {
        self.store
            .read()
            .expect("relay store lock")
            .revoked_jtis
            .contains(&jti)
    }

    pub fn revoke_jti(&self, jti: Uuid, reason: Option<String>) -> usize {
        let total = self.revoke_jti_in_memory(jti, reason);
        self.persist_if_configured();
        total
    }

    fn revoke_jti_in_memory(&self, jti: Uuid, reason: Option<String>) -> usize {
        let mut guard = self.store.write().expect("relay store lock");
        guard.revoked_jtis.insert(jti);
        if let Some(reason) = reason.filter(|r| !r.trim().is_empty()) {
            guard.revocation_reasons.insert(jti, reason);
        }
        guard.revoked_jtis.len()
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RegisterRelayInstanceRequest {
    pub instance_id: String,
}

#[derive(Debug, Serialize)]
pub struct RegisterRelayInstanceResponse {
    pub instance_id: String,
    pub auth_token: String,
    pub community_monthly_limit: u64,
}

fn sha256_hex(input: &str) -> String {
    hex::encode(Sha256::digest(input.as_bytes()))
}

fn generate_tofu_secret_token() -> String {
    // Distill 366 bits of OS CSPRNG entropy (3 × UUIDv4) via SHA-256 into a 32-byte (64-hex) secret.
    let mut hasher = Sha256::new();
    for _ in 0..3 {
        hasher.update(Uuid::new_v4().as_bytes());
    }
    hex::encode(hasher.finalize())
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

fn extract_client_ip(config: &RelayConfig, headers: &HeaderMap, peer: Option<IpAddr>) -> String {
    let trust_forwarded = peer.is_none_or(|ip| match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback() || v6.is_unique_local() || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    });
    if trust_forwarded {
        // Security (P1-1): Never blindly trust unauthenticated `cf-connecting-ip` or leftmost
        // `x-forwarded-for`. Only read an explicitly configured header (or the rightmost hop
        // appended by the trusted reverse proxy in `x-forwarded-for`).
        if let Some(ref hdr_name) = config.trusted_forwarded_header {
            let hdr_lower = hdr_name.trim().to_ascii_lowercase();
            if let Some(raw) = headers
                .get(hdr_lower.as_str())
                .and_then(|v| v.to_str().ok())
            {
                let candidate = if hdr_lower == "x-forwarded-for" {
                    raw.rsplit(',').map(str::trim).find(|s| !s.is_empty())
                } else {
                    Some(raw.trim()).filter(|s| !s.is_empty())
                };
                if let Some(ip_str) = candidate
                    && let Ok(parsed) = ip_str.parse::<IpAddr>()
                {
                    return parsed.to_string();
                }
            }
        } else if let Some(raw) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
            && let Some(rightmost) = raw.rsplit(',').map(str::trim).find(|s| !s.is_empty())
            && let Ok(parsed) = rightmost.parse::<IpAddr>()
        {
            return parsed.to_string();
        }
    }
    peer.map_or_else(|| "unknown".to_string(), |ip| ip.to_string())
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
    let client_ip = extract_client_ip(&state.config, &headers, peer_ip);
    let auth_token = {
        let mut store = state.store.write().expect("relay store lock");
        // Enforce per-IP hourly registration rate limit with strict memory cap against spoof storms.
        let window_cutoff = now - ChronoDuration::seconds(REGISTER_IP_WINDOW_SECS);
        if !store.register_ip_windows.contains_key(&client_ip)
            && store.register_ip_windows.len() >= MAX_REGISTER_IP_WINDOWS
        {
            store
                .register_ip_windows
                .retain(|_, (started, _)| *started > window_cutoff);
            if store.register_ip_windows.len() >= MAX_REGISTER_IP_WINDOWS
                && let Some(oldest_key) = store
                    .register_ip_windows
                    .iter()
                    .min_by_key(|(_, (started, _))| *started)
                    .map(|(k, _)| k.clone())
            {
                store.register_ip_windows.remove(&oldest_key);
            }
        }
        let max_per_hour = state.config.register_ip_max_per_hour.max(1);
        let entry = store
            .register_ip_windows
            .entry(client_ip)
            .or_insert((now, 0));
        if entry.0 <= window_cutoff {
            *entry = (now, 0);
        }
        if entry.1 >= max_per_hour {
            return error_response(
                StatusCode::TOO_MANY_REQUESTS,
                RelayErrorBody {
                    code: "relay_register_rate_limited".into(),
                    message: "Too many instance registrations from this IP; retry later".into(),
                    used: None,
                    limit: Some(u64::from(max_per_hour)),
                    reset_at: Some(entry.0 + ChronoDuration::seconds(REGISTER_IP_WINDOW_SECS)),
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        entry.1 = entry.1.saturating_add(1);

        // TOFU first-binding lock: reject re-registration for any already-claimed instance_id.
        if store
            .registered_instance_token_hashes
            .contains_key(instance_id)
            || state.config.instance_secrets.contains_key(instance_id)
        {
            return error_response(
                StatusCode::CONFLICT,
                RelayErrorBody {
                    code: "instance_already_registered".into(),
                    message: "instance_id is already registered (TOFU binding locked)".into(),
                    used: None,
                    limit: None,
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        if store.registered_instance_token_hashes.len() >= state.config.max_registered_instances {
            return error_response(
                StatusCode::SERVICE_UNAVAILABLE,
                RelayErrorBody {
                    code: "relay_registration_capacity_reached".into(),
                    message: "Push relay instance registration capacity reached".into(),
                    used: None,
                    limit: Some(state.config.max_registered_instances as u64),
                    reset_at: None,
                    tier: None,
                    license_revoked: false,
                },
            );
        }
        let tok = generate_tofu_secret_token();
        let tok_hash = sha256_hex(&tok);
        store
            .registered_instance_token_hashes
            .insert(instance_id.to_string(), tok_hash);
        tok
    };
    state.persist_if_configured_async().await;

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

pub fn router(state: RelayState) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/v1/relay/register", post(handle_register_instance))
        .route("/v1/relay/push", post(handle_relay_push))
        .route("/internal/v1/revocations", post(handle_revoke_jti))
        .route("/internal/v1/usage/{instance_id}", get(handle_get_usage))
        .with_state(state)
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

fn constant_time_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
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

fn authorize_instance(state: &RelayState, headers: &HeaderMap, instance_id: &str) -> bool {
    let bearer = extract_bearer(headers);
    if let Some(expected) = state.config.instance_secrets.get(instance_id) {
        return bearer.is_some_and(|tok| constant_time_eq(tok, expected));
    }
    // TOFU-registered instances must present their bound high-entropy token (no HMAC fallback).
    if let Some(stored_hash) = state
        .store
        .read()
        .expect("relay store lock")
        .registered_instance_token_hashes
        .get(instance_id)
        .cloned()
    {
        return bearer.is_some_and(|tok| constant_time_eq(&sha256_hex(tok), &stored_hash));
    }
    // Backwards compatibility: allow ops pre-provisioned HMAC tokens when no TOFU record exists.
    if let Some(shared) = state.config.shared_instance_secret.as_deref() {
        let Some(tok) = bearer else {
            return false;
        };
        let derived = derive_instance_hmac_token(shared, instance_id);
        return constant_time_eq(tok, shared) || constant_time_eq(tok, &derived);
    }
    !state.config.require_instance_auth
}

fn authorize_internal(config: &RelayConfig, headers: &HeaderMap) -> bool {
    if config.internal_admin_secret.trim().is_empty() {
        return false;
    }
    extract_bearer(headers).is_some_and(|tok| constant_time_eq(tok, &config.internal_admin_secret))
}

async fn healthz() -> impl IntoResponse {
    Json(serde_json::json!({ "status": "ok", "service": "oarchat-push-relay" }))
}

fn error_response(status: StatusCode, body: RelayErrorBody) -> Response {
    (status, Json(body)).into_response()
}

async fn handle_relay_push(
    State(state): State<RelayState>,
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

    if !authorize_instance(&state, &headers, instance_id) {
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
    }

    let now = state.clock.now();
    let month = utc_month_key(now);
    let reset_at = next_utc_month_start(now);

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

    // Reserve 1 quota unit atomically under write lock before forwarding.
    // Security (P0-6): For commercial `.oar-license` keys (including wildcard `instance_id = "*"`),
    // also enforce the monthly quota against `(lic:<jti>, YYYY-MM)` so rotating `instance_id`
    // can NEVER multiply a single license's 500,000/month cap across N instances.
    let license_bucket = active_license_jti.map(|jti| (format!("lic:{jti}"), month.clone()));
    let reserved_count = {
        let mut store = state.store.write().expect("relay store lock");
        let inst_key = (instance_id.to_string(), month.clone());
        if !store.usage.contains_key(&inst_key) {
            let tracked_in_month = store
                .usage
                .keys()
                .filter(|(k, m)| m == &month && !k.starts_with("lic:"))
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
        let inst_cur = *store.usage.get(&inst_key).unwrap_or(&0);
        let lic_cur = license_bucket
            .as_ref()
            .map(|k| *store.usage.get(k).unwrap_or(&0))
            .unwrap_or(0);
        let effective_cur = inst_cur.max(lic_cur);
        if effective_cur >= limit {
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
                    used: Some(effective_cur),
                    limit: Some(limit),
                    reset_at: Some(reset_at),
                    tier: Some(effective_tier.as_str().to_string()),
                    license_revoked,
                },
            );
        }
        let inst_next = inst_cur + 1;
        store.usage.insert(inst_key, inst_next);
        let lic_next = if let Some(ref lk) = license_bucket {
            let n = lic_cur + 1;
            store.usage.insert(lk.clone(), n);
            n
        } else {
            0
        };
        store
            .last_tier
            .insert(instance_id.to_string(), effective_tier.as_str().to_string());
        inst_next.max(lic_next)
    };
    state.persist_if_configured_async().await;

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
            // Roll back reserved counts on transient upstream error so customer is not charged,
            // and prune newly-created zero-usage entries so failed pushes never bloat memory.
            {
                let mut store = state.store.write().expect("relay store lock");
                let key = (instance_id.to_string(), month);
                if let Some(v) = store.usage.get_mut(&key) {
                    if *v <= 1 {
                        store.usage.remove(&key);
                    } else {
                        *v -= 1;
                    }
                }
                if !store.usage.keys().any(|(inst, _)| inst == instance_id) {
                    store.last_tier.remove(instance_id);
                }
                if let Some(ref lk) = license_bucket
                    && let Some(v) = store.usage.get_mut(lk)
                {
                    if *v <= 1 {
                        store.usage.remove(lk);
                    } else {
                        *v -= 1;
                    }
                }
            }
            state.persist_if_configured_async().await;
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
    let total = state.revoke_jti_in_memory(req.jti, req.reason);
    state.persist_if_configured_async().await;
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
    let now = state.clock.now();
    let month = utc_month_key(now);
    let reset_at = next_utc_month_start(now);
    let store = state.store.read().expect("relay store lock");
    let used = *store
        .usage
        .get(&(instance_id.clone(), month.clone()))
        .unwrap_or(&0);
    let last_tier = store
        .last_tier
        .get(&instance_id)
        .cloned()
        .unwrap_or_else(|| LicenseTier::Community.as_str().to_string());
    let revoked_jti_count = store.revoked_jtis.len();

    (
        StatusCode::OK,
        Json(InstanceUsageResponse {
            instance_id,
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
            "instance_id": "inst-1",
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
        cfg.community_monthly_limit = 2; // small cap for crisp unit testing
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

        // 4. Revoke JTI via internal API (refund/chargeback) -> immediately drops back to community cap (2 -> 429)!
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
    async fn atomic_state_file_persists_usage_and_revoked_jtis_across_restart_and_prunes_old_months()
     {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let tmp_dir = std::env::temp_dir().join(format!("oarchat-relay-test-{}", Uuid::new_v4()));
        let state_path = tmp_dir.join("relay-state.json");

        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 4, 15, 12, 0, 0).unwrap(),
        ));
        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.state_file = Some(state_path.clone());
        cfg.community_monthly_limit = 5;

        let state1 = RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        );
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

        // Record 2 pushes in 2026-04 and revoke a JTI
        assert_eq!(send_push(app1.clone()).await.status(), StatusCode::OK);
        assert_eq!(send_push(app1.clone()).await.status(), StatusCode::OK);
        let revoked_jti = Uuid::new_v4();
        assert_eq!(
            state1.revoke_jti(revoked_jti, Some("full_refund".into())),
            1
        );
        assert!(state_path.exists());

        // Rebuild a fresh RelayState from the same state_file (simulating restart/deploy)
        let state2 = RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        );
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

        // Two requests across two different instance_ids exhaust the 2-push commercial JTI limit
        assert_eq!(
            push_as(app.clone(), "inst-rot-1", &lic).await.status(),
            StatusCode::OK
        );
        assert_eq!(
            push_as(app.clone(), "inst-rot-2", &lic).await.status(),
            StatusCode::OK
        );
        // Rotating to a third instance_id with the same wildcard license MUST hit 429!
        let r3 = push_as(app.clone(), "inst-rot-3", &lic).await;
        assert_eq!(r3.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn unconfigured_http_forwarder_fails_closed_without_dry_run_and_register_enforces_tofu() {
        let forwarder = HttpWakeupForwarder::new_with_dry_run(None, None, None, false);
        let err = forwarder
            .forward(&RelayPushRequest {
                instance_id: "inst-1".into(),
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

        let (_, pk_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pk_b64).unwrap();
        let tmp_dir =
            std::env::temp_dir().join(format!("oarchat-relay-tofu-test-{}", Uuid::new_v4()));
        let state_path = tmp_dir.join("relay-state.json");
        let mut cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        cfg.community_monthly_limit = 5;
        cfg.commercial_monthly_limit = 50;
        cfg.shared_instance_secret = Some("relay-hmac-master-secret".into());
        cfg.require_instance_auth = true;
        cfg.state_file = Some(state_path.clone());
        cfg.register_ip_max_per_hour = 3;
        cfg.max_tracked_instances_per_month = 2;
        let clock = Arc::new(FixedClock::new(
            Utc.with_ymd_and_hms(2026, 8, 10, 12, 0, 0).unwrap(),
        ));
        let state = RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        );
        let app = router(state.clone());

        // 1. First TOFU registration issues a random 64-hex token (NOT derived from shared HMAC).
        let reg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.10")
                    .body(Body::from(r#"{"instance_id":"inst-selfhost-demo"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(reg_resp.status(), StatusCode::OK);
        let reg_body = json_body(reg_resp).await;
        let tok = reg_body["auth_token"].as_str().unwrap().to_string();
        assert_eq!(tok.len(), 64);
        assert_ne!(
            tok,
            derive_instance_hmac_token("relay-hmac-master-secret", "inst-selfhost-demo")
        );

        // 2. Duplicate TOFU registration for the same instance_id is rejected with 409 Conflict.
        let dup_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.10")
                    .body(Body::from(r#"{"instance_id":"inst-selfhost-demo"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(dup_resp.status(), StatusCode::CONFLICT);

        // 3. Once TOFU-bound, legacy HMAC token is rejected for that instance_id; TOFU token succeeds.
        let hmac_tok = derive_instance_hmac_token("relay-hmac-master-secret", "inst-selfhost-demo");
        let push_with = |app: Router, inst: &str, bearer: &str| {
            let inst = inst.to_string();
            let bearer = bearer.to_string();
            async move {
                app.oneshot(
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
                )
                .await
                .unwrap()
            }
        };
        assert_eq!(
            push_with(app.clone(), "inst-selfhost-demo", &hmac_tok)
                .await
                .status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            push_with(app.clone(), "inst-selfhost-demo", &tok)
                .await
                .status(),
            StatusCode::OK
        );

        // 4. Unregistered pre-provisioned instance still accepts legacy HMAC token.
        let legacy_hmac = derive_instance_hmac_token("relay-hmac-master-secret", "inst-legacy-ops");
        assert_eq!(
            push_with(app.clone(), "inst-legacy-ops", &legacy_hmac)
                .await
                .status(),
            StatusCode::OK
        );

        // 5. Monthly tracked instances cap (2) blocks a 3rd distinct instance with 503.
        let third_hmac = derive_instance_hmac_token("relay-hmac-master-secret", "inst-third-cap");
        assert_eq!(
            push_with(app.clone(), "inst-third-cap", &third_hmac)
                .await
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );

        // 6. Per-IP register rate limit (3/hr: 2 calls already made from 203.0.113.10) triggers 429 on 4th.
        let r3 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.10")
                    .body(Body::from(r#"{"instance_id":"inst-selfhost-two"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        let r4 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/v1/relay/register")
                    .header("content-type", "application/json")
                    .header("x-forwarded-for", "203.0.113.10")
                    .body(Body::from(r#"{"instance_id":"inst-selfhost-three"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r4.status(), StatusCode::TOO_MANY_REQUESTS);

        // 7. TOFU token hash survives restart from state_file.
        let reloaded = RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            clock.clone(),
        );
        let app2 = router(reloaded);
        assert_eq!(
            push_with(app2.clone(), "inst-selfhost-demo", &tok)
                .await
                .status(),
            StatusCode::OK
        );

        // 8. Upstream failure rolls back usage and prunes zero-usage entry cleanly.
        struct AlwaysFailForwarder;
        #[async_trait]
        impl RelayForwarder for AlwaysFailForwarder {
            async fn forward(&self, _: &RelayPushRequest) -> Result<ForwardResult, ForwardError> {
                Err(ForwardError::Upstream("mock upstream 502".into()))
            }
        }
        let mut fail_cfg = RelayConfig::with_defaults(pk, "internal-secret".into());
        fail_cfg.require_instance_auth = false;
        let fail_state = RelayState::new(fail_cfg, Arc::new(AlwaysFailForwarder), clock);
        let fail_app = router(fail_state.clone());
        let fail_resp = push_with(fail_app, "inst-rollback-zero", "ignored").await;
        assert_eq!(fail_resp.status(), StatusCode::BAD_GATEWAY);
        {
            let guard = fail_state.store.read().unwrap();
            assert!(
                guard.usage.is_empty(),
                "zero-usage bucket must be removed after upstream rollback"
            );
            assert!(
                guard.last_tier.is_empty(),
                "last_tier entry must be removed when no usage remains"
            );
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[tokio::test]
    async fn rejects_colon_instance_id_and_hardens_client_ip_extraction() {
        let (_, pub_b64) = generate_keypair_b64().unwrap();
        let pk = parse_public_key_bytes(&pub_b64).unwrap();
        let mut cfg = RelayConfig::with_defaults(pk, "admin-secret".into());
        cfg.require_instance_auth = false;
        let app = router(RelayState::new(
            cfg.clone(),
            Arc::new(RecordingForwarder::default()),
            Arc::new(SystemRelayClock),
        ));

        // P0-4: `instance_id` containing `:` (e.g. attempting to collide with `lic:<jti>`) must be rejected with 400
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

        // P1-1: Never blindly trust spoofed `cf-connecting-ip` or leftmost `x-forwarded-for`
        let mut hdrs = HeaderMap::new();
        hdrs.insert("cf-connecting-ip", "1.2.3.4".parse().unwrap());
        hdrs.insert("x-forwarded-for", "1.1.1.1, 198.51.100.7".parse().unwrap());
        assert_eq!(extract_client_ip(&cfg, &hdrs, None), "198.51.100.7");
        // Direct public peer must ignore forged forwarded headers completely
        let pub_peer: IpAddr = "203.0.113.55".parse().unwrap();
        assert_eq!(
            extract_client_ip(&cfg, &hdrs, Some(pub_peer)),
            "203.0.113.55"
        );

        // Only honor `cf-connecting-ip` when explicitly configured via `trusted_forwarded_header`
        let mut cf_cfg = cfg;
        cf_cfg.trusted_forwarded_header = Some("cf-connecting-ip".into());
        assert_eq!(extract_client_ip(&cf_cfg, &hdrs, None), "1.2.3.4");
    }
}
