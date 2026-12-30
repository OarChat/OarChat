use crate::config::derive_config_master_key;
use crate::dynamic_config::{AbuseTracker, ConfigCrypto, RuntimeSnapshot};
use crate::error::{ApiError, ApiResult};
use crate::files::FileStorageLocation;
use crate::metrics::Metrics;
use crate::oauth::OAuthConfig;
use crate::presence::InMemoryPresence;
use crate::ratelimit::InMemoryRateLimiter;
use crate::storage::{LocalStorage, Storage, normalize_s3_target_key};
use arc_swap::ArcSwap;
use axum::http::HeaderMap;
use redis::aio::ConnectionManager;
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, broadcast, watch};

pub const DEFAULT_MAX_UPLOAD_SPOOL_BYTES: u64 = 4 * 1024 * 1024 * 1024;

macro_rules! build_struct {
    ($ty:ident { $($f:ident $(: $v:expr)?),* $(,)? }) => { $ty { $($f $(: $v)?,)* } };
}

fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn non_empty_s3_key(ep: &str, bkt: &str) -> Option<(String, String)> {
    let key = normalize_s3_target_key(ep, bkt);
    (!key.0.is_empty() && !key.1.is_empty()).then_some(key)
}

fn storage_s3_key(s: &dyn Storage) -> Option<(String, String)> {
    let (ep, bkt) = s.s3_location()?;
    non_empty_s3_key(ep, bkt)
}

fn s3_file_location((ep, bkt): (String, String)) -> FileStorageLocation {
    build_struct! { FileStorageLocation { backend: Some("s3".into()), endpoint: Some(ep), bucket: Some(bkt) } }
}

#[derive(Debug)]
pub struct SpoolBudget {
    used_bytes: AtomicU64,
    max_bytes: AtomicU64,
    live_paths: Mutex<HashSet<PathBuf>>,
    residual_files: Mutex<HashMap<PathBuf, u64>>,
    active_user_uploads: Mutex<HashMap<uuid::Uuid, usize>>,
    active_ws_uploads: Mutex<HashMap<uuid::Uuid, usize>>,
}

impl Default for SpoolBudget {
    fn default() -> Self {
        Self::new(DEFAULT_MAX_UPLOAD_SPOOL_BYTES)
    }
}

macro_rules! spool_getters {
    ($(pub fn $name:ident(&$self:ident $(, $arg:ident : $aty:ty)*) -> $ret:ty => $body:expr;)*) => {
        $(pub fn $name(&$self $(, $arg: $aty)*) -> $ret { $body })*
    };
}

impl SpoolBudget {
    pub fn new(max_bytes: u64) -> Self {
        build_struct! { Self {
            used_bytes: AtomicU64::new(0), max_bytes: AtomicU64::new(max_bytes.max(1)),
            live_paths: Mutex::new(HashSet::new()), residual_files: Mutex::new(HashMap::new()),
            active_user_uploads: Mutex::new(HashMap::new()), active_ws_uploads: Mutex::new(HashMap::new()),
        } }
    }

    spool_getters! {
        pub fn set_max_bytes(&self, max_bytes: u64) -> () => self.max_bytes.store(max_bytes.max(1), Ordering::Release);
        pub fn used_bytes(&self) -> u64 => self.used_bytes.load(Ordering::Acquire);
        pub fn max_bytes(&self) -> u64 => self.max_bytes.load(Ordering::Acquire);
        pub fn is_live_path(&self, path: &Path) -> bool => lock_unpoisoned(&self.live_paths).contains(path);
        pub fn has_residual_file(&self, path: &Path) -> bool => lock_unpoisoned(&self.residual_files).contains_key(path);
    }

