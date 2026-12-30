//! OarChat Pulse — Native Web Analytics, 3-Layer IVT Anti-Fraud & Progressive AdGuard.
//! Zero Cloudflare dependency; powered natively by Rust/Axum + PostgreSQL 16 (+ optional Redis).

pub mod api;
pub mod config;
pub mod crawler_ip;
pub mod geoip;
pub mod ingest;
pub mod jobs;
pub mod public_share;
pub mod query;
pub mod scoring;

use crate::analytics::config::AnalyticsConfig;
use crate::analytics::crawler_ip::CrawlerIpDirectory;
use crate::analytics::geoip::GeoIpResolver;
use crate::analytics::scoring::AdGuardMode;
use crate::dynamic_config::ConfigCrypto;
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use chrono::{DateTime, Utc};
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, mpsc, watch};
use uuid::Uuid;

/// Validates external `site_id` syntax before DB lookup or per-site bucket allocation (Round-2 High #3).
pub fn is_valid_site_id_format(site_id: &str) -> bool {
    !site_id.is_empty()
        && site_id.len() <= 64
        && site_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Embedded `f.js` tracker asset (verified at build/CI time by `xtask analytics-sdk-verify`).
pub const TRACKER_JS: &str = include_str!("../../assets/analytics_sdk/f.js");

/// Constant-time byte-slice equality (replaces deprecated `ring::constant_time`).
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b.iter())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// Encrypts a secret string into a Base64-encoded AES-256-GCM string suitable for `text` DB columns.
pub fn encrypt_secret_b64(
    crypto: &ConfigCrypto,
    domain: &str,
    plain: &str,
) -> anyhow::Result<String> {
    let ct = crypto.encrypt_text(domain, plain)?;
    Ok(BASE64.encode(ct))
}

/// Decrypts a Base64-encoded AES-256-GCM string produced by `encrypt_secret_b64`.
pub fn decrypt_secret_b64(
    crypto: &ConfigCrypto,
    domain: &str,
    encoded: &str,
) -> anyhow::Result<String> {
    let raw = BASE64.decode(encoded.trim().as_bytes())?;
    crypto.decrypt_text(domain, &raw)
}

/// A fully scored analytics event ready for batch append into `analytics_events`.
#[derive(Debug, Clone)]
pub struct QueuedAnalyticsEvent {
    pub site_id: String,
    pub received_at: DateTime<Utc>,
    pub kind: String, // "pageview" | "event" | "leave" | "vitals"
    pub visitor_id: String,
    pub session_id: String,
    pub path: String,
    pub referrer_host: Option<String>,
    pub channel_group: String,
    pub country: String,
    pub region: String,
    pub city: String,
    pub asn_label: String,
    pub browser: String,
    pub os: String,
    pub device: String,
    pub screen_size: String,
    pub utm_source: Option<String>,
    pub utm_campaign: Option<String>,
    pub utm_medium: Option<String>,
    pub ft_source: Option<String>,
    pub click_id: Option<String>,
    pub event_name: Option<String>,
    pub revenue_cents: i64,
    pub engaged_ms: i32,
    pub scroll_pct: i16,
    pub rage_clicks: i16,
    pub dead_clicks: i16,
    pub js_errors: i16,
    pub lcp_ms: Option<f64>,
    pub inp_ms: Option<f64>,
    pub cls_score: Option<f64>,
    pub fcp_ms: Option<f64>,
    pub ttfb_ms: Option<f64>,
    pub ip_subnet_hash: Option<String>,
    pub fp_hash: Option<String>,
    pub subnet_kind: Option<String>,
    pub user_agent: String,
    pub verdict: String,
    pub crawler_category: Option<String>,
    pub crawler_verified: bool,
    pub bot_score: i16,
    pub bot_flags: i32,
    pub proxied: bool,
    /// Optional auto-honeypot composite blocklist `(subnet_kind, ip_subnet_hash, fp_hash)`
    /// persisted by the single background batch writer instead of spawning per-event tasks (High #10).
    pub auto_blocklist: Option<(String, String, String)>,
}

/// Cached per-site runtime metadata decrypted in memory for hot-path `/in` and `/v`.
#[derive(Debug, Clone)]
pub struct SiteRuntimeMeta {
    pub id: String,
    pub workspace_id: Uuid,
    pub name: String,
    pub allowed_domains: Vec<String>,
    pub timezone: String,
    pub proxy_secret: String,
    pub site_pepper: Vec<u8>,
    pub adguard_mode: AdGuardMode,
    pub shadow_until: Option<DateTime<Utc>>,
    pub consent_free: bool,
    pub honeypot_enabled: bool,
    pub android_sensors_enabled: bool,
    pub env_corroboration_enabled: bool,
    pub clean_max_score: i16,
    pub suspect_max_score: i16,
    pub raw_retain_days: i32,
    pub public_token_hash: Option<String>,
    pub linked_channel_id: Option<Uuid>,
    pub cached_at: Instant,
}

impl SiteRuntimeMeta {
    pub fn primary_domain(&self) -> &str {
        self.allowed_domains
            .first()
            .map(String::as_str)
            .unwrap_or(&self.name)
    }

    pub fn is_shadow_active(&self) -> bool {
        self.shadow_until.is_some_and(|until| until > Utc::now())
    }
}

#[derive(Debug, Default)]
pub struct AnalyticsCounters {
    pub events_ingested: AtomicU64,
    pub events_dropped_queue_full: AtomicU64,
    pub events_dropped_rate_limited: AtomicU64,
    pub events_written: AtomicU64,
    pub events_quarantined: AtomicU64,
    pub verify_requests: AtomicU64,
    pub verify_blocked: AtomicU64,
    pub verify_shadow_flagged: AtomicU64,
}

impl AnalyticsCounters {
    pub fn render_prometheus(&self) -> String {
        format!(
            concat!(
                "# HELP oarchat_pulse_events_ingested_total Total Pulse analytics events accepted.\n",
                "# TYPE oarchat_pulse_events_ingested_total counter\n",
                "oarchat_pulse_events_ingested_total {}\n",
                "# HELP oarchat_pulse_events_dropped_queue_full_total Pulse events dropped due to full bounded mpsc queue.\n",
                "# TYPE oarchat_pulse_events_dropped_queue_full_total counter\n",
                "oarchat_pulse_events_dropped_queue_full_total {}\n",
                "# HELP oarchat_pulse_events_dropped_rate_limited_total Pulse events rejected by per-site token bucket.\n",
                "# TYPE oarchat_pulse_events_dropped_rate_limited_total counter\n",
                "oarchat_pulse_events_dropped_rate_limited_total {}\n",
                "# HELP oarchat_pulse_events_written_total Pulse events persisted to PG16 daily partitions.\n",
                "# TYPE oarchat_pulse_events_written_total counter\n",
                "oarchat_pulse_events_written_total {}\n",
                "# HELP oarchat_pulse_events_quarantined_total Pulse events persisted to quarantine fallback.\n",
                "# TYPE oarchat_pulse_events_quarantined_total counter\n",
                "oarchat_pulse_events_quarantined_total {}\n",
                "# HELP oarchat_pulse_verify_requests_total Total AdGuard /v verification calls.\n",
                "# TYPE oarchat_pulse_verify_requests_total counter\n",
                "oarchat_pulse_verify_requests_total {}\n",
                "# HELP oarchat_pulse_verify_blocked_total AdGuard /v active blocks.\n",
                "# TYPE oarchat_pulse_verify_blocked_total counter\n",
                "oarchat_pulse_verify_blocked_total {}\n",
                "# HELP oarchat_pulse_verify_shadow_flagged_total AdGuard /v shadow-mode flagged visits.\n",
                "# TYPE oarchat_pulse_verify_shadow_flagged_total counter\n",
                "oarchat_pulse_verify_shadow_flagged_total {}\n",
            ),
            self.events_ingested.load(Ordering::Relaxed),
            self.events_dropped_queue_full.load(Ordering::Relaxed),
            self.events_dropped_rate_limited.load(Ordering::Relaxed),
            self.events_written.load(Ordering::Relaxed),
            self.events_quarantined.load(Ordering::Relaxed),
            self.verify_requests.load(Ordering::Relaxed),
            self.verify_blocked.load(Ordering::Relaxed),
            self.verify_shadow_flagged.load(Ordering::Relaxed),
        )
    }
}

