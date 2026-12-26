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
use std::collections::HashMap;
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
    /// eviction of full/LRU buckets when at capacity so legitimate sites are never locked out (Round-2 High #3).
    pub fn allow_n(&self, site_id: &str, rps: u32, cost: u32) -> bool {
        let rate = f64::from(rps.max(1));
        let burst = (rate * 3.0).max(30.0);
        let need = f64::from(cost.max(1));
        let now = Instant::now();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if st.map.len() >= MAX_TOKEN_BUCKETS && now.duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            st.map
                .retain(|_, b| now.duration_since(b.last) < Duration::from_secs(120));
            st.last_prune = now;
        }
        if !st.map.contains_key(site_id) && st.map.len() >= MAX_TOKEN_BUCKETS {
            // Reclaim idle/refilled buckets first, then fall back to evicting the single
            // least-recently-used bucket so active legitimate sites cannot be starved globally.
            st.map.retain(|_, b| {
                let idle = now.duration_since(b.last);
                if idle >= Duration::from_secs(120) {
                    return false;
                }
                let refilled = b.tokens + idle.as_secs_f64() * rate;
                !(refilled >= burst && idle >= Duration::from_secs(5))
            });
            st.last_prune = now;
            if st.map.len() >= MAX_TOKEN_BUCKETS
                && let Some(evict_key) = st
                    .map
                    .iter()
                    .min_by_key(|(_, b)| {
                        let refilled =
                            (b.tokens + now.duration_since(b.last).as_secs_f64() * rate) >= burst;
                        // Prefer evicting refilled (inactive) buckets before actively throttled ones,
                        // breaking ties by oldest `last` timestamp.
                        (!refilled, b.last)
                    })
                    .map(|(k, _)| k.clone())
            {
                st.map.remove(&evict_key);
            }
        }
        let b = st.map.entry(site_id.to_string()).or_insert(TokenBucket {
            tokens: burst,
            last: now,
        });
        let elapsed = now.duration_since(b.last).as_secs_f64();
        b.tokens = (b.tokens + elapsed * rate).min(burst);
        b.last = now;
        if b.tokens >= need {
            b.tokens -= need;
            true
        } else {
            false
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
            && now.duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            st.counts
                .retain(|_, (ts, _)| now.duration_since(*ts) < Duration::from_secs(60));
            st.last_prune = now;
        }
        let key = (site_id.to_string(), subnet_hash.to_string());
        if !st.counts.contains_key(&key) && st.counts.len() >= MAX_SUBNET_BURST_ENTRIES {
            return 1;
        }
        let entry = st.counts.entry(key).or_insert((now, 0));
        if now.duration_since(entry.0) >= Duration::from_secs(60) {
            entry.0 = now;
            entry.1 = 1;
        } else {
            entry.1 = entry.1.saturating_add(1);
        }
        entry.1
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

type RealtimeSiteVisitors = HashMap<String, (i64, String)>;
type CompositeBlocklistMap = HashMap<(String, String, String), DateTime<Utc>>;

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

#[derive(Debug, Default)]
pub struct InMemoryRealtime {
    /// site_id -> (last_prune, visitor_id -> (unix_ts, last_path))
    visitors: Mutex<RealtimeVisitorsState>,
    /// site_id -> minute_bucket_ts -> pv_count (30-min sparkline)
    minute_pv: Mutex<HashMap<String, HashMap<i64, i64>>>,
}

impl InMemoryRealtime {
    pub fn touch(
        &self,
        site_id: &str,
        visitor_id: &str,
        path: &str,
        now_ts: i64,
        is_pageview: bool,
    ) {
        let now = Instant::now();
        {
            let mut st = self.visitors.lock().unwrap_or_else(|e| e.into_inner());
            if st.sites.len() >= MAX_REALTIME_SITES
                && now.duration_since(st.last_site_prune) >= PRUNE_INTERVAL
            {
                let cutoff = now_ts - 300;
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
                    && now.duration_since(*last_prune) >= PRUNE_INTERVAL
                {
                    let cutoff = now_ts - 300;
                    site_map.retain(|_, (ts, _)| *ts >= cutoff);
                    *last_prune = now;
                }
                if site_map.contains_key(visitor_id)
                    || site_map.len() < MAX_REALTIME_VISITORS_PER_SITE
                {
                    site_map.insert(visitor_id.to_string(), (now_ts, path.to_string()));
                }
            }
        }
        if is_pageview {
            let bucket = now_ts / 60;
            let mut m = self.minute_pv.lock().unwrap_or_else(|e| e.into_inner());
            if m.contains_key(site_id) || m.len() < MAX_REALTIME_SITES {
                let sm = m.entry(site_id.to_string()).or_default();
                if sm.len() > 45 {
                    sm.retain(|&b, _| b >= bucket - 30);
                }
                *sm.entry(bucket).or_insert(0) += 1;
            }
        }
    }