    fn cas_used(&self, f: impl Fn(u64) -> Option<u64>) -> Option<u64> {
        let mut cur = self.used_bytes();
        loop {
            let next = f(cur)?;
            match self.used_bytes.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return Some(cur),
                Err(actual) => cur = actual,
            }
        }
    }

    fn add_used_unbounded(&self, bytes: u64) -> u64 {
        if bytes == 0 {
            0
        } else {
            (u64::MAX
                - self
                    .cas_used(|c| Some(c.saturating_add(bytes)))
                    .unwrap_or(0))
            .min(bytes)
        }
    }

    fn sub_used(&self, bytes: u64) {
        if bytes > 0 {
            let _ = self.cas_used(|c| Some(c.saturating_sub(bytes)));
        }
    }

    pub fn release_residual_file(&self, path: &Path) {
        if let Some(bytes) = lock_unpoisoned(&self.residual_files).remove(path) {
            self.sub_used(bytes);
        }
    }

    pub fn reconcile_residual_files(&self, mut surviving: HashMap<PathBuf, u64>) {
        {
            let live = lock_unpoisoned(&self.live_paths);
            surviving.retain(|p, _| !live.contains(p));
        }
        let mut residual = lock_unpoisoned(&self.residual_files);
        let stale: Vec<PathBuf> = residual
            .keys()
            .filter(|p| !surviving.contains_key(*p))
            .cloned()
            .collect();
        for key in stale {
            if let Some(prev) = residual.remove(&key) {
                self.sub_used(prev);
            }
        }
        for (path, bytes) in surviving {
            match residual.get(&path).copied() {
                None => {
                    residual.insert(path, self.add_used_unbounded(bytes));
                }
                Some(prev) if bytes > prev => {
                    residual.insert(path, prev + self.add_used_unbounded(bytes - prev));
                }
                Some(prev) if bytes < prev => {
                    self.sub_used(prev - bytes);
                    residual.insert(path, bytes);
                }
                Some(_) => {}
            }
        }
    }

    pub fn try_reserve(self: &Arc<Self>, bytes: u64) -> Option<SpoolReservation> {
        self.try_reserve_inner(bytes, None)
    }

    pub fn try_reserve_for_path(
        self: &Arc<Self>,
        bytes: u64,
        spool_path: PathBuf,
    ) -> Option<SpoolReservation> {
        self.try_reserve_inner(bytes, Some(spool_path))
    }

    fn try_reserve_inner(
        self: &Arc<Self>,
        bytes: u64,
        spool_path: Option<PathBuf>,
    ) -> Option<SpoolReservation> {
        if let Some(ref p) = spool_path {
            self.release_residual_file(p);
        }
        let cap = self.max_bytes();
        self.cas_used(|c| c.checked_add(bytes).filter(|&n| n <= cap))?;
        if let Some(ref p) = spool_path {
            lock_unpoisoned(&self.live_paths).insert(p.clone());
        }
        Some(
            build_struct! { SpoolReservation { budget: Arc::clone(self), reserved: bytes, live_path: spool_path, upload_slot: None } },
        )
    }

    pub fn try_reserve_for_upload(
        self: &Arc<Self>,
        bytes: u64,
        spool_path: PathBuf,
        user_id: uuid::Uuid,
        workspace_id: uuid::Uuid,
        max_per_user: usize,
        max_per_ws: usize,
    ) -> Option<SpoolReservation> {
        {
            let mut umap = lock_unpoisoned(&self.active_user_uploads);
            let mut wmap = lock_unpoisoned(&self.active_ws_uploads);
            if umap.get(&user_id).copied().unwrap_or(0) >= max_per_user
                || wmap.get(&workspace_id).copied().unwrap_or(0) >= max_per_ws
            {
                return None;
            }
            *umap.entry(user_id).or_insert(0) += 1;
            *wmap.entry(workspace_id).or_insert(0) += 1;
        }
        let Some(mut res) = self.try_reserve_for_path(bytes, spool_path) else {
            self.release_upload_slot(user_id, workspace_id);
            return None;
        };
        res.upload_slot = Some((user_id, workspace_id));
        Some(res)
    }

    fn release_upload_slot(&self, user_id: uuid::Uuid, workspace_id: uuid::Uuid) {
        let mut umap = lock_unpoisoned(&self.active_user_uploads);
        if let Some(c) = umap.get_mut(&user_id) {
            *c = c.saturating_sub(1);
            if *c == 0 {
                umap.remove(&user_id);
            }
        }
        let mut wmap = lock_unpoisoned(&self.active_ws_uploads);
        if let Some(c) = wmap.get_mut(&workspace_id) {
            *c = c.saturating_sub(1);
            if *c == 0 {
                wmap.remove(&workspace_id);
            }
        }
    }
}