#[derive(Debug)]
struct TokenBucket {
    tokens: f64,
    last: Instant,
    rate: f64,
    burst: f64,
}

impl TokenBucket {
    fn is_refilled(&self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens + elapsed * self.rate >= self.burst
    }
}

#[derive(Debug)]
struct TokenBucketState {
    map: HashMap<String, TokenBucket>,
    last_prune: Instant,
}

impl Default for TokenBucketState {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

#[derive(Debug, Default)]
pub struct PerSiteTokenBuckets {
    state: Mutex<TokenBucketState>,
}

const MAX_TOKEN_BUCKETS: usize = 8192;
const PRUNE_INTERVAL: Duration = Duration::from_secs(15);

impl PerSiteTokenBuckets {
    pub fn allow(&self, site_id: &str, rps: u32) -> bool {
        self.allow_n(site_id, rps, 1)
    }

    /// Consumes `cost` tokens (clamped to `>= 1`) for `site_id`, with throttled pruning and
    /// eviction evaluated using each bucket's own `rate`/`burst` so legitimate sites are never
    /// locked out or prematurely evicted (Round-2 High #3).
    pub fn allow_n(&self, site_id: &str, rps: u32, cost: u32) -> bool {
        let rate = f64::from(rps.max(1));
        let burst = (rate * 3.0).max(30.0);
        let need = f64::from(cost.max(1));
        let now = Instant::now();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.map.len() >= MAX_TOKEN_BUCKETS
            && now.saturating_duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            st.map.retain(|_, b| {
                let idle = now.saturating_duration_since(b.last);
                if idle >= Duration::from_secs(120) {
                    return false;
                }
                !(b.is_refilled(now) && idle >= Duration::from_secs(5))
            });
            st.last_prune = now;
        }
        if !st.map.contains_key(site_id) && st.map.len() >= MAX_TOKEN_BUCKETS {
            // Reclaim a single bucket when strictly at capacity without repeating an unthrottled
            // full-table `retain`, evaluating each bucket against its OWN `rate`/`burst` so
            // actively throttled high-RPS sites are not misclassified as refilled by low-RPS callers.
            if let Some(evict_key) = st
                .map
                .iter()
                .min_by_key(|(_, b)| (!b.is_refilled(now), b.last))
                .map(|(k, _)| k.clone())
            {
                st.map.remove(&evict_key);
            }
        }
        if let Some(b) = st.map.get_mut(site_id) {
            let elapsed = now.saturating_duration_since(b.last).as_secs_f64();
            b.rate = rate;
            b.burst = burst;
            b.tokens = (b.tokens + elapsed * rate).min(burst);
            b.last = now;
            if b.tokens >= need {
                b.tokens -= need;
                true
            } else {
                false
            }
        } else {
            let mut b = TokenBucket {
                tokens: burst,
                last: now,
                rate,
                burst,
            };
            let allowed = if b.tokens >= need {
                b.tokens -= need;
                true
            } else {
                false
            };
            st.map.insert(site_id.to_string(), b);
            allowed
        }
    }
}

#[derive(Debug)]
struct SubnetBurstState {
    counts: HashMap<(String, String), (Instant, u32)>,
    last_prune: Instant,
}