    pub fn online_count(&self, site_id: &str, now_ts: i64) -> i64 {
        let cutoff = now_ts - 300;
        let mut st = self.visitors.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_, site_map)) = st.sites.get_mut(site_id) else {
            return 0;
        };
        site_map.retain(|_, (ts, _)| *ts >= cutoff);
        site_map.len() as i64
    }

    pub fn spark_30m(&self, site_id: &str, now_ts: i64) -> (i64, Vec<i64>) {
        let cur_bucket = now_ts / 60;
        let m = self.minute_pv.lock().unwrap_or_else(|e| e.into_inner());
        let Some(sm) = m.get(site_id) else {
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
        self.minute_pv
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(site_id);
    }
}

#[derive(Debug)]
struct SiteCacheState {
    positive: HashMap<String, SiteRuntimeMeta>,
    /// Bounded short-TTL negative cache for unknown/deleted `site_id`s to prevent unauthenticated
    /// random `site_id` floods from exhausting `query_pool` (High #11).
    negative: HashMap<String, Instant>,
    last_prune: Instant,
}

impl Default for SiteCacheState {
    fn default() -> Self {
        Self {
            positive: HashMap::new(),
            negative: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

#[derive(Debug)]
struct BlocklistCacheState {
    map: CompositeBlocklistMap,
    last_prune: Instant,
}

impl Default for BlocklistCacheState {
    fn default() -> Self {
        Self {
            map: HashMap::new(),
            last_prune: Instant::now(),
        }
    }
}

const MAX_SITE_POS_CACHE: usize = 2048;
const MAX_SITE_NEG_CACHE: usize = 4096;
const SITE_POS_FRESH_TTL: Duration = Duration::from_secs(30);
const SITE_POS_STALE_TTL: Duration = Duration::from_secs(600);
const SITE_NEG_TTL: Duration = Duration::from_secs(10);

/// Result of a public-endpoint site lookup guarded by in-memory cache + pre-DB miss rate limiting
/// so unauthenticated random `site_id` floods can NEVER exhaust `query_pool` (Round-3 High #1).
pub enum PublicSiteLookup {
    Found(Box<SiteRuntimeMeta>),
    NotFound,
    RateLimited,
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
    /// Bounded concurrency cap on best-effort Redis realtime ZSET updates (High #10).
    pub redis_rt_semaphore: Arc<Semaphore>,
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
        let geoip = Arc::new(GeoIpResolver::load(
            config.geoip_mode,
            config.geoip_path.as_deref(),
            config.geoip_asn_path.as_deref(),
        ));
        let runtime = Self {
            config: Arc::new(config),
            ingest_pool,
            query_pool,
            ingest_tx,
            ingest_semaphore: Arc::new(Semaphore::new(256)),
            redis_rt_semaphore: Arc::new(Semaphore::new(32)),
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
        let mut st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
        st.positive.remove(site_id);
        st.negative.remove(site_id);
        drop(st);
        self.public_share_cache.invalidate_site(site_id);
    }

    /// Purges all in-memory runtime caches (site meta, share cache, composite blocklist, realtime)
    /// for a deleted site (High #20).
    pub fn clear_site_runtime_state(&self, site_id: &str) {
        self.invalidate_site_cache(site_id);
        self.realtime_mem.clear_site(site_id);
        let mut bl = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        bl.map.retain(|(sid, _, _), _| sid != site_id);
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
        if st.map.len() >= MAX_BLOCKLIST_CACHE
            && now_inst.duration_since(st.last_prune) >= PRUNE_INTERVAL
        {
            let now = Utc::now();
            st.map.retain(|_, exp| *exp > now);
            st.last_prune = now_inst;
        }
        let key = (site_id.to_string(), ip_subnet_hash, fp_hash);
        if st.map.contains_key(&key) || st.map.len() < MAX_BLOCKLIST_CACHE {
            st.map.insert(key, expires_at);
        }
    }

    pub fn remove_blocklist_entry(&self, site_id: &str, ip_subnet_hash: &str, fp_hash: &str) {
        let mut st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        st.map.remove(&(
            site_id.to_string(),
            ip_subnet_hash.to_string(),
            fp_hash.to_string(),
        ));
    }

    /// Checks composite blocklist `(site_id, ip_subnet_hash, fp_hash)` or `(site_id, ip_subnet_hash, "*")`.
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
        if let Some(fp) = fp_hash.filter(|s| !s.is_empty())
            && st
                .map
                .get(&(site_id.to_string(), sub.to_string(), fp.to_string()))
                .is_some_and(|exp| *exp > now)
        {
            return true;
        }
        st.map
            .get(&(site_id.to_string(), sub.to_string(), "*".to_string()))
            .is_some_and(|exp| *exp > now)
    }

    pub async fn sync_blocklist_from_db(&self) -> usize {
        let rows = match sqlx::query(
            "SELECT site_id, ip_subnet_hash, fp_hash, expires_at
             FROM analytics_blocklist
             WHERE expires_at > now()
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
        let mut st = self
            .blocklist_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        st.map.clear();
        st.last_prune = Instant::now();
        for row in rows {
            let sid: String = row.get("site_id");
            let sub: String = row.get("ip_subnet_hash");
            let fp: String = row.get("fp_hash");
            let exp: DateTime<Utc> = row.get("expires_at");
            st.map.insert((sid, sub, fp), exp);
        }
        st.map.len()
    }

    async fn fetch_site_meta_from_db(
        &self,
        site_id: &str,
        crypto: &ConfigCrypto,
    ) -> Result<Option<SiteRuntimeMeta>, ()> {
        let row_opt = match sqlx::query(
            "SELECT id, workspace_id, name, allowed_domains,
                    proxy_secret_enc, crypto_salt_enc,
                    adguard_mode, shadow_until, consent_free,
                    honeypot_enabled, android_sensors_enabled, env_corroboration_enabled,
                    clean_max_score, suspect_max_score, raw_retain_days,
                    public_token_hash, linked_channel_id
             FROM analytics_sites
             WHERE id = $1 AND deleted_at IS NULL",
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

    /// Public-endpoint site lookup guarded by in-memory positive/negative cache + pre-DB cold-miss
    /// rate limiting (`"__site_miss__"`) so unauthenticated random `site_id` floods NEVER exhaust
    /// `query_pool`, while previously-known sites refresh via an isolated channel with stale fallback
    /// so legitimate traffic is never starved (Round-3 High #1).
    pub async fn get_site_meta_public(
        &self,
        site_id: &str,
        crypto: &ConfigCrypto,
        unknown_bucket: &str,
        unknown_rps: u32,
        cost: u32,
    ) -> PublicSiteLookup {
        let mut stale_positive: Option<SiteRuntimeMeta> = None;
        let mut neg_hit = false;
        {
            let st = self.site_cache.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(meta) = st.positive.get(site_id) {
                let age = meta.cached_at.elapsed();
                if age < SITE_POS_FRESH_TTL {
                    return PublicSiteLookup::Found(Box::new(meta.clone()));
                }
                if age < SITE_POS_STALE_TTL {
                    stale_positive = Some(meta.clone());
                }
            } else if let Some(miss_at) = st.negative.get(site_id)
                && miss_at.elapsed() < SITE_NEG_TTL
            {
                neg_hit = true;
            }
        }

        if neg_hit {
            return if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                PublicSiteLookup::NotFound
            } else {
                PublicSiteLookup::RateLimited
            };
        }

        // Known previously-valid site whose 30s TTL expired: refresh on an isolated per-site
        // channel so random-ID cold-miss floods on `"__site_miss__"` can never starve it.
        if let Some(stale) = stale_positive {
            let refresh_key = format!("__refresh__:{site_id}");
            if !self.rate_limiter.allow(&refresh_key, 2) {
                return PublicSiteLookup::Found(Box::new(stale));
            }
            return match self.fetch_site_meta_from_db(site_id, crypto).await {
                Ok(Some(fresh)) => PublicSiteLookup::Found(Box::new(fresh)),
                Ok(None) => {
                    if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                        PublicSiteLookup::NotFound
                    } else {
                        PublicSiteLookup::RateLimited
                    }
                }
                Err(()) => PublicSiteLookup::Found(Box::new(stale)),
            };
        }

        // Cold cache miss: enforce pre-DB cold-miss rate limit BEFORE touching `query_pool`!
        if !self.rate_limiter.allow_n("__site_miss__", 30, 1) {
            return PublicSiteLookup::RateLimited;
        }
        match self.fetch_site_meta_from_db(site_id, crypto).await {
            Ok(Some(meta)) => PublicSiteLookup::Found(Box::new(meta)),
            Ok(None) | Err(()) => {
                if self.rate_limiter.allow_n(unknown_bucket, unknown_rps, cost) {
                    PublicSiteLookup::NotFound
                } else {
                    PublicSiteLookup::RateLimited
                }
            }
        }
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
}