pub struct SpoolReservation {
    budget: Arc<SpoolBudget>,
    reserved: u64,
    live_path: Option<PathBuf>,
    upload_slot: Option<(uuid::Uuid, uuid::Uuid)>,
}

impl SpoolReservation {
    pub fn reserved_bytes(&self) -> u64 {
        self.reserved
    }

    /// Atomically reserves `additional` bytes on top of this reservation.
    pub fn try_grow(&mut self, additional: u64) -> bool {
        if additional == 0 {
            return true;
        }
        let cap = self.budget.max_bytes();
        if self
            .budget
            .cas_used(|c| c.checked_add(additional).filter(|&n| n <= cap))
            .is_some()
        {
            self.reserved = self.reserved.saturating_add(additional);
            true
        } else {
            false
        }
    }

    /// Atomically releases excess bytes from this reservation without dropping the remaining
    /// hold (zero race window when shrinking extracted archive buffers down to retained blobs).
    pub fn shrink_to(&mut self, new_bytes: u64) {
        if new_bytes < self.reserved {
            let diff = self.reserved - new_bytes;
            self.budget.sub_used(diff);
            self.reserved = new_bytes;
        }
    }
}

impl Drop for SpoolReservation {
    fn drop(&mut self) {
        if let Some(ref path) = self.live_path {
            lock_unpoisoned(&self.budget.live_paths).remove(path);
        }
        if let Some((uid, wsid)) = self.upload_slot {
            self.budget.release_upload_slot(uid, wsid);
        }
        self.budget.sub_used(self.reserved);
    }
}