impl Default for SubnetBurstState {
    fn default() -> Self {
        Self {
            counts: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

#[derive(Debug, Default)]
pub struct SubnetBurstTracker {
    state: Mutex<SubnetBurstState>,
}

const MAX_SUBNET_BURST_ENTRIES: usize = 16_384;

impl SubnetBurstTracker {
    pub fn record_and_count(&self, site_id: &str, subnet_hash: &str) -> u32 {
        let now = Instant::now();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.counts.len() >= MAX_SUBNET_BURST_ENTRIES
            && now.saturating_duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            st.counts
                .retain(|_, (ts, _)| now.saturating_duration_since(*ts) < Duration::from_secs(60));
            st.last_prune = now;
        }
        let key = (site_id.to_string(), subnet_hash.to_string());
        if !st.counts.contains_key(&key)
            && st.counts.len() >= MAX_SUBNET_BURST_ENTRIES
            && let Some(oldest_key) = st
                .counts
                .iter()
                .min_by_key(|(_, (ts, _))| *ts)
                .map(|(k, _)| k.clone())
        {
            st.counts.remove(&oldest_key);
        }
        let entry = st.counts.entry(key).or_insert((now, 0));
        if now.saturating_duration_since(entry.0) >= Duration::from_secs(60) {
            entry.0 = now;
            entry.1 = 1;
        } else {
            entry.1 = entry.1.saturating_add(1);
        }
        entry.1
    }

    pub fn peek_count(&self, site_id: &str, subnet_hash: &str) -> u32 {
        let now = Instant::now();
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.counts
            .get(&(site_id.to_string(), subnet_hash.to_string()))
            .filter(|(ts, _)| now.saturating_duration_since(*ts) < Duration::from_secs(60))
            .map(|(_, c)| *c)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
struct CachedPublicShare {
    payload: Arc<serde_json::Value>,
    expires_at: Instant,
}

#[derive(Debug)]
struct PublicShareCacheState {
    entries: HashMap<String, CachedPublicShare>,
    /// Level-triggered watch channels eliminate Notify lost-wakeup races (Round-2 High #4).
    in_flight: HashMap<String, watch::Sender<bool>>,
    last_prune: Instant,
}

impl Default for PublicShareCacheState {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            in_flight: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

pub enum SingleflightSlot {
    Hit(Arc<serde_json::Value>),
    Leader,
    Follower(watch::Receiver<bool>),
}

#[derive(Debug, Default)]
pub struct PublicShareCache {
    state: Mutex<PublicShareCacheState>,
}

const MAX_PUBLIC_SHARE_CACHE: usize = 1024;

impl PublicShareCache {
    pub fn get(&self, key: &str) -> Option<Arc<serde_json::Value>> {
        let now = Instant::now();
        let st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries
            .get(key)
            .filter(|e| e.expires_at > now)
            .map(|e| Arc::clone(&e.payload))
    }

    /// Acquires a singleflight slot so concurrent misses on the same `(site_id, period)` coalesce
    /// onto ONE database query with level-triggered watch notification (High #15 & Round-2 High #4).
    pub fn acquire_slot(&self, key: &str) -> SingleflightSlot {
        let now = Instant::now();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(hit) = st.entries.get(key).filter(|e| e.expires_at > now) {
            return SingleflightSlot::Hit(Arc::clone(&hit.payload));
        }
        if let Some(tx) = st.in_flight.get(key) {
            return SingleflightSlot::Follower(tx.subscribe());
        }
        let (tx, _rx) = watch::channel(false);
        st.in_flight.insert(key.to_string(), tx);
        SingleflightSlot::Leader
    }

    pub fn finish_leader(&self, key: &str, payload: Option<(serde_json::Value, Duration)>) {
        let now = Instant::now();
        let tx = {
            let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((val, ttl)) = payload {
                if st.entries.len() >= MAX_PUBLIC_SHARE_CACHE
                    && now.duration_since(st.last_prune) >= PRUNE_INTERVAL
                {
                    st.entries.retain(|_, v| v.expires_at > now);
                    st.last_prune = now;
                }
                if st.entries.contains_key(key) || st.entries.len() < MAX_PUBLIC_SHARE_CACHE {
                    st.entries.insert(
                        key.to_string(),
                        CachedPublicShare {
                            payload: Arc::new(val),
                            expires_at: now + ttl,
                        },
                    );
                }
            }
            st.in_flight.remove(key)
        };
        if let Some(tx) = tx {
            let _ = tx.send_replace(true);
        }
    }

    pub fn invalidate_site(&self, site_id: &str) {
        let prefix = format!("{site_id}:");
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        st.entries.retain(|k, _| !k.starts_with(&prefix));
    }
}

/// Visitor entry in `InMemoryRealtime`: `(last_seen_unix_ts, sliding_session_epoch_30m)`.
/// Stores zero heap-allocated path strings while providing cookie-free 30-minute sliding
/// session continuity across multi-page (MPA) navigations under `consent_free = true`!
type RealtimeSiteVisitors = HashMap<String, (i64, i64)>;
/// Nested composite blocklist map:
/// `site_id -> ip_subnet_hash -> fp_hash -> (expires_at, local_grace_until)`.
/// `local_grace_until` preserves freshly added in-memory honeypot blocks that are still queued in
/// `mpsc` when the 60s `sync_blocklist_from_db` sweep runs.
type CompositeBlocklistMap =
    HashMap<String, HashMap<String, HashMap<String, (DateTime<Utc>, Option<Instant>)>>>;

const MAX_REALTIME_SITES: usize = 2048;
const MAX_REALTIME_VISITORS_PER_SITE: usize = 4096;
const MAX_BLOCKLIST_CACHE: usize = 32_768;

#[derive(Debug)]
struct RealtimeVisitorsState {
    sites: HashMap<String, (Instant, RealtimeSiteVisitors)>,
    last_site_prune: Instant,
}

impl Default for RealtimeVisitorsState {
    fn default() -> Self {
        Self {
            sites: HashMap::new(),
            last_site_prune: Instant::now(),
        }
    }
}

#[derive(Debug)]
struct RealtimeMinutePvState {
    /// site_id -> (latest_bucket_min, minute_bucket_ts -> pv_count)
    sites: HashMap<String, (i64, HashMap<i64, i64>)>,
    last_site_prune: Instant,
    last_prune_bucket: i64,
}

impl Default for RealtimeMinutePvState {
    fn default() -> Self {
        Self {
            sites: HashMap::new(),
            last_site_prune: Instant::now(),
            last_prune_bucket: i64::MIN,
        }
    }
}

#[derive(Debug, Default)]
pub struct InMemoryRealtime {
    /// Clean human online presence ONLY: site_id -> (last_prune, visitor_id -> (last_seen_ts, _))
    visitors: Mutex<RealtimeVisitorsState>,
    /// Dedicated sliding 30m session epochs for `consent_free` traffic so non-clean visitors
    /// never pollute `online_count` (`visitors`).
    session_epochs: Mutex<RealtimeVisitorsState>,
    /// site_id -> (latest_bucket_min, minute_bucket_ts -> pv_count) (30-min sparkline)
    minute_pv: Mutex<RealtimeMinutePvState>,
}

impl InMemoryRealtime {
    /// Resolves a deterministic 30-minute sliding session epoch for `consent_free` multi-page
    /// sites without writing any client cookies or localStorage:
    /// - Within 30 minutes of activity on the same node, keeps the initial `now_ts / 1800` epoch.
    /// - Stored strictly in `session_epochs` (never `visitors`), so suspect/non-clean traffic
    ///   never inflates `online_count`!
    pub fn resolve_consent_free_session_epoch(
        &self,
        site_id: &str,
        visitor_id: &str,
        now_ts: i64,
    ) -> i64 {
        let default_epoch = now_ts / 1800;
        let now = Instant::now();
        let mut st = self
            .session_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.sites.len() >= MAX_REALTIME_SITES
            && now.saturating_duration_since(st.last_site_prune) >= PRUNE_INTERVAL
        {
            let cutoff = now_ts - 1800;
            st.sites.retain(|_, (_, vm)| {
                vm.retain(|_, (ts, _)| *ts >= cutoff);
                !vm.is_empty()
            });
            st.last_site_prune = now;
        }
        if let Some((_, site_map)) = st.sites.get_mut(site_id)
            && let Some((last_ts, epoch)) = site_map.get_mut(visitor_id)
        {
            if now_ts.saturating_sub(*last_ts) <= 1800 {
                *last_ts = now_ts;
                return *epoch;
            }
            *last_ts = now_ts;
            *epoch = default_epoch;
            return default_epoch;
        }
        if st.sites.contains_key(site_id) || st.sites.len() < MAX_REALTIME_SITES {
            let (last_prune, site_map) = st
                .sites
                .entry(site_id.to_string())
                .or_insert_with(|| (now, HashMap::new()));
            if site_map.len() >= MAX_REALTIME_VISITORS_PER_SITE
                && now.saturating_duration_since(*last_prune) >= PRUNE_INTERVAL
            {
                let cutoff = now_ts - 1800;
                site_map.retain(|_, (ts, _)| *ts >= cutoff);
                *last_prune = now;
            }
            if site_map.len() < MAX_REALTIME_VISITORS_PER_SITE {
                site_map.insert(visitor_id.to_string(), (now_ts, default_epoch));
            }
        }
        default_epoch
    }

    pub fn touch(
        &self,
        site_id: &str,
        visitor_id: &str,
        _path: &str,
        now_ts: i64,
        is_pageview: bool,
    ) {
        let now = Instant::now();
        {
            let mut st = self.visitors.lock().unwrap_or_else(|e| e.into_inner());
            if st.sites.len() >= MAX_REALTIME_SITES
                && now.saturating_duration_since(st.last_site_prune) >= PRUNE_INTERVAL
            {
                let cutoff = now_ts - 1800;
                st.sites.retain(|_, (_, vm)| {
                    vm.retain(|_, (ts, _)| *ts >= cutoff);
                    !vm.is_empty()
                });
                st.last_site_prune = now;
            }
            if st.sites.contains_key(site_id) || st.sites.len() < MAX_REALTIME_SITES {
                let (last_prune, site_map) = st
                    .sites
                    .entry(site_id.to_string())
                    .or_insert_with(|| (now, HashMap::new()));
                if site_map.len() >= MAX_REALTIME_VISITORS_PER_SITE
                    && now.saturating_duration_since(*last_prune) >= PRUNE_INTERVAL
                {
                    let cutoff = now_ts - 1800;
                    site_map.retain(|_, (ts, _)| *ts >= cutoff);
                    *last_prune = now;
                }
                if let Some((last_ts, epoch)) = site_map.get_mut(visitor_id) {
                    if now_ts.saturating_sub(*last_ts) > 1800 {
                        *epoch = now_ts / 1800;
                    }
                    *last_ts = now_ts;
                } else if site_map.len() < MAX_REALTIME_VISITORS_PER_SITE {
                    site_map.insert(visitor_id.to_string(), (now_ts, now_ts / 1800));
                }
            }
        }
        if is_pageview {
            let bucket = now_ts / 60;
            let stale_cutoff = bucket - 30;
            let mut st = self.minute_pv.lock().unwrap_or_else(|e| e.into_inner());
            let should_prune = st.sites.len() >= MAX_REALTIME_SITES
                && (now.saturating_duration_since(st.last_site_prune) >= PRUNE_INTERVAL
                    || (!st.sites.contains_key(site_id) && st.last_prune_bucket != bucket));
            if should_prune {
                // Reclaim stale site entries whose latest minute bucket is older than 30 minutes
                // so new sites are never permanently starved of 30m sparklines.
                st.sites.retain(|_, (latest_bucket, sm)| {
                    if *latest_bucket < stale_cutoff {
                        return false;
                    }
                    sm.retain(|&b, _| b >= stale_cutoff);
                    !sm.is_empty()
                });
                st.last_site_prune = now;
                st.last_prune_bucket = bucket;
            }
            if let Some((latest_bucket, sm)) = st.sites.get_mut(site_id) {
                if bucket > *latest_bucket {
                    *latest_bucket = bucket;
                }
                if sm.len() > 45 {
                    sm.retain(|&b, _| b >= stale_cutoff);
                }
                *sm.entry(bucket).or_insert(0) += 1;
            } else if st.sites.len() < MAX_REALTIME_SITES {
                let mut sm = HashMap::new();
                sm.insert(bucket, 1);
                st.sites.insert(site_id.to_string(), (bucket, sm));
            }
        }
    }

    pub fn online_count(&self, site_id: &str, now_ts: i64) -> i64 {
        let cutoff = now_ts - 300;
        let session_cutoff = now_ts - 1800;
        let mut st = self.visitors.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, site_map)) = st.sites.get_mut(site_id) else {
            return 0;
        };
        site_map.retain(|_, (ts, _)| *ts >= session_cutoff);
        site_map.values().filter(|(ts, _)| *ts >= cutoff).count() as i64
    }

    pub fn spark_30m(&self, site_id: &str, now_ts: i64) -> (i64, Vec<i64>) {
        let cur_bucket = now_ts / 60;
        let st = self.minute_pv.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, sm)) = st.sites.get(site_id) else {
            return (0, vec![0; 30]);
        };
        let mut spark = Vec::with_capacity(30);
        let mut total = 0i64;
        for offset in (0..30).rev() {
            let c = sm.get(&(cur_bucket - offset)).copied().unwrap_or(0);
            total += c;
            spark.push(c);
        }
        (total, spark)
    }

    pub fn clear_site(&self, site_id: &str) {
        self.visitors
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sites
            .remove(site_id);
        self.session_epochs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sites
            .remove(site_id);
        self.minute_pv
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .sites
            .remove(site_id);
    }
}

#[derive(Debug)]
struct SiteCacheState {
    positive: HashMap<String, SiteRuntimeMeta>,
    /// Bounded short-TTL negative cache for unknown/deleted `site_id`s to prevent unauthenticated
    /// random `site_id` floods from exhausting `query_pool` (High #11).
    negative: HashMap<String, Instant>,
    /// Known valid `site_id`s that were recently invalidated so post-update refreshes coalesce
    /// without burning the unknown cold-miss bucket.
    recently_invalidated: HashMap<String, Instant>,
    /// Single-flight in-flight refresh set so at most ONE concurrent request refreshes a stale
    /// cached site from DB while concurrent callers immediately receive `stale_positive`.
    refreshing: HashSet<String>,
    /// Single-flight watch channels for cold / recently-invalidated fetches so concurrent bursts
    /// after `invalidate_site_cache` coalesce onto ONE DB query instead of a thundering herd.
    cold_in_flight: HashMap<String, watch::Sender<bool>>,
    /// Per-site timestamp of last stale refresh attempt to rate-limit retries on DB failure.
    last_refresh_attempt: HashMap<String, Instant>,
    last_prune: Instant,
}

impl Default for SiteCacheState {
    fn default() -> Self {
        Self {
            positive: HashMap::new(),
            negative: HashMap::new(),
            recently_invalidated: HashMap::new(),
            refreshing: HashSet::new(),
            cold_in_flight: HashMap::new(),
            last_refresh_attempt: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

struct ColdFetchLeaderGuard {
    site_cache: Arc<Mutex<SiteCacheState>>,
    site_id: String,
}

impl Drop for ColdFetchLeaderGuard {
    fn drop(&mut self) {
        let tx = {
            let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            st.cold_in_flight.remove(&self.site_id)
        };
        if let Some(tx) = tx {
            let _ = tx.send_replace(true);
        }
    }
}

/// RAII guard ensuring a per-site in-flight refresh flag is ALWAYS cleared on completion,
/// error, cancellation, or panic.
struct SiteRefreshGuard {
    site_cache: Arc<Mutex<SiteCacheState>>,
    site_id: String,
}

impl Drop for SiteRefreshGuard {
    fn drop(&mut self) {
        let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
        st.refreshing.remove(&self.site_id);
    }
}

#[derive(Debug)]
struct BlocklistCacheState {
    map: CompositeBlocklistMap,
    total_entries: usize,
    last_prune: Instant,
}

impl Default for BlocklistCacheState {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            total_entries: 0,
            last_prune: Instant::now(),
        }
    }
}

const MAX_SITE_POS_CACHE: usize = 2048;
const MAX_SITE_NEG_CACHE: usize = 4096;
const SITE_POS_FRESH_TTL: Duration = Duration::from_secs(30);
const SITE_POS_STALE_TTL: Duration = Duration::from_secs(600);
const SITE_REFRESH_COOLDOWN: Duration = Duration::from_secs(5);
const SITE_NEG_TTL: Duration = Duration::from_secs(10);

/// Result of a public-endpoint site lookup guarded by in-memory cache + pre-DB miss rate limiting
/// so unauthenticated random `site_id` floods can NEVER exhaust `query_pool` (Round-3 High #1).
pub enum PublicSiteLookup {
    Found(Box<SiteRuntimeMeta>),
    NotFound,
    RateLimited,
    Unavailable,
}

/// Shared runtime held inside `AppState` for OarChat Pulse.
#[derive(Clone)]
pub struct AnalyticsRuntime {
    pub config: Arc<AnalyticsConfig>,
    /// Dedicated write-only PgPool (`ANALYTICS_INGEST_POOL_MAX`, default 2) so slow queries
    /// NEVER starve the background batch writer.
    pub ingest_pool: PgPool,
    /// Dedicated read/query PgPool (`ANALYTICS_QUERY_POOL_MAX`, default 4).
    pub query_pool: PgPool,
    /// Bounded `mpsc` ingest channel (default 16_384).
    pub ingest_tx: mpsc::Sender<QueuedAnalyticsEvent>,
    /// Concurrency cap on public ingest handlers so burst traffic stays isolated from IM.
    pub ingest_semaphore: Arc<Semaphore>,
    /// Dedicated bounded concurrency cap for public read-only share slow paths (`/p/{site_id}/{token}`)
    /// so public share DB queries and singleflight waits NEVER contend with `/in` or `/v`.
    pub public_share_semaphore: Arc<Semaphore>,
    /// Bounded concurrency cap on best-effort Redis realtime ZSET updates (High #10).
    pub redis_rt_semaphore: Arc<Semaphore>,
    /// Bounded concurrency cap on throttled `analytics_api_tokens.last_used_at` updates.
    pub api_token_touch_semaphore: Arc<Semaphore>,
    pub rate_limiter: Arc<PerSiteTokenBuckets>,
    pub burst_tracker: Arc<SubnetBurstTracker>,
    pub geoip: Arc<GeoIpResolver>,
    pub crawlers: Arc<CrawlerIpDirectory>,
    pub counters: Arc<AnalyticsCounters>,
    pub public_share_cache: Arc<PublicShareCache>,
    pub realtime_mem: Arc<InMemoryRealtime>,
    site_cache: Arc<Mutex<SiteCacheState>>,
    /// Composite blocklist cache: (site_id, ip_subnet_hash, fp_hash) -> expires_at
    blocklist_cache: Arc<Mutex<BlocklistCacheState>>,
}

impl AnalyticsRuntime {
    pub fn new(
        config: AnalyticsConfig,
        ingest_pool: PgPool,
        query_pool: PgPool,
    ) -> (Self, mpsc::Receiver<QueuedAnalyticsEvent>) {
        let cap = config.queue_capacity.max(256);
        let (ingest_tx, ingest_rx) = mpsc::channel(cap);
        let geoip = Arc::new(GeoIpResolver::load_with_cache(
            config.geoip_mode,
            config.geoip_edition,
            config.geoip_path.as_deref(),
            config.geoip_asn_path.as_deref(),
            config.geoip_cache_dir.as_deref(),
        ));
        let runtime = Self {
            config: Arc::new(config),
            ingest_pool,
            query_pool,
            ingest_tx,
            ingest_semaphore: Arc::new(Semaphore::new(256)),
            public_share_semaphore: Arc::new(Semaphore::new(64)),
            redis_rt_semaphore: Arc::new(Semaphore::new(32)),
            api_token_touch_semaphore: Arc::new(Semaphore::new(16)),
            rate_limiter: Arc::new(PerSiteTokenBuckets::default()),
            burst_tracker: Arc::new(SubnetBurstTracker::default()),
            geoip,
            crawlers: Arc::new(CrawlerIpDirectory::new()),
            counters: Arc::new(AnalyticsCounters::default()),
            public_share_cache: Arc::new(PublicShareCache::default()),
            realtime_mem: Arc::new(InMemoryRealtime::default()),
            site_cache: Arc::new(Mutex::new(SiteCacheState::default())),
            blocklist_cache: Arc::new(Mutex::new(BlocklistCacheState::default())),
        };
        (runtime, ingest_rx)
    }

    pub fn for_shared_pool(pool: PgPool) -> (Self, mpsc::Receiver<QueuedAnalyticsEvent>) {
        Self::new(AnalyticsConfig::default(), pool.clone(), pool)
    }

    pub fn invalidate_site_cache(&self, site_id: &str) {
        let now = Instant::now();
        let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
        let existed = st.positive.remove(site_id).is_some();
        st.negative.remove(site_id);
        st.last_refresh_attempt.remove(site_id);
        if existed {
            if st.recently_invalidated.len() >= MAX_SITE_POS_CACHE {
                st.recently_invalidated
                    .retain(|_, ts| now.saturating_duration_since(*ts) < SITE_POS_STALE_TTL);
            }
            st.recently_invalidated.insert(site_id.to_string(), now);
        }
        drop(st);
        self.public_share_cache.invalidate_site(site_id);
    }

    pub fn invalidate_workspace_sites(&self, workspace_id: Uuid) {
        let mut removed_ids = Vec::new();
        {
            let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            st.positive.retain(|sid, meta| {
                if meta.workspace_id == workspace_id {
                    removed_ids.push(sid.clone());
                    false
                } else {
                    true
                }
            });
            for sid in &removed_ids {
                st.recently_invalidated.remove(sid);
                st.last_refresh_attempt.remove(sid);
            }
        }
        for sid in removed_ids {
            self.public_share_cache.invalidate_site(&sid);
        }
    }