macro_rules! pub_structs {
    ($($(#[$m:meta])* pub struct $name:ident { $($vis:vis $f:ident : $ty:ty),* $(,)? })*) => {
        $($(#[$m])* pub struct $name { $($vis $f: $ty,)* })*
    };
}

pub_structs! {
    #[derive(Default)]
    pub struct InMemoryRuntime {
        pub rate_limiter: InMemoryRateLimiter, pub presence: InMemoryPresence,
        pub abuse_tracker: AbuseTracker, pub link_previews: crate::links::LinkPreviewCache,
        pub pilot_relay: crate::pilot::relay::PilotRelayHub,
    }
    #[derive(Clone)]
    pub struct AppState {
        pub db: PgPool, pub redis: Option<ConnectionManager>, pub memory: Arc<InMemoryRuntime>,
        pub jwt_secret: Arc<String>, pub hub: broadcast::Sender<Value>, pub storage: Arc<dyn Storage>,
        pub cn_route_secret: Option<Arc<String>>, pub cn_storage: Option<Arc<dyn Storage>>,
        pub files_dir: PathBuf, pub web_client: Option<Arc<crate::web_client::WebClientBundle>>,
        pub spool_budget: Arc<SpoolBudget>,
        pub import_memory_budget: Arc<SpoolBudget>, pub import_parse_semaphore: Arc<tokio::sync::Semaphore>,
        pub export_memory_budget: Arc<SpoolBudget>, pub export_semaphore: Arc<tokio::sync::Semaphore>,
        pub metrics: Arc<Metrics>,
        pub app_base_url: Arc<String>, pub public_api_base_url: Arc<String>,
        pub trust_proxy_headers: bool, pub trusted_proxy_cidrs: Arc<Vec<String>>,
        pub metrics_bearer_token: Option<Arc<String>>,
        pub oauth: Arc<OAuthConfig>,
        pub runtime: Arc<ArcSwap<RuntimeSnapshot>>,
        pub config_reload_lock: Arc<tokio::sync::Mutex<()>>, pub config_crypto: ConfigCrypto,
        pub app_env: String, pub demo_sandbox_mode: bool, pub demo_reset_interval_hours: u64,
        pub ws_token_recheck_interval: Duration,
        pub upload_lease_heartbeat_interval: Duration, pub gc_claim_heartbeat_interval: Duration,
        pub http: reqwest::Client, pub push_wakeup: Arc<Notify>, pub shutdown: watch::Receiver<bool>,
        pub analytics: crate::analytics::AnalyticsRuntime,
        _shutdown_tx: Option<Arc<watch::Sender<bool>>>,
    }
}

pub(crate) async fn wait_for_shutdown(shutdown: &mut watch::Receiver<bool>) {
    if shutdown.wait_for(|&stop| stop).await.is_err() {
        std::future::pending::<()>().await;
    }
}

pub(crate) async fn wait_for_stop(stop_rx: &mut watch::Receiver<bool>) {
    let _ = stop_rx.wait_for(|&stop| stop).await;
}

macro_rules! state_methods {
    ($($(#[$m:meta])* pub fn $fn:ident($($args:tt)*) -> $ret:ty => $body:block)*) => {
        $($(#[$m])* pub fn $fn($($args)*) -> $ret $body)*
    };
}

macro_rules! state_setters {
    ($($(#[$m:meta])* $fn:ident($f:ident : $ty:ty)),* $(,)?) => {
        $($(#[$m])* pub fn $fn(mut self, v: $ty) -> Self { self.$f = v; self })*
    };
}

impl AppState {
    state_methods! {
        #[allow(clippy::too_many_arguments, dead_code)]
        pub fn new(db: PgPool, redis: ConnectionManager, jwt_secret: String, hub: broadcast::Sender<Value>, storage: Arc<dyn Storage>, app_base_url: String, trust_proxy_headers: bool) -> Self => {
            let (tx, rx) = watch::channel(false);
            let mut s = Self::with_shutdown(db, redis, jwt_secret, hub, storage, app_base_url, trust_proxy_headers, rx);
            s._shutdown_tx = Some(Arc::new(tx));
            s
        }
        #[allow(clippy::too_many_arguments)]
        pub fn with_shutdown(db: PgPool, redis: ConnectionManager, jwt_secret: String, hub: broadcast::Sender<Value>, storage: Arc<dyn Storage>, app_base_url: String, trust_proxy_headers: bool, shutdown: watch::Receiver<bool>) -> Self => {
            Self::with_optional_redis(db, Some(redis), jwt_secret, hub, storage, app_base_url, trust_proxy_headers, OAuthConfig::default(), shutdown)
        }
        #[allow(clippy::too_many_arguments)]
        pub fn with_optional_redis(db: PgPool, redis: Option<ConnectionManager>, jwt_secret: String, hub: broadcast::Sender<Value>, storage: Arc<dyn Storage>, app_base_url: String, trust_proxy_headers: bool, oauth: OAuthConfig, shutdown: watch::Receiver<bool>) -> Self => {
            let http = reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::new(true)))
                .build()
                .unwrap_or_default();
            let master_key = derive_config_master_key(None, &jwt_secret).unwrap_or([0x33; 32]);
            let snap = RuntimeSnapshot::default_from_state(&jwt_secret, &app_base_url, &app_base_url, &oauth);
            let app_base_url = Arc::new(app_base_url);
            let spool_bytes = std::env::var("MAX_UPLOAD_SPOOL_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&mb| mb > 0).map_or(DEFAULT_MAX_UPLOAD_SPOOL_BYTES, |mb| mb.saturating_mul(1024 * 1024));
            let import_mem_bytes = std::env::var("OARCHAT_IMPORT_MEMORY_BUDGET_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&mb| mb > 0).map_or(512 * 1024 * 1024, |mb| mb.saturating_mul(1024 * 1024));
            let import_parse_slots = std::env::var("OARCHAT_IMPORT_MAX_CONCURRENT_PARSE").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0).unwrap_or(2);
            let export_mem_bytes = std::env::var("OARCHAT_EXPORT_MEMORY_BUDGET_MB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&mb| mb > 0).map_or(512 * 1024 * 1024, |mb| mb.saturating_mul(1024 * 1024));
            let export_slots = std::env::var("OARCHAT_EXPORT_MAX_CONCURRENT").ok().and_then(|v| v.trim().parse::<usize>().ok()).filter(|&n| n > 0).unwrap_or(2);
            let (analytics, _unused_rx) = crate::analytics::AnalyticsRuntime::for_shared_pool(db.clone());
            build_struct! { Self {
                db, redis, memory: Arc::new(InMemoryRuntime::default()), jwt_secret: Arc::new(jwt_secret),
                hub, storage, cn_route_secret: None, cn_storage: None, files_dir: PathBuf::from(".data/files"),
                web_client: None,
                spool_budget: Arc::new(SpoolBudget::new(spool_bytes)),
                import_memory_budget: Arc::new(SpoolBudget::new(import_mem_bytes)),
                import_parse_semaphore: Arc::new(tokio::sync::Semaphore::new(import_parse_slots)),
                export_memory_budget: Arc::new(SpoolBudget::new(export_mem_bytes)),
                export_semaphore: Arc::new(tokio::sync::Semaphore::new(export_slots)),
                metrics: Arc::new(Metrics::new()),
                public_api_base_url: app_base_url.clone(), app_base_url, trust_proxy_headers,
                trusted_proxy_cidrs: Arc::new(if trust_proxy_headers { crate::config::default_trusted_proxy_cidrs() } else { Vec::new() }),
                metrics_bearer_token: None, oauth: Arc::new(oauth),
                runtime: Arc::new(ArcSwap::from_pointee(snap)), config_reload_lock: Arc::new(tokio::sync::Mutex::new(())),
                config_crypto: ConfigCrypto::new(master_key), app_env: "development".into(),
                demo_sandbox_mode: false, demo_reset_interval_hours: 4,
                ws_token_recheck_interval: Duration::from_secs(60), upload_lease_heartbeat_interval: Duration::from_secs(60),
                gc_claim_heartbeat_interval: Duration::from_secs(60), http, push_wakeup: Arc::new(Notify::new()),
                shutdown, analytics, _shutdown_tx: None,
            } }
        }
        pub fn with_public_api_base_url(mut self, url: String) -> Self => {
            self.runtime.store(Arc::new(RuntimeSnapshot::default_from_state(&self.jwt_secret, &self.app_base_url, &url, &self.oauth)));
            self.public_api_base_url = Arc::new(url);
            self
        }
        #[allow(dead_code)]
        pub fn with_oauth(mut self, oauth: OAuthConfig) -> Self => {
            self.runtime.store(Arc::new(RuntimeSnapshot::default_from_state(&self.jwt_secret, &self.app_base_url, &self.public_api_base_url, &oauth)));
            self.oauth = Arc::new(oauth);
            self
        }
        pub fn with_runtime(mut self, runtime: Arc<ArcSwap<RuntimeSnapshot>>, crypto: ConfigCrypto, app_env: String) -> Self => {
            self.http = reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::for_env(&app_env)))
                .build()
                .unwrap_or_else(|_| self.http.clone());
            (self.runtime, self.config_crypto, self.app_env) = (runtime, crypto, app_env);
            self
        }
        pub fn with_max_upload_spool_bytes(self, max_bytes: u64) -> Self => {
            self.spool_budget.set_max_bytes(max_bytes);
            self
        }
        pub fn with_cn_stack(mut self, route_secret: Option<String>, cn_storage: Option<Arc<dyn Storage>>) -> Self => {
            self.cn_route_secret = route_secret.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).map(Arc::new);
            self.cn_storage = cn_storage;
            self
        }
        pub fn with_demo_sandbox(mut self, enabled: bool, reset_interval_hours: u64) -> Self => {
            self.demo_sandbox_mode = enabled;
            self.demo_reset_interval_hours = reset_interval_hours.clamp(1, 168);
            self
        }
    }

    state_setters! {
        with_config_reload_lock(config_reload_lock: Arc<tokio::sync::Mutex<()>>),
        with_ws_token_recheck_interval(ws_token_recheck_interval: Duration),
        with_upload_lease_heartbeat_interval(upload_lease_heartbeat_interval: Duration),
        #[allow(dead_code)] with_gc_claim_heartbeat_interval(gc_claim_heartbeat_interval: Duration),
        with_files_dir(files_dir: PathBuf),
        with_web_client(web_client: Option<Arc<crate::web_client::WebClientBundle>>),
        with_analytics(analytics: crate::analytics::AnalyticsRuntime),
    }

    pub async fn reload_runtime_from_db(&self) -> anyhow::Result<bool> {
        crate::dynamic_config::reload_runtime_serialized(
            &self.db,
            &self.config_crypto,
            &self.app_env,
            &self.jwt_secret,
            &self.runtime,
            &self.config_reload_lock,
        )
        .await
    }

    pub fn is_cn_route(&self, headers: &HeaderMap) -> bool {
        let Some((exp, got)) = self.cn_route_secret.as_deref().zip(
            headers
                .get("x-oarchat-cn-route")
                .and_then(|v| v.to_str().ok())
                .map(str::trim),
        ) else {
            return false;
        };
        exp.len() == got.len()
            && exp
                .bytes()
                .zip(got.bytes())
                .fold(0u8, |d, (x, y)| d | (x ^ y))
                == 0
    }

    pub fn cn_storage_location(&self) -> Option<FileStorageLocation> {
        storage_s3_key(self.cn_storage.as_deref()?).map(s3_file_location)
    }

    pub fn upload_storage_location_for_request(&self, headers: &HeaderMap) -> FileStorageLocation {
        if self.is_cn_route(headers)
            && let Some(cn_loc) = self.cn_storage_location()
        {
            return cn_loc;
        }
        self.active_storage_location()
    }

    pub fn is_same_region_storage(&self, headers: &HeaderMap, loc: &FileStorageLocation) -> bool {
        let file_key = match loc.backend.as_deref() {
            Some("s3" | "r2") => loc
                .endpoint
                .as_deref()
                .zip(loc.bucket.as_deref())
                .and_then(|(e, b)| non_empty_s3_key(e, b)),
            None => storage_s3_key(&*self.storage),
            Some(_) => None,
        };
        let Some(file_key) = file_key else {
            return false;
        };
        (self.cn_storage.as_deref().and_then(storage_s3_key).as_ref() == Some(&file_key))
            == self.is_cn_route(headers)
    }

    pub fn active_storage(&self) -> Arc<dyn Storage> {
        let snap = self.runtime.load();
        if let Some(ref s3) = snap.active_storage {
            return s3.clone();
        }
        if snap.storage.backend == "local" {
            self.local_storage()
        } else {
            self.storage.clone()
        }
    }

    pub fn active_storage_location(&self) -> FileStorageLocation {
        let snap = self.runtime.load();
        if snap.active_storage.is_some() {
            s3_file_location(normalize_s3_target_key(
                &snap.storage.endpoint,
                &snap.storage.bucket,
            ))
        } else if snap.storage.backend == "local" || self.storage.backend_kind() == "local" {
            build_struct! { FileStorageLocation { backend: Some("local".into()), endpoint: None, bucket: None } }
        } else {
            self.storage
                .s3_location()
                .map(|(e, b)| s3_file_location(normalize_s3_target_key(e, b)))
                .unwrap_or_default()
        }
    }

    pub fn local_storage(&self) -> Arc<dyn Storage> {
        if self.storage.backend_kind() == "local" {
            self.storage.clone()
        } else {
            Arc::new(LocalStorage::new(self.files_dir.clone()))
        }
    }

    pub fn try_storage_for_location(&self, loc: &FileStorageLocation) -> Option<Arc<dyn Storage>> {
        match loc.backend.as_deref() {
            None => Some(self.storage.clone()),
            Some("local") => Some(self.local_storage()),
            Some("s3" | "r2") => {
                let key = non_empty_s3_key(loc.endpoint.as_deref()?, loc.bucket.as_deref()?)?;
                if let Some(found) = self.runtime.load().historical_s3_storages.get(&key) {
                    return Some(found.clone());
                }
                [self.cn_storage.as_ref(), Some(&self.storage)]
                    .into_iter()
                    .flatten()
                    .find(|s| storage_s3_key(&***s).as_ref() == Some(&key))
                    .cloned()
            }
            Some(_) => None,
        }
    }

    pub async fn resolve_storage_for_location(
        &self,
        loc: &FileStorageLocation,
    ) -> ApiResult<Arc<dyn Storage>> {
        if let Some(s) = self.try_storage_for_location(loc) {
            return Ok(s);
        }
        let _ = self.reload_runtime_from_db().await;
        self.try_storage_for_location(loc).ok_or_else(|| {
            ApiError::service_unavailable(
                "storage_target_unavailable",
                "文件所属的目标存储实例在当前节点暂不可用，请稍后重试",
                2,
            )
        })
    }
    pub fn with_trusted_proxy_cidrs(mut self, cidrs: Vec<String>) -> Self {
        self.trusted_proxy_cidrs = Arc::new(cidrs);
        self
    }

    pub fn with_metrics_bearer_token(mut self, token: Option<String>) -> Self {
        self.metrics_bearer_token = token.map(Arc::new);
        self
    }

    pub fn is_production(&self) -> bool {
        crate::config::is_production_env(&self.app_env)
    }

    pub fn is_deployed_env(&self) -> bool {
        crate::config::is_deployed_env(&self.app_env)
    }

    pub fn allowed_app_base_hosts(&self) -> Vec<String> {
        let mut hosts = Vec::new();
        for raw in [
            self.app_base_url.as_str(),
            self.public_api_base_url.as_str(),
        ] {
            if let Ok(u) = reqwest::Url::parse(raw.trim())
                && let Some(h) = u.host_str()
            {
                let norm = crate::net_guard::normalize_host(h);
                if !norm.is_empty() && !hosts.contains(&norm) {
                    hosts.push(norm);
                }
            }
        }
        if let Ok(extra) = std::env::var("ALLOWED_APP_BASE_HOSTS") {
            for item in extra.split(',').map(crate::net_guard::normalize_host) {
                if !item.is_empty() && !hosts.contains(&item) {
                    hosts.push(item);
                }
            }
        }
        hosts
    }
}

#[cfg(test)]
mod dual_stack_tests {
    use super::*;
    use crate::files::FileStorageLocation;
    use crate::storage::{S3Config, S3Storage};
    use axum::http::{HeaderMap, HeaderValue};

    #[test]
    fn cn_route_header_requires_exact_secret_and_routes_storage_by_region() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = broadcast::channel(8);
        let (_tx, rx) = watch::channel(false);

        let r2: Arc<dyn Storage> = Arc::new(
            S3Storage::from_config(S3Config {
                endpoint: "https://acct.r2.cloudflarestorage.com".to_string(),
                bucket: "oarchat-files".to_string(),
                region: "auto".to_string(),
                access_key_id: "r2-key".to_string(),
                secret_access_key: "r2-secret".to_string(),
            })
            .unwrap(),
        );
        let cos: Arc<dyn Storage> = Arc::new(
            S3Storage::from_config(S3Config {
                endpoint: "https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com".to_string(),
                bucket: "oarchat-1250000000".to_string(),
                region: "ap-guangzhou".to_string(),
                access_key_id: "cos-key".to_string(),
                secret_access_key: "cos-secret".to_string(),
            })
            .unwrap(),
        );

        let state = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef".to_string(),
            hub,
            r2.clone(),
            "https://api.oarchat.com".to_string(),
            true,
            OAuthConfig::default(),
            rx,
        )
        .with_cn_stack(Some("secret-cn-token".to_string()), Some(cos));
        let mut snap = (*state.runtime.load_full()).clone();
        snap.storage.backend = "r2".to_string();
        snap.storage.endpoint = "https://acct.r2.cloudflarestorage.com".to_string();
        snap.storage.bucket = "oarchat-files".to_string();
        snap.active_storage = Some(r2);
        state.runtime.store(Arc::new(snap));

        let global_headers = HeaderMap::new();
        let mut wrong_headers = HeaderMap::new();
        wrong_headers.insert("x-oarchat-cn-route", HeaderValue::from_static("wrong"));
        let mut cn_headers = HeaderMap::new();
        cn_headers.insert(
            "x-oarchat-cn-route",
            HeaderValue::from_static("secret-cn-token"),
        );

        assert!(!state.is_cn_route(&global_headers));
        assert!(!state.is_cn_route(&wrong_headers));
        assert!(state.is_cn_route(&cn_headers));

        let global_loc = state.upload_storage_location_for_request(&global_headers);
        assert_eq!(global_loc.bucket.as_deref(), Some("oarchat-files"));
        let cn_loc = state.upload_storage_location_for_request(&cn_headers);
        assert_eq!(cn_loc.bucket.as_deref(), Some("oarchat-1250000000"));

        // Both storage locations resolve cleanly for downloads / thumbnails / GC.
        assert!(state.try_storage_for_location(&global_loc).is_some());
        assert!(state.try_storage_for_location(&cn_loc).is_some());

        // Same-region matrix: CN+COS=true, Global+R2=true, cross-region=false.
        assert!(state.is_same_region_storage(&cn_headers, &cn_loc));
        assert!(state.is_same_region_storage(&global_headers, &global_loc));
        assert!(!state.is_same_region_storage(&cn_headers, &global_loc));
        assert!(!state.is_same_region_storage(&global_headers, &cn_loc));

        // Legacy or alternate COS endpoint formatting (bare regional vs
        // virtual-hosted `<bucket>.cos.<region>.myqcloud.com`) resolves to the
        // same COS storage and preserves same-region detection.
        let cn_loc_regional = FileStorageLocation {
            backend: Some("s3".to_string()),
            endpoint: Some("https://cos.ap-guangzhou.myqcloud.com".to_string()),
            bucket: Some("oarchat-1250000000".to_string()),
        };
        let cn_loc_vhost = FileStorageLocation {
            backend: Some("s3".to_string()),
            endpoint: Some("https://oarchat-1250000000.cos.ap-guangzhou.myqcloud.com".to_string()),
            bucket: Some("oarchat-1250000000".to_string()),
        };
        assert!(state.try_storage_for_location(&cn_loc_regional).is_some());
        assert!(state.try_storage_for_location(&cn_loc_vhost).is_some());
        assert!(state.is_same_region_storage(&cn_headers, &cn_loc_regional));
        assert!(state.is_same_region_storage(&cn_headers, &cn_loc_vhost));
        assert!(!state.is_same_region_storage(&global_headers, &cn_loc_regional));
        assert!(!state.is_same_region_storage(&global_headers, &cn_loc_vhost));

        let local_loc = FileStorageLocation {
            backend: Some("local".to_string()),
            endpoint: None,
            bucket: None,
        };
        assert!(!state.is_same_region_storage(&cn_headers, &local_loc));
        assert!(!state.is_same_region_storage(&global_headers, &local_loc));
    }
}