    /// Purges all in-memory runtime caches (site meta, share cache, composite blocklist, realtime)
    /// for a deleted site (High #20).
    pub fn clear_site_runtime_state(&self, site_id: &str) {
        {
            let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            st.positive.remove(site_id);
            st.recently_invalidated.remove(site_id);
            st.last_refresh_attempt.remove(site_id);
            st.negative.insert(site_id.to_string(), Instant::now());
        }
        self.public_share_cache.invalidate_site(site_id);
        self.realtime_mem.clear_site(site_id);
        let mut bl = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(by_sub) = bl.map.remove(site_id) {
            let removed: usize = by_sub.values().map(HashMap::len).sum();
            bl.total_entries = bl.total_entries.saturating_sub(removed);
        }
    }

    pub fn cache_blocklist_entry(
        &self,
        site_id: &str,
        ip_subnet_hash: String,
        fp_hash: String,
        expires_at: DateTime<Utc>,
    ) {
        let now_inst = Instant::now();
        let mut st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if st.total_entries >= MAX_BLOCKLIST_CACHE
            && now_inst.saturating_duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            let now = Utc::now();
            st.map.retain(|_, by_sub| {
                by_sub.retain(|_, by_fp| {
                    by_fp.retain(|_, (exp, _)| *exp > now);
                    !by_fp.is_empty()
                });
                !by_sub.is_empty()
            });
            st.total_entries = st
                .map
                .values()
                .flat_map(|by_sub| by_sub.values())
                .map(HashMap::len)
                .sum();
            st.last_prune = now_inst;
        }
        let grace = Some(now_inst + Duration::from_secs(30));
        if let Some(existing) = st
            .map
            .get_mut(site_id)
            .and_then(|by_sub| by_sub.get_mut(&ip_subnet_hash))
            .and_then(|by_fp| by_fp.get_mut(&fp_hash))
        {
            *existing = (expires_at, grace);
            return;
        }
        if st.total_entries >= MAX_BLOCKLIST_CACHE {
            // Evict one earliest-expiring entry rather than silently dropping fresh bans at capacity.
            let mut victim: Option<(String, String, String)> = None;
            let mut min_exp: Option<DateTime<Utc>> = None;
            for (sid, by_sub) in &st.map {
                for (sub, by_fp) in by_sub {
                    for (fp, (exp, _)) in by_fp {
                        if min_exp.is_none_or(|m| *exp < m) {
                            min_exp = Some(*exp);
                            victim = Some((sid.clone(), sub.clone(), fp.clone()));
                        }
                    }
                }
            }
            if let Some((v_sid, v_sub, v_fp)) = victim {
                let mut evicted_one = false;
                let mut empty_site = false;
                if let Some(by_sub) = st.map.get_mut(&v_sid) {
                    let mut empty_sub = false;
                    if let Some(by_fp) = by_sub.get_mut(&v_sub) {
                        evicted_one = by_fp.remove(&v_fp).is_some();
                        empty_sub = by_fp.is_empty();
                    }
                    if empty_sub {
                        by_sub.remove(&v_sub);
                    }
                    empty_site = by_sub.is_empty();
                }
                if empty_site {
                    st.map.remove(&v_sid);
                }
                if evicted_one {
                    st.total_entries = st.total_entries.saturating_sub(1);
                }
            }
        }
        if st.total_entries < MAX_BLOCKLIST_CACHE {
            st.map
                .entry(site_id.to_string())
                .or_default()
                .entry(ip_subnet_hash)
                .or_default()
                .insert(fp_hash, (expires_at, grace));
            st.total_entries += 1;
        }
    }

    pub fn remove_blocklist_entry(&self, site_id: &str, ip_subnet_hash: &str, fp_hash: &str) {
        let mut st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut remove_site = false;
        let mut removed_one = false;
        if let Some(by_sub) = st.map.get_mut(site_id) {
            let mut remove_sub = false;
            if let Some(by_fp) = by_sub.get_mut(ip_subnet_hash) {
                if by_fp.remove(fp_hash).is_some() {
                    removed_one = true;
                }
                remove_sub = by_fp.is_empty();
            }
            if remove_sub {
                by_sub.remove(ip_subnet_hash);
            }
            remove_site = by_sub.is_empty();
        }
        if remove_site {
            st.map.remove(site_id);
        }
        if removed_one {
            st.total_entries = st.total_entries.saturating_sub(1);
        }
    }

    /// Checks composite blocklist `(site_id, ip_subnet_hash, fp_hash)` or `(site_id, ip_subnet_hash, "*")`
    /// with ZERO heap allocations under the global lock.
    /// NEVER matches on standalone `fp_hash` without server-observed `ip_subnet_hash` (P0-3).
    pub fn is_composite_blocklisted(
        &self,
        site_id: &str,
        ip_subnet_hash: Option<&str>,
        fp_hash: Option<&str>,
    ) -> bool {
        let Some(sub) = ip_subnet_hash.filter(|s| !s.is_empty()) else {
            return false;
        };
        let now = Utc::now();
        let st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(by_sub) = st.map.get(site_id) else {
            return false;
        };
        let Some(by_fp) = by_sub.get(sub) else {
            return false;
        };
        if let Some(fp) = fp_hash.filter(|s| !s.is_empty())
            && by_fp.get(fp).is_some_and(|(exp, _)| *exp > now)
        {
            return true;
        }
        by_fp.get("*").is_some_and(|(exp, _)| *exp > now)
    }

    pub async fn sync_blocklist_from_db(&self) -> usize {
        let rows = match sqlx::query(
            "SELECT b.site_id, b.ip_subnet_hash, b.fp_hash, b.expires_at
             FROM analytics_blocklist b
             JOIN analytics_sites s ON s.id = b.site_id AND s.deleted_at IS NULL
             JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
             WHERE b.expires_at > now()
             ORDER BY b.expires_at DESC
             LIMIT 32768",
        )
        .fetch_all(&self.query_pool)
        .await
        {
            Ok(r) => r,
            Err(err) => {
                tracing::debug!(?err, "analytics blocklist sync skipped");
                return 0;
            }
        };
        let now_inst = Instant::now();
        let now_utc = Utc::now();
        let mut st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        // Preserve only fresh locally-cached honeypot entries still within their 30s mpsc flush grace window
        // so uncommitted queue items are never wiped during a 60s sync sweep!
        st.map.retain(|_, by_sub| {
            by_sub.retain(|_, by_fp| {
                by_fp.retain(|_, (exp, grace)| {
                    *exp > now_utc && grace.is_some_and(|g| g > now_inst)
                });
                !by_fp.is_empty()
            });
            !by_sub.is_empty()
        });
        st.last_prune = now_inst;
        for row in rows {
            let sid: String = row.get("site_id");
            let sub: String = row.get("ip_subnet_hash");
            let fp: String = row.get("fp_hash");
            let exp: DateTime<Utc> = row.get("expires_at");
            st.map
                .entry(sid)
                .or_default()
                .entry(sub)
                .or_default()
                .insert(fp, (exp, None));
        }
        st.total_entries = st
            .map
            .values()
            .flat_map(|by_sub| by_sub.values())
            .map(HashMap::len)
            .sum();
        st.total_entries
    }

    async fn fetch_site_meta_from_db(
        &self,
        site_id: &str,
        crypto: &ConfigCrypto,
    ) -> Result<Option<SiteRuntimeMeta>, ()> {
        let row_opt = match sqlx::query(
            "SELECT s.id, s.workspace_id, s.name, s.allowed_domains, s.timezone,
                    s.proxy_secret_enc, s.crypto_salt_enc,
                    s.adguard_mode, s.shadow_until, s.consent_free,
                    s.honeypot_enabled, s.android_sensors_enabled, s.env_corroboration_enabled,
                    s.clean_max_score, s.suspect_max_score, s.raw_retain_days,
                    s.public_token_hash, s.linked_channel_id
             FROM analytics_sites s
             JOIN workspaces w ON w.id = s.workspace_id
             WHERE s.id = $1 AND s.deleted_at IS NULL AND w.suspended_at IS NULL",
        )
        .bind(site_id)
        .fetch_optional(&self.query_pool)
        .await
        {
            Ok(r) => r,
            Err(err) => {
                tracing::warn!(site_id, %err, "analytics get_site_meta DB query failed");
                return Err(());
            }
        };

        let Some(row) = row_opt else {
            let now = Instant::now();
            let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            st.positive.remove(site_id);
            st.recently_invalidated.remove(site_id);
            if st.negative.len() >= MAX_SITE_NEG_CACHE {
                st.negative.retain(|_, ts| ts.elapsed() < SITE_NEG_TTL);
                st.last_prune = now;
                if !st.negative.contains_key(site_id)
                    && st.negative.len() >= MAX_SITE_NEG_CACHE
                    && let Some(oldest_key) = st
                        .negative
                        .iter()
                        .min_by_key(|(_, ts)| *ts)
                        .map(|(k, _)| k.clone())
                {
                    st.negative.remove(&oldest_key);
                }
            }
            st.negative.insert(site_id.to_string(), now);
            return Ok(None);
        };

        let proxy_enc: String = row.get("proxy_secret_enc");
        let salt_enc: String = row.get("crypto_salt_enc");
        let proxy_secret = match decrypt_secret_b64(crypto, "analytics.proxy_secret", &proxy_enc) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(site_id, %err, "analytics failed to decrypt proxy_secret_enc");
                return Err(());
            }
        };
        let salt_hex = match decrypt_secret_b64(crypto, "analytics.crypto_salt", &salt_enc) {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(site_id, %err, "analytics failed to decrypt crypto_salt_enc");
                return Err(());
            }
        };
        let site_pepper = hex::decode(&salt_hex).unwrap_or_else(|_| salt_hex.into_bytes());
        let mode_raw: String = row.get("adguard_mode");

        let meta = SiteRuntimeMeta {
            id: row.get("id"),
            workspace_id: row.get("workspace_id"),
            name: row.get("name"),
            allowed_domains: row.get("allowed_domains"),
            timezone: row.get("timezone"),
            proxy_secret,
            site_pepper,
            adguard_mode: AdGuardMode::parse(&mode_raw),
            shadow_until: row.get("shadow_until"),
            consent_free: row.get("consent_free"),
            honeypot_enabled: row.get("honeypot_enabled"),
            android_sensors_enabled: row.get("android_sensors_enabled"),
            env_corroboration_enabled: row.get("env_corroboration_enabled"),
            clean_max_score: row.get("clean_max_score"),
            suspect_max_score: row.get("suspect_max_score"),
            raw_retain_days: row.get("raw_retain_days"),
            public_token_hash: row.get("public_token_hash"),
            linked_channel_id: row.get("linked_channel_id"),
            cached_at: Instant::now(),
        };
        {
            let now = Instant::now();
            let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            st.negative.remove(site_id);
            st.recently_invalidated.remove(site_id);
            if st.positive.len() >= MAX_SITE_POS_CACHE {
                st.positive
                    .retain(|_, v| v.cached_at.elapsed() < SITE_POS_STALE_TTL);
                st.last_prune = now;
                if !st.positive.contains_key(site_id)
                    && st.positive.len() >= MAX_SITE_POS_CACHE
                    && let Some(oldest_key) = st
                        .positive
                        .iter()
                        .min_by_key(|(_, v)| v.cached_at)
                        .map(|(k, _)| k.clone())
                {
                    st.positive.remove(&oldest_key);
                }
            }
            st.positive.insert(site_id.to_string(), meta.clone());
        }
        Ok(Some(meta))
    }

    pub async fn get_site_meta(
        &self,
        site_id: &str,
        crypto: &ConfigCrypto,
    ) -> Option<SiteRuntimeMeta> {
        {
            let st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(meta) = st.positive.get(site_id)
                && meta.cached_at.elapsed() < SITE_POS_FRESH_TTL
            {
                return Some(meta.clone());
            }
            if let Some(miss_at) = st.negative.get(site_id)
                && miss_at.elapsed() < SITE_NEG_TTL
            {
                return None;
            }
        }
        self.fetch_site_meta_from_db(site_id, crypto)
            .await
            .ok()
            .flatten()
    }

    fn try_claim_stale_refresh(
        &self,
        site_id: &str,
    ) -> (Option<SiteRuntimeMeta>, Option<SiteRefreshGuard>, bool) {
        let now = Instant::now();
        let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(meta) = st.positive.get(site_id) {
            let age = now.saturating_duration_since(meta.cached_at);
            if age < SITE_POS_FRESH_TTL {
                return (Some(meta.clone()), None, false);
            }
            if age < SITE_POS_STALE_TTL {
                let meta_clone = meta.clone();
                let recently_attempted = st
                    .last_refresh_attempt
                    .get(site_id)
                    .is_some_and(|ts| now.saturating_duration_since(*ts) < SITE_REFRESH_COOLDOWN);
                let guard = if !st.refreshing.contains(site_id) && !recently_attempted {
                    st.refreshing.insert(site_id.to_string());
                    if st.last_refresh_attempt.len() >= MAX_SITE_POS_CACHE {
                        st.last_refresh_attempt.retain(|_, ts| {
                            now.saturating_duration_since(*ts) < SITE_POS_STALE_TTL
                        });
                    }
                    st.last_refresh_attempt.insert(site_id.to_string(), now);
                    Some(SiteRefreshGuard {
                        site_cache: Arc::clone(&self.site_cache),
                        site_id: site_id.to_string(),
                    })
                } else {
                    None
                };
                return (Some(meta_clone), guard, false);
            }
        } else if let Some(miss_at) = st.negative.get(site_id)
            && now.saturating_duration_since(*miss_at) < SITE_NEG_TTL
        {
            return (None, None, true);
        }
        (None, None, false)
    }

    /// Public-endpoint site lookup guarded by in-memory positive/negative cache, single-flight
    /// cold-fetch coalescing, and per-caller-subnet + global cold-miss rate limiting so random
    /// `site_id` floods from one attacker subnet can NEVER starve other visitors or newly updated
    /// sites, and transient DB failures report `Unavailable` (`503`) rather than false `404`/`401`.
    pub async fn get_site_meta_public(
        &self,
        site_id: &str,
        crypto: &ConfigCrypto,
        caller_subnet_key: &str,
        unknown_bucket: &str,
        unknown_rps: u32,
        cost: u32,
    ) -> PublicSiteLookup {
        for _ in 0..3 {
            let (cached_positive, refresh_guard, neg_hit) = self.try_claim_stale_refresh(site_id);

            if neg_hit {
                return if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                    PublicSiteLookup::NotFound
                } else {
                    PublicSiteLookup::RateLimited
                };
            }

            if let Some(meta) = cached_positive {
                let Some(_guard) = refresh_guard else {
                    return PublicSiteLookup::Found(Box::new(meta));
                };
                return match self.fetch_site_meta_from_db(site_id, crypto).await {
                    Ok(Some(fresh)) => PublicSiteLookup::Found(Box::new(fresh)),
                    Ok(None) => {
                        if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                            PublicSiteLookup::NotFound
                        } else {
                            PublicSiteLookup::RateLimited
                        }
                    }
                    Err(()) => PublicSiteLookup::Found(Box::new(meta)),
                };
            }

            // Cold miss or post-`invalidate_site_cache` miss: coalesce concurrent fetches per `site_id`!
            enum ColdAction {
                Leader {
                    _guard: ColdFetchLeaderGuard,
                    was_recently_invalidated: bool,
                },
                Follower(watch::Receiver<bool>),
            }
            let action = {
                let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(tx) = st.cold_in_flight.get(site_id) {
                    ColdAction::Follower(tx.subscribe())
                } else {
                    let was_recently_invalidated = st
                        .recently_invalidated
                        .get(site_id)
                        .is_some_and(|ts| ts.elapsed() < SITE_POS_STALE_TTL);
                    let (tx, _rx) = watch::channel(false);
                    if st.cold_in_flight.len() < MAX_SITE_NEG_CACHE {
                        st.cold_in_flight.insert(site_id.to_string(), tx);
                    }
                    ColdAction::Leader {
                        _guard: ColdFetchLeaderGuard {
                            site_cache: Arc::clone(&self.site_cache),
                            site_id: site_id.to_string(),
                        },
                        was_recently_invalidated,
                    }
                }
            };

            match action {
                ColdAction::Follower(mut rx) => {
                    let _ = tokio::time::timeout(Duration::from_secs(3), rx.wait_for(|&done| done))
                        .await;
                    continue;
                }
                ColdAction::Leader {
                    _guard,
                    was_recently_invalidated,
                } => {
                    if !was_recently_invalidated {
                        let caller_miss_bucket = format!("__site_miss__:{caller_subnet_key}");
                        if !self.rate_limiter.allow_n(&caller_miss_bucket, 30, 1)
                            || !self.rate_limiter.allow_n("__site_miss_global__", 400, 1)
                        {
                            return PublicSiteLookup::RateLimited;
                        }
                    }
                    return match self.fetch_site_meta_from_db(site_id, crypto).await {
                        Ok(Some(meta)) => PublicSiteLookup::Found(Box::new(meta)),
                        Ok(None) => {
                            if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                                PublicSiteLookup::NotFound
                            } else {
                                PublicSiteLookup::RateLimited
                            }
                        }
                        Err(()) => PublicSiteLookup::Unavailable,
                    };
                }
            }
        }
        PublicSiteLookup::Unavailable
    }

    #[cfg(test)]
    pub(crate) fn insert_site_meta_for_test(&self, meta: SiteRuntimeMeta) {
        let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
        st.negative.remove(&meta.id);
        st.positive.insert(meta.id.clone(), meta);
    }

    pub fn geoip_attribution(&self) -> Option<String> {
        let st = self.geoip.status();
        st.requires_dbip_attribution
            .then(|| "IP Geolocation by DB-IP (https://db-ip.com)".to_string())
    }
}

/// Checks whether a browser `Origin` URL matches a site's `allowed_domains`.
pub fn origin_matches_site(meta: &SiteRuntimeMeta, origin: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(origin.trim()) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = crate::net_guard::normalize_host(host);
    meta.allowed_domains.iter().any(|allowed| {
        let norm = crate::net_guard::normalize_host(allowed);
        if let Some(suffix) = norm.strip_prefix("*.") {
            h == suffix || h.ends_with(&format!(".{suffix}"))
        } else {
            h == norm || h == format!("www.{norm}")
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn per_site_token_buckets_evicts_lru_instead_of_global_lockout() {
        let buckets = PerSiteTokenBuckets::default();
        for i in 0..MAX_TOKEN_BUCKETS {
            assert!(buckets.allow(&format!("site-{i}"), 200));
        }
        // A legitimate new site MUST succeed via eviction rather than suffering global 429 DoS (Round-2 High #3).
        assert!(
            buckets.allow("legit-new-site", 200),
            "new legitimate site must not be globally locked out when bucket table reaches cap"
        );
    }

    #[test]
    fn per_site_token_buckets_evaluates_eviction_with_each_buckets_own_rate_and_burst() {
        let buckets = PerSiteTokenBuckets::default();
        let now = Instant::now();
        {
            let mut st = buckets.state.lock().unwrap();
            // Actively-throttled high-RPS site: burst=600, tokens=100 (NOT refilled under its own
            // burst=600, even though 100 >= 30 for a low-RPS caller!). Oldest timestamp.
            st.map.insert(
                "high-rps-throttled".to_string(),
                TokenBucket {
                    tokens: 100.0,
                    last: now - Duration::from_secs(10),
                    rate: 1.0, // slow refill so 100 + 10*1 = 110 < 600
                    burst: 600.0,
                },
            );
            // Genuinely refilled (idle) low-RPS site: burst=30, tokens=30, slightly newer timestamp.
            st.map.insert(
                "idle-refilled".to_string(),
                TokenBucket {
                    tokens: 30.0,
                    last: now - Duration::from_secs(2),
                    rate: 1.0,
                    burst: 30.0,
                },
            );
            // Fill remaining slots with active non-refilled buckets at `now`.
            for i in 0..(MAX_TOKEN_BUCKETS - 2) {
                st.map.insert(
                    format!("active-{i}"),
                    TokenBucket {
                        tokens: 0.0,
                        last: now,
                        rate: 10.0,
                        burst: 30.0,
                    },
                );
            }
            st.last_prune = now;
        }

        // Low-RPS caller (rps=1, burst=30) triggers single-entry eviction at capacity:
        // must evict `idle-refilled` rather than misclassifying `high-rps-throttled` as refilled.
        assert!(buckets.allow("new-low-rps-caller", 1));
        let st = buckets.state.lock().unwrap();
        assert!(
            st.map.contains_key("high-rps-throttled"),
            "actively throttled high-burst bucket must not be misclassified as refilled by low-RPS caller"
        );
        assert!(
            !st.map.contains_key("idle-refilled"),
            "genuinely refilled bucket should be evicted before actively throttled buckets"
        );
    }

    #[test]
    fn realtime_minute_pv_prunes_stale_sites_at_capacity() {
        let rt = InMemoryRealtime::default();
        let t0 = 1_700_000_000i64;
        for i in 0..MAX_REALTIME_SITES {
            rt.touch(&format!("stale-site-{i}"), "v1", "/", t0, true);
        }
        // 35 minutes later, all earlier sites are older than 30 minutes and MUST be pruned
        // so a new site is never permanently starved of 30m sparklines.
        let t1 = t0 + 35 * 60;
        rt.touch("fresh-site", "v2", "/pricing", t1, true);
        let (total, spark) = rt.spark_30m("fresh-site", t1);
        assert_eq!(
            total, 1,
            "new site must record sparkline after stale sites expire"
        );
        assert_eq!(spark.last().copied(), Some(1));
    }

    #[test]
    fn composite_blocklist_nested_map_lookup_removal_and_site_clear() {
        let rt_tokio = tokio::runtime::Runtime::new().unwrap();
        let pool = rt_tokio.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (analytics, _rx) = AnalyticsRuntime::for_shared_pool(pool);
        let future = Utc::now() + chrono::Duration::hours(2);
        let past = Utc::now() - chrono::Duration::minutes(5);

        analytics.cache_blocklist_entry("site-a", "sub1".into(), "fp1".into(), future);
        analytics.cache_blocklist_entry("site-a", "sub2".into(), "*".into(), future);
        analytics.cache_blocklist_entry("site-a", "sub3".into(), "fp_exp".into(), past);
        analytics.cache_blocklist_entry("site-b", "sub1".into(), "fp1".into(), future);

        assert!(analytics.is_composite_blocklisted("site-a", Some("sub1"), Some("fp1")));
        assert!(!analytics.is_composite_blocklisted("site-a", Some("sub1"), Some("fp_other")));
        assert!(!analytics.is_composite_blocklisted("site-a", None, Some("fp1")));
        assert!(analytics.is_composite_blocklisted("site-a", Some("sub2"), Some("any_fp")));
        assert!(!analytics.is_composite_blocklisted("site-a", Some("sub3"), Some("fp_exp")));

        analytics.remove_blocklist_entry("site-a", "sub1", "fp1");
        assert!(!analytics.is_composite_blocklisted("site-a", Some("sub1"), Some("fp1")));
        assert!(analytics.is_composite_blocklisted("site-b", Some("sub1"), Some("fp1")));

        analytics.clear_site_runtime_state("site-a");
        assert!(!analytics.is_composite_blocklisted("site-a", Some("sub2"), Some("any_fp")));
        assert!(analytics.is_composite_blocklisted("site-b", Some("sub1"), Some("fp1")));
        let bl = analytics.blocklist_cache.lock().unwrap();
        assert_eq!(bl.total_entries, 1);
    }

    #[test]
    fn stale_site_cache_refresh_allows_at_most_one_concurrent_leader_and_recovers_on_drop() {
        let rt_tokio = tokio::runtime::Runtime::new().unwrap();
        let pool = rt_tokio.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (analytics, _rx) = AnalyticsRuntime::for_shared_pool(pool);
        let stale_meta = SiteRuntimeMeta {
            id: "site-stale".to_string(),
            workspace_id: Uuid::new_v4(),
            name: "Stale Site".to_string(),
            allowed_domains: vec!["example.com".to_string()],
            timezone: "UTC".to_string(),
            proxy_secret: "prx_secret".to_string(),
            site_pepper: vec![1u8; 32],
            adguard_mode: AdGuardMode::Balanced,
            shadow_until: None,
            consent_free: false,
            honeypot_enabled: true,
            android_sensors_enabled: true,
            env_corroboration_enabled: true,
            clean_max_score: 29,
            suspect_max_score: 69,
            raw_retain_days: 90,
            public_token_hash: None,
            linked_channel_id: None,
            cached_at: Instant::now() - Duration::from_secs(45),
        };
        analytics.insert_site_meta_for_test(stale_meta);

        // First caller claims the single-flight refresh guard.
        let (meta1, guard1, neg1) = analytics.try_claim_stale_refresh("site-stale");
        assert!(meta1.is_some());
        assert!(
            guard1.is_some(),
            "first stale caller must become refresh leader"
        );
        assert!(!neg1);

        // All subsequent concurrent callers immediately get stale positive WITHOUT a guard.
        for _ in 0..30 {
            let (meta_n, guard_n, neg_n) = analytics.try_claim_stale_refresh("site-stale");
            assert!(meta_n.is_some());
            assert!(
                guard_n.is_none(),
                "concurrent stale callers must NOT trigger parallel DB refreshes"
            );
            assert!(!neg_n);
        }

        // Dropping the guard (e.g. on error, cancellation, or panic) clears `refreshing`.
        drop(guard1);
        {
            let st = analytics.site_cache.lock().unwrap();
            assert!(!st.refreshing.contains("site-stale"));
        }

        // Within `SITE_REFRESH_COOLDOWN`, another attempt still returns stale without hammering DB.
        let (meta_cd, guard_cd, _) = analytics.try_claim_stale_refresh("site-stale");
        assert!(meta_cd.is_some());
        assert!(
            guard_cd.is_none(),
            "cooldown must throttle immediate retry after error"
        );

        // Once cooldown elapses, a single new refresh leader can proceed again.
        {
            let mut st = analytics.site_cache.lock().unwrap();
            st.last_refresh_attempt.insert(
                "site-stale".to_string(),
                Instant::now() - SITE_REFRESH_COOLDOWN - Duration::from_secs(1),
            );
        }
        let (_, guard_after, _) = analytics.try_claim_stale_refresh("site-stale");
        assert!(guard_after.is_some());
    }

    #[tokio::test]
    async fn public_share_singleflight_watch_never_loses_wakeup() {
        let cache = PublicShareCache::default();
        assert!(matches!(
            cache.acquire_slot("site-1:7d"),
            SingleflightSlot::Leader
        ));
        let mut follower_rx = match cache.acquire_slot("site-1:7d") {
            SingleflightSlot::Follower(rx) => rx,
            _ => panic!("expected Follower slot while leader is in-flight"),
        };

        // Leader completes BEFORE follower even starts awaiting `wait_for`!
        cache.finish_leader(
            "site-1:7d",
            Some((serde_json::json!({ "ok": true }), Duration::from_secs(30))),
        );

        let wait_res = tokio::time::timeout(
            Duration::from_millis(50),
            follower_rx.wait_for(|&done| done),
        )
        .await;
        assert!(
            wait_res.is_ok(),
            "level-triggered watch channel must wake immediately even when leader finished first"
        );
        let hit = cache.get("site-1:7d").expect("cached value must exist");
        assert_eq!(hit["ok"], serde_json::json!(true));
    }

    #[test]
    fn consent_free_session_epochs_never_pollute_online_visitor_count() {
        let rt = InMemoryRealtime::default();
        let now_ts = 1_760_000_100;
        let ep1 = rt.resolve_consent_free_session_epoch("site-cf", "suspect-visitor", now_ts);
        let ep2 =
            rt.resolve_consent_free_session_epoch("site-cf", "suspect-visitor", now_ts + 1200);
        assert_eq!(ep1, ep2, "30m sliding epoch must remain continuous");
        assert_eq!(
            rt.online_count("site-cf", now_ts + 1200),
            0,
            "resolve_consent_free_session_epoch MUST NOT insert non-clean visitors into online_count"
        );

        rt.touch("site-cf", "clean-human", "/docs", now_ts + 1200, true);
        assert_eq!(rt.online_count("site-cf", now_ts + 1200), 1);

        rt.clear_site("site-cf");
        assert_eq!(rt.online_count("site-cf", now_ts + 1200), 0);
    }
}
