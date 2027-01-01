use crate::error::{ApiError, ApiResult};
use crate::files::generate_bounded_webp_thumbnail;
use axum::body::Bytes;
use futures_util::StreamExt as _;
use reqwest::header as hdr;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::watch;
use uuid::Uuid;

const MAX_HTML_BYTES: usize = 512 * 1024;
const BODY_FALLBACK_SCAN_BYTES: usize = 192 * 1024;
const MAX_OEMBED_BYTES: usize = 64 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;
const MAX_CONCURRENT_PREVIEW_IMAGE_FETCHES: usize = 4;
const MAX_CONCURRENT_UNFURL_FETCHES: usize = 16;
const MAX_CONCURRENT_UNFURL_PER_USER: usize = 4;
const MAX_CONCURRENT_IMAGE_PER_USER: usize = 2;
const SEMAPHORE_ACQUIRE_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_REDIRECTS: usize = 6;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const FETCH_TIMEOUT: Duration = Duration::from_secs(10);
const TOTAL_UNFURL_TIMEOUT: Duration = Duration::from_secs(15);
const TOTAL_IMAGE_TIMEOUT: Duration = Duration::from_secs(12);
const PREVIEW_CACHE_MAX: usize = 512;
const PREVIEW_TTL: Duration = Duration::from_secs(15 * 60);
const NEGATIVE_TTL: Duration = Duration::from_secs(2 * 60);
const IMAGE_CACHE_MAX: usize = 128;
const IMAGE_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;
const IMAGE_TTL: Duration = Duration::from_secs(30 * 60);
const IMAGE_ORIGIN_MAX: usize = 512;
const IMAGE_ORIGIN_TTL: Duration = Duration::from_secs(30 * 60);
const HTML_STOP_SCAN_STRIDE: usize = 4 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; OarChatLinkPreview/1.0; +https://oarchat.com)";
const CARD_BOT_USER_AGENT: &str = "Twitterbot/1.0";
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! fns {
    ($($v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($v fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! mfns {
    ($($v:vis fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) $(-> $r:ty)? => $b:expr;)+) => {
        $($v fn $n(&$s $(, $a: $t)*) $(-> $r)? { $b })+
    };
}
macro_rules! mmfns {
    ($($v:vis fn $n:ident(&mut $s:ident $(, $a:ident : $t:ty)*) $(-> $r:ty)? => $b:expr;)+) => {
        $($v fn $n(&mut $s $(, $a: $t)*) $(-> $r)? { $b })+
    };
}

fn lk<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fns! {
    fn bad_err(c: &'static str, m: &'static str) -> ApiError => ApiError::bad_request(c, m);
    pub fn normalize_host(h: &str) -> String => crate::net_guard::normalize_host(h);
    pub fn is_public_ip(ip: IpAddr) -> bool => crate::net_guard::is_public_ip(ip);
    fn find_ascii_case_insensitive(hay: &[u8], ndl: &[u8]) -> Option<usize> => (!ndl.is_empty() && hay.len() >= ndl.len()).then(|| hay.windows(ndl.len()).position(|w| w.eq_ignore_ascii_case(ndl)))?;
    pub fn validate_target_url(raw: &str) -> ApiResult<reqwest::Url> => {
        let t = raw.trim();
        err_if! { t.is_empty() || t.len() > 2048 => bad_err("invalid_url", "链接格式不合法"); }
        let p = reqwest::Url::parse(t).map_err(|_| bad_err("invalid_url", "链接格式不合法"))?;
        let h = normalize_host(p.host_str().ok_or_else(|| bad_err("invalid_url", "链接缺少主机名"))?);
        let blk = crate::net_guard::is_blocked_internal_hostname(&h) || h.trim_matches(['[', ']']).parse::<IpAddr>().is_ok_and(|ip| !is_public_ip(ip));
        err_if! {
            !matches!(p.scheme(), "http" | "https") => bad_err("invalid_url", "仅支持 HTTP/HTTPS 链接");
            !p.username().is_empty() || p.password().is_some() => bad_err("invalid_url", "链接不能包含凭据");
            matches!(p.port(), Some(pt) if pt != 80 && pt != 443) => bad_err("invalid_url", "不支持该端口链接预览");
            blk => bad_err("url_blocked", "禁止预览内网或本机链接");
        }
        Ok(p)
    };
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LinkPreviewDto {
    pub url: String,
    pub host: String,
    pub provider: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme_color: Option<String>,
}

struct TtlMap<V> {
    entries: HashMap<String, (V, Instant, usize)>,
    total_bytes: usize,
}
impl<V> Default for TtlMap<V> {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            total_bytes: 0,
        }
    }
}
impl<V: Clone> TtlMap<V> {
    mmfns! {
        fn get(&mut self, k: &str) -> Option<V> => match self.entries.get(k) {
            Some((v, exp, _)) if *exp > Instant::now() => Some(v.clone()),
            Some(_) => {
                if let Some((_, _, sz)) = self.entries.remove(k) {
                    self.total_bytes = self.total_bytes.saturating_sub(sz);
                }
                None
            }
            None => None,
        };
        fn insert(&mut self, k: String, v: V, max: usize, ttl: Duration) => {
            self.insert_sized(k, v, 0, max, None, ttl);
        };
        fn insert_sized(&mut self, k: String, v: V, entry_bytes: usize, max: usize, max_bytes: Option<usize>, ttl: Duration) => {
            if let Some((_, _, prev_sz)) = self.entries.remove(&k) {
                self.total_bytes = self.total_bytes.saturating_sub(prev_sz);
            }
            if max_bytes.is_some_and(|cap| entry_bytes > cap) {
                return;
            }
            let now = Instant::now();
            let over_budget = |map: &Self| {
                map.entries.len() >= max
                    || max_bytes.is_some_and(|cap| map.total_bytes.saturating_add(entry_bytes) > cap)
            };
            if over_budget(self) {
                let mut expired_bytes = 0usize;
                self.entries.retain(|_, (_, exp, sz)| {
                    if *exp > now {
                        true
                    } else {
                        expired_bytes = expired_bytes.saturating_add(*sz);
                        false
                    }
                });
                self.total_bytes = self.total_bytes.saturating_sub(expired_bytes);
                while over_budget(self) {
                    let Some(old) = self
                        .entries
                        .iter()
                        .min_by_key(|(_, (_, e, _))| *e)
                        .map(|(k, _)| k.clone())
                    else {
                        break;
                    };
                    if let Some((_, _, sz)) = self.entries.remove(&old) {
                        self.total_bytes = self.total_bytes.saturating_sub(sz);
                    }
                }
            }
            self.entries.insert(k, (v, now + ttl, entry_bytes));
            self.total_bytes = self.total_bytes.saturating_add(entry_bytes);
        };
    }
}

#[derive(Clone, Debug, PartialEq)]
enum FlightOutcome<V> {
    Cached(Option<V>),
    TransientFailure,
}

struct FlightState<V> {
    cache: TtlMap<Option<V>>,
    inflight: HashMap<String, watch::Receiver<Option<FlightOutcome<V>>>>,
}
impl<V> Default for FlightState<V> {
    fn default() -> Self {
        Self {
            cache: TtlMap::default(),
            inflight: HashMap::new(),
        }
    }
}

enum Flight<'a, V: Clone> {
    Hit(Option<V>),
    Wait(watch::Receiver<Option<FlightOutcome<V>>>),
    Leader(FlightGuard<'a, V>),
}
type PreviewFlight<'a> = Flight<'a, LinkPreviewDto>;
type ImageFlight<'a> = Flight<'a, Arc<Bytes>>;

struct FlightGuard<'a, V: Clone> {
    state: &'a Mutex<FlightState<V>>,
    max: usize,
    max_bytes: Option<usize>,
    size_fn: fn(&Option<V>) -> usize,
    pos_ttl: Duration,
    key: String,
    tx: Option<watch::Sender<Option<FlightOutcome<V>>>>,
}
impl<V: Clone> FlightGuard<'_, V> {
    fn complete(mut self, val: Option<V>) {
        if let Some(tx) = self.tx.take() {
            let sz = (self.size_fn)(&val);
            let mut st = lk(self.state);
            st.cache.insert_sized(
                self.key.clone(),
                val.clone(),
                sz,
                self.max,
                self.max_bytes,
                if val.is_some() {
                    self.pos_ttl
                } else {
                    NEGATIVE_TTL
                },
            );
            st.inflight.remove(&self.key);
            drop(st);
            let _ = tx.send(Some(FlightOutcome::Cached(val)));
        }
    }

    fn fail_transient(mut self) {
        if let Some(tx) = self.tx.take() {
            lk(self.state).inflight.remove(&self.key);
            let _ = tx.send(Some(FlightOutcome::TransientFailure));
        }
    }
}
impl<V: Clone> Drop for FlightGuard<'_, V> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            lk(self.state).inflight.remove(&self.key);
            drop(tx);
        }
    }
}

fn zero_size<V>(_: &Option<V>) -> usize {
    0
}

fn arc_bytes_size(val: &Option<Arc<Bytes>>) -> usize {
    val.as_ref().map_or(0, |b| b.len())
}

fn begin_flight<'a, V: Clone>(
    st: &'a Mutex<FlightState<V>>,
    k: &str,
    max: usize,
    max_bytes: Option<usize>,
    size_fn: fn(&Option<V>) -> usize,
    ttl: Duration,
) -> Flight<'a, V> {
    let mut g = lk(st);
    if let Some(hit) = g.cache.get(k) {
        return Flight::Hit(hit);
    }
    if let Some(rx) = g.inflight.get(k) {
        return Flight::Wait(rx.clone());
    }
    let (tx, rx) = watch::channel(None);
    g.inflight.insert(k.into(), rx);
    Flight::Leader(FlightGuard {
        state: st,
        max,
        max_bytes,
        size_fn,
        pos_ttl: ttl,
        key: k.into(),
        tx: Some(tx),
    })
}

#[derive(Default)]
struct PerUserFlightLimiter {
    active: Mutex<HashMap<Uuid, usize>>,
}

struct UserFlightPermit<'a> {
    limiter: &'a PerUserFlightLimiter,
    user_id: Uuid,
}

impl Drop for UserFlightPermit<'_> {
    fn drop(&mut self) {
        let mut g = lk(&self.limiter.active);
        if let Some(cnt) = g.get_mut(&self.user_id) {
            if *cnt <= 1 {
                g.remove(&self.user_id);
            } else {
                *cnt -= 1;
            }
        }
    }
}

impl PerUserFlightLimiter {
    fn try_acquire(&self, user_id: Uuid, max_concurrent: usize) -> Option<UserFlightPermit<'_>> {
        let mut g = lk(&self.active);
        let cur = g.get(&user_id).copied().unwrap_or(0);
        if cur >= max_concurrent {
            return None;
        }
        g.insert(user_id, cur + 1);
        Some(UserFlightPermit {
            limiter: self,
            user_id,
        })
    }
}

#[derive(Default)]
pub struct LinkPreviewCache {
    preview_state: Mutex<FlightState<LinkPreviewDto>>,
    image_state: Mutex<FlightState<Arc<Bytes>>>,
    image_origins: Mutex<TtlMap<String>>,
    unfurl_user_limiter: PerUserFlightLimiter,
    image_user_limiter: PerUserFlightLimiter,
}

impl LinkPreviewCache {
    mfns! {
        pub fn get_preview(&self, u: &str) -> Option<Option<LinkPreviewDto>> => lk(&self.preview_state).cache.get(u);
        pub fn put_preview(&self, u: String, v: Option<LinkPreviewDto>) => lk(&self.preview_state).cache.insert(u, v.clone(), PREVIEW_CACHE_MAX, if v.is_some() { PREVIEW_TTL } else { NEGATIVE_TTL });
        pub fn get_image(&self, u: &str) -> Option<Option<Arc<Bytes>>> => lk(&self.image_state).cache.get(u);
        pub fn put_image(&self, u: String, b: Option<Arc<Bytes>>) => {
            let sz = arc_bytes_size(&b);
            let ttl = if b.is_some() { IMAGE_TTL } else { NEGATIVE_TTL };
            lk(&self.image_state).cache.insert_sized(u, b, sz, IMAGE_CACHE_MAX, Some(IMAGE_CACHE_MAX_BYTES), ttl);
        };
        fn remember_image_origin(&self, img: String, orig: String) => lk(&self.image_origins).insert(img, orig, IMAGE_ORIGIN_MAX, IMAGE_ORIGIN_TTL);
        fn get_image_origin(&self, img: &str) -> Option<String> => lk(&self.image_origins).get(img);
        fn begin_preview(&self, k: &str) -> PreviewFlight<'_> => begin_flight(&self.preview_state, k, PREVIEW_CACHE_MAX, None, zero_size, PREVIEW_TTL);
        fn begin_image(&self, k: &str) -> ImageFlight<'_> => begin_flight(&self.image_state, k, IMAGE_CACHE_MAX, Some(IMAGE_CACHE_MAX_BYTES), arc_bytes_size, IMAGE_TTL);
    }
}

fn upgrade_http_to_https_url(url: &reqwest::Url) -> Option<reqwest::Url> {
    if url.scheme() != "http" {
        return None;
    }
    let mut upgraded = url.clone();
    upgraded.set_scheme("https").ok()?;
    if upgraded.port() == Some(80) {
        upgraded.set_port(None).ok()?;
    }
    validate_target_url(upgraded.as_str()).ok()
}

fn is_html_like_content_type(content_type: &str) -> bool {
    content_type.is_empty()
        || content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml")
        || content_type.contains("text/plain")
}

fn shared_link_preview_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::LazyLock<reqwest::Client> = std::sync::LazyLock::new(|| {
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(FETCH_TIMEOUT)
            .user_agent(USER_AGENT)
            .dns_resolver(std::sync::Arc::new(
                crate::net_guard::SsrfSafeDnsResolver::new(false),
            ))
            .build()
            .expect("link preview reqwest client init")
    });
    &CLIENT
}

fn shared_preview_image_fetch_semaphore() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static SEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(tokio::sync::Semaphore::new(
                MAX_CONCURRENT_PREVIEW_IMAGE_FETCHES,
            ))
        });
    &SEM
}

fn shared_unfurl_fetch_semaphore() -> &'static std::sync::Arc<tokio::sync::Semaphore> {
    static SEM: std::sync::LazyLock<std::sync::Arc<tokio::sync::Semaphore>> =
        std::sync::LazyLock::new(|| {
            std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_UNFURL_FETCHES))
        });
    &SEM
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchMode {
    HtmlUnfurl,
    StructuredApi,
    PreviewImage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FetchFailure {
    InvalidUrl,
    SsrfBlocked,
    Timeout,
    TooManyRedirects,
    InvalidContentType,
    PayloadTooLarge,
    HttpStatus(u16),
    Transport,
}

impl FetchFailure {
    fn is_retryable_image_error(&self) -> bool {
        match self {
            Self::InvalidUrl
            | Self::SsrfBlocked
            | Self::Timeout
            | Self::TooManyRedirects
            | Self::InvalidContentType
            | Self::PayloadTooLarge => false,
            Self::HttpStatus(code) => matches!(code, 406 | 418 | 500..=599),
            Self::Transport => true,
        }
    }

    fn into_api_error(self) -> ApiError {
        match self {
            Self::InvalidUrl => bad_err("invalid_url", "链接格式不合法"),
            Self::SsrfBlocked => bad_err("url_blocked", "禁止预览内网或本机链接"),
            Self::Timeout => bad_err("unfurl_timeout", "链接解析超时"),
            Self::TooManyRedirects => bad_err("unfurl_failed", "重定向次数过多"),
            Self::InvalidContentType => bad_err("unfurl_failed", "不支持的内容类型"),
            Self::PayloadTooLarge => bad_err("unfurl_failed", "目标内容过大"),
            Self::HttpStatus(_) => bad_err("unfurl_failed", "目标页面不可访问"),
            Self::Transport => bad_err("unfurl_failed", "无法获取链接内容"),
        }
    }
}

fn validate_target_url_for_fetch(raw: &str) -> Result<reqwest::Url, FetchFailure> {
    validate_target_url(raw).map_err(|err| match err.code() {
        "url_blocked" => FetchFailure::SsrfBlocked,
        _ => FetchFailure::InvalidUrl,
    })
}

fn map_reqwest_fetch_failure(err: &reqwest::Error) -> FetchFailure {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(e) = cur {
        if let Some(io_err) = e.downcast_ref::<std::io::Error>() {
            match io_err.kind() {
                std::io::ErrorKind::PermissionDenied => return FetchFailure::SsrfBlocked,
                std::io::ErrorKind::TimedOut => return FetchFailure::Timeout,
                _ => {}
            }
        }
        let msg = e.to_string();
        if msg.contains("SSRF policy") || msg.contains("blocked internal/private") {
            return FetchFailure::SsrfBlocked;
        }
        if msg.contains("DNS resolution timed out") {
            return FetchFailure::Timeout;
        }
        cur = e.source();
    }
    if err.is_timeout() {
        return FetchFailure::Timeout;
    }
    FetchFailure::Transport
}

fn is_acceptable_preview_image_content_type(content_type: &str) -> bool {
    let mime = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if mime.is_empty() || mime == "application/octet-stream" {
        return true;
    }
    mime.starts_with("image/") && !mime.contains("svg")
}

async fn safe_get_bounded(
    init_url: &str,
    accept: &str,
    max_b: usize,
    stop_html: bool,
    referer: Option<&str>,
) -> ApiResult<(reqwest::Url, String, Vec<u8>)> {
    safe_get_bounded_with_ua(init_url, accept, max_b, stop_html, referer, None).await
}

async fn safe_get_bounded_with_ua(
    init_url: &str,
    accept: &str,
    max_b: usize,
    stop_html: bool,
    referer: Option<&str>,
    ua_override: Option<&str>,
) -> ApiResult<(reqwest::Url, String, Vec<u8>)> {
    let cur = validate_target_url(init_url)?;
    let _fetch_permit = tokio::time::timeout(
        SEMAPHORE_ACQUIRE_TIMEOUT,
        shared_unfurl_fetch_semaphore().clone().acquire_owned(),
    )
    .await
    .map_err(|_| ApiError::service_unavailable("unfurl_busy", "链接预览服务繁忙，请稍后重试", 2))?
    .map_err(|_| ApiError::Internal(anyhow::anyhow!("link unfurl fetch semaphore closed")))?;
    let mode = if stop_html {
        FetchMode::HtmlUnfurl
    } else {
        FetchMode::StructuredApi
    };
    fetch_bounded_with_client(
        shared_link_preview_client(),
        cur,
        accept,
        max_b,
        mode,
        referer,
        ua_override,
        validate_target_url_for_fetch,
    )
    .await
    .map_err(FetchFailure::into_api_error)
}

#[allow(clippy::too_many_arguments)]
async fn fetch_bounded_with_client(
    client: &reqwest::Client,
    mut cur: reqwest::Url,
    accept: &str,
    max_b: usize,
    mode: FetchMode,
    referer: Option<&str>,
    ua_override: Option<&str>,
    validate_hop: fn(&str) -> Result<reqwest::Url, FetchFailure>,
) -> Result<(reqwest::Url, String, Vec<u8>), FetchFailure> {
    for hop in 0..=MAX_REDIRECTS {
        let mut req = client
            .get(cur.clone())
            .header(hdr::ACCEPT, accept)
            .header(hdr::ACCEPT_LANGUAGE, "zh-CN,zh;q=0.9,en-US;q=0.8,en;q=0.7");
        if mode == FetchMode::PreviewImage {
            req = req.header(hdr::ACCEPT_ENCODING, "identity");
        }
        if let Some(ua) = ua_override {
            req = req.header(hdr::USER_AGENT, ua);
        }
        if let Some(r) = referer {
            req = req.header(hdr::REFERER, r);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| map_reqwest_fetch_failure(&e))?;
        if resp.status().is_redirection() {
            if hop == MAX_REDIRECTS {
                return Err(FetchFailure::TooManyRedirects);
            }
            let loc = resp
                .headers()
                .get(hdr::LOCATION)
                .and_then(|v| v.to_str().ok())
                .ok_or(FetchFailure::Transport)?;
            let joined = cur.join(loc.trim()).map_err(|_| FetchFailure::InvalidUrl)?;
            cur = validate_hop(joined.as_str())?;
            continue;
        }
        if !resp.status().is_success() {
            return Err(FetchFailure::HttpStatus(resp.status().as_u16()));
        }
        let ct = resp
            .headers()
            .get(hdr::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        // Skip buffering bodies for direct raster image URLs or non-HTML payloads
        // (e.g. PDF/JSON/binary downloads) during metadata unfurl.
        if mode == FetchMode::HtmlUnfurl
            && (!is_html_like_content_type(&ct) || is_direct_raster_image_content_type(&ct))
        {
            return Ok((cur, ct, Vec::new()));
        }
        if mode == FetchMode::PreviewImage {
            if !is_acceptable_preview_image_content_type(&ct) {
                return Err(FetchFailure::InvalidContentType);
            }
            let declared_len = resp.content_length().or_else(|| {
                resp.headers()
                    .get(hdr::CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())
            });
            if declared_len.is_some_and(|len| len > max_b as u64) {
                return Err(FetchFailure::PayloadTooLarge);
            }
        }
        let (mut buf, mut scanner, mut stream) = (
            Vec::with_capacity(max_b.min(32768)),
            HtmlStopScanner::default(),
            resp.bytes_stream(),
        );
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| map_reqwest_fetch_failure(&e))?;
            if mode == FetchMode::PreviewImage {
                if buf.len().saturating_add(chunk.len()) > max_b {
                    return Err(FetchFailure::PayloadTooLarge);
                }
                buf.extend_from_slice(&chunk);
                continue;
            }
            let rem = max_b.saturating_sub(buf.len());
            if rem == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..chunk.len().min(rem)]);
            if chunk.len() > rem
                || (mode == FetchMode::HtmlUnfurl && scanner.should_stop_unfurl_streaming(&buf))
            {
                break;
            }
        }
        return Ok((cur, ct, buf));
    }
    Err(FetchFailure::Transport)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum HtmlHeadScanState {
    #[default]
    Normal,
    InComment,
    InScript,
    InStyle,
}

#[derive(Debug, Default)]
struct HtmlStopScanner {
    last_scan_len: usize,
    head_cursor: usize,
    head_state: HtmlHeadScanState,
    head_end_pos: Option<usize>,
    og_cursor: usize,
    seen_og_title: bool,
    seen_twitter_title: bool,
    seen_og_description: bool,
    seen_og_image: bool,
    seen_twitter_image: bool,
    seen_wechat_title: bool,
    seen_wechat_cdn: bool,
}

impl HtmlStopScanner {
    fn scan_meta_markers(&mut self, buf: &[u8]) {
        let s = &buf[self.og_cursor.saturating_sub(16)..];
        self.seen_og_title |= find_ascii_case_insensitive(s, b"og:title").is_some();
        self.seen_twitter_title |= find_ascii_case_insensitive(s, b"twitter:title").is_some();
        self.seen_og_description |= find_ascii_case_insensitive(s, b"og:description").is_some();
        self.seen_og_image |= find_ascii_case_insensitive(s, b"og:image").is_some();
        self.seen_twitter_image |= find_ascii_case_insensitive(s, b"twitter:image").is_some();
        self.seen_wechat_title |= find_ascii_case_insensitive(s, b"msg_title").is_some();
        self.seen_wechat_cdn |= find_ascii_case_insensitive(s, b"msg_cdn_url").is_some();
        self.og_cursor = buf.len();
    }

    fn should_stop_unfurl_streaming(&mut self, buf: &[u8]) -> bool {
        buf.len().saturating_sub(self.last_scan_len) >= HTML_STOP_SCAN_STRIDE && {
            self.last_scan_len = buf.len();
            self.scan_unfurl_incremental(buf)
        }
    }

    fn scan_unfurl_incremental(&mut self, buf: &[u8]) -> bool {
        self.scan_meta_markers(buf);
        let has_core_meta = (self.seen_og_title || self.seen_twitter_title)
            && (self.seen_og_image || self.seen_twitter_image);
        if self.head_end_pos.is_none() && self.advance_head_end(buf) {
            self.head_end_pos = Some(self.head_cursor);
        }
        if let Some(head_pos) = self.head_end_pos {
            // Fast path: stop immediately after `</head>` when core title + image meta tags are present.
            if has_core_meta {
                return true;
            }
            // Body fallback path: keep streaming past `</head>` for WeChat `var msg_title` /
            // Next.js streaming metadata / body JSON-LD / hero `<img>` / `<h1>`, capped at BODY_FALLBACK_SCAN_BYTES.
            if self.seen_wechat_title && self.seen_wechat_cdn {
                return true;
            }
            return buf.len().saturating_sub(head_pos) >= BODY_FALLBACK_SCAN_BYTES;
        }
        // Huge inline-CSS `<head>` fast path (e.g. WeChat 300KB+ style block after OG metas).
        buf.len() >= 65536
            && self.seen_og_title
            && self.seen_og_description
            && (self.seen_og_image || self.seen_twitter_image)
    }

    #[cfg(test)]
    fn should_stop_streaming(&mut self, buf: &[u8]) -> bool {
        buf.len().saturating_sub(self.last_scan_len) >= HTML_STOP_SCAN_STRIDE && {
            self.last_scan_len = buf.len();
            self.scan_incremental(buf)
        }
    }

    #[cfg(test)]
    fn scan_incremental(&mut self, buf: &[u8]) -> bool {
        self.advance_head_end(buf)
            || (buf.len() >= 65536 && {
                self.scan_meta_markers(buf);
                self.seen_og_title && self.seen_og_description && self.seen_og_image
            })
    }

    mmfns! {
        fn advance_head_end(&mut self, buf: &[u8]) -> bool => {
            use HtmlHeadScanState::{InComment, InScript, InStyle, Normal};
            while self.head_cursor < buf.len() {
                let close: &[u8] = match self.head_state { Normal => b"", InComment => b"-->", InScript => b"</script>", InStyle => b"</style>" };
                if !close.is_empty() {
                    let Some(end) = find_ascii_case_insensitive(&buf[self.head_cursor..], close) else {
                        self.head_cursor = self.head_cursor.max(buf.len().saturating_sub(close.len() - 1));
                        return false;
                    };
                    self.head_cursor += end + close.len();
                    self.head_state = Normal;
                    continue;
                }
                let Some(rel) = buf[self.head_cursor..].iter().position(|&b| b == b'<') else {
                    self.head_cursor = buf.len();
                    return false;
                };
                self.head_cursor += rel;
                let rest = &buf[self.head_cursor..];
                if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"</head>") { return true; }
                if rest.len() < 8 { return false; }
                let dl = |b: u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/');
                let (step, st) = if rest[..4] == *b"<!--" { (4, InComment) } else if rest[..7].eq_ignore_ascii_case(b"<script") && dl(rest[7]) { (7, InScript) } else if rest[..6].eq_ignore_ascii_case(b"<style") && dl(rest[6]) { (6, InStyle) } else { (1, Normal) };
                self.head_cursor += step;
                self.head_state = st;
            }
            false
        };
    }
}

#[cfg(test)]
fn has_head_end_outside_script_style(buf: &[u8]) -> bool {
    let mut scanner = HtmlStopScanner::default();
    scanner.advance_head_end(buf)
}

#[cfg(test)]
fn should_stop_reading_html(buf: &[u8]) -> bool {
    let mut scanner = HtmlStopScanner::default();
    scanner.scan_incremental(buf)
}

fn extract_charset_from_header(content_type: &str) -> Option<&str> {
    for part in content_type.split(';').skip(1) {
        let trimmed = part.trim();
        if let Some(rest) = trimmed
            .strip_prefix("charset=")
            .or_else(|| trimmed.strip_prefix("CHARSET="))
        {
            let value = rest.trim().trim_matches('"').trim_matches('\'').trim();
            if !value.is_empty() {
                return Some(value);
            }
        }
    }
    None
}

fn sniff_meta_charset(bytes: &[u8]) -> Option<String> {
    let prefix_len = bytes.len().min(4096);
    let prefix = String::from_utf8_lossy(&bytes[..prefix_len]);
    for tag in iter_tags(&prefix, "meta") {
        let attrs = parse_tag_attrs(tag);
        if let Some(cs) = attrs.get("charset") {
            let cleaned = cs.trim();
            if !cleaned.is_empty() {
                return Some(cleaned.to_string());
            }
        }
        let is_ct = attrs
            .get("http-equiv")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("content-type"));
        if is_ct
            && let Some(content) = attrs.get("content")
            && let Some(cs) = extract_charset_from_header(&content.to_ascii_lowercase())
        {
            return Some(cs.to_string());
        }
    }
    None
}

pub fn decode_html_bytes(bytes: &[u8], content_type: &str) -> String {
    let label = extract_charset_from_header(content_type)
        .map(str::to_string)
        .or_else(|| sniff_meta_charset(bytes));
    let encoding = label
        .as_deref()
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .unwrap_or(encoding_rs::UTF_8);
    let (decoded, _, _) = encoding.decode(bytes);
    decoded.into_owned()
}

fn looks_like_html_document(bytes: &[u8]) -> bool {
    let prefix = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]);
    let trimmed = prefix.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("<!doctype html")
        || lower.starts_with("<html")
        || lower.starts_with("<head")
        || lower.contains("<meta ")
}

fn origin_string(url: &reqwest::Url) -> Option<String> {
    let host = url.host_str()?;
    Some(match url.port() {
        Some(port) => format!("{}://{host}:{port}/", url.scheme()),
        None => format!("{}://{host}/", url.scheme()),
    })
}

fn is_data_uri(raw: &str) -> bool {
    raw.as_bytes()
        .get(..5)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"data:"))
}

fn is_non_raster_image_url(url: &reqwest::Url) -> bool {
    let path = url.path().to_ascii_lowercase();
    path.ends_with(".svg")
        || path.ends_with(".svgz")
        || path.ends_with(".ico")
        || path.ends_with(".mp4")
        || path.ends_with(".m4v")
        || path.ends_with(".mov")
        || path.ends_with(".webm")
        || path.ends_with(".m3u8")
        || path.ends_with(".mpd")
}

fn is_allowed_twitter_media_host(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    matches!(
        host.as_str(),
        "pbs.twimg.com" | "abs.twimg.com" | "video.twimg.com" | "ton.twimg.com"
    )
}

fn is_direct_raster_image_content_type(content_type: &str) -> bool {
    content_type.starts_with("image/")
        && !content_type.contains("svg")
        && !content_type.contains("icon")
}

fn build_direct_image_preview(
    final_url: &reqwest::Url,
    content_type: &str,
) -> Option<LinkPreviewDto> {
    if !is_direct_raster_image_content_type(content_type) {
        return None;
    }
    let image_path = build_proxied_image_path(final_url, final_url.as_str())?;
    let raw_host = normalize_host(final_url.host_str().unwrap_or_default());
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();
    let filename = final_url
        .path_segments()
        .and_then(|mut segs| segs.rfind(|s| !s.is_empty()))
        .map(url_decode_percent)
        .map(|s| clean_text(&s, 120))
        .filter(|s| !s.is_empty());
    Some(LinkPreviewDto {
        url: final_url.as_str().to_string(),
        host: display_host.clone(),
        provider: detect_provider(&raw_host).to_string(),
        site_name: None,
        title: filename.or(Some(display_host)),
        description: None,
        image_path: Some(image_path),
        image_kind: Some("media".to_string()),
        avatar_path: None,
        theme_color: None,
    })
}

fn build_proxied_image_path(base_url: &reqwest::Url, raw_image: &str) -> Option<String> {
    let decoded = decode_html_entities(raw_image.trim());
    let cleaned = decoded.trim();
    if cleaned.is_empty() || is_data_uri(cleaned) {
        return None;
    }
    let resolved = base_url.join(cleaned).ok()?;
    let validated = validate_target_url(resolved.as_str()).ok()?;
    if is_non_raster_image_url(&validated) {
        return None;
    }
    Some(format!(
        "/v1/links/image?url={}",
        percent_encode_query(validated.as_str())
    ))
}

fn build_proxied_twitter_media_path(base_url: &reqwest::Url, raw_image: &str) -> Option<String> {
    let decoded = decode_html_entities(raw_image.trim());
    let cleaned = decoded.trim();
    if cleaned.is_empty() || is_data_uri(cleaned) {
        return None;
    }
    let resolved = base_url.join(cleaned).ok()?;
    let validated = validate_target_url(resolved.as_str()).ok()?;
    if is_non_raster_image_url(&validated) || !is_allowed_twitter_media_host(&validated) {
        return None;
    }
    Some(format!(
        "/v1/links/image?url={}",
        percent_encode_query(validated.as_str())
    ))
}

fn record_single_proxied_image_origin(
    cache: &LinkPreviewCache,
    page_url: &reqwest::Url,
    img_path: Option<&str>,
) {
    let Some(img_path) = img_path else {
        return;
    };
    let Some(encoded_img) = img_path.strip_prefix("/v1/links/image?url=") else {
        return;
    };
    let decoded = url_decode_percent(encoded_img);
    let Ok(validated_img) = validate_target_url(&decoded) else {
        return;
    };
    if let Some(origin) = origin_string(page_url) {
        cache.remember_image_origin(validated_img.into(), origin);
    }
}

fn record_preview_image_origin(
    cache: &LinkPreviewCache,
    page_url: &reqwest::Url,
    preview: &LinkPreviewDto,
) {
    record_single_proxied_image_origin(cache, page_url, preview.image_path.as_deref());
    record_single_proxied_image_origin(cache, page_url, preview.avatar_path.as_deref());
}

fn prefers_card_bot_ua(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let h = h.strip_prefix("mobile.").unwrap_or(h);
    matches!(
        h,
        "x.com"
            | "twitter.com"
            | "t.co"
            | "youtube.com"
            | "m.youtube.com"
            | "reddit.com"
            | "old.reddit.com"
            | "m.reddit.com"
            | "np.reddit.com"
            | "redd.it"
            | "instagram.com"
            | "threads.net"
            | "threads.com"
            | "linkedin.com"
            | "tiktok.com"
            | "m.tiktok.com"
            | "vm.tiktok.com"
            | "vt.tiktok.com"
            | "twitch.tv"
            | "m.twitch.tv"
            | "discord.com"
            | "discord.gg"
    )
}

fn is_x_official_host(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let h = h.strip_prefix("mobile.").unwrap_or(h);
    matches!(h, "x.com" | "twitter.com")
}

fn canonicalize_x_fetch_url(url: &reqwest::Url) -> reqwest::Url {
    let mut clean = url.clone();
    clean.set_fragment(None);
    let segs: Vec<&str> = clean
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let is_status = extract_x_status_id(&clean).is_some();
    let is_single_profile = segs.len() == 1
        && !matches!(
            segs[0].to_ascii_lowercase().as_str(),
            "home" | "explore" | "search" | "notifications" | "messages" | "i" | "intent" | "share"
        );
    if is_status || is_single_profile {
        // Strip X share tracking query parameters (e.g. `?s=46&t=...`, `?I9=...`, `?SJ=...`).
        clean.set_query(None);
    }
    if is_x_official_host(&clean) {
        let _ = clean.set_scheme("https");
        let _ = clean.set_host(Some("x.com"));
    }
    clean
}

fn is_x_default_placeholder_image(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("abs.twimg.com/x-web/assets/og/default-og")
        || lower.contains("abs.twimg.com/responsive-web/client-web/icon-")
        || lower.contains("abs.twimg.com/favicons/")
}

fn is_x_avatar_image_url(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("pbs.twimg.com/profile_images/")
        || lower.contains("abs.twimg.com/sticky/default_profile_images/")
}

fn is_x_banner_image_url(raw: &str) -> bool {
    raw.trim()
        .to_ascii_lowercase()
        .contains("pbs.twimg.com/profile_banners/")
}

fn is_blocked_security_wall_host(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    matches!(
        host.as_str(),
        "sec.douban.com"
            | "visitor.passport.weibo.cn"
            | "passport.weibo.com"
            | "challenges.cloudflare.com"
    )
}

fn is_youtube_watch_or_short(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let path = url.path();
    if h == "youtu.be" {
        return path.len() > 1;
    }
    if h == "youtube.com" || h == "m.youtube.com" {
        return path == "/watch"
            || path.starts_with("/shorts/")
            || path.starts_with("/live/")
            || path.starts_with("/embed/");
    }
    false
}

fn is_explicit_fxtwitter_host(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let h = h.strip_prefix("mobile.").unwrap_or(h);
    matches!(
        h,
        "fxtwitter.com" | "vxtwitter.com" | "fixupx.com" | "fixvx.com"
    )
}

fn should_query_fxtwitter(url: &reqwest::Url, synd_preview: Option<&LinkPreviewDto>) -> bool {
    is_explicit_fxtwitter_host(url) && synd_preview.is_none_or(|p| p.image_path.is_none())
}

fn extract_x_status_id(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let h = h.strip_prefix("mobile.").unwrap_or(h);
    if !matches!(
        h,
        "x.com" | "twitter.com" | "fxtwitter.com" | "vxtwitter.com" | "fixupx.com" | "fixvx.com"
    ) {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    for win in segs.windows(2) {
        if (win[0].eq_ignore_ascii_case("status") || win[0].eq_ignore_ascii_case("statuses"))
            && !win[1].is_empty()
            && win[1].len() <= 24
            && win[1].chars().all(|c| c.is_ascii_digit())
        {
            return Some(win[1].to_string());
        }
    }
    None
}

/// Exact ECMAScript / V8 `((Number(id) / 1e15) * Math.PI).toString(36).replace(/(0+|\.)/g, '')`.
fn twitter_syndication_token(tweet_id: &str) -> Option<String> {
    const RADIX: f64 = 36.0;
    const RADIX_U8: u8 = 36;
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_992.0; // 2^53

    let id_num: f64 = tweet_id.parse().ok()?;
    if !id_num.is_finite() || id_num <= 0.0 {
        return None;
    }
    let val = (id_num / 1e15) * std::f64::consts::PI;
    if !val.is_finite() || val <= 0.0 || val >= MAX_SAFE_INTEGER {
        return None;
    }

    let integer = val.floor();
    let mut fraction = val - integer;
    // Half-ULP spacing matching V8 `DoubleToRadixCString` for shortest radix-36 representation.
    let mut delta = (0.5 * (val.next_up() - val)).max(f64::from_bits(1));

    let mut int_digits: Vec<u8> = Vec::new();
    let mut int_part = integer as u64;
    if int_part == 0 {
        int_digits.push(0);
    } else {
        while int_part > 0 {
            int_digits.push((int_part % u64::from(RADIX_U8)) as u8);
            int_part /= u64::from(RADIX_U8);
        }
        int_digits.reverse();
    }

    let mut frac_digits: Vec<u8> = Vec::new();
    if fraction >= delta {
        loop {
            fraction *= RADIX;
            delta *= RADIX;
            let digit = (fraction.floor() as u8).min(RADIX_U8 - 1);
            frac_digits.push(digit);
            fraction -= f64::from(digit);
            if (fraction > 0.5 || (fraction == 0.5 && (digit & 1) != 0)) && fraction + delta > 1.0 {
                let mut carry = true;
                while let Some(&last) = frac_digits.last() {
                    if last + 1 < RADIX_U8 {
                        if let Some(slot) = frac_digits.last_mut() {
                            *slot += 1;
                        }
                        carry = false;
                        break;
                    }
                    frac_digits.pop();
                }
                if carry {
                    for slot in int_digits.iter_mut().rev() {
                        if *slot + 1 < RADIX_U8 {
                            *slot += 1;
                            carry = false;
                            break;
                        }
                        *slot = 0;
                    }
                    if carry {
                        int_digits.insert(0, 1);
                    }
                }
                break;
            }
            if fraction < delta {
                break;
            }
        }
    }

    let cleaned: String = int_digits
        .into_iter()
        .chain(frac_digits)
        .filter(|&d| d != 0)
        .map(|d| DIGITS[usize::from(d)] as char)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

fn strip_x_media_shortlinks(input: &str) -> String {
    let mut tokens: Vec<&str> = input.split_whitespace().collect();
    while let Some(&last) = tokens.last() {
        let l = last.to_ascii_lowercase();
        let is_media_short = l.starts_with("pic.twitter.com/")
            || l.starts_with("pic.x.com/")
            || l.starts_with("https://pic.twitter.com/")
            || l.starts_with("https://pic.x.com/")
            || l.starts_with("https://t.co/")
            || l.starts_with("http://t.co/");
        if is_media_short {
            tokens.pop();
        } else {
            break;
        }
    }
    tokens.join(" ")
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BilibiliVideoId {
    Bvid(String),
    Aid(u64),
}

fn extract_bilibili_video_id(url: &reqwest::Url) -> Option<BilibiliVideoId> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "bilibili.com" && !h.ends_with(".bilibili.com") {
        return None;
    }
    for segment in url.path_segments()? {
        if segment.starts_with("BV")
            && segment.len() >= 10
            && segment.len() <= 20
            && segment.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return Some(BilibiliVideoId::Bvid(segment.to_string()));
        }
        if segment.len() >= 3
            && segment.len() <= 16
            && segment.as_bytes()[..2].eq_ignore_ascii_case(b"av")
            && segment[2..].chars().all(|c| c.is_ascii_digit())
            && let Ok(aid) = segment[2..].parse::<u64>()
            && aid > 0
        {
            return Some(BilibiliVideoId::Aid(aid));
        }
    }
    None
}

#[cfg(test)]
fn extract_bilibili_bvid(url: &reqwest::Url) -> Option<String> {
    match extract_bilibili_video_id(url) {
        Some(BilibiliVideoId::Bvid(bv)) => Some(bv),
        _ => None,
    }
}

fn extract_wikipedia_article(url: &reqwest::Url) -> Option<(String, String)> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let sub = host.strip_suffix(".wikipedia.org")?;
    let lang = sub.strip_suffix(".m").unwrap_or(sub);
    if lang.len() < 2
        || lang.len() > 12
        || matches!(
            lang,
            "www" | "meta" | "commons" | "upload" | "species" | "donate"
        )
        || !lang.chars().all(|c| c.is_ascii_lowercase() || c == '-')
    {
        return None;
    }
    let rest = url.path().strip_prefix("/wiki/")?;
    let title = rest.trim_matches('/');
    if title.is_empty() || title.contains('/') {
        return None;
    }
    let decoded_lower = url_decode_percent(title).to_ascii_lowercase();
    const NON_ARTICLE_PREFIXES: &[&str] = &[
        "special:",
        "file:",
        "help:",
        "category:",
        "talk:",
        "user:",
        "wikipedia:",
        "template:",
        "portal:",
    ];
    if NON_ARTICLE_PREFIXES
        .iter()
        .any(|p| decoded_lower.starts_with(p))
    {
        return None;
    }
    Some((lang.to_string(), title.to_string()))
}

fn extract_github_repo(url: &reqwest::Url) -> Option<(String, String)> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "github.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if segs.len() != 2 {
        return None;
    }
    let (owner, raw_repo) = (segs[0], segs[1]);
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    const RESERVED: &[&str] = &[
        "about",
        "account",
        "apps",
        "collections",
        "contact",
        "customer-stories",
        "enterprise",
        "events",
        "explore",
        "features",
        "gist",
        "issues",
        "join",
        "login",
        "logout",
        "marketplace",
        "new",
        "notifications",
        "orgs",
        "organizations",
        "pricing",
        "pulls",
        "readme",
        "search",
        "security",
        "sessions",
        "settings",
        "signup",
        "sponsors",
        "team",
        "topics",
        "trending",
        "users",
    ];
    if owner.is_empty()
        || repo.is_empty()
        || owner.len() > 64
        || repo.len() > 100
        || RESERVED.contains(&owner.to_ascii_lowercase().as_str())
        || !owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        || !repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

fn rewrite_arxiv_pdf_url(url: &reqwest::Url) -> Option<reqwest::Url> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "arxiv.org" {
        return None;
    }
    let rest = url.path().strip_prefix("/pdf/")?;
    let id = rest.trim_matches('/');
    let id = id.strip_suffix(".pdf").unwrap_or(id);
    if id.is_empty()
        || id.len() > 48
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '/' | '_'))
    {
        return None;
    }
    reqwest::Url::parse(&format!("https://arxiv.org/abs/{id}")).ok()
}

fn rewrite_netease_music_hash_url(url: &reqwest::Url) -> Option<reqwest::Url> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    if host != "music.163.com" {
        return None;
    }
    let frag = url.fragment()?.trim_start_matches('/');
    let allowed = [
        "song?",
        "album?",
        "playlist?",
        "artist?",
        "dj?",
        "program?",
        "mv?",
    ];
    if !allowed.iter().any(|p| frag.starts_with(p)) {
        return None;
    }
    reqwest::Url::parse(&format!("https://music.163.com/{frag}")).ok()
}

fn is_reddit_post_url(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    matches!(
        h,
        "reddit.com" | "old.reddit.com" | "np.reddit.com" | "m.reddit.com"
    ) && url.path().contains("/comments/")
}

fn extract_stackexchange_question(url: &reqwest::Url) -> Option<(String, String, &'static str)> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let (site, site_name): (String, &'static str) = if h == "stackoverflow.com" {
        ("stackoverflow".to_string(), "Stack Overflow")
    } else if h == "serverfault.com" {
        ("serverfault".to_string(), "Server Fault")
    } else if h == "superuser.com" {
        ("superuser".to_string(), "Super User")
    } else if h == "askubuntu.com" {
        ("askubuntu".to_string(), "Ask Ubuntu")
    } else if let Some(sub) = h.strip_suffix(".stackexchange.com")
        && !sub.is_empty()
        && !sub.contains('.')
        && sub.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        (sub.to_string(), "Stack Exchange")
    } else {
        return None;
    };
    let mut segs = url.path_segments()?;
    let first = segs.next()?;
    if first != "questions" && first != "q" {
        return None;
    }
    let id = segs.next()?;
    if id.is_empty() || id.len() > 16 || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some((site, id.to_string(), site_name))
}

fn extract_npm_package(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "npmjs.com" {
        return None;
    }
    let mut segs = url.path_segments()?;
    if segs.next()? != "package" {
        return None;
    }
    let first = segs.next()?;
    if first.is_empty() || first == "." || first == ".." {
        return None;
    }
    let pkg = if first.starts_with('@') {
        let second = segs.next()?;
        if second.is_empty() || second == "." || second == ".." {
            return None;
        }
        format!("{first}/{second}")
    } else {
        first.to_string()
    };
    if pkg.len() > 214
        || !pkg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '/' | '-' | '_' | '.'))
    {
        return None;
    }
    Some(pkg)
}

fn extract_crates_io_name(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "crates.io" {
        return None;
    }
    let mut segs = url.path_segments()?;
    if segs.next()? != "crates" {
        return None;
    }
    let name = segs.next()?;
    if name.is_empty()
        || name.len() > 64
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return None;
    }
    Some(name.to_string())
}

fn is_soundcloud_track_url(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "soundcloud.com" && h != "m.soundcloud.com" {
        return false;
    }
    let segs: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    if segs.len() < 2 {
        return false;
    }
    !matches!(
        segs[0],
        "discover" | "search" | "stream" | "settings" | "upload" | "you" | "pages"
    )
}

fn is_tiktok_video_url(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    let h = h.strip_prefix("m.").unwrap_or(h);
    if h != "tiktok.com" {
        return false;
    }
    let segs: Vec<&str> = url
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    segs.windows(2).any(|w| {
        (w[0].eq_ignore_ascii_case("video") || w[0].eq_ignore_ascii_case("photo"))
            && !w[1].is_empty()
            && w[1].len() <= 32
            && w[1].chars().all(|c| c.is_ascii_digit())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BlueskyTarget {
    Post { actor: String, rkey: String },
    Profile { actor: String },
}

fn extract_bluesky_target(url: &reqwest::Url) -> Option<BlueskyTarget> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "bsky.app" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 || segs[0] != "profile" {
        return None;
    }
    let actor = segs[1];
    if actor.is_empty()
        || actor.len() > 128
        || !actor
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    {
        return None;
    }
    if segs.len() >= 4 && segs[2] == "post" {
        let rkey = segs[3];
        if !rkey.is_empty()
            && rkey.len() <= 64
            && rkey
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        {
            return Some(BlueskyTarget::Post {
                actor: actor.to_string(),
                rkey: rkey.to_string(),
            });
        }
    } else if segs.len() == 2 {
        return Some(BlueskyTarget::Profile {
            actor: actor.to_string(),
        });
    }
    None
}

fn extract_hackernews_item_id(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    if host != "news.ycombinator.com" || url.path() != "/item" {
        return None;
    }
    let id = url
        .query_pairs()
        .find_map(|(k, v)| (k == "id").then(|| v.into_owned()))?;
    if id.is_empty() || id.len() > 16 || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(id)
}

fn extract_apple_app_store_id(url: &reqwest::Url) -> Option<(Option<String>, String)> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "apps.apple.com" && h != "itunes.apple.com" {
        return None;
    }
    let segs: Vec<&str> = url.path_segments()?.filter(|s| !s.is_empty()).collect();
    if !segs.iter().any(|s| s.eq_ignore_ascii_case("app")) {
        return None;
    }
    let country = segs
        .first()
        .filter(|s| s.len() == 2 && s.chars().all(|c| c.is_ascii_alphabetic()))
        .map(|s| s.to_ascii_lowercase());
    let app_id = segs.iter().rev().find_map(|s| {
        let rest = s.strip_prefix("id").or_else(|| s.strip_prefix("ID"))?;
        (!rest.is_empty() && rest.len() <= 16 && rest.chars().all(|c| c.is_ascii_digit()))
            .then(|| rest.to_string())
    })?;
    Some((country, app_id))
}

fn extract_pypi_package(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "pypi.org" {
        return None;
    }
    let mut segs = url.path_segments()?.filter(|s| !s.is_empty());
    if segs.next()? != "project" {
        return None;
    }
    let name = segs.next()?;
    if name.is_empty()
        || name.len() > 100
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return None;
    }
    Some(name.to_string())
}

fn extract_v2ex_topic_id(url: &reqwest::Url) -> Option<String> {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "v2ex.com" {
        return None;
    }
    let mut segs = url.path_segments()?.filter(|s| !s.is_empty());
    if segs.next()? != "t" {
        return None;
    }
    let id = segs.next()?;
    if id.is_empty() || id.len() > 16 || !id.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(id.to_string())
}

async fn fetch_youtube_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://www.youtube.com/oembed?url={}&format=json",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_oembed_json(target_url, &bytes, Some("youtube"), Some("YouTube"))
}

async fn fetch_x_syndication(target_url: &reqwest::Url, tweet_id: &str) -> Option<LinkPreviewDto> {
    let token = twitter_syndication_token(tweet_id)?;
    let endpoint = format!(
        "https://cdn.syndication.twimg.com/tweet-result?id={tweet_id}&lang=zh-cn&token={token}"
    );
    let (_, _, bytes) = safe_get_bounded_with_ua(
        &endpoint,
        "application/json",
        MAX_OEMBED_BYTES,
        false,
        None,
        Some(BROWSER_USER_AGENT),
    )
    .await
    .ok()?;
    parse_x_syndication_json(target_url, &bytes)
}

async fn fetch_x_fxtwitter(target_url: &reqwest::Url, tweet_id: &str) -> Option<LinkPreviewDto> {
    let endpoint = format!("https://api.fxtwitter.com/status/{tweet_id}");
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_x_fxtwitter_json(target_url, &bytes)
}

async fn fetch_x_official_html(target_url: &reqwest::Url) -> Result<Option<LinkPreviewDto>, u16> {
    let fetch_url = canonicalize_x_fetch_url(target_url);
    let validated = match validate_target_url_for_fetch(fetch_url.as_str()) {
        Ok(u) => u,
        Err(_) => return Ok(None),
    };
    let Ok(_permit) = tokio::time::timeout(
        SEMAPHORE_ACQUIRE_TIMEOUT,
        shared_unfurl_fetch_semaphore().clone().acquire_owned(),
    )
    .await
    else {
        return Ok(None);
    };
    let html_accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
    match fetch_bounded_with_client(
        shared_link_preview_client(),
        validated,
        html_accept,
        MAX_HTML_BYTES,
        FetchMode::HtmlUnfurl,
        None,
        Some(CARD_BOT_USER_AGENT),
        validate_target_url_for_fetch,
    )
    .await
    {
        Ok((final_url, content_type, bytes)) => {
            if !is_html_like_content_type(&content_type) {
                return Ok(None);
            }
            let html = decode_html_bytes(&bytes, &content_type);
            let mut parsed = parse_html_metadata(&final_url, &html);
            if let Some(ref mut p) = parsed {
                p.url = target_url.as_str().to_string();
            }
            Ok(parsed)
        }
        Err(FetchFailure::HttpStatus(code @ (404 | 410))) => Err(code),
        Err(_) => Ok(None),
    }
}

async fn fetch_tiktok_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://www.tiktok.com/oembed?url={}",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_oembed_json(target_url, &bytes, Some("tiktok"), Some("TikTok"))
}

async fn fetch_bluesky_preview(
    target_url: &reqwest::Url,
    target: &BlueskyTarget,
) -> Option<LinkPreviewDto> {
    match target {
        BlueskyTarget::Profile { actor } => {
            let endpoint = format!(
                "https://public.api.bsky.app/xrpc/app.bsky.actor.getProfile?actor={}",
                percent_encode_query(actor)
            );
            let (_, _, bytes) =
                safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
                    .await
                    .ok()?;
            parse_bluesky_profile_json(target_url, &bytes)
        }
        BlueskyTarget::Post { actor, rkey } => {
            let at_uri = format!("at://{actor}/app.bsky.feed.post/{rkey}");
            let endpoint = format!(
                "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri={}&depth=0&parentHeight=0",
                percent_encode_query(&at_uri)
            );
            let (_, _, bytes) = safe_get_bounded(
                &endpoint,
                "application/json",
                MAX_OEMBED_BYTES * 2,
                false,
                None,
            )
            .await
            .ok()?;
            parse_bluesky_post_json(target_url, &bytes)
        }
    }
}

async fn fetch_hackernews_item(target_url: &reqwest::Url, item_id: &str) -> Option<LinkPreviewDto> {
    let endpoint = format!("https://hacker-news.firebaseio.com/v0/item/{item_id}.json");
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_hackernews_json(target_url, &bytes)
}

async fn fetch_apple_app_store_meta(
    target_url: &reqwest::Url,
    country: Option<&str>,
    app_id: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = match country {
        Some(cc) => format!("https://itunes.apple.com/lookup?id={app_id}&country={cc}"),
        None => format!("https://itunes.apple.com/lookup?id={app_id}"),
    };
    let (_, _, bytes) = safe_get_bounded(
        &endpoint,
        "application/json",
        MAX_OEMBED_BYTES * 2,
        false,
        None,
    )
    .await
    .ok()?;
    parse_apple_app_store_json(target_url, &bytes)
}

async fn fetch_pypi_package_meta(
    target_url: &reqwest::Url,
    pkg_name: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://pypi.org/pypi/{}/json",
        percent_encode_query(pkg_name)
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_HTML_BYTES, false, None)
            .await
            .ok()?;
    parse_pypi_json(target_url, &bytes)
}

async fn fetch_v2ex_topic_fallback(
    target_url: &reqwest::Url,
    topic_id: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!("https://www.v2ex.com/api/topics/show.json?id={topic_id}");
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_v2ex_topic_json(target_url, &bytes)
}

async fn fetch_x_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://publish.twitter.com/oembed?url={}&omit_script=true",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_x_oembed_json(target_url, &bytes)
}

fn is_vimeo_video_url(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    let h = host.strip_prefix("www.").unwrap_or(&host);
    if h != "vimeo.com" {
        return false;
    }
    url.path_segments()
        .and_then(|mut s| s.next())
        .is_some_and(|seg| !seg.is_empty() && seg.chars().all(|c| c.is_ascii_digit()))
}

fn is_spotify_share_url(url: &reqwest::Url) -> bool {
    let host = normalize_host(url.host_str().unwrap_or_default());
    host == "open.spotify.com" && url.path().len() > 1
}

async fn fetch_vimeo_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://vimeo.com/api/oembed.json?url={}",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_oembed_json(target_url, &bytes, Some("vimeo"), Some("Vimeo"))
}

async fn fetch_spotify_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://open.spotify.com/oembed?url={}",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_oembed_json(target_url, &bytes, Some("spotify"), Some("Spotify"))
}

async fn fetch_soundcloud_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://soundcloud.com/oembed?format=json&url={}",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_oembed_json(target_url, &bytes, Some("soundcloud"), Some("SoundCloud"))
}

async fn fetch_reddit_oembed(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://www.reddit.com/oembed?url={}",
        percent_encode_query(target_url.as_str())
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_reddit_oembed_json(target_url, &bytes)
}

fn build_reddit_post_json_url(target_url: &reqwest::Url) -> reqwest::Url {
    let mut json_url = target_url.clone();
    json_url.set_query(Some("raw_json=1&limit=0&depth=0"));
    json_url.set_fragment(None);
    let path = json_url.path().trim_end_matches('/');
    let json_path = if path.ends_with(".json") {
        path.to_string()
    } else {
        format!("{path}.json")
    };
    json_url.set_path(&json_path);
    json_url
}

async fn fetch_reddit_post_json(target_url: &reqwest::Url) -> Option<LinkPreviewDto> {
    let json_url = build_reddit_post_json_url(target_url);
    let (_, _, bytes) = safe_get_bounded(
        json_url.as_str(),
        "application/json",
        MAX_OEMBED_BYTES * 2,
        false,
        None,
    )
    .await
    .ok()?;
    parse_reddit_post_json(target_url, &bytes)
}

async fn fetch_stackexchange_question(
    target_url: &reqwest::Url,
    site: &str,
    question_id: &str,
    site_name: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://api.stackexchange.com/2.3/questions/{question_id}?site={}",
        percent_encode_query(site)
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_stackexchange_json(target_url, &bytes, site_name)
}

async fn fetch_npm_package_meta(
    target_url: &reqwest::Url,
    package_name: &str,
) -> Option<LinkPreviewDto> {
    let encoded_pkg = if package_name.starts_with('@') {
        percent_encode_query(package_name)
    } else {
        package_name.to_string()
    };
    let endpoint = format!("https://registry.npmjs.org/{encoded_pkg}/latest");
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_npm_registry_json(target_url, &bytes)
}

async fn fetch_crates_io_meta(
    target_url: &reqwest::Url,
    crate_name: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!(
        "https://crates.io/api/v1/crates/{}?include=",
        percent_encode_query(crate_name)
    );
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_crates_io_json(target_url, &bytes)
}

async fn fetch_bilibili_video_meta(
    vid: &BilibiliVideoId,
    canonical_url: &reqwest::Url,
) -> Option<LinkPreviewDto> {
    let endpoint = match vid {
        BilibiliVideoId::Bvid(bvid) => format!(
            "https://api.bilibili.com/x/web-interface/view?bvid={}",
            percent_encode_query(bvid)
        ),
        BilibiliVideoId::Aid(aid) => {
            format!("https://api.bilibili.com/x/web-interface/view?aid={aid}")
        }
    };
    let (_, _, bytes) = safe_get_bounded(
        &endpoint,
        "application/json",
        MAX_OEMBED_BYTES,
        false,
        Some("https://www.bilibili.com/"),
    )
    .await
    .ok()?;
    parse_bilibili_api_json(canonical_url, &bytes)
}

async fn fetch_wikipedia_summary(
    target_url: &reqwest::Url,
    lang: &str,
    encoded_title: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!("https://{lang}.wikipedia.org/api/rest_v1/page/summary/{encoded_title}");
    let (_, _, bytes) =
        safe_get_bounded(&endpoint, "application/json", MAX_OEMBED_BYTES, false, None)
            .await
            .ok()?;
    parse_wikipedia_summary_json(target_url, lang, &bytes)
}

async fn fetch_github_repo_fallback(
    target_url: &reqwest::Url,
    owner: &str,
    repo: &str,
) -> Option<LinkPreviewDto> {
    let endpoint = format!("https://api.github.com/repos/{owner}/{repo}");
    let (_, _, bytes) = safe_get_bounded(
        &endpoint,
        "application/vnd.github+json",
        MAX_OEMBED_BYTES,
        false,
        None,
    )
    .await
    .ok()?;
    parse_github_repo_json(target_url, &bytes)
}

fn parse_wikipedia_summary_json(
    target_url: &reqwest::Url,
    lang: &str,
    bytes: &[u8],
) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if json.get("type").and_then(|v| v.as_str())
        == Some("https://mediawiki.org/wiki/HyperSwitch/errors/not_found")
    {
        return None;
    }
    let title = json
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let description = json
        .get("extract")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 280))
        .filter(|s| !s.is_empty());
    let img = json
        .get("thumbnail")
        .and_then(|t| t.get("source"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            json.get("originalimage")
                .and_then(|t| t.get("source"))
                .and_then(|v| v.as_str())
        });
    let image_path = img.and_then(|u| build_proxied_image_path(target_url, u));
    let raw_host = normalize_host(target_url.host_str().unwrap_or_default());
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();
    let site_name = if lang.starts_with("zh") {
        "维基百科"
    } else {
        "Wikipedia"
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: display_host,
        provider: "wikipedia".to_string(),
        site_name: Some(site_name.to_string()),
        title: Some(title),
        description,
        image_path,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_github_repo_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let full_name = json
        .get("full_name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 120))
        .filter(|s| !s.is_empty())?;
    let raw_desc = json
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 220))
        .filter(|s| !s.is_empty());
    let stars = json.get("stargazers_count").and_then(|v| v.as_u64());
    let lang = json
        .get("language")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 32))
        .filter(|s| !s.is_empty());
    let mut parts = Vec::new();
    if let Some(d) = raw_desc {
        parts.push(d);
    }
    if let Some(st) = stars
        && st > 0
    {
        parts.push(format!("★ {st}"));
    }
    if let Some(l) = lang {
        parts.push(l);
    }
    let description = (!parts.is_empty()).then(|| clamp_chars(&parts.join(" · "), 280));
    let og_img = format!("https://opengraph.githubassets.com/1/{full_name}");
    let image_path = build_proxied_image_path(target_url, &og_img);
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "github.com".to_string(),
        provider: "github".to_string(),
        site_name: Some("GitHub".to_string()),
        title: Some(full_name),
        description,
        image_path,
        image_kind: Some("media".to_string()),
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_oembed_json(
    target_url: &reqwest::Url,
    bytes: &[u8],
    provider_override: Option<&str>,
    site_override: Option<&str>,
) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let title = json
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty());
    let author = json
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 120))
        .filter(|s| !s.is_empty());
    let raw_desc = json
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(&strip_html_tags(s), 240))
        .filter(|s| !s.is_empty());
    let description = match (author, raw_desc) {
        (Some(a), Some(d)) => Some(clamp_chars(&format!("{a} · {d}"), 280)),
        (Some(a), None) => Some(a),
        (None, Some(d)) => Some(d),
        (None, None) => None,
    };
    let site_name = site_override.map(str::to_string).or_else(|| {
        json.get("provider_name")
            .and_then(|v| v.as_str())
            .map(|s| clean_text(s, 64))
            .filter(|s| !s.is_empty())
    });
    let image_path = json
        .get("thumbnail_url")
        .and_then(|v| v.as_str())
        .and_then(|img| build_proxied_image_path(target_url, img));
    if title.is_none() && image_path.is_none() {
        return None;
    }
    let raw_host = normalize_host(target_url.host_str().unwrap_or_default());
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();
    let provider = provider_override
        .unwrap_or_else(|| detect_provider(&raw_host))
        .to_string();
    let image_kind = image_path.as_ref().map(|_| "media".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: display_host,
        provider,
        site_name,
        title,
        description,
        image_path,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_reddit_oembed_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let title = json
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let author = json
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty());
    let subreddit = target_url.path_segments().and_then(|mut segs| {
        if segs.next()? == "r" {
            segs.next()
                .filter(|s| !s.is_empty())
                .map(|s| format!("r/{s}"))
        } else {
            None
        }
    });
    let description = match (subreddit, author) {
        (Some(sub), Some(a)) => Some(format!("{sub} · u/{a}")),
        (Some(sub), None) => Some(sub),
        (None, Some(a)) => Some(format!("u/{a}")),
        (None, None) => None,
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "reddit.com".to_string(),
        provider: "reddit".to_string(),
        site_name: Some("Reddit".to_string()),
        title: Some(title),
        description,
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_reddit_post_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let post = json
        .as_array()?
        .first()?
        .get("data")?
        .get("children")?
        .as_array()?
        .first()?
        .get("data")?;
    let title = post
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let sub = post
        .get("subreddit_name_prefixed")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty());
    let author = post
        .get("author")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty() && s != "[deleted]");
    let selftext = post
        .get("selftext")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 200))
        .filter(|s| !s.is_empty());
    let meta = match (sub, author) {
        (Some(s), Some(a)) => Some(format!("{s} · u/{a}")),
        (Some(s), None) => Some(s),
        (None, Some(a)) => Some(format!("u/{a}")),
        (None, None) => None,
    };
    let description = match (meta, selftext) {
        (Some(m), Some(t)) => Some(clamp_chars(&format!("{m} · {t}"), 280)),
        (Some(m), None) => Some(m),
        (None, Some(t)) => Some(t),
        (None, None) => None,
    };
    let img_candidate = post
        .get("preview")
        .and_then(|p| p.get("images"))
        .and_then(|arr| arr.as_array())
        .and_then(|arr| arr.first())
        .and_then(|im| im.get("source"))
        .and_then(|src| src.get("url"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            post.get("url_overridden_by_dest")
                .and_then(|v| v.as_str())
                .filter(|u| {
                    let l = u.to_ascii_lowercase();
                    l.ends_with(".jpg")
                        || l.ends_with(".jpeg")
                        || l.ends_with(".png")
                        || l.ends_with(".webp")
                })
        })
        .or_else(|| {
            post.get("thumbnail")
                .and_then(|v| v.as_str())
                .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        });
    let image_path = img_candidate.and_then(|u| build_proxied_image_path(target_url, u));
    let image_kind = image_path.as_ref().map(|_| "media".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "reddit.com".to_string(),
        provider: "reddit".to_string(),
        site_name: Some("Reddit".to_string()),
        title: Some(title),
        description,
        image_path,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_stackexchange_json(
    target_url: &reqwest::Url,
    bytes: &[u8],
    site_name: &str,
) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let item = json.get("items")?.as_array()?.first()?;
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let tags: Vec<String> = item
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str())
                .take(4)
                .map(|t| format!("#{t}"))
                .collect()
        })
        .unwrap_or_default();
    let mut parts = Vec::new();
    if let Some(score) = item.get("score").and_then(|v| v.as_i64()) {
        parts.push(format!("▲ {score}"));
    }
    if let Some(answers) = item.get("answer_count").and_then(|v| v.as_u64()) {
        parts.push(format!("{answers} answers"));
    }
    if !tags.is_empty() {
        parts.push(tags.join(" "));
    }
    let description = (!parts.is_empty()).then(|| clamp_chars(&parts.join(" · "), 240));
    let raw_host = normalize_host(target_url.host_str().unwrap_or_default());
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: display_host,
        provider: "stackoverflow".to_string(),
        site_name: Some(site_name.to_string()),
        title: Some(title),
        description,
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_npm_registry_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let name = json
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 100))
        .filter(|s| !s.is_empty())?;
    let version = json
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 32))
        .filter(|s| !s.is_empty());
    let title = match version {
        Some(v) => format!("{name} v{v}"),
        None => name,
    };
    let description = json
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 260))
        .filter(|s| !s.is_empty());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "npmjs.com".to_string(),
        provider: "npm".to_string(),
        site_name: Some("npm".to_string()),
        title: Some(title),
        description,
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_crates_io_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let krate = json.get("crate")?;
    let name = krate
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty())?;
    let version = krate
        .get("max_version")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 32))
        .filter(|s| !s.is_empty());
    let title = match version {
        Some(v) => format!("{name} v{v}"),
        None => name.clone(),
    };
    let description = krate
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 260))
        .filter(|s| !s.is_empty());
    let og_img = format!("https://static.crates.io/og-images/{name}.png");
    let image_path = build_proxied_image_path(target_url, &og_img);
    let image_kind = image_path.as_ref().map(|_| "media".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "crates.io".to_string(),
        provider: "crates".to_string(),
        site_name: Some("crates.io".to_string()),
        title: Some(title),
        description,
        image_path,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn extract_x_syndication_media_url(obj: &serde_json::Value) -> Option<&str> {
    if let Some(u) = obj
        .get("photos")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|p| p.get("url"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(u) = obj
        .get("mediaDetails")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|m| {
            m.get("media_url_https")
                .or_else(|| m.get("media_url"))
                .and_then(|v| v.as_str())
        })
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(u) = obj
        .get("video")
        .and_then(|v| v.get("poster"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(bv) = obj.get("card").and_then(|c| c.get("binding_values")) {
        for key in [
            "photo_image_full_size_large",
            "summary_photo_image_large",
            "thumbnail_image_large",
            "player_image_large",
            "photo_image_full_size",
            "summary_photo_image",
            "thumbnail_image",
        ] {
            if let Some(u) = bv
                .get(key)
                .and_then(|k| k.get("image_value"))
                .and_then(|iv| iv.get("url"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                return Some(u);
            }
        }
    }
    None
}

fn parse_x_syndication_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let raw_text = json.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let cleaned_text = strip_x_media_shortlinks(&clean_text(raw_text, 320));
    let author = json
        .get("user")
        .and_then(|u| u.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let media_url = extract_x_syndication_media_url(&json).or_else(|| {
        json.get("quoted_tweet")
            .and_then(extract_x_syndication_media_url)
    });
    let image_path = media_url.and_then(|u| build_proxied_image_path(target_url, u));
    if cleaned_text.is_empty() && image_path.is_none() {
        return None;
    }
    let title = match (&author, cleaned_text.is_empty()) {
        (Some(a), false) => Some(clamp_chars(&format!("{a} on X: \"{cleaned_text}\""), 160)),
        (Some(a), true) => Some(format!("{a} on X")),
        (None, false) => Some(clamp_chars(&cleaned_text, 160)),
        (None, true) => None,
    };
    let description = (!cleaned_text.is_empty()).then(|| clamp_chars(&cleaned_text, 280));
    let avatar_path = json
        .get("user")
        .and_then(|u| u.get("profile_image_url_https"))
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_twitter_media_path(target_url, u));
    let (final_img, final_kind, final_av) = match image_path {
        Some(img) => (Some(img), Some("media".to_string()), avatar_path),
        None => match avatar_path {
            Some(av) => (Some(av), Some("avatar".to_string()), None),
            None => (None, None, None),
        },
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "x.com".to_string(),
        provider: "x".to_string(),
        site_name: Some("X".to_string()),
        title,
        description,
        image_path: final_img,
        image_kind: final_kind,
        avatar_path: final_av,
        theme_color: None,
    })
}

fn collect_fxtwitter_media_candidates<'a>(tweet: &'a serde_json::Value, out: &mut Vec<&'a str>) {
    let mut push_non_empty = |opt: Option<&'a str>| {
        if let Some(u) = opt.map(str::trim).filter(|s| !s.is_empty()) {
            out.push(u);
        }
    };
    if let Some(media) = tweet.get("media") {
        if let Some(photos) = media.get("photos").and_then(|v| v.as_array()) {
            for photo in photos {
                push_non_empty(photo.get("url").and_then(|v| v.as_str()));
            }
        }
        if let Some(videos) = media.get("videos").and_then(|v| v.as_array()) {
            for video in videos {
                push_non_empty(video.get("thumbnail_url").and_then(|v| v.as_str()));
            }
        }
        if let Some(all) = media.get("all").and_then(|v| v.as_array()) {
            for item in all {
                push_non_empty(item.get("thumbnail_url").and_then(|v| v.as_str()));
                let is_video_or_gif = item.get("type").and_then(|v| v.as_str()).is_some_and(|t| {
                    t.eq_ignore_ascii_case("video") || t.eq_ignore_ascii_case("gif")
                });
                if !is_video_or_gif {
                    push_non_empty(item.get("url").and_then(|v| v.as_str()));
                }
            }
        }
    }
    if let Some(article) = tweet.get("article") {
        push_non_empty(
            article
                .get("cover_media")
                .and_then(|c| c.get("media_info"))
                .and_then(|m| m.get("original_img_url"))
                .and_then(|v| v.as_str()),
        );
        push_non_empty(article.get("image_url").and_then(|v| v.as_str()));
    }
    if let Some(card) = tweet.get("card") {
        push_non_empty(card.get("image_url").and_then(|v| v.as_str()));
    }
}

fn extract_fxtwitter_media_url(
    target_url: &reqwest::Url,
    tweet: &serde_json::Value,
) -> Option<String> {
    let mut candidates = Vec::new();
    collect_fxtwitter_media_candidates(tweet, &mut candidates);
    if let Some(quote) = tweet.get("quote") {
        collect_fxtwitter_media_candidates(quote, &mut candidates);
    }
    candidates
        .into_iter()
        .find_map(|u| build_proxied_twitter_media_path(target_url, u))
}

fn parse_x_fxtwitter_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let tweet = json.get("tweet").or_else(|| json.get("status"))?;
    let author = tweet
        .get("author")
        .and_then(|a| a.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let article_title = tweet
        .get("article")
        .and_then(|a| a.get("title"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty());
    let article_desc = tweet
        .get("article")
        .and_then(|a| a.get("preview_text").or_else(|| a.get("description")))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 280))
        .filter(|s| !s.is_empty());
    let raw_text = tweet.get("text").and_then(|v| v.as_str()).unwrap_or("");
    let cleaned_text = strip_x_media_shortlinks(&clean_text(raw_text, 320));
    let body_text = if !cleaned_text.is_empty() {
        cleaned_text
    } else {
        article_desc.clone().unwrap_or_default()
    };
    let image_path = extract_fxtwitter_media_url(target_url, tweet);
    if article_title.is_none() && body_text.is_empty() && image_path.is_none() {
        return None;
    }
    let title = if let Some(at) = article_title {
        Some(match &author {
            Some(a) => clamp_chars(&format!("{a} on X: \"{at}\""), 160),
            None => at,
        })
    } else {
        match (&author, body_text.is_empty()) {
            (Some(a), false) => Some(clamp_chars(&format!("{a} on X: \"{body_text}\""), 160)),
            (Some(a), true) => Some(format!("{a} on X")),
            (None, false) => Some(clamp_chars(&body_text, 160)),
            (None, true) => None,
        }
    };
    let description = if !body_text.is_empty() {
        Some(clamp_chars(&body_text, 280))
    } else {
        article_desc
    };
    let raw_host = normalize_host(target_url.host_str().unwrap_or_default());
    let display_host = raw_host.strip_prefix("www.").unwrap_or(&raw_host);
    let host = if display_host.is_empty() {
        "x.com".to_string()
    } else {
        display_host.to_string()
    };
    let avatar_path = tweet
        .get("author")
        .and_then(|a| a.get("avatar_url"))
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_twitter_media_path(target_url, u));
    let image_kind = image_path.as_ref().map(|_| "media".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host,
        provider: "x".to_string(),
        site_name: Some("X".to_string()),
        title,
        description,
        image_path,
        image_kind,
        avatar_path,
        theme_color: None,
    })
}

fn parse_x_oembed_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let author = json
        .get("author_name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let tweet_html = json.get("html").and_then(|v| v.as_str())?;
    let tweet_text = extract_first_p_text(tweet_html)
        .map(|s| strip_x_media_shortlinks(&clean_text(&s, 280)))
        .filter(|s| !s.is_empty())?;
    let title = match &author {
        Some(a) => clamp_chars(&format!("{a} on X: \"{tweet_text}\""), 160),
        None => clamp_chars(&tweet_text, 160),
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "x.com".to_string(),
        provider: "x".to_string(),
        site_name: Some("X".to_string()),
        title: Some(title),
        description: Some(tweet_text),
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_bilibili_api_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if json.get("code").and_then(|v| v.as_i64()) != Some(0) {
        return None;
    }
    let data = json.get("data")?;
    let title = data
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let owner = data
        .get("owner")
        .and_then(|o| o.get("name"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty());
    let raw_desc = data
        .get("desc")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 220))
        .filter(|s| !s.is_empty() && s != "-");
    let description = match (owner, raw_desc) {
        (Some(up), Some(desc)) => Some(clamp_chars(&format!("UP主：{up} · {desc}"), 280)),
        (Some(up), None) => Some(format!("UP主：{up}")),
        (None, Some(desc)) => Some(desc),
        (None, None) => None,
    };
    let image_path = data
        .get("pic")
        .and_then(|v| v.as_str())
        .map(|p| {
            let trimmed = p.trim();
            if let Some(rest) = trimmed.strip_prefix("http://") {
                format!("https://{rest}")
            } else {
                trimmed.to_string()
            }
        })
        .and_then(|img| build_proxied_image_path(target_url, &img));
    let image_kind = image_path.as_ref().map(|_| "media".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "bilibili.com".to_string(),
        provider: "bilibili".to_string(),
        site_name: Some("哔哩哔哩".to_string()),
        title: Some(title),
        description,
        image_path,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_bluesky_profile_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let handle = json
        .get("handle")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty())?;
    let display_name = json
        .get("displayName")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let title = match display_name {
        Some(name) if !name.eq_ignore_ascii_case(&handle) => format!("{name} (@{handle})"),
        _ => format!("@{handle}"),
    };
    let description = json
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 280))
        .filter(|s| !s.is_empty());
    let banner = json
        .get("banner")
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_image_path(target_url, u));
    let avatar = json
        .get("avatar")
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_image_path(target_url, u));
    let (image_path, image_kind, avatar_path) = match (banner, avatar) {
        (Some(b), av) => (Some(b), Some("banner".to_string()), av),
        (None, Some(av)) => (Some(av), Some("avatar".to_string()), None),
        (None, None) => (None, None, None),
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "bsky.app".to_string(),
        provider: "bluesky".to_string(),
        site_name: Some("Bluesky".to_string()),
        title: Some(title),
        description,
        image_path,
        image_kind,
        avatar_path,
        theme_color: None,
    })
}

fn extract_bluesky_embed_image(embed: &serde_json::Value) -> Option<&str> {
    if let Some(u) = embed
        .get("images")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|im| im.get("fullsize").or_else(|| im.get("thumb")))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(u) = embed
        .get("thumbnail")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(u) = embed
        .get("external")
        .and_then(|e| e.get("thumb"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return Some(u);
    }
    if let Some(media) = embed.get("media") {
        return extract_bluesky_embed_image(media);
    }
    None
}

fn parse_bluesky_post_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let post = json.get("thread")?.get("post")?;
    let author = post.get("author")?;
    let handle = author
        .get("handle")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let display_name = author
        .get("displayName")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 80))
        .filter(|s| !s.is_empty());
    let text = post
        .get("record")
        .and_then(|r| r.get("text"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 280))
        .filter(|s| !s.is_empty());
    let media_img = post
        .get("embed")
        .and_then(extract_bluesky_embed_image)
        .and_then(|u| build_proxied_image_path(target_url, u));
    let avatar = author
        .get("avatar")
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_image_path(target_url, u));
    if text.is_none() && media_img.is_none() {
        return None;
    }
    let author_label = match (display_name, handle) {
        (Some(n), Some(h)) if !n.eq_ignore_ascii_case(&h) => Some(format!("{n} (@{h})")),
        (Some(n), _) => Some(n),
        (None, Some(h)) => Some(format!("@{h}")),
        (None, None) => None,
    };
    let (image_path, image_kind, avatar_path) = match (media_img, avatar) {
        (Some(m), av) => (Some(m), Some("media".to_string()), av),
        (None, Some(av)) => (Some(av), Some("avatar".to_string()), None),
        (None, None) => (None, None, None),
    };
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "bsky.app".to_string(),
        provider: "bluesky".to_string(),
        site_name: Some("Bluesky".to_string()),
        title: author_label.or_else(|| text.clone()),
        description: text,
        image_path,
        image_kind,
        avatar_path,
        theme_color: None,
    })
}

fn parse_hackernews_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    if json.is_null()
        || json.get("deleted").and_then(|v| v.as_bool()) == Some(true)
        || json.get("dead").and_then(|v| v.as_bool()) == Some(true)
    {
        return None;
    }
    let raw_title = json
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty());
    let raw_text = json
        .get("text")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(&strip_html_tags(s), 240))
        .filter(|s| !s.is_empty());
    let title = raw_title.or_else(|| raw_text.clone())?;
    let mut parts = Vec::new();
    if let Some(score) = json.get("score").and_then(|v| v.as_i64()) {
        parts.push(format!("▲ {score}"));
    }
    if let Some(descendants) = json.get("descendants").and_then(|v| v.as_u64()) {
        parts.push(format!("{descendants} comments"));
    }
    if let Some(by) = json
        .get("by")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 48))
        .filter(|s| !s.is_empty())
    {
        parts.push(format!("by {by}"));
    }
    if let Some(ext_url) = json.get("url").and_then(|v| v.as_str())
        && let Ok(parsed_ext) = reqwest::Url::parse(ext_url)
        && let Some(h) = parsed_ext.host_str()
    {
        let clean_h = normalize_host(h);
        let disp = clean_h.strip_prefix("www.").unwrap_or(&clean_h);
        if !disp.is_empty() {
            parts.push(disp.to_string());
        }
    }
    let description = (!parts.is_empty()).then(|| clamp_chars(&parts.join(" · "), 240));
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "news.ycombinator.com".to_string(),
        provider: "hackernews".to_string(),
        site_name: Some("Hacker News".to_string()),
        title: Some(title),
        description,
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_apple_app_store_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let item = json.get("results")?.as_array()?.first()?;
    let name = item
        .get("trackName")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 140))
        .filter(|s| !s.is_empty())?;
    let seller = item
        .get("sellerName")
        .or_else(|| item.get("artistName"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 64))
        .filter(|s| !s.is_empty());
    let genre = item
        .get("primaryGenreName")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 40))
        .filter(|s| !s.is_empty());
    let rating = item
        .get("averageUserRating")
        .and_then(|v| v.as_f64())
        .filter(|&r| r > 0.0)
        .map(|r| format!("★ {r:.1}"));
    let raw_desc = item
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 180))
        .filter(|s| !s.is_empty());
    let mut parts = Vec::new();
    if let Some(s) = seller {
        parts.push(s);
    }
    if let Some(g) = genre {
        parts.push(g);
    }
    if let Some(r) = rating {
        parts.push(r);
    }
    if let Some(d) = raw_desc {
        parts.push(d);
    }
    let description = (!parts.is_empty()).then(|| clamp_chars(&parts.join(" · "), 260));
    let icon = item
        .get("artworkUrl512")
        .or_else(|| item.get("artworkUrl100"))
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_image_path(target_url, u));
    let image_kind = icon.as_ref().map(|_| "icon".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "apps.apple.com".to_string(),
        provider: "apple".to_string(),
        site_name: Some("App Store".to_string()),
        title: Some(name),
        description,
        image_path: icon,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_pypi_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let info = json.get("info")?;
    let name = info
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 100))
        .filter(|s| !s.is_empty())?;
    let version = info
        .get("version")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 32))
        .filter(|s| !s.is_empty());
    let title = match version {
        Some(v) => format!("{name} v{v}"),
        None => name,
    };
    let description = info
        .get("summary")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 260))
        .filter(|s| !s.is_empty());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "pypi.org".to_string(),
        provider: "pypi".to_string(),
        site_name: Some("PyPI".to_string()),
        title: Some(title),
        description,
        image_path: None,
        image_kind: None,
        avatar_path: None,
        theme_color: None,
    })
}

fn parse_v2ex_topic_json(target_url: &reqwest::Url, bytes: &[u8]) -> Option<LinkPreviewDto> {
    let json: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let item = json.as_array()?.first()?;
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 160))
        .filter(|s| !s.is_empty())?;
    let node = item
        .get("node")
        .and_then(|n| n.get("title"))
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 40))
        .filter(|s| !s.is_empty());
    let replies = item.get("replies").and_then(|v| v.as_u64());
    let content = item
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| clean_text(s, 200))
        .filter(|s| !s.is_empty());
    let mut parts = Vec::new();
    if let Some(n) = node {
        parts.push(n);
    }
    if let Some(r) = replies {
        parts.push(format!("{r} 条回复"));
    }
    if let Some(c) = content {
        parts.push(c);
    }
    let description = (!parts.is_empty()).then(|| clamp_chars(&parts.join(" · "), 260));
    let avatar = item
        .get("member")
        .and_then(|m| m.get("avatar_large").or_else(|| m.get("avatar_normal")))
        .and_then(|v| v.as_str())
        .and_then(|u| build_proxied_image_path(target_url, u));
    let image_kind = avatar.as_ref().map(|_| "avatar".to_string());
    Some(LinkPreviewDto {
        url: target_url.as_str().to_string(),
        host: "v2ex.com".to_string(),
        provider: "v2ex".to_string(),
        site_name: Some("V2EX".to_string()),
        title: Some(title),
        description,
        image_path: avatar,
        image_kind,
        avatar_path: None,
        theme_color: None,
    })
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for ch in input.chars() {
        match ch {
            '<' => {
                in_tag = true;
                out.push(' ');
            }
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out
}

fn extract_first_p_text(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find("<p")?;
    let after_open = html[start..].find('>')? + start + 1;
    let end_rel = lower[after_open..].find("</p>")?;
    let inner = &html[after_open..after_open + end_rel];
    Some(strip_html_tags(inner))
}

fn merge_preview_enrichment(base: LinkPreviewDto, extra: LinkPreviewDto) -> LinkPreviewDto {
    let (image_path, image_kind) = match base.image_path {
        Some(img) => (Some(img), base.image_kind.or(extra.image_kind)),
        None => (extra.image_path, extra.image_kind),
    };
    LinkPreviewDto {
        url: base.url,
        host: base.host,
        provider: if base.provider != "web" {
            base.provider
        } else {
            extra.provider
        },
        site_name: base.site_name.or(extra.site_name),
        title: base.title.or(extra.title),
        description: base.description.or(extra.description),
        image_path,
        image_kind,
        avatar_path: base.avatar_path.or(extra.avatar_path),
        theme_color: base.theme_color.or(extra.theme_color),
    }
}

async fn parse_fetched_html_with_oembed(
    final_url: &reqwest::Url,
    content_type: &str,
    bytes: &[u8],
) -> (Option<LinkPreviewDto>, Option<reqwest::Url>) {
    let is_html = content_type.is_empty()
        || content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml")
        || (content_type.contains("text/plain") && looks_like_html_document(bytes));
    if !is_html {
        return (None, None);
    }
    let html = decode_html_bytes(bytes, content_type);
    let parsed = parse_html_metadata(final_url, &html);
    if parsed.is_none() {
        let stripped = strip_html_comments(&html);
        let markup = strip_script_and_style_blocks(&stripped);
        if let Some(refresh_url) = extract_meta_refresh_url(final_url, &markup) {
            return (None, Some(refresh_url));
        }
    }
    // Generic `<link rel="alternate" type="application/json+oembed">` discovery
    // when HTML metadata is missing title or cover image.
    let needs_oembed = parsed
        .as_ref()
        .is_none_or(|p| p.title.is_none() || p.image_path.is_none());
    let enriched = if needs_oembed
        && let Some(oembed_url) = extract_oembed_json_url(final_url, &html)
        && let Ok((_, _, oembed_bytes)) = safe_get_bounded(
            &oembed_url,
            "application/json",
            MAX_OEMBED_BYTES,
            false,
            None,
        )
        .await
        && let Some(oembed) = parse_oembed_json(final_url, &oembed_bytes, None, None)
    {
        match parsed {
            Some(base) => Some(merge_preview_enrichment(base, oembed)),
            None => Some(oembed),
        }
    } else {
        parsed
    };
    (enriched, None)
}

async fn try_structured_provider_unfurl(
    cache: &LinkPreviewCache,
    validated: &reqwest::Url,
) -> Option<LinkPreviewDto> {
    if is_youtube_watch_or_short(validated)
        && let Some(preview) = fetch_youtube_oembed(validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if is_vimeo_video_url(validated)
        && let Some(preview) = fetch_vimeo_oembed(validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if is_spotify_share_url(validated)
        && let Some(preview) = fetch_spotify_oembed(validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if is_soundcloud_track_url(validated)
        && let Some(preview) = fetch_soundcloud_oembed(validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if is_tiktok_video_url(validated)
        && let Some(preview) = fetch_tiktok_oembed(validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if let Some(bsky_target) = extract_bluesky_target(validated)
        && let Some(preview) = fetch_bluesky_preview(validated, &bsky_target).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if let Some(hn_id) = extract_hackernews_item_id(validated)
        && let Some(preview) = fetch_hackernews_item(validated, &hn_id).await
    {
        return Some(preview);
    }
    if let Some((country, app_id)) = extract_apple_app_store_id(validated)
        && let Some(preview) =
            fetch_apple_app_store_meta(validated, country.as_deref(), &app_id).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if let Some((site, qid, site_name)) = extract_stackexchange_question(validated)
        && let Some(preview) = fetch_stackexchange_question(validated, &site, &qid, site_name).await
    {
        return Some(preview);
    }
    if let Some(pkg) = extract_npm_package(validated)
        && let Some(preview) = fetch_npm_package_meta(validated, &pkg).await
    {
        return Some(preview);
    }
    if let Some(pkg) = extract_pypi_package(validated)
        && let Some(preview) = fetch_pypi_package_meta(validated, &pkg).await
    {
        return Some(preview);
    }
    if let Some(crate_name) = extract_crates_io_name(validated)
        && let Some(preview) = fetch_crates_io_meta(validated, &crate_name).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if let Some((lang, wiki_title)) = extract_wikipedia_article(validated)
        && let Some(preview) = fetch_wikipedia_summary(validated, &lang, &wiki_title).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    if let Some(vid) = extract_bilibili_video_id(validated)
        && let Some(preview) = fetch_bilibili_video_meta(&vid, validated).await
    {
        record_preview_image_origin(cache, validated, &preview);
        return Some(preview);
    }
    None
}

async fn unfurl_url_uncached(
    cache: &LinkPreviewCache,
    validated: &reqwest::Url,
) -> ApiResult<Option<LinkPreviewDto>> {
    // 1. Official public oEmbed / metadata APIs for major platforms whose raw
    // HTML is JS-rendered, sparse, or gated by consent/WAF interstitials.
    if let Some(preview) = try_structured_provider_unfurl(cache, validated).await {
        return Ok(Some(preview));
    }

    let mut reddit_fallback = None;
    if is_reddit_post_url(validated) {
        let reddit_json = fetch_reddit_post_json(validated).await;
        let preview = match reddit_json {
            Some(p) if p.image_path.is_some() => Some(p),
            Some(p) => match fetch_reddit_oembed(validated).await {
                Some(oe) => Some(merge_preview_enrichment(p, oe)),
                None => Some(p),
            },
            None => fetch_reddit_oembed(validated).await,
        };
        if let Some(p) = preview {
            if p.image_path.is_some() {
                record_preview_image_origin(cache, validated, &p);
                return Ok(Some(p));
            }
            // Keep oEmbed/JSON text as fallback, but allow official card-bot HTML pass
            // below to enrich missing post image if available.
            reddit_fallback = Some(p);
        }
    }

    let mut x_oembed_preview = None;
    if let Some(tweet_id) = extract_x_status_id(validated) {
        // 1a. Official x.com / twitter.com SSR Open Graph & Twitter Cards (returns
        //     full tweet media photos/video posters or author avatar without any third-party proxy).
        if is_x_official_host(validated) {
            match fetch_x_official_html(validated).await {
                Ok(Some(preview)) => {
                    record_preview_image_origin(cache, validated, &preview);
                    return Ok(Some(preview));
                }
                Err(404 | 410) => return Ok(None),
                Ok(None) | Err(_) => {}
            }
        }
        // 1b. Syndication (and explicit fxtwitter/vxtwitter/fixupx/fixvx hosts).
        let synd = fetch_x_syndication(validated, &tweet_id).await;
        let rich_x = if should_query_fxtwitter(validated, synd.as_ref()) {
            match synd {
                Some(p) => match fetch_x_fxtwitter(validated, &tweet_id).await {
                    Some(fx) => Some(merge_preview_enrichment(p, fx)),
                    None => Some(p),
                },
                None => fetch_x_fxtwitter(validated, &tweet_id).await,
            }
        } else {
            // Regular x.com / twitter.com URLs only query official Twitter endpoints;
            // explicit fxtwitter/fixupx/vxtwitter/fixvx links with syndication media
            // also skip unnecessary third-party calls.
            synd
        };
        if let Some(preview) = rich_x {
            record_preview_image_origin(cache, validated, &preview);
            return Ok(Some(preview));
        }
        x_oembed_preview = fetch_x_oembed(validated).await;
    } else if is_x_official_host(validated) {
        // Official X profiles (e.g. `https://x.com/OpenBot_`), X Articles, Lists, Communities.
        return match fetch_x_official_html(validated).await {
            Ok(Some(preview)) => {
                record_preview_image_origin(cache, validated, &preview);
                Ok(Some(preview))
            }
            Ok(None) | Err(_) => Ok(None),
        };
    }

    let html_target =
        rewrite_arxiv_pdf_url(validated).or_else(|| rewrite_netease_music_hash_url(validated));
    let fetch_url = html_target.as_ref().unwrap_or(validated);
    let html_accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

    let mut preview = match fetch_and_parse_html_preview(cache, fetch_url, html_accept).await {
        Ok(p) => p,
        Err(err) => {
            if let Some(x_preview) = x_oembed_preview {
                return Ok(Some(x_preview));
            }
            if let Some(r_preview) = reddit_fallback {
                record_preview_image_origin(cache, validated, &r_preview);
                return Ok(Some(r_preview));
            }
            return Err(err);
        }
    };
    if html_target.is_some()
        && let Some(ref mut p) = preview
    {
        p.url = validated.as_str().to_string();
    }
    if preview.is_none()
        && let Some((owner, repo)) = extract_github_repo(validated)
        && let Some(gh_preview) = fetch_github_repo_fallback(validated, &owner, &repo).await
    {
        record_preview_image_origin(cache, validated, &gh_preview);
        preview = Some(gh_preview);
    }
    if preview.is_none()
        && let Some(v2ex_id) = extract_v2ex_topic_id(validated)
        && let Some(v2ex_preview) = fetch_v2ex_topic_fallback(validated, &v2ex_id).await
    {
        record_preview_image_origin(cache, validated, &v2ex_preview);
        preview = Some(v2ex_preview);
    }

    if let Some(x_preview) = x_oembed_preview {
        preview = match preview {
            Some(html_preview) => Some(merge_preview_enrichment(x_preview, html_preview)),
            None => Some(x_preview),
        };
    }
    if let Some(r_preview) = reddit_fallback {
        preview = match preview {
            Some(html_preview) => {
                let merged = merge_preview_enrichment(r_preview, html_preview);
                record_preview_image_origin(cache, validated, &merged);
                Some(merged)
            }
            None => Some(r_preview),
        };
    }

    Ok(preview)
}

async fn safe_get_html_preview_bounded(
    url: &str,
    html_accept: &str,
    ua_override: Option<&str>,
) -> ApiResult<Option<(reqwest::Url, String, Vec<u8>)>> {
    match safe_get_bounded_with_ua(url, html_accept, MAX_HTML_BYTES, true, None, ua_override).await
    {
        Ok(v) => Ok(Some(v)),
        Err(err @ ApiError::ServiceUnavailable { .. }) => Err(err),
        Err(err) if err.code() == "unfurl_timeout" => Err(ApiError::service_unavailable(
            "unfurl_timeout",
            "链接解析超时，请稍后重试",
            2,
        )),
        Err(_) => Ok(None),
    }
}

async fn fetch_and_parse_html_preview(
    cache: &LinkPreviewCache,
    fetch_url: &reqwest::Url,
    html_accept: &str,
) -> ApiResult<Option<LinkPreviewDto>> {
    let ua_override = prefers_card_bot_ua(fetch_url).then_some(CARD_BOT_USER_AGENT);
    let Some((final_url, content_type, bytes)) =
        safe_get_html_preview_bounded(fetch_url.as_str(), html_accept, ua_override).await?
    else {
        return Ok(None);
    };

    if is_blocked_security_wall_host(&final_url) {
        return Ok(None);
    }

    if let Some(img_preview) = build_direct_image_preview(&final_url, &content_type) {
        record_preview_image_origin(cache, &final_url, &img_preview);
        return Ok(Some(img_preview));
    }

    // Shortened links (`b23.tv`, `t.co`, `vm.tiktok.com`, `redd.it`, `youtu.be`, etc.)
    // re-dispatch to official structured APIs or X official SSR after following redirects.
    if final_url.as_str() != fetch_url.as_str() {
        if let Some(mut structured) = try_structured_provider_unfurl(cache, &final_url).await {
            structured.url = fetch_url.as_str().to_string();
            return Ok(Some(structured));
        }
        if is_x_official_host(&final_url)
            && !is_x_official_host(fetch_url)
            && let Ok(Some(mut x_prev)) = fetch_x_official_html(&final_url).await
        {
            x_prev.url = fetch_url.as_str().to_string();
            record_preview_image_origin(cache, &final_url, &x_prev);
            return Ok(Some(x_prev));
        }
    } else if let Some(vid) = extract_bilibili_video_id(&final_url)
        && let Some(bili_preview) = fetch_bilibili_video_meta(&vid, &final_url).await
    {
        record_preview_image_origin(cache, &final_url, &bili_preview);
        return Ok(Some(bili_preview));
    }

    if !is_html_like_content_type(&content_type) {
        return Ok(None);
    }

    let (parsed, refresh_target) =
        parse_fetched_html_with_oembed(&final_url, &content_type, &bytes).await;
    if let Some(p) = parsed {
        record_preview_image_origin(cache, &final_url, &p);
        return Ok(Some(p));
    }
    if refresh_target.is_none()
        && ua_override.is_none()
        && detect_provider(final_url.host_str().unwrap_or_default()) == "wechat"
        && let Some((wx_final, wx_ct, wx_bytes)) =
            safe_get_html_preview_bounded(fetch_url.as_str(), html_accept, Some(BROWSER_USER_AGENT))
                .await?
        && is_html_like_content_type(&wx_ct)
    {
        let (wx_parsed, _) = parse_fetched_html_with_oembed(&wx_final, &wx_ct, &wx_bytes).await;
        if let Some(p) = wx_parsed {
            record_preview_image_origin(cache, &wx_final, &p);
            return Ok(Some(p));
        }
    }
    if let Some(refresh_url) = refresh_target {
        let ref_ua = prefers_card_bot_ua(&refresh_url).then_some(CARD_BOT_USER_AGENT);
        if let Some((ref_final, ref_ct, ref_bytes)) =
            safe_get_html_preview_bounded(refresh_url.as_str(), html_accept, ref_ua).await?
        {
            if is_blocked_security_wall_host(&ref_final) {
                return Ok(None);
            }
            if let Some(img_preview) = build_direct_image_preview(&ref_final, &ref_ct) {
                record_preview_image_origin(cache, &ref_final, &img_preview);
                return Ok(Some(img_preview));
            }
            if !is_html_like_content_type(&ref_ct) {
                return Ok(None);
            }
            let (ref_parsed, _) =
                parse_fetched_html_with_oembed(&ref_final, &ref_ct, &ref_bytes).await;
            if let Some(p) = ref_parsed {
                record_preview_image_origin(cache, &ref_final, &p);
                return Ok(Some(p));
            }
        }
    }
    Ok(None)
}

pub async fn unfurl_url(
    cache: &LinkPreviewCache,
    raw_url: &str,
) -> ApiResult<Option<LinkPreviewDto>> {
    unfurl_url_for_user(cache, None, raw_url).await
}

pub async fn unfurl_url_for_user(
    cache: &LinkPreviewCache,
    user_id: Option<Uuid>,
    raw_url: &str,
) -> ApiResult<Option<LinkPreviewDto>> {
    let validated = validate_target_url(raw_url)?;
    let key = validated.as_str().to_string();

    loop {
        match cache.begin_preview(&key) {
            PreviewFlight::Hit(cached) => return Ok(cached),
            PreviewFlight::Wait(mut rx) => {
                let received = loop {
                    if let Some(outcome) = rx.borrow_and_update().clone() {
                        break Some(outcome);
                    }
                    if rx.changed().await.is_err() {
                        break None;
                    }
                };
                match received {
                    Some(FlightOutcome::Cached(val)) => return Ok(val),
                    Some(FlightOutcome::TransientFailure) => {
                        return Err(ApiError::service_unavailable(
                            "unfurl_timeout",
                            "链接预览繁忙或超时，请稍后重试",
                            2,
                        ));
                    }
                    None => {}
                }
            }
            PreviewFlight::Leader(guard) => {
                let _user_permit = match user_id {
                    Some(uid) => match cache
                        .unfurl_user_limiter
                        .try_acquire(uid, MAX_CONCURRENT_UNFURL_PER_USER)
                    {
                        Some(p) => Some(p),
                        None => {
                            drop(guard);
                            return Err(ApiError::service_unavailable(
                                "link_preview_busy",
                                "链接预览并发请求过多，请稍后重试",
                                2,
                            ));
                        }
                    },
                    None => None,
                };
                match tokio::time::timeout(
                    TOTAL_UNFURL_TIMEOUT,
                    unfurl_url_uncached(cache, &validated),
                )
                .await
                {
                    Ok(Ok(preview)) => {
                        guard.complete(preview.clone());
                        return Ok(preview);
                    }
                    Ok(Err(err)) => {
                        // F-dc2729d41d: Never negatively cache semaphore or fetch timeouts.
                        guard.fail_transient();
                        return Err(err);
                    }
                    Err(_) => {
                        guard.fail_transient();
                        return Err(ApiError::service_unavailable(
                            "unfurl_timeout",
                            "链接解析超时，请稍后重试",
                            2,
                        ));
                    }
                }
            }
        }
    }
}

async fn fetch_preview_image_bytes(
    client: &reqwest::Client,
    validated: &reqwest::Url,
    referer: Option<&str>,
    max_b: usize,
    validate_hop: fn(&str) -> Result<reqwest::Url, FetchFailure>,
) -> Result<(reqwest::Url, String, Vec<u8>), FetchFailure> {
    let img_accept = "image/webp,image/png,image/jpeg,image/*;q=0.8";
    // First attempt with honest bot UA without Referer (best privacy; works for
    // WeChat `mmbiz.qpic.cn`, Bilibili `i0.hdslb.com`, GitHub, YouTube, Spotify).
    // Only retry on retryable failures (transient 5xx / transport); never loop on
    // SSRF blocks, 4xx permanent statuses, invalid Content-Type, oversized payloads, or timeouts.
    let mut fetched = fetch_bounded_with_client(
        client,
        validated.clone(),
        img_accept,
        max_b,
        FetchMode::PreviewImage,
        None,
        None,
        validate_hop,
    )
    .await;
    // Hotlink-protected CDNs commonly return 403 when `Referer` is omitted.
    // When we have a verified page origin (`referer = Some(r)`), retry ONCE with
    // that Referer + browser UA and stop immediately (never fall through to a 4x loop).
    if let Err(FetchFailure::HttpStatus(403)) = fetched
        && let Some(r) = referer
    {
        return fetch_bounded_with_client(
            client,
            validated.clone(),
            img_accept,
            max_b,
            FetchMode::PreviewImage,
            Some(r),
            Some(BROWSER_USER_AGENT),
            validate_hop,
        )
        .await;
    }
    if let Err(ref err) = fetched
        && err.is_retryable_image_error()
        && let Some(r) = referer
    {
        fetched = fetch_bounded_with_client(
            client,
            validated.clone(),
            img_accept,
            max_b,
            FetchMode::PreviewImage,
            Some(r),
            Some(BROWSER_USER_AGENT),
            validate_hop,
        )
        .await;
    }
    if let Err(ref err) = fetched
        && err.is_retryable_image_error()
    {
        fetched = fetch_bounded_with_client(
            client,
            validated.clone(),
            img_accept,
            max_b,
            FetchMode::PreviewImage,
            None,
            Some(BROWSER_USER_AGENT),
            validate_hop,
        )
        .await;
    }
    if let Err(ref err) = fetched
        && err.is_retryable_image_error()
        && let Some(https_url) = upgrade_http_to_https_url(validated)
    {
        fetched = fetch_bounded_with_client(
            client,
            https_url,
            img_accept,
            max_b,
            FetchMode::PreviewImage,
            referer,
            Some(BROWSER_USER_AGENT),
            validate_hop,
        )
        .await;
    }
    fetched
}

async fn fetch_preview_image_uncached(
    cache: &LinkPreviewCache,
    thumbnail_semaphore: &std::sync::Arc<tokio::sync::Semaphore>,
    validated: &reqwest::Url,
) -> ApiResult<Option<Arc<Bytes>>> {
    // Bound concurrent upstream image fetches + buffered raw payloads BEFORE acquiring
    // `thumbnail_semaphore` so distinct URLs cannot stack unbounded 8 MiB buffers in heap.
    let fetch_permit = tokio::time::timeout(
        SEMAPHORE_ACQUIRE_TIMEOUT,
        shared_preview_image_fetch_semaphore()
            .clone()
            .acquire_owned(),
    )
    .await
    .map_err(|_| {
        ApiError::service_unavailable("link_preview_busy", "预览图片服务繁忙，请稍后重试", 2)
    })?
    .map_err(|_| ApiError::Internal(anyhow::anyhow!("preview image fetch semaphore closed")))?;
    let referer = cache
        .get_image_origin(validated.as_str())
        .or_else(|| origin_string(validated));
    let fetched = fetch_preview_image_bytes(
        shared_link_preview_client(),
        validated,
        referer.as_deref(),
        MAX_IMAGE_BYTES,
        validate_target_url_for_fetch,
    )
    .await;

    match fetched {
        Ok((_, content_type, bytes)) => {
            if !is_acceptable_preview_image_content_type(&content_type) {
                Ok(None)
            } else {
                // Share the file-thumbnail decode budget so parallel unfurls
                // cannot stack multi-megapixel decodes in heap memory.
                let permit = tokio::time::timeout(
                    SEMAPHORE_ACQUIRE_TIMEOUT,
                    thumbnail_semaphore.clone().acquire_owned(),
                )
                .await
                .map_err(|_| {
                    ApiError::service_unavailable(
                        "link_preview_busy",
                        "预览图片解码繁忙，请稍后重试",
                        2,
                    )
                })?
                .map_err(|_| ApiError::Internal(anyhow::anyhow!("thumbnail semaphore closed")))?;
                let webp = tokio::task::spawn_blocking(move || {
                    let _fetch_permit = fetch_permit;
                    let _permit = permit;
                    generate_bounded_webp_thumbnail(&bytes, crate::files::DEFAULT_THUMBNAIL_MAX_DIM)
                        .map(|(webp, _)| Arc::new(Bytes::from(webp)))
                })
                .await
                .ok()
                .flatten();
                Ok(webp)
            }
        }
        Err(
            FetchFailure::Timeout
            | FetchFailure::Transport
            | FetchFailure::HttpStatus(429 | 500..=599),
        ) => Err(ApiError::service_unavailable(
            "link_preview_timeout",
            "预览图片获取超时，请稍后重试",
            2,
        )),
        Err(_) => Ok(None),
    }
}

pub async fn fetch_preview_image(
    cache: &LinkPreviewCache,
    thumbnail_semaphore: &std::sync::Arc<tokio::sync::Semaphore>,
    raw_url: &str,
) -> ApiResult<Arc<Bytes>> {
    fetch_preview_image_for_user(cache, thumbnail_semaphore, None, raw_url).await
}

pub async fn fetch_preview_image_for_user(
    cache: &LinkPreviewCache,
    thumbnail_semaphore: &std::sync::Arc<tokio::sync::Semaphore>,
    user_id: Option<Uuid>,
    raw_url: &str,
) -> ApiResult<Arc<Bytes>> {
    let validated = validate_target_url(raw_url)?;
    let key = validated.as_str().to_string();

    loop {
        match cache.begin_image(&key) {
            ImageFlight::Hit(cached) => return cached.ok_or(ApiError::NotFound),
            ImageFlight::Wait(mut rx) => {
                let received = loop {
                    if let Some(outcome) = rx.borrow_and_update().clone() {
                        break Some(outcome);
                    }
                    if rx.changed().await.is_err() {
                        break None;
                    }
                };
                match received {
                    Some(FlightOutcome::Cached(val)) => return val.ok_or(ApiError::NotFound),
                    Some(FlightOutcome::TransientFailure) => {
                        return Err(ApiError::service_unavailable(
                            "link_preview_timeout",
                            "预览图片繁忙或超时，请稍后重试",
                            2,
                        ));
                    }
                    None => {}
                }
            }
            ImageFlight::Leader(guard) => {
                let _user_permit = match user_id {
                    Some(uid) => match cache
                        .image_user_limiter
                        .try_acquire(uid, MAX_CONCURRENT_IMAGE_PER_USER)
                    {
                        Some(p) => Some(p),
                        None => {
                            drop(guard);
                            return Err(ApiError::service_unavailable(
                                "link_preview_busy",
                                "预览图片并发请求过多，请稍后重试",
                                2,
                            ));
                        }
                    },
                    None => None,
                };
                match tokio::time::timeout(
                    TOTAL_IMAGE_TIMEOUT,
                    fetch_preview_image_uncached(cache, thumbnail_semaphore, &validated),
                )
                .await
                {
                    Ok(Ok(bytes)) => {
                        guard.complete(bytes.clone());
                        return bytes.ok_or(ApiError::NotFound);
                    }
                    Ok(Err(e)) => {
                        // F-dc2729d41d: Do not negatively cache transient errors or timeouts.
                        guard.fail_transient();
                        return Err(e);
                    }
                    Err(_) => {
                        guard.fail_transient();
                        return Err(ApiError::service_unavailable(
                            "link_preview_timeout",
                            "预览图片获取超时，请稍后重试",
                            2,
                        ));
                    }
                }
            }
        }
    }
}

pub fn detect_provider(host: &str) -> &'static str {
    let h = normalize_host(host);
    let h = h.strip_prefix("www.").unwrap_or(&h);
    if h == "mp.weixin.qq.com" || h == "weixin.qq.com" || h.ends_with(".weixin.qq.com") {
        "wechat"
    } else if h == "github.com" || h.ends_with(".github.com") {
        "github"
    } else if h == "gitlab.com" || h.ends_with(".gitlab.com") {
        "gitlab"
    } else if h == "figma.com" || h.ends_with(".figma.com") {
        "figma"
    } else if h == "linear.app" || h.ends_with(".linear.app") {
        "linear"
    } else if h == "notion.so"
        || h == "notion.site"
        || h == "notion.com"
        || h.ends_with(".notion.site")
        || h.ends_with(".notion.com")
    {
        "notion"
    } else if h == "youtube.com" || h == "youtu.be" || h.ends_with(".youtube.com") {
        "youtube"
    } else if h == "bilibili.com" || h == "b23.tv" || h.ends_with(".bilibili.com") {
        "bilibili"
    } else if h.ends_with(".feishu.cn")
        || h == "feishu.cn"
        || h.ends_with(".larksuite.com")
        || h == "larkoffice.com"
        || h.ends_with(".larkoffice.com")
    {
        "feishu"
    } else if h == "docs.google.com" || h == "drive.google.com" {
        "google_docs"
    } else if h == "x.com"
        || h == "twitter.com"
        || h == "fxtwitter.com"
        || h == "vxtwitter.com"
        || h == "fixupx.com"
        || h == "fixvx.com"
        || h.ends_with(".x.com")
        || h.ends_with(".twitter.com")
    {
        "x"
    } else if h == "zhihu.com" || h.ends_with(".zhihu.com") {
        "zhihu"
    } else if h == "juejin.cn" || h.ends_with(".juejin.cn") {
        "juejin"
    } else if h == "xiaohongshu.com" || h.ends_with(".xiaohongshu.com") || h == "xhslink.com" {
        "xiaohongshu"
    } else if h == "weibo.com"
        || h == "weibo.cn"
        || h.ends_with(".weibo.com")
        || h.ends_with(".weibo.cn")
    {
        "weibo"
    } else if h == "yuque.com" || h.ends_with(".yuque.com") {
        "yuque"
    } else if h == "douyin.com"
        || h.ends_with(".douyin.com")
        || h == "iesdouyin.com"
        || h.ends_with(".iesdouyin.com")
    {
        "douyin"
    } else if h == "tiktok.com" || h.ends_with(".tiktok.com") {
        "tiktok"
    } else if h == "csdn.net" || h.ends_with(".csdn.net") {
        "csdn"
    } else if h == "cnblogs.com" || h.ends_with(".cnblogs.com") {
        "cnblogs"
    } else if h == "sspai.com" || h.ends_with(".sspai.com") {
        "sspai"
    } else if h == "v2ex.com" || h.ends_with(".v2ex.com") {
        "v2ex"
    } else if h == "huggingface.co" || h.ends_with(".huggingface.co") {
        "huggingface"
    } else if h == "arxiv.org" || h.ends_with(".arxiv.org") {
        "arxiv"
    } else if h == "vercel.com" || h.ends_with(".vercel.com") {
        "vercel"
    } else if h == "apple.com" || h.ends_with(".apple.com") {
        "apple"
    } else if h == "taobao.com"
        || h.ends_with(".taobao.com")
        || h == "tmall.com"
        || h.ends_with(".tmall.com")
    {
        "taobao"
    } else if h == "jd.com" || h.ends_with(".jd.com") {
        "jd"
    } else if h == "vimeo.com" || h.ends_with(".vimeo.com") {
        "vimeo"
    } else if h == "open.spotify.com" || h == "spotify.com" {
        "spotify"
    } else if h == "soundcloud.com" || h.ends_with(".soundcloud.com") {
        "soundcloud"
    } else if h == "reddit.com" || h.ends_with(".reddit.com") {
        "reddit"
    } else if h == "stackoverflow.com"
        || h == "serverfault.com"
        || h == "superuser.com"
        || h == "askubuntu.com"
        || h.ends_with(".stackexchange.com")
    {
        "stackoverflow"
    } else if h == "npmjs.com" || h.ends_with(".npmjs.com") {
        "npm"
    } else if h == "crates.io" {
        "crates"
    } else if h == "douban.com" || h.ends_with(".douban.com") {
        "douban"
    } else if h == "wikipedia.org" || h.ends_with(".wikipedia.org") {
        "wikipedia"
    } else if h == "bsky.app" || h.ends_with(".bsky.app") {
        "bluesky"
    } else if h == "news.ycombinator.com" {
        "hackernews"
    } else if h == "threads.net"
        || h == "threads.com"
        || h.ends_with(".threads.net")
        || h.ends_with(".threads.com")
    {
        "threads"
    } else if h == "instagram.com" || h.ends_with(".instagram.com") {
        "instagram"
    } else if h == "pypi.org" || h.ends_with(".pypi.org") {
        "pypi"
    } else if h == "store.steampowered.com" || h == "steamcommunity.com" {
        "steam"
    } else if h == "linkedin.com" || h.ends_with(".linkedin.com") {
        "linkedin"
    } else if h == "substack.com" || h.ends_with(".substack.com") {
        "substack"
    } else if h == "medium.com" || h.ends_with(".medium.com") {
        "medium"
    } else if h == "twitch.tv" || h.ends_with(".twitch.tv") {
        "twitch"
    } else if h == "discord.com" || h == "discord.gg" || h.ends_with(".discord.com") {
        "discord"
    } else if h == "music.163.com" || h == "y.music.163.com" {
        "netease_music"
    } else {
        "web"
    }
}

#[derive(Default)]
struct ExtractedMeta {
    og_type: Option<String>,
    tw_card: Option<String>,
    og_title: Option<String>,
    tw_title: Option<String>,
    item_title: Option<String>,
    meta_title: Option<String>,
    og_desc: Option<String>,
    tw_desc: Option<String>,
    meta_desc: Option<String>,
    item_desc: Option<String>,
    og_site: Option<String>,
    app_name: Option<String>,
    og_image: Option<String>,
    tw_image: Option<String>,
    item_image: Option<String>,
    link_image: Option<String>,
    apple_touch_icon: Option<String>,
    theme_color: Option<String>,
}

fn scan_meta_and_link_tags(html: &str, out: &mut ExtractedMeta) {
    for tag in iter_tags(html, "meta") {
        let attrs = parse_tag_attrs(tag);
        let content = attrs.get("content").map(|v| v.as_str());
        let Some(content) = content else {
            continue;
        };
        let cleaned = clean_text(content, 400);
        if cleaned.is_empty() {
            continue;
        }
        if let Some(key) = attrs
            .get("property")
            .or_else(|| attrs.get("name"))
            .map(|v| v.trim().to_ascii_lowercase())
        {
            match key.as_str() {
                "og:type" if out.og_type.is_none() => {
                    out.og_type = Some(cleaned.to_ascii_lowercase());
                }
                "twitter:card" if out.tw_card.is_none() => {
                    out.tw_card = Some(cleaned.to_ascii_lowercase());
                }
                "og:title" if out.og_title.is_none() => out.og_title = Some(cleaned.clone()),
                "twitter:title" if out.tw_title.is_none() => out.tw_title = Some(cleaned.clone()),
                "title" | "dc.title" | "citation_title" if out.meta_title.is_none() => {
                    out.meta_title = Some(cleaned.clone());
                }
                "og:description" if out.og_desc.is_none() => out.og_desc = Some(cleaned.clone()),
                "twitter:description" if out.tw_desc.is_none() => {
                    out.tw_desc = Some(cleaned.clone());
                }
                "description" | "dc.description" if out.meta_desc.is_none() => {
                    out.meta_desc = Some(cleaned.clone());
                }
                "og:site_name" if out.og_site.is_none() => out.og_site = Some(cleaned.clone()),
                "application-name" if out.app_name.is_none() => {
                    out.app_name = Some(cleaned.clone());
                }
                "og:image" | "og:image:secure_url" | "og:image:url" if out.og_image.is_none() => {
                    out.og_image = Some(content.trim().to_string());
                }
                "twitter:image" | "twitter:image:src" if out.tw_image.is_none() => {
                    out.tw_image = Some(content.trim().to_string());
                }
                "theme-color" if out.theme_color.is_none() => {
                    out.theme_color = sanitize_hex_color(&cleaned);
                }
                _ => {}
            }
        }
        if let Some(itemprop) = attrs.get("itemprop").map(|v| v.trim().to_ascii_lowercase()) {
            match itemprop.as_str() {
                "name" | "headline" if out.item_title.is_none() => out.item_title = Some(cleaned),
                "description" if out.item_desc.is_none() => out.item_desc = Some(cleaned),
                "image" if out.item_image.is_none() => {
                    out.item_image = Some(content.trim().to_string());
                }
                _ => {}
            }
        }
    }

    if out.link_image.is_none() || out.apple_touch_icon.is_none() {
        for tag in iter_tags(html, "link") {
            let attrs = parse_tag_attrs(tag);
            let rel = attrs
                .get("rel")
                .map(|v| v.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let Some(href) = attrs
                .get("href")
                .map(|h| h.trim())
                .filter(|h| !h.is_empty())
            else {
                continue;
            };
            if out.link_image.is_none() && rel.split_whitespace().any(|r| r == "image_src") {
                out.link_image = Some(href.to_string());
            } else if out.apple_touch_icon.is_none()
                && rel
                    .split_whitespace()
                    .any(|r| r == "apple-touch-icon" || r == "apple-touch-icon-precomposed")
            {
                out.apple_touch_icon = Some(href.to_string());
            }
            if out.link_image.is_some() && out.apple_touch_icon.is_some() {
                break;
            }
        }
    }
}

fn extract_oembed_json_url(final_url: &reqwest::Url, html: &str) -> Option<String> {
    let stripped = strip_html_comments(html);
    let markup = strip_script_and_style_blocks(&stripped);
    let scan = match find_head_end(&markup) {
        Some(end) => &markup[..end],
        None => &markup,
    };
    for tag in iter_tags(scan, "link") {
        let attrs = parse_tag_attrs(tag);
        let rel = attrs
            .get("rel")
            .map(|v| v.to_ascii_lowercase())
            .unwrap_or_default();
        let kind = attrs
            .get("type")
            .map(|v| v.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if rel.split_whitespace().any(|r| r == "alternate")
            && kind.contains("application/json+oembed")
            && let Some(href) = attrs.get("href")
        {
            let decoded = decode_html_entities(href.trim());
            if let Ok(resolved) = final_url.join(decoded.trim())
                && validate_target_url(resolved.as_str()).is_ok()
            {
                return Some(resolved.into());
            }
        }
    }
    None
}

fn extract_meta_refresh_url(base_url: &reqwest::Url, markup: &str) -> Option<reqwest::Url> {
    for tag in iter_tags(markup, "meta") {
        let attrs = parse_tag_attrs(tag);
        let is_refresh = attrs
            .get("http-equiv")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("refresh"));
        if !is_refresh {
            continue;
        }
        let Some(raw_content) = attrs.get("content") else {
            continue;
        };
        let content = raw_content.trim();
        let (delay_part, rest) = match content.find(';') {
            Some(idx) => (&content[..idx], content[idx + 1..].trim()),
            None => continue,
        };
        let delay: f64 = delay_part.trim().parse().unwrap_or(99.0);
        if !(0.0..=5.0).contains(&delay) {
            continue;
        }
        let rest_lower = rest.to_ascii_lowercase();
        let Some(after_url) = rest_lower.strip_prefix("url") else {
            continue;
        };
        let after_url_orig = &rest[rest.len() - after_url.len()..];
        let Some(target_part) = after_url_orig.trim_start().strip_prefix('=') else {
            continue;
        };
        let target_raw = target_part
            .trim()
            .trim_matches('"')
            .trim_matches('\'')
            .trim();
        if target_raw.is_empty() {
            continue;
        }
        let decoded = decode_html_entities(target_raw);
        let Ok(resolved) = base_url.join(decoded.trim()) else {
            continue;
        };
        let Ok(validated) = validate_target_url(resolved.as_str()) else {
            continue;
        };
        if validated.as_str() != base_url.as_str() {
            return Some(validated);
        }
    }
    None
}

#[derive(Default)]
struct JsonLdMeta {
    title: Option<String>,
    description: Option<String>,
    site_name: Option<String>,
    image: Option<String>,
}

fn json_ld_image_url(val: &serde_json::Value) -> Option<String> {
    match val {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        serde_json::Value::Array(items) => items.iter().find_map(json_ld_image_url),
        serde_json::Value::Object(map) => map
            .get("url")
            .or_else(|| map.get("contentUrl"))
            .and_then(json_ld_image_url),
        _ => None,
    }
}

fn collect_json_ld_node(node: &serde_json::Value, out: &mut JsonLdMeta) {
    match node {
        serde_json::Value::Array(items) => {
            for item in items {
                collect_json_ld_node(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            if let Some(graph) = map.get("@graph") {
                collect_json_ld_node(graph, out);
            }
            if out.title.is_none()
                && let Some(t) = map
                    .get("headline")
                    .or_else(|| map.get("name"))
                    .and_then(|v| v.as_str())
            {
                let cleaned = clean_text(t, 200);
                if !cleaned.is_empty() {
                    out.title = Some(cleaned);
                }
            }
            if out.description.is_none()
                && let Some(d) = map.get("description").and_then(|v| v.as_str())
            {
                let cleaned = clean_text(d, 300);
                if !cleaned.is_empty() {
                    out.description = Some(cleaned);
                }
            }
            if out.image.is_none()
                && let Some(img) = map
                    .get("image")
                    .or_else(|| map.get("thumbnailUrl"))
                    .and_then(json_ld_image_url)
            {
                out.image = Some(img);
            }
            if out.site_name.is_none()
                && let Some(pub_name) = map
                    .get("publisher")
                    .and_then(|p| p.get("name"))
                    .and_then(|v| v.as_str())
            {
                let cleaned = clean_text(pub_name, 64);
                if !cleaned.is_empty() {
                    out.site_name = Some(cleaned);
                }
            }
        }
        _ => {}
    }
}

fn extract_json_ld_metadata(html: &str) -> JsonLdMeta {
    let mut out = JsonLdMeta::default();
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    let mut blocks_checked = 0usize;
    while blocks_checked < 6 {
        let Some(rel_start) = lower[cursor..].find("<script") else {
            break;
        };
        let tag_start = cursor + rel_start;
        let Some(rel_gt) = html[tag_start..].find('>') else {
            break;
        };
        let open_tag = &html[tag_start + "<script".len()..tag_start + rel_gt];
        let body_start = tag_start + rel_gt + 1;
        let Some(rel_end) = lower[body_start..].find("</script>") else {
            break;
        };
        let body_end = body_start + rel_end;
        cursor = body_end + "</script>".len();

        let attrs = parse_tag_attrs(open_tag);
        let is_ld = attrs
            .get("type")
            .is_some_and(|v| v.to_ascii_lowercase().contains("application/ld+json"));
        if !is_ld {
            continue;
        }
        blocks_checked += 1;
        let raw_json = html[body_start..body_end].trim();
        if raw_json.is_empty() || raw_json.len() > 64 * 1024 {
            continue;
        }
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw_json) {
            collect_json_ld_node(&parsed, &mut out);
        }
    }
    out
}

fn extract_js_string_var(html: &str, var_name: &str) -> Option<String> {
    let needle = format!("var {var_name}");
    let mut cursor = 0usize;
    while let Some(rel) = html[cursor..].find(&needle) {
        let pos = cursor + rel + needle.len();
        cursor = pos;
        let rest = html[pos..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        // Handle both `var msg_title = '...'` and `var msg_desc = htmlDecode("...")`.
        let rest = rest
            .strip_prefix("htmlDecode(")
            .map(str::trim_start)
            .unwrap_or(rest);
        let bytes = rest.as_bytes();
        let Some(&quote) = bytes.first() else {
            continue;
        };
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        let mut i = 1usize;
        let mut escaped = false;
        while i < bytes.len() && i < 2048 {
            let b = bytes[i];
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == quote {
                let raw = &rest[1..i];
                let unescaped = raw
                    .replace("\\\"", "\"")
                    .replace("\\'", "'")
                    .replace("\\/", "/")
                    .replace("\\x26", "&")
                    .replace("\\x2f", "/")
                    .replace("\\x2F", "/")
                    .replace("\\x3a", ":")
                    .replace("\\x3A", ":")
                    .replace("\\n", " ");
                let cleaned = clean_text(&unescaped, 300);
                if !cleaned.is_empty() {
                    return Some(cleaned);
                }
                break;
            }
            i += 1;
        }
    }
    None
}

fn extract_wechat_script_metadata(html: &str) -> JsonLdMeta {
    JsonLdMeta {
        title: extract_js_string_var(html, "msg_title"),
        description: extract_js_string_var(html, "msg_desc"),
        site_name: extract_js_string_var(html, "nickname"),
        image: extract_js_string_var(html, "msg_cdn_url")
            .or_else(|| extract_js_string_var(html, "cdn_url_235_1"))
            .or_else(|| extract_js_string_var(html, "cdn_url_1_1")),
    }
}

fn extract_first_content_image(final_url: &reqwest::Url, markup: &str) -> Option<String> {
    const SRC_ATTRS: &[&str] = &["src", "data-src", "data-original", "data-lazy-src"];
    for tag in iter_tags(markup, "img").into_iter().take(24) {
        let attrs = parse_tag_attrs(tag);
        let raw_src = SRC_ATTRS
            .iter()
            .filter_map(|k| attrs.get(*k))
            .map(|s| s.trim())
            .find(|s| !s.is_empty() && !is_data_uri(s));
        let Some(src) = raw_src else {
            continue;
        };
        let too_small = ["width", "height"].iter().any(|k| {
            attrs
                .get(*k)
                .and_then(|v| {
                    let trimmed = v.trim();
                    let num = trimmed
                        .strip_suffix("px")
                        .or_else(|| trimmed.strip_suffix("PX"))
                        .unwrap_or(trimmed)
                        .trim();
                    num.parse::<u32>().ok()
                })
                .is_some_and(|n| n < 64)
        });
        if too_small {
            continue;
        }
        let lower_src = src.to_ascii_lowercase();
        let lower_cls = attrs
            .get("class")
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        const SKIP_TOKENS: &[&str] = &[
            "avatar", "favicon", "icon", "logo", "badge", "emoji", "spacer", "pixel", "tracker",
            "1x1", "spinner", "loading", "sprite",
        ];
        if SKIP_TOKENS
            .iter()
            .any(|tok| lower_src.contains(tok) || lower_cls.contains(tok))
        {
            continue;
        }
        if let Some(proxied) = build_proxied_image_path(final_url, src) {
            return Some(proxied);
        }
    }
    None
}

fn extract_first_h1_text(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("<h1") {
        let start = cursor + rel;
        let next = html.as_bytes().get(start + 3).copied();
        if !matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            cursor = start + 3;
            continue;
        }
        let after_open = html[start..].find('>')? + start + 1;
        let end_rel = lower[after_open..].find("</h1>")?;
        let raw = strip_html_tags(&html[after_open..after_open + end_rel]);
        let cleaned = clean_text(&raw, 160);
        if !cleaned.is_empty() {
            return Some(cleaned);
        }
        cursor = after_open + end_rel + "</h1>".len();
    }
    None
}

fn is_interstitial_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "环境异常"
            | "验证"
            | "安全验证"
            | "访问验证"
            | "人机验证"
            | "正在进行安全检测..."
            | "正在进行安全检测"
            | "请稍候..."
            | "sina visitor system"
            | "just a moment..."
            | "just a moment"
            | "attention required! | cloudflare"
            | "attention required"
            | "one more step"
            | "verify you are human"
            | "ddos-guard"
            | "access denied"
            | "access to this page has been denied"
            | "pardon our interruption"
            | "403 forbidden"
            | "404 not found"
            | "找不到页面"
            | "redirecting..."
            | "redirecting"
            | "redirect"
            | "正在跳转"
            | "正在跳转..."
            | "页面跳转中"
            | "页面跳转中..."
            | "跳转中"
            | "跳转中..."
            | "loading"
            | "loading..."
            | "加载中"
            | "加载中..."
            | "robot check"
            | "security check"
            | "checking your browser"
            | "please wait..."
            | "x"
            | "x / ?"
            | "twitter"
            | "log in / x"
            | "x. it’s what’s happening / x"
            | "x. it's what's happening / x"
            | "post not found - x | 404 error"
            | "reddit"
            | "reddit - dive into anything"
            | "豆瓣"
            | "微博-随时随地发现新鲜事"
            | "知乎 - 有问题，就会有答案"
            | "instagram"
            | "threads"
            | "tiktok - make your day"
    )
}

fn classify_non_x_image_kind(
    raw_img: &str,
    og_type: Option<&str>,
    tw_card: Option<&str>,
    provider: &str,
) -> Option<String> {
    let lower = raw_img.trim().to_ascii_lowercase();
    if lower.contains("cdn.v2ex.com/avatar/")
        || lower.contains("-profile_image-")
        || lower.contains("yt3.googleusercontent.com/ytc/")
        || ((provider == "threads" || provider == "instagram")
            && (lower.contains("_s150x150_")
                || lower.contains("_s320x320_")
                || lower.contains("_s640x640_")))
    {
        return Some("avatar".to_string());
    }
    if lower.contains("company-logo_") || lower.contains(":100:100.") {
        return Some("icon".to_string());
    }
    if tw_card == Some("summary_large_image") {
        return Some("media".to_string());
    }
    if og_type == Some("profile") {
        return Some("avatar".to_string());
    }
    None
}

fn is_hard_error_title(title: &str) -> bool {
    let lower = title.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "post not found - x | 404 error"
            | "404 not found"
            | "403 forbidden"
            | "just a moment..."
            | "just a moment"
            | "attention required! | cloudflare"
            | "sina visitor system"
            | "找不到页面"
    )
}

fn strip_html_comments(html: &str) -> String {
    if !html.contains("<!--") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        if let Some(end) = after.find("-->") {
            rest = &after[end + 3..];
        } else {
            return out;
        }
    }
    out.push_str(rest);
    out
}

fn strip_script_and_style_blocks(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    if !lower.contains("<script") && !lower.contains("<style") {
        return html.to_string();
    }
    let mut out = String::with_capacity(html.len());
    let bytes = lower.as_bytes();
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let Some(rel_lt) = bytes[cursor..].iter().position(|&b| b == b'<') else {
            out.push_str(&html[cursor..]);
            break;
        };
        let pos = cursor + rel_lt;
        let rest = &bytes[pos..];
        let block_close: Option<&[u8]> = if rest.len() >= 8
            && rest[..7] == *b"<script"
            && matches!(rest[7], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        {
            Some(b"</script>")
        } else if rest.len() >= 7
            && rest[..6] == *b"<style"
            && matches!(rest[6], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        {
            Some(b"</style>")
        } else {
            None
        };
        if let Some(close_tag) = block_close {
            out.push_str(&html[cursor..pos]);
            out.push(' ');
            if let Some(rel_end) = find_ascii_case_insensitive(&bytes[pos + 1..], close_tag) {
                cursor = pos + 1 + rel_end + close_tag.len();
            } else {
                // Unclosed trailing `<script>` / `<style>` (e.g. early-stopped WeChat CSS).
                break;
            }
        } else {
            out.push_str(&html[cursor..pos + 1]);
            cursor = pos + 1;
        }
    }
    out
}

pub fn parse_html_metadata(final_url: &reqwest::Url, html: &str) -> Option<LinkPreviewDto> {
    let stripped = strip_html_comments(html);
    let markup = strip_script_and_style_blocks(&stripped);
    let head_slice = match find_head_end(&markup) {
        Some(end) => &markup[..end],
        None => &markup,
    };

    let mut meta = ExtractedMeta::default();
    scan_meta_and_link_tags(head_slice, &mut meta);

    let html_title = extract_title_tag(head_slice)
        .map(|t| clean_text(&t, 200))
        .filter(|s| !s.is_empty());

    // If `</head>` ended early before body microdata/JSON-LD, also scan the
    // full fetched slice when title, description, or image is still missing.
    let needs_body_scan = (meta.og_title.is_none()
        && meta.tw_title.is_none()
        && meta.item_title.is_none()
        && html_title.is_none())
        || (meta.og_desc.is_none()
            && meta.tw_desc.is_none()
            && meta.meta_desc.is_none()
            && meta.item_desc.is_none())
        || (meta.og_image.is_none()
            && meta.tw_image.is_none()
            && meta.item_image.is_none()
            && meta.link_image.is_none());
    if needs_body_scan && head_slice.len() < markup.len() {
        scan_meta_and_link_tags(&markup[head_slice.len()..], &mut meta);
    }

    let ld = if needs_body_scan || meta.og_site.is_none() {
        extract_json_ld_metadata(&stripped)
    } else {
        JsonLdMeta::default()
    };

    let raw_host = normalize_host(final_url.host_str().unwrap_or_default());
    let display_host = raw_host
        .strip_prefix("www.")
        .unwrap_or(&raw_host)
        .to_string();
    let provider = detect_provider(&raw_host);

    let wechat_fallback = if provider == "wechat"
        && (meta.og_title.is_none() || meta.og_desc.is_none() || meta.og_image.is_none())
    {
        extract_wechat_script_metadata(&stripped)
    } else {
        JsonLdMeta::default()
    };

    let title = meta
        .og_title
        .or(meta.tw_title)
        .or(meta.item_title)
        .or(meta.meta_title)
        .or(ld.title)
        .or(html_title)
        .or(wechat_fallback.title)
        .or_else(|| extract_first_h1_text(&markup))
        .filter(|s| !s.is_empty())
        .map(|s| clamp_chars(&s, 160));
    let description = meta
        .og_desc
        .or(meta.tw_desc)
        .or(meta.meta_desc)
        .or(meta.item_desc)
        .or(ld.description)
        .or(wechat_fallback.description)
        .filter(|s| !s.is_empty())
        .map(|s| clamp_chars(&s, 280));
    let site_name = meta
        .og_site
        .or(meta.app_name)
        .or(ld.site_name)
        .or(wechat_fallback.site_name)
        .filter(|s| !s.is_empty())
        .map(|s| clamp_chars(&s, 64));

    // Select primary image + semantic image_kind (+ optional avatar_path).
    let (image_path, image_kind, avatar_path) = if provider == "x" {
        let og_img = meta
            .og_image
            .as_deref()
            .filter(|u| !is_x_default_placeholder_image(u));
        let tw_img = meta
            .tw_image
            .as_deref()
            .filter(|u| !is_x_default_placeholder_image(u));
        let is_profile = meta.og_type.as_deref() == Some("profile");
        let is_large_card = meta.tw_card.as_deref() == Some("summary_large_image");
        if is_profile {
            let banner_raw = [tw_img, og_img]
                .into_iter()
                .flatten()
                .find(|u| is_x_banner_image_url(u) || (is_large_card && !is_x_avatar_image_url(u)));
            let avatar_raw = [og_img, tw_img]
                .into_iter()
                .flatten()
                .find(|u| is_x_avatar_image_url(u));
            match (
                banner_raw.and_then(|u| build_proxied_image_path(final_url, u)),
                avatar_raw.and_then(|u| build_proxied_image_path(final_url, u)),
            ) {
                (Some(banner), av) => (Some(banner), Some("banner".to_string()), av),
                (None, Some(av)) => (Some(av), Some("avatar".to_string()), None),
                (None, None) => {
                    let fallback = [og_img, tw_img]
                        .into_iter()
                        .flatten()
                        .find_map(|u| build_proxied_image_path(final_url, u));
                    let kind = fallback.as_ref().map(|_| "avatar".to_string());
                    (fallback, kind, None)
                }
            }
        } else {
            let media_raw = [og_img, tw_img]
                .into_iter()
                .flatten()
                .find(|u| !is_x_avatar_image_url(u) && !is_x_banner_image_url(u));
            let avatar_raw = [og_img, tw_img]
                .into_iter()
                .flatten()
                .find(|u| is_x_avatar_image_url(u));
            match (
                media_raw.and_then(|u| build_proxied_image_path(final_url, u)),
                avatar_raw.and_then(|u| build_proxied_image_path(final_url, u)),
            ) {
                (Some(media), av) => (Some(media), Some("media".to_string()), av),
                (None, Some(av)) => (Some(av), Some("avatar".to_string()), None),
                (None, None) => (None, None, None),
            }
        }
    } else {
        // Try image candidates in priority order so an `.svg` / `.ico` or invalid
        // `og:image` cleanly falls through to a valid raster `twitter:image` / JSON-LD image
        // / first real content `<img>` / `apple-touch-icon`.
        let picked_meta = [
            meta.og_image.as_deref(),
            meta.tw_image.as_deref(),
            meta.item_image.as_deref(),
            ld.image.as_deref(),
            meta.link_image.as_deref(),
            wechat_fallback.image.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find_map(|raw| build_proxied_image_path(final_url, raw).map(|p| (raw, p)));
        let (img, kind) = if let Some((raw, p)) = picked_meta {
            let k = classify_non_x_image_kind(
                raw,
                meta.og_type.as_deref(),
                meta.tw_card.as_deref(),
                provider,
            );
            (Some(p), k)
        } else if let Some(content_img) = extract_first_content_image(final_url, &markup) {
            (Some(content_img), None)
        } else if let Some(icon) = meta
            .apple_touch_icon
            .as_deref()
            .and_then(|img| build_proxied_image_path(final_url, img))
        {
            (Some(icon), Some("icon".to_string()))
        } else {
            (None, None)
        };
        (img, kind, None)
    };

    if title.is_none() && description.is_none() && image_path.is_none() {
        return None;
    }
    if title.is_none()
        && description.is_none()
        && matches!(image_kind.as_deref(), Some("icon" | "avatar"))
    {
        return None;
    }
    if title.as_deref().is_some_and(is_hard_error_title) {
        return None;
    }
    if description.is_none()
        && (image_path.is_none() || matches!(image_kind.as_deref(), Some("icon" | "avatar")))
        && title.as_deref().is_some_and(is_interstitial_title)
    {
        return None;
    }

    Some(LinkPreviewDto {
        url: final_url.as_str().to_string(),
        host: display_host,
        provider: provider.to_string(),
        site_name,
        title,
        description,
        image_path,
        image_kind,
        avatar_path,
        theme_color: meta.theme_color,
    })
}

fn find_head_end(html: &str) -> Option<usize> {
    let lower = html.to_ascii_lowercase();
    lower.find("</head>").map(|idx| idx + "</head>".len())
}

fn extract_title_tag(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("<title") {
        let start = cursor + rel;
        let next = html.as_bytes().get(start + 6).copied();
        if !matches!(next, Some(b'>' | b' ' | b'\t' | b'\r' | b'\n' | b'/')) {
            cursor = start + 6;
            continue;
        }
        let after_open = html[start..].find('>')? + start + 1;
        let end_rel = lower[after_open..].find("</title>")?;
        return Some(html[after_open..after_open + end_rel].to_string());
    }
    None
}

fn iter_tags<'a>(html: &'a str, tag_name: &'a str) -> Vec<&'a str> {
    let mut tags = Vec::new();
    let bytes = html.as_bytes();
    let needle = tag_name.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<'
            && i + 1 + needle.len() < bytes.len()
            && bytes[i + 1..i + 1 + needle.len()].eq_ignore_ascii_case(needle)
            && matches!(
                bytes[i + 1 + needle.len()],
                b' ' | b'\t' | b'\r' | b'\n' | b'/'
            )
        {
            let mut j = i + 1 + needle.len();
            let mut quote: Option<u8> = None;
            while j < bytes.len() {
                let b = bytes[j];
                if let Some(q) = quote {
                    if b == q {
                        quote = None;
                    }
                } else if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    tags.push(&html[i + 1 + needle.len()..j]);
                    i = j + 1;
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
        } else {
            i += 1;
        }
    }
    tags
}

fn parse_tag_attrs(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if name_start == i {
            i += 1;
            continue;
        }
        let name = raw[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let val = if bytes[i] == b'"' || bytes[i] == b'\'' {
            let quote = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let slice = &raw[start..i];
            if i < bytes.len() {
                i += 1;
            }
            slice
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'/' {
                i += 1;
            }
            &raw[start..i]
        };
        map.insert(name, val.to_string());
    }
    map
}

fn decode_html_entities_once(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '&'
            && let Some(rel_semi) = chars[i + 1..].iter().take(12).position(|&c| c == ';')
        {
            let entity: String = chars[i + 1..i + 1 + rel_semi].iter().collect();
            let decoded = match entity.as_str() {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "mdash" => Some('—'),
                "ndash" => Some('–'),
                "hellip" => Some('…'),
                "lsquo" => Some('‘'),
                "rsquo" => Some('’'),
                "ldquo" => Some('“'),
                "rdquo" => Some('”'),
                "middot" => Some('·'),
                "bull" => Some('•'),
                "copy" => Some('©'),
                "reg" => Some('®'),
                "trade" => Some('™'),
                "laquo" => Some('«'),
                "raquo" => Some('»'),
                "times" => Some('×'),
                "divide" => Some('÷'),
                "plusmn" => Some('±'),
                "deg" => Some('°'),
                "yen" => Some('¥'),
                "euro" => Some('€'),
                "pound" => Some('£'),
                "rarr" => Some('→'),
                "larr" => Some('←'),
                s if s.starts_with("#x") || s.starts_with("#X") => u32::from_str_radix(&s[2..], 16)
                    .ok()
                    .and_then(char::from_u32),
                s if s.starts_with('#') => s[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
                i += rel_semi + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn decode_html_entities(input: &str) -> String {
    let first = decode_html_entities_once(input);
    if first.contains('&') && first != input {
        decode_html_entities_once(&first)
    } else {
        first
    }
}

fn clean_text(raw: &str, max_chars: usize) -> String {
    let decoded = decode_html_entities(raw);
    let collapsed = decoded
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>();
    let normalized = collapsed.split_whitespace().collect::<Vec<_>>().join(" ");
    clamp_chars(&normalized, max_chars)
}

fn clamp_chars(s: &str, max_chars: usize) -> String {
    let mut iter = s.chars();
    let head: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn sanitize_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    if s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        return Some(s.to_ascii_uppercase());
    }
    if s.len() == 4 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit()) {
        let chars: Vec<char> = s[1..].chars().collect();
        return Some(
            format!(
                "#{}{}{}{}{}{}",
                chars[0], chars[0], chars[1], chars[1], chars[2], chars[2]
            )
            .to_ascii_uppercase(),
        );
    }
    None
}

fn percent_encode_query(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(*b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "%{b:02X}");
        }
    }
    out
}

fn url_decode_percent(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(val) = u8::from_str_radix(hex_str, 16)
        {
            out.push(val);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_private_and_loopback_ips_for_ssrf_safety() {
        for blocked in [
            "127.0.0.1",
            "10.0.0.5",
            "172.16.0.1",
            "192.168.1.10",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "::1",
            "fc00::1",
            "fe80::1",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
        ] {
            let ip: IpAddr = blocked.parse().unwrap();
            assert!(!is_public_ip(ip), "expected {blocked} to be blocked");
        }
        for allowed in ["1.1.1.1", "8.8.8.8", "140.82.114.4", "2606:4700:4700::1111"] {
            let ip: IpAddr = allowed.parse().unwrap();
            assert!(is_public_ip(ip), "expected {allowed} to be allowed");
        }
    }

    #[test]
    fn validates_and_blocks_unsafe_urls() {
        assert!(validate_target_url("https://github.com/rust-lang/rust").is_ok());
        assert!(validate_target_url("https://GitHub.com./rust-lang/rust").is_ok());
        assert!(validate_target_url("http://127.0.0.1/admin").is_err());
        assert!(validate_target_url("http://localhost:8091/").is_err());
        assert!(validate_target_url("http://localhost./").is_err());
        assert!(
            validate_target_url("http://metadata.google.internal./computeMetadata/v1/").is_err()
        );
        assert!(validate_target_url("http://[::ffff:127.0.0.1]/").is_err());
        assert!(validate_target_url("http://169.254.169.254/latest/meta-data/").is_err());
        assert!(validate_target_url("https://example.com:6379/").is_err());
        assert!(validate_target_url("file:///etc/passwd").is_err());
        assert!(validate_target_url("https://user:pass@example.com/").is_err());
    }

    #[test]
    fn normalizes_trailing_dots_and_case_for_hosts_and_providers() {
        assert_eq!(normalize_host("  GitHub.COM.. "), "github.com");
        assert_eq!(detect_provider("GitHub.com."), "github");
        assert_eq!(detect_provider("www.DOCS.GOOGLE.COM."), "google_docs");
        assert_eq!(detect_provider("docs.feishu.cn."), "feishu");

        let url = reqwest::Url::parse("https://www.GitHub.com./oarchat/oarchat").unwrap();
        let html = r#"<html><head><title>OarChat</title></head><body></body></html>"#;
        let parsed = parse_html_metadata(&url, html).expect("preview");
        assert_eq!(parsed.host, "github.com");
        assert_eq!(parsed.provider, "github");
    }

    #[test]
    fn parses_opengraph_twitter_and_html_metadata() {
        let url = reqwest::Url::parse("https://github.com/oarchat/oarchat").unwrap();
        let html = r##"<!doctype html>
        <html><head>
          <title>Fallback Title</title>
          <meta property="og:site_name" content="GitHub" />
          <meta property="og:title" content="oarchat/oarchat &amp; Quiet Precision" />
          <meta property="og:description" content="A calm, high-contrast team messaging app&#39;s workspace." />
          <meta property="og:image" content="/assets/og-card.png" />
          <meta name="theme-color" content="#1e2327" />
        </head><body></body></html>"##;
        let parsed = parse_html_metadata(&url, html).expect("preview");
        assert_eq!(parsed.host, "github.com");
        assert_eq!(parsed.provider, "github");
        assert_eq!(parsed.site_name.as_deref(), Some("GitHub"));
        assert_eq!(
            parsed.title.as_deref(),
            Some("oarchat/oarchat & Quiet Precision")
        );
        assert_eq!(
            parsed.description.as_deref(),
            Some("A calm, high-contrast team messaging app's workspace.")
        );
        assert_eq!(parsed.theme_color.as_deref(), Some("#1E2327"));
        assert!(
            parsed
                .image_path
                .as_deref()
                .unwrap()
                .starts_with("/v1/links/image?url=https%3A%2F%2Fgithub.com%2Fassets%2Fog-card.png")
        );
    }

    #[test]
    fn parses_wechat_large_head_and_script_fallback() {
        let url = reqwest::Url::parse("https://mp.weixin.qq.com/s/s_ECnncx8eUo5XnfRcZwOg").unwrap();
        // Simulate WeChat's 300 KB inline CSS before `</head>` (previously truncated!).
        let huge_css = "/* css */".repeat(36_000);
        let html = format!(
            r#"<!doctype html><html><head>
            <meta property="og:title" content="杭州7个人，没有办公室，靠一款健康 App 做到了年收入上千万元" />
            <meta property="og:image" content="https://mmbiz.qpic.cn/mmbiz_jpg/abc/0?wx_fmt=jpeg" />
            <meta property="og:description" content="杭州有一个只有7个人的创业团队，做了一款叫 Grow 的健康 App。" />
            <meta property="og:site_name" content="微信公众平台" />
            <title></title>
            <style>{huge_css}</style>
            </head><body></body></html>"#
        );
        let parsed = parse_html_metadata(&url, &html).expect("wechat preview");
        assert_eq!(parsed.provider, "wechat");
        assert_eq!(parsed.site_name.as_deref(), Some("微信公众平台"));
        assert_eq!(
            parsed.title.as_deref(),
            Some("杭州7个人，没有办公室，靠一款健康 App 做到了年收入上千万元")
        );
        assert_eq!(
            parsed.description.as_deref(),
            Some("杭州有一个只有7个人的创业团队，做了一款叫 Grow 的健康 App。")
        );
        assert!(
            parsed
                .image_path
                .as_deref()
                .unwrap()
                .contains("mmbiz.qpic.cn")
        );

        // Also test WeChat script fallback when OG tags are omitted.
        let script_only = r#"<html><head><title></title></head><body><script>
            var nickname = "产品沉思录";
            var msg_title = 'AI 时代的团队沟通设计'.html(false);
            var msg_desc = htmlDecode("把复杂留给系统，把安静留给用户。");
            var msg_cdn_url = "https://mmbiz.qpic.cn/mmbiz_jpg/fallback/0?wx_fmt=jpeg";
        </script></body></html>"#;
        let fallback = parse_html_metadata(&url, script_only).expect("wechat script fallback");
        assert_eq!(fallback.provider, "wechat");
        assert_eq!(fallback.title.as_deref(), Some("AI 时代的团队沟通设计"));
        assert_eq!(
            fallback.description.as_deref(),
            Some("把复杂留给系统，把安静留给用户。")
        );
        assert_eq!(fallback.site_name.as_deref(), Some("产品沉思录"));
        assert!(fallback.image_path.is_some());
    }

    #[test]
    fn decodes_gbk_chinese_html_without_mojibake() {
        let html_utf8 = r#"<html><head><meta charset="gbk"><title>网易新闻中心 &mdash; 热点资讯</title><meta name="description" content="中文 GBK 页面正常解析"></head><body></body></html>"#;
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode(html_utf8);
        let decoded = decode_html_bytes(&gbk_bytes, "text/html");
        let url = reqwest::Url::parse("https://news.163.com/article/1").unwrap();
        let parsed = parse_html_metadata(&url, &decoded).expect("gbk preview");
        assert_eq!(parsed.title.as_deref(), Some("网易新闻中心 — 热点资讯"));
        assert_eq!(parsed.description.as_deref(), Some("中文 GBK 页面正常解析"));
    }

    #[test]
    fn parses_json_ld_itemprop_oembed_and_rejects_interstitials() {
        let url = reqwest::Url::parse("https://example.com/blog/post").unwrap();
        let html = r##"<html><head>
          <!-- <meta property="og:title" content="Commented Fake Title" /> -->
          <link rel="alternate" type="application/json+oembed" href="/oembed.json" />
          <script type="application/ld+json">
            {
              "@context": "https://schema.org",
              "@graph": [{
                "@type": "Article",
                "headline": "Deep Dive &amp;ldquo;Unfurl&amp;rdquo;",
                "description": "Structured JSON-LD summary.",
                "image": { "url": "https://cdn.example.com/cover.jpg" },
                "publisher": { "name": "Example Engineering" }
              }]
            }
          </script>
        </head><body></body></html>"##;
        let parsed = parse_html_metadata(&url, html).expect("json-ld preview");
        assert_eq!(parsed.title.as_deref(), Some("Deep Dive “Unfurl”"));
        assert_eq!(
            parsed.description.as_deref(),
            Some("Structured JSON-LD summary.")
        );
        assert_eq!(parsed.site_name.as_deref(), Some("Example Engineering"));
        assert!(
            parsed
                .image_path
                .as_deref()
                .unwrap()
                .contains("cdn.example.com")
        );
        assert_eq!(
            extract_oembed_json_url(&url, html).as_deref(),
            Some("https://example.com/oembed.json")
        );

        // Interstitial / verification pages with no description or image are rejected.
        let captcha_html = r#"<html><head><title>环境异常</title></head><body></body></html>"#;
        assert!(parse_html_metadata(&url, captcha_html).is_none());
        let cf_html = r#"<html><head><title>Just a moment...</title></head><body></body></html>"#;
        assert!(parse_html_metadata(&url, cf_html).is_none());
    }

    #[test]
    fn parses_x_youtube_and_bilibili_structured_payloads() {
        let x_url = reqwest::Url::parse("https://x.com/jack/status/20").unwrap();
        let x_json = br#"{"author_name":"jack","html":"<blockquote class=\"twitter-tweet\"><p lang=\"en\">just setting up my twttr</p>&mdash; jack</blockquote>"}"#;
        let x_preview = parse_x_oembed_json(&x_url, x_json).expect("x oembed");
        assert_eq!(x_preview.provider, "x");
        assert_eq!(
            x_preview.title.as_deref(),
            Some("jack on X: \"just setting up my twttr\"")
        );

        let bili_url = reqwest::Url::parse("https://www.bilibili.com/video/BV1GJ411x7h7/").unwrap();
        assert_eq!(
            extract_bilibili_bvid(&bili_url).as_deref(),
            Some("BV1GJ411x7h7")
        );
        let bili_json = r#"{"code":0,"data":{"title":"Never Gonna Give You Up","desc":"-","pic":"http://i1.hdslb.com/bfs/archive/cover.jpg","owner":{"name":"索尼音乐中国"}}}"#
            .as_bytes();
        let bili_preview = parse_bilibili_api_json(&bili_url, bili_json).expect("bili api");
        assert_eq!(bili_preview.provider, "bilibili");
        assert_eq!(
            bili_preview.title.as_deref(),
            Some("Never Gonna Give You Up")
        );
        assert_eq!(
            bili_preview.description.as_deref(),
            Some("UP主：索尼音乐中国")
        );
        assert!(
            bili_preview
                .image_path
                .as_deref()
                .unwrap()
                .contains("https%3A%2F%2Fi1.hdslb.com")
        );

        let yt_url = reqwest::Url::parse("https://youtu.be/dQw4w9WgXcQ").unwrap();
        assert!(is_youtube_watch_or_short(&yt_url));
        let yt_json = br#"{"title":"Official Video","author_name":"Rick Astley","provider_name":"YouTube","thumbnail_url":"https://i.ytimg.com/vi/dQw4w9WgXcQ/hqdefault.jpg"}"#;
        let yt_preview =
            parse_oembed_json(&yt_url, yt_json, Some("youtube"), Some("YouTube")).expect("yt");
        assert_eq!(yt_preview.provider, "youtube");
        assert_eq!(yt_preview.title.as_deref(), Some("Official Video"));
        assert_eq!(yt_preview.description.as_deref(), Some("Rick Astley"));
        assert!(yt_preview.image_path.is_some());
    }

    #[test]
    fn extracts_meta_refresh_redirect_and_enforces_ssrf_bounds() {
        let baidu = reqwest::Url::parse("https://www.baidu.com/").unwrap();
        let baidu_html = r#"<html><head><script>location.replace("http://www.baidu.com/");</script></head><body><noscript><meta http-equiv="refresh" content="0;url=http://www.baidu.com/"></noscript></body></html>"#;
        let markup = strip_script_and_style_blocks(&strip_html_comments(baidu_html));
        assert_eq!(
            extract_meta_refresh_url(&baidu, &markup)
                .as_ref()
                .map(|u| u.as_str()),
            Some("http://www.baidu.com/")
        );

        let relative_html = r#"<html><head><meta http-equiv="REFRESH" content="1; URL='/articles/42'"></head></html>"#;
        assert_eq!(
            extract_meta_refresh_url(&baidu, relative_html)
                .as_ref()
                .map(|u| u.as_str()),
            Some("https://www.baidu.com/articles/42")
        );

        // Slow refresh (>5s), self-redirect, and SSRF loopback target must be ignored.
        let slow_html = r#"<meta http-equiv="refresh" content="30;url=https://example.com/">"#;
        assert!(extract_meta_refresh_url(&baidu, slow_html).is_none());
        let ssrf_html = r#"<meta http-equiv="refresh" content="0;url=http://127.0.0.1/admin">"#;
        assert!(extract_meta_refresh_url(&baidu, ssrf_html).is_none());
        let self_html = r#"<meta http-equiv="refresh" content="0;url=https://www.baidu.com/">"#;
        assert!(extract_meta_refresh_url(&baidu, self_html).is_none());
    }

    #[test]
    fn script_and_style_blocks_never_poison_head_or_metadata_and_skips_svg_og_image() {
        let url = reqwest::Url::parse("https://example.com/post").unwrap();
        let prefix_inside_script =
            br#"<html><head><script>const x = "</head><meta property='og:title' content='FAKE'>";</script>"#;
        assert!(
            !has_head_end_outside_script_style(prefix_inside_script),
            "script literal </head> must not trigger early-stop"
        );

        let full_html = r#"<html><head>
            <script>const decoy = "</head><title>Fake Title</title><meta property='og:title' content='Decoy' />";</script>
            <style>.x::after { content: "<meta property='og:description' content='CSS Decoy'>"; }</style>
            <meta property="og:title" content="Real Article Title" />
            <meta property="og:description" content="Real Summary" />
            <meta property="og:image" content="/brand/logo.svg" />
            <meta name="twitter:image" content="/assets/card.png" />
        </head><body><h1>Body H1</h1></body></html>"#;
        assert!(has_head_end_outside_script_style(full_html.as_bytes()));

        let parsed = parse_html_metadata(&url, full_html).expect("real preview");
        assert_eq!(parsed.title.as_deref(), Some("Real Article Title"));
        assert_eq!(parsed.description.as_deref(), Some("Real Summary"));
        assert!(
            parsed
                .image_path
                .as_deref()
                .unwrap()
                .contains("assets%2Fcard.png"),
            "expected .svg og:image to fall through to raster twitter:image"
        );

        // Newly observed interstitial titles are rejected when lacking description/image.
        let weibo_visitor =
            r#"<html><head><title>Sina Visitor System</title></head><body></body></html>"#;
        assert!(parse_html_metadata(&url, weibo_visitor).is_none());
        let waf_cn = r#"<html><head><title>正在进行安全检测...</title></head><body></body></html>"#;
        assert!(parse_html_metadata(&url, waf_cn).is_none());
    }

    #[test]
    fn parses_reddit_stackexchange_npm_crates_and_soundcloud_payloads() {
        let reddit_url =
            reqwest::Url::parse("https://www.reddit.com/r/rust/comments/1b0p5q9/example/").unwrap();
        assert!(is_reddit_post_url(&reddit_url));
        let reddit_json =
            br#"{"author_name":"tyns17","provider_name":"reddit","title":"Async Rust tips"}"#;
        let reddit_preview = parse_reddit_oembed_json(&reddit_url, reddit_json).expect("reddit");
        assert_eq!(reddit_preview.provider, "reddit");
        assert_eq!(reddit_preview.title.as_deref(), Some("Async Rust tips"));
        assert_eq!(
            reddit_preview.description.as_deref(),
            Some("r/rust · u/tyns17")
        );

        let so_url = reqwest::Url::parse(
            "https://stackoverflow.com/questions/11227809/why-is-sorted-faster",
        )
        .unwrap();
        assert_eq!(
            extract_stackexchange_question(&so_url),
            Some((
                "stackoverflow".to_string(),
                "11227809".to_string(),
                "Stack Overflow"
            ))
        );
        let so_json = br#"{"items":[{"title":"Why is processing a sorted array faster &amp; cleaner?","tags":["java","c++","performance"],"score":27548,"answer_count":25}]}"#;
        let so_preview = parse_stackexchange_json(&so_url, so_json, "Stack Overflow").expect("so");
        assert_eq!(so_preview.provider, "stackoverflow");
        assert_eq!(
            so_preview.title.as_deref(),
            Some("Why is processing a sorted array faster & cleaner?")
        );
        assert!(so_preview.description.as_deref().unwrap().contains("27548"));

        let npm_url = reqwest::Url::parse("https://www.npmjs.com/package/@types/node").unwrap();
        assert_eq!(
            extract_npm_package(&npm_url).as_deref(),
            Some("@types/node")
        );
        let npm_json = br#"{"name":"@types/node","version":"22.10.0","description":"TypeScript definitions for node"}"#;
        let npm_preview = parse_npm_registry_json(&npm_url, npm_json).expect("npm");
        assert_eq!(npm_preview.provider, "npm");
        assert_eq!(npm_preview.title.as_deref(), Some("@types/node v22.10.0"));
        assert_eq!(
            npm_preview.description.as_deref(),
            Some("TypeScript definitions for node")
        );

        let crates_url = reqwest::Url::parse("https://crates.io/crates/tokio").unwrap();
        assert_eq!(
            extract_crates_io_name(&crates_url).as_deref(),
            Some("tokio")
        );
        let crates_json = br#"{"crate":{"name":"tokio","max_version":"1.44.0","description":"An event-driven async runtime for Rust."}}"#;
        let crates_preview = parse_crates_io_json(&crates_url, crates_json).expect("crates");
        assert_eq!(crates_preview.provider, "crates");
        assert_eq!(crates_preview.title.as_deref(), Some("tokio v1.44.0"));
        assert!(
            crates_preview
                .image_path
                .as_deref()
                .unwrap()
                .contains("static.crates.io")
        );

        let sc_url = reqwest::Url::parse("https://soundcloud.com/forss/flickermood").unwrap();
        assert!(is_soundcloud_track_url(&sc_url));
        let sc_json = br#"{"title":"Flickermood","author_name":"Forss","description":"From <b>Soulhack</b>","thumbnail_url":"https://i1.sndcdn.com/artworks-1.jpg"}"#;
        let sc_preview =
            parse_oembed_json(&sc_url, sc_json, Some("soundcloud"), Some("SoundCloud"))
                .expect("soundcloud");
        assert_eq!(sc_preview.provider, "soundcloud");
        assert_eq!(
            sc_preview.description.as_deref(),
            Some("Forss · From Soulhack")
        );
    }

    #[tokio::test]
    async fn single_flight_deduplicates_concurrent_lookups_and_recovers_on_cancel() {
        let cache = std::sync::Arc::new(LinkPreviewCache::default());
        let key = "https://example.com/shared-article";

        // 1. Leader cancellation wakes waiter cleanly so it can take over.
        let leader = match cache.begin_preview(key) {
            PreviewFlight::Leader(g) => g,
            _ => panic!("expected leader"),
        };
        let mut waiter = match cache.begin_preview(key) {
            PreviewFlight::Wait(rx) => rx,
            _ => panic!("expected waiter"),
        };
        drop(leader);
        assert!(
            waiter.changed().await.is_err(),
            "dropping unfinished leader must notify waiters"
        );

        // 2. Active leader publishes once and wakes all concurrent waiters with the result.
        let leader2 = match cache.begin_preview(key) {
            PreviewFlight::Leader(g) => g,
            _ => panic!("expected second leader after cancel"),
        };
        let mut rx_a = match cache.begin_preview(key) {
            PreviewFlight::Wait(rx) => rx,
            _ => panic!("expected waiter A"),
        };
        let mut rx_b = match cache.begin_preview(key) {
            PreviewFlight::Wait(rx) => rx,
            _ => panic!("expected waiter B"),
        };
        let expected = LinkPreviewDto {
            url: key.to_string(),
            host: "example.com".to_string(),
            provider: "web".to_string(),
            site_name: Some("Example".to_string()),
            title: Some("Coalesced Title".to_string()),
            description: None,
            image_path: None,
            image_kind: None,
            avatar_path: None,
            theme_color: None,
        };
        leader2.complete(Some(expected.clone()));
        assert_eq!(
            rx_a.borrow_and_update().clone(),
            Some(FlightOutcome::Cached(Some(expected.clone())))
        );
        assert_eq!(
            rx_b.borrow_and_update().clone(),
            Some(FlightOutcome::Cached(Some(expected.clone())))
        );
        assert!(matches!(
            cache.begin_preview(key),
            PreviewFlight::Hit(Some(_))
        ));

        // 3. Verified page origin is recorded for hotlink-protected CDN Referer fallback.
        let img_url = "https://img1.doubanio.com/view/subject/l/public/s1070959.jpg";
        cache.remember_image_origin(img_url.to_string(), "https://book.douban.com/".to_string());
        assert_eq!(
            cache.get_image_origin(img_url).as_deref(),
            Some("https://book.douban.com/")
        );
    }

    #[tokio::test]
    async fn real_reqwest_decompresses_gzip_and_early_stops_huge_wechat_head() {
        use axum::{Router, http::HeaderMap, routing::get};

        // Pre-compressed gzip payload of a Chinese GBK HTML page (testing real
        // reqwest gzip feature + encoding_rs GBK decoding end-to-end).
        let gbk_html = r#"<html><head><meta charset="gbk"><title>中文压缩页面测试</title><meta name="description" content="开启 gzip 后不再乱码"></head><body>hello</body></html>"#;
        let (gbk_bytes, _, _) = encoding_rs::GBK.encode(gbk_html);
        // Valid minimal gzip wrapper built via simple stored deflate block (RFC 1952 + RFC 1951)
        // so we don't need extra dev-dependencies.
        let gzipped = gzip_stored_bytes(&gbk_bytes);

        let huge_wechat = format!(
            r#"<!doctype html><html><head>
            <meta property="og:title" content="杭州7个人，没有办公室，靠一款健康 App 做到了年收入上千万元" />
            <meta property="og:image" content="https://mmbiz.qpic.cn/mmbiz_jpg/abc/0?wx_fmt=jpeg" />
            <meta property="og:description" content="杭州有一个只有7个人的创业团队，做了一款叫 Grow 的健康 App。" />
            <meta property="og:site_name" content="微信公众平台" />
            <style>{}</style></head><body>body</body></html>"#,
            "/* pad */".repeat(60_000)
        );

        let gzip_body = gzipped.clone();
        let wx_body = huge_wechat.clone();
        let router = Router::new()
            .route(
                "/gzip-gbk",
                get(move || {
                    let body = gzip_body.clone();
                    async move {
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            "text/html; charset=gbk".parse().unwrap(),
                        );
                        headers.insert(
                            axum::http::header::CONTENT_ENCODING,
                            "gzip".parse().unwrap(),
                        );
                        (headers, body)
                    }
                }),
            )
            .route(
                "/wechat-huge",
                get(move || {
                    let body = wx_body.clone();
                    async move {
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            "text/html; charset=utf-8".parse().unwrap(),
                        );
                        (headers, body)
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .no_proxy()
            .build()
            .unwrap();

        // 1. Gzip + GBK page decompresses cleanly via reqwest and decodes to crisp UTF-8.
        let resp = client
            .get(format!("http://{addr}/gzip-gbk"))
            .send()
            .await
            .unwrap();
        let ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let raw = resp.bytes().await.unwrap();
        let decoded = decode_html_bytes(&raw, &ct);
        let fake_public = reqwest::Url::parse("https://news.163.com/gzip-gbk").unwrap();
        let parsed = parse_html_metadata(&fake_public, &decoded).expect("gzip+gbk preview");
        assert_eq!(parsed.title.as_deref(), Some("中文压缩页面测试"));
        assert_eq!(parsed.description.as_deref(), Some("开启 gzip 后不再乱码"));

        // 2. Huge 540 KB WeChat head triggers early-stop streaming once >= 64 KB + core OG tags arrive.
        let resp_wx = client
            .get(format!("http://{addr}/wechat-huge"))
            .send()
            .await
            .unwrap();
        let mut buf = Vec::new();
        let mut stream = resp_wx.bytes_stream();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk.unwrap());
            if should_stop_reading_html(&buf) {
                break;
            }
        }
        assert!(
            buf.len() < huge_wechat.len(),
            "expected early-stop before full {} bytes, got {}",
            huge_wechat.len(),
            buf.len()
        );
        let wx_html = decode_html_bytes(&buf, "text/html; charset=utf-8");
        let wx_url = reqwest::Url::parse("https://mp.weixin.qq.com/s/test").unwrap();
        let wx_preview = parse_html_metadata(&wx_url, &wx_html).expect("wechat early-stop preview");
        assert_eq!(wx_preview.provider, "wechat");
        assert_eq!(
            wx_preview.title.as_deref(),
            Some("杭州7个人，没有办公室，靠一款健康 App 做到了年收入上千万元")
        );
        server.abort();
    }

    #[test]
    fn incremental_html_stop_scanner_handles_tiny_chunks_and_split_tokens_linearly() {
        // Adversarial 512 KiB unclosed comment fed in 8-byte chunks must stay O(N)
        // and never falsely trigger early stop.
        let mut scanner = HtmlStopScanner::default();
        let mut buf = Vec::with_capacity(MAX_HTML_BYTES);
        buf.extend_from_slice(b"<html><head><!--");
        let chunk = [b'x'; 8];
        while buf.len() + chunk.len() <= MAX_HTML_BYTES {
            buf.extend_from_slice(&chunk);
            assert!(!scanner.should_stop_streaming(&buf));
        }

        // Split `</head>` across a stride boundary must still be detected cleanly.
        let mut split_scanner = HtmlStopScanner::default();
        let mut split_buf = vec![b'a'; HTML_STOP_SCAN_STRIDE - 3];
        split_buf.extend_from_slice(b"</he");
        assert!(!split_scanner.should_stop_streaming(&split_buf));
        split_buf.extend_from_slice(b"ad>");
        split_buf.extend_from_slice(&vec![b'b'; HTML_STOP_SCAN_STRIDE]);
        assert!(split_scanner.should_stop_streaming(&split_buf));

        // Real `</head>` after closed `<script>` containing `"</head>"` literal.
        let mut script_scanner = HtmlStopScanner::default();
        let mut html = b"<html><head><script>var s='</head>';</script>".to_vec();
        html.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE]);
        assert!(!script_scanner.should_stop_streaming(&html));
        html.extend_from_slice(b"</head>");
        html.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE]);
        assert!(script_scanner.should_stop_streaming(&html));
    }

    fn gzip_stored_bytes(data: &[u8]) -> Vec<u8> {
        assert!(data.len() <= u16::MAX as usize);
        let mut out = Vec::with_capacity(data.len() + 23);
        // RFC 1952 gzip header
        out.extend_from_slice(&[0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff]);
        // RFC 1951 final stored deflate block
        let len = data.len() as u16;
        let nlen = !len;
        out.push(0x01);
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&nlen.to_le_bytes());
        out.extend_from_slice(data);
        // CRC-32 (IEEE) + ISIZE
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        crc = !crc;
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out
    }

    #[test]
    fn unfurl_stop_scanner_reads_past_head_when_og_missing_and_stops_when_complete() {
        // 1. Fast path: `</head>` with complete OG tags stops immediately.
        let mut fast = HtmlStopScanner::default();
        let mut fast_buf = br#"<html><head><meta property="og:title" content="Fast" /><meta property="og:image" content="https://example.com/a.png" /></head>"#.to_vec();
        fast_buf.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE]);
        assert!(
            fast.should_stop_unfurl_streaming(&fast_buf),
            "complete OG in <head> must trigger immediate early stop after </head>"
        );

        // 2. Body fallback path: `</head>` WITHOUT OG tags keeps reading past `</head>`
        // so WeChat body script vars / Next.js streaming metadata / body JSON-LD are captured.
        let mut body_scan = HtmlStopScanner::default();
        let mut buf = b"<html><head><title></title></head><body>".to_vec();
        buf.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE * 2]);
        assert!(
            !body_scan.should_stop_unfurl_streaming(&buf),
            "empty <head> must continue reading into <body> for script/JSON-LD fallbacks"
        );
        buf.extend_from_slice(
            br#"<script>var msg_title = "Body WeChat Title"; var msg_cdn_url = "https://mmbiz.qpic.cn/a.jpg";</script>"#,
        );
        buf.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE]);
        assert!(
            body_scan.should_stop_unfurl_streaming(&buf),
            "finding msg_title + msg_cdn_url in body should stop early cleanly"
        );

        // 3. Body scan is strictly capped at BODY_FALLBACK_SCAN_BYTES past </head>.
        let mut cap_scan = HtmlStopScanner::default();
        let mut cap_buf = b"<html><head><title>Plain</title></head><body>".to_vec();
        cap_buf.extend_from_slice(&vec![
            b'x';
            BODY_FALLBACK_SCAN_BYTES + HTML_STOP_SCAN_STRIDE
        ]);
        assert!(
            cap_scan.should_stop_unfurl_streaming(&cap_buf),
            "body fallback scan must stop once BODY_FALLBACK_SCAN_BYTES past </head> is reached"
        );
    }

    #[test]
    fn parses_wikipedia_github_bilibili_aid_arxiv_direct_image_apple_icon_and_providers() {
        // Wikipedia REST summary extraction & JSON parsing (ZH + EN)
        let zh_wiki = reqwest::Url::parse("https://zh.wikipedia.org/wiki/量子计算").unwrap();
        let (lang, title) = extract_wikipedia_article(&zh_wiki).expect("zh wiki article");
        assert_eq!(lang, "zh");
        assert!(!title.is_empty());
        let wiki_json = r#"{"title":"量子计算","extract":"量子计算是一种遵循量子力学规律调控量子信息单元进行计算的新型计算模式。","thumbnail":{"source":"https://upload.wikimedia.org/wikipedia/commons/thumb/a.png"}}"#.as_bytes();
        let wiki_dto = parse_wikipedia_summary_json(&zh_wiki, &lang, wiki_json).expect("wiki dto");
        assert_eq!(wiki_dto.provider, "wikipedia");
        assert_eq!(wiki_dto.site_name.as_deref(), Some("维基百科"));
        assert_eq!(wiki_dto.title.as_deref(), Some("量子计算"));
        assert!(wiki_dto.image_path.is_some());

        let special_wiki =
            reqwest::Url::parse("https://en.wikipedia.org/wiki/Special:Search").unwrap();
        assert!(extract_wikipedia_article(&special_wiki).is_none());

        // GitHub repo API fallback extractor & JSON parser
        let gh_url = reqwest::Url::parse("https://github.com/longbridge/nsh.git").unwrap();
        assert_eq!(
            extract_github_repo(&gh_url),
            Some(("longbridge".to_string(), "nsh".to_string()))
        );
        assert!(
            extract_github_repo(
                &reqwest::Url::parse("https://github.com/settings/profile").unwrap()
            )
            .is_none()
        );
        assert!(
            extract_github_repo(
                &reqwest::Url::parse("https://github.com/longbridge/nsh/issues/1").unwrap()
            )
            .is_none()
        );
        let gh_json = br#"{"full_name":"longbridge/nsh","description":"Pure Rust UI engine","stargazers_count":4200,"language":"Rust"}"#;
        let gh_dto = parse_github_repo_json(&gh_url, gh_json).expect("gh fallback");
        assert_eq!(gh_dto.provider, "github");
        assert_eq!(gh_dto.title.as_deref(), Some("longbridge/nsh"));
        assert!(gh_dto.description.as_deref().unwrap().contains("4200"));
        assert!(
            gh_dto
                .image_path
                .as_deref()
                .unwrap()
                .contains("opengraph.githubassets.com")
        );

        // Bilibili av{id} support alongside BV{id}
        let bili_av = reqwest::Url::parse("https://www.bilibili.com/video/av170001/").unwrap();
        assert_eq!(
            extract_bilibili_video_id(&bili_av),
            Some(BilibiliVideoId::Aid(170001))
        );

        // arXiv PDF -> /abs/ rewrite
        let arxiv_pdf = reqwest::Url::parse("https://arxiv.org/pdf/2301.00001.pdf").unwrap();
        assert_eq!(
            rewrite_arxiv_pdf_url(&arxiv_pdf)
                .as_ref()
                .map(|u| u.as_str()),
            Some("https://arxiv.org/abs/2301.00001")
        );

        // Direct raster image URL preview (and SVG rejection)
        let png_url =
            reqwest::Url::parse("https://cdn.example.com/shots/architecture.png").unwrap();
        let img_dto =
            build_direct_image_preview(&png_url, "image/png").expect("direct image preview");
        assert_eq!(img_dto.title.as_deref(), Some("architecture.png"));
        assert!(
            img_dto
                .image_path
                .as_deref()
                .unwrap()
                .contains("architecture.png")
        );
        assert!(build_direct_image_preview(&png_url, "image/svg+xml").is_none());

        // meta name="title" + dc.description + apple-touch-icon lowest-priority fallback
        let icon_url = reqwest::Url::parse("https://docs.example.com/guide").unwrap();
        let icon_html = r#"<html><head>
            <meta name="title" content="Guide Meta Title" />
            <meta name="dc.description" content="Dublin Core summary." />
            <link rel="apple-touch-icon" sizes="180x180" href="/apple-touch-icon.png" />
        </head><body></body></html>"#;
        let icon_dto =
            parse_html_metadata(&icon_url, icon_html).expect("apple-touch-icon fallback");
        assert_eq!(icon_dto.title.as_deref(), Some("Guide Meta Title"));
        assert_eq!(
            icon_dto.description.as_deref(),
            Some("Dublin Core summary.")
        );
        assert!(
            icon_dto
                .image_path
                .as_deref()
                .unwrap()
                .contains("apple-touch-icon.png")
        );

        // Chinese redirect interstitial title is rejected so meta-refresh is followed
        let cn_redir = r#"<html><head><title>正在跳转...</title></head><body></body></html>"#;
        assert!(parse_html_metadata(&icon_url, cn_redir).is_none());

        // Expanded modern provider detection
        for (host, expected) in [
            ("team.larkoffice.com", "feishu"),
            ("v.douyin.com", "douyin"),
            ("www.tiktok.com", "tiktok"),
            ("blog.csdn.net", "csdn"),
            ("www.cnblogs.com", "cnblogs"),
            ("sspai.com", "sspai"),
            ("www.v2ex.com", "v2ex"),
            ("huggingface.co", "huggingface"),
            ("arxiv.org", "arxiv"),
            ("vercel.com", "vercel"),
            ("developer.apple.com", "apple"),
            ("item.taobao.com", "taobao"),
            ("item.jd.com", "jd"),
        ] {
            assert_eq!(
                detect_provider(host),
                expected,
                "provider mismatch for {host}"
            );
        }
    }

    #[tokio::test]
    async fn https_upgrade_normalizes_port_80_and_body_script_streams_with_honest_ua() {
        use axum::{Router, routing::get};

        // Explicit `:80` on HTTP image URLs must upgrade to default HTTPS port (443), never `:80`.
        let http_explicit_80 = reqwest::Url::parse("http://example.com:80/a.png?v=1").unwrap();
        let upgraded = upgrade_http_to_https_url(&http_explicit_80).expect("https upgrade");
        assert_eq!(upgraded.as_str(), "https://example.com/a.png?v=1");
        assert_eq!(upgraded.port(), None);
        assert!(
            upgrade_http_to_https_url(&reqwest::Url::parse("https://example.com/a.png").unwrap())
                .is_none()
        );
        assert!(!is_html_like_content_type("application/pdf"));
        assert!(!is_html_like_content_type("application/json"));
        assert!(is_html_like_content_type("text/html; charset=utf-8"));

        let router = Router::new().route(
            "/wechat-body",
            get(|| async move {
                let pad = " ".repeat(12 * 1024);
                format!(
                    r#"<html><head><title></title></head><body>{pad}<script>var msg_title = "正文延迟标题"; var msg_desc = "正文延迟摘要"; var msg_cdn_url = "https://mmbiz.qpic.cn/mmbiz_jpg/body/0";</script></body></html>"#
                )
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .no_proxy()
            .build()
            .unwrap();

        // WeChat body script after empty </head> is captured by should_stop_unfurl_streaming
        // using honest bot USER_AGENT (no browser UA spoofing).
        let r_wx = client
            .get(format!("http://{addr}/wechat-body"))
            .send()
            .await
            .unwrap();
        let mut buf = Vec::new();
        let mut scanner = HtmlStopScanner::default();
        let mut stream = r_wx.bytes_stream();
        while let Some(chunk) = stream.next().await {
            buf.extend_from_slice(&chunk.unwrap());
            if scanner.should_stop_unfurl_streaming(&buf) {
                break;
            }
        }
        let wx_html = decode_html_bytes(&buf, "text/html; charset=utf-8");
        let wx_url = reqwest::Url::parse("https://mp.weixin.qq.com/s/body-test").unwrap();
        let wx_dto = parse_html_metadata(&wx_url, &wx_html).expect("wechat body script preview");
        assert_eq!(wx_dto.title.as_deref(), Some("正文延迟标题"));
        assert_eq!(wx_dto.description.as_deref(), Some("正文延迟摘要"));
        assert!(wx_dto.image_path.is_some());

        server.abort();
    }

    #[test]
    fn x_rich_media_parsers_content_image_fallback_and_scanner_image_continuation() {
        // 1. X / Twitter status ID extraction across x.com, twitter.com, fxtwitter, vxtwitter
        for raw in [
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46",
            "https://mobile.twitter.com/jack/status/20",
            "https://fxtwitter.com/karpathy/status/1899001122",
            "https://vxtwitter.com/i/status/1899001122",
        ] {
            let u = reqwest::Url::parse(raw).unwrap();
            assert!(
                extract_x_status_id(&u).is_some(),
                "expected tweet id for {raw}"
            );
            assert_eq!(detect_provider(u.host_str().unwrap()), "x");
        }
        assert!(twitter_syndication_token("2135183356396732534").is_some());

        // 2. Twitter Syndication JSON extracts photo + strips trailing t.co / pic.twitter.com
        let x_url = reqwest::Url::parse(
            "https://x.com/survivors492814/status/2135183356396732534?a=eKh-P6qCWRQ7HTPsNJE&s=46",
        )
        .unwrap();
        let synd_json = r#"{
            "text": "Opus 5.6 做了冲浪游戏！ https://t.co/abc123 pic.twitter.com/xyz789",
            "user": { "name": "高松灯", "screen_name": "survivors492814" },
            "photos": [{ "url": "https://pbs.twimg.com/media/G12345.jpg", "width": 1200, "height": 675 }]
        }"#
        .as_bytes();
        let synd_preview =
            parse_x_syndication_json(&x_url, synd_json).expect("syndication preview");
        assert_eq!(synd_preview.provider, "x");
        assert_eq!(
            synd_preview.description.as_deref(),
            Some("Opus 5.6 做了冲浪游戏！")
        );
        assert!(
            synd_preview
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("pbs.twimg.com") && p.contains("G12345.jpg")),
            "expected proxied pbs.twimg.com photo, got {:?}",
            synd_preview.image_path
        );

        // 3. FxTwitter JSON extracts video thumbnail_url & X Article cover cleanly
        let fx_video_json = r#"{
            "code": 200,
            "tweet": {
                "text": "浏览器大浪冲浪演示",
                "author": { "name": "高松灯", "screen_name": "survivors492814" },
                "media": {
                    "videos": [{
                        "thumbnail_url": "https://pbs.twimg.com/ext_tw_video_thumb/999/pu/img/frame.jpg",
                        "width": 1280,
                        "height": 720
                    }]
                }
            }
        }"#
        .as_bytes();
        let fx_preview = parse_x_fxtwitter_json(&x_url, fx_video_json).expect("fxtwitter preview");
        assert!(
            fx_preview
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("ext_tw_video_thumb")),
            "expected proxied video poster, got {:?}",
            fx_preview.image_path
        );

        // 4. oEmbed fallback also strips ugly `pic.twitter.com/...` suffix
        let oembed_json = r#"{"author_name":"高松灯","html":"<blockquote class=\"twitter-tweet\"><p>纯手写冲浪游戏！ pic.twitter.com/abc123</p></blockquote>"}"#.as_bytes();
        let oe = parse_x_oembed_json(&x_url, oembed_json).expect("x oembed");
        assert_eq!(oe.description.as_deref(), Some("纯手写冲浪游戏！"));

        // 5. HtmlStopScanner continues past </head> when <head> lacks an image (even if og:description exists)
        let mut scanner = HtmlStopScanner::default();
        let mut head_no_img = br#"<html><head><meta property="og:title" content="Blog" /><meta property="og:description" content="Desc" /></head><body>"#.to_vec();
        head_no_img.extend_from_slice(&vec![b' '; HTML_STOP_SCAN_STRIDE]);
        assert!(
            !scanner.should_stop_unfurl_streaming(&head_no_img),
            "<head> without og:image or twitter:image must continue streaming body for hero image / JSON-LD"
        );

        // 6. General HTML without og:image falls back to first real content <img> (skipping avatars/icons)
        let blog_url = reqwest::Url::parse("https://blog.example.com/posts/surf").unwrap();
        let blog_html = r#"<html><head><title>Surf Engine</title><meta name="description" content="Pure JS surf" /></head>
            <body>
                <img class="author-avatar" src="/images/avatar.png" width="32" height="32" />
                <img src="/images/pixel.gif" width="1" height="1" />
                <article><img data-src="https://cdn.example.com/hero-wave.jpg" width="1200" height="630" /></article>
            </body></html>"#;
        let blog_preview = parse_html_metadata(&blog_url, blog_html).expect("blog preview");
        assert!(
            blog_preview
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("hero-wave.jpg")),
            "expected first real content <img> fallback, got {:?}",
            blog_preview.image_path
        );

        // 7. WeChat fallback captures `cdn_url_235_1` with `\x2f` / `\x3a` escapes
        let wx_url = reqwest::Url::parse("https://mp.weixin.qq.com/s/test123").unwrap();
        let wx_html = r#"<html><head><title></title></head><body><script>
            var msg_title = "微信文章标题";
            var cdn_url_235_1 = "https\x3a\x2f\x2fmmbiz.qpic.cn\x2fmmbiz_jpg\x2fcover.jpg";
        </script></body></html>"#;
        let wx_preview = parse_html_metadata(&wx_url, wx_html).expect("wechat preview");
        assert!(
            wx_preview
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("mmbiz.qpic.cn") && p.contains("cover.jpg")),
            "expected WeChat cdn_url_235_1 cover, got {:?}",
            wx_preview.image_path
        );
    }

    #[test]
    fn fxtwitter_is_gated_to_explicit_hosts_and_enforces_twitter_media_allowlist() {
        let plain_synd = LinkPreviewDto {
            url: "https://x.com/jack/status/20".to_string(),
            host: "x.com".to_string(),
            provider: "x".to_string(),
            site_name: Some("X".to_string()),
            title: Some("jack on X: \"just setting up my twttr\"".to_string()),
            description: Some("just setting up my twttr".to_string()),
            image_path: None,
            image_kind: None,
            avatar_path: None,
            theme_color: None,
        };
        let rich_synd = LinkPreviewDto {
            image_path: Some(
                "/v1/links/image?url=https%3A%2F%2Fpbs.twimg.com%2Fmedia%2Fa.jpg".to_string(),
            ),
            ..plain_synd.clone()
        };

        // Regular x.com / twitter.com URLs must NEVER query unofficial api.fxtwitter.com.
        for official in [
            "https://x.com/jack/status/20",
            "https://www.x.com/jack/status/20",
            "https://mobile.x.com/jack/status/20",
            "https://twitter.com/jack/status/20",
            "https://www.twitter.com/jack/status/20",
            "https://mobile.twitter.com/jack/status/20",
            "https://fxtwitter.com.evil.example/jack/status/20",
        ] {
            let u = reqwest::Url::parse(official).unwrap();
            assert!(!is_explicit_fxtwitter_host(&u), "must reject {official}");
            assert!(
                !should_query_fxtwitter(&u, None),
                "must not leak {official} on synd failure"
            );
            assert!(
                !should_query_fxtwitter(&u, Some(&plain_synd)),
                "must not leak {official} on plain-text synd"
            );
            assert!(!should_query_fxtwitter(&u, Some(&rich_synd)));
        }

        // Explicit fxtwitter / fixupx / vxtwitter / fixvx URLs allow api.fxtwitter.com only when needed.
        for explicit in [
            "https://fxtwitter.com/jack/status/20",
            "https://www.fxtwitter.com/jack/status/20",
            "https://fixupx.com/jack/status/20",
            "https://www.fixupx.com/jack/status/20",
            "https://vxtwitter.com/jack/status/20",
            "https://mobile.vxtwitter.com/jack/status/20",
            "https://fixvx.com/jack/status/20",
        ] {
            let u = reqwest::Url::parse(explicit).unwrap();
            assert!(is_explicit_fxtwitter_host(&u), "must allow {explicit}");
            assert!(should_query_fxtwitter(&u, None));
            assert!(should_query_fxtwitter(&u, Some(&plain_synd)));
            assert!(
                !should_query_fxtwitter(&u, Some(&rich_synd)),
                "must skip extra fxtwitter request when syndication already returned media"
            );
        }

        // FxTwitter parser rejects arbitrary/non-Twitter media hosts and .mp4 videos.
        let fx_url =
            reqwest::Url::parse("https://fxtwitter.com/karpathy/status/1899001122").unwrap();
        let hostile_media_json = r#"{
            "tweet": {
                "text": "Hostile third-party image injection",
                "author": { "name": "Demo" },
                "media": {
                    "photos": [{ "url": "https://evil.example/track.jpg" }],
                    "all": [
                        { "type": "video", "url": "https://video.twimg.com/ext_tw_video/1/vid/720x1280/clip.mp4?tag=12" },
                        { "type": "photo", "url": "https://pbs.twimg.com.evil.example/fake.jpg" }
                    ],
                    "mosaic": { "formats": { "webp": "https://mosaic.fxtwitter.com/webp/1/a/b" } }
                }
            }
        }"#
        .as_bytes();
        let parsed_hostile =
            parse_x_fxtwitter_json(&fx_url, hostile_media_json).expect("text preview still parsed");
        assert_eq!(parsed_hostile.host, "fxtwitter.com");
        assert!(
            parsed_hostile.image_path.is_none(),
            "non-Twitter hosts and .mp4 URLs must be rejected, got {:?}",
            parsed_hostile.image_path
        );

        // Video item in media.all without thumbnail_url must not shadow a later official photo.
        let video_then_photo_json = r#"{
            "tweet": {
                "text": "Mixed media tweet",
                "author": { "name": "Demo" },
                "media": {
                    "all": [
                        { "type": "video", "url": "https://video.twimg.com/ext_tw_video/1/vid/clip.mp4" },
                        { "type": "photo", "url": "https://pbs.twimg.com/media/ValidPhoto.jpg" }
                    ]
                }
            }
        }"#
        .as_bytes();
        let parsed_mixed =
            parse_x_fxtwitter_json(&fx_url, video_then_photo_json).expect("mixed preview");
        assert!(
            parsed_mixed
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("pbs.twimg.com") && p.contains("ValidPhoto.jpg")),
            "expected fallback past .mp4 to ValidPhoto.jpg, got {:?}",
            parsed_mixed.image_path
        );

        // Video-only media.all with only a .mp4 url produces no image_path.
        let mp4_only_json = r#"{
            "tweet": {
                "text": "MP4 only",
                "author": { "name": "Demo" },
                "media": {
                    "all": [
                        { "type": "video", "url": "https://video.twimg.com/ext_tw_video/1/vid/clip.mp4?tag=12" }
                    ]
                }
            }
        }"#
        .as_bytes();
        let parsed_mp4 = parse_x_fxtwitter_json(&fx_url, mp4_only_json).expect("mp4 text preview");
        assert!(parsed_mp4.image_path.is_none());
    }

    #[test]
    fn extract_first_content_image_handles_lazy_data_src_and_rejects_zero_pixels() {
        let base = reqwest::Url::parse("https://blog.example.com/articles/lazy").unwrap();

        // `src="data:..."` must not shadow `data-src`
        let lazy_data_uri = r#"<html><body>
            <img src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" data-src="https://cdn.example.com/lazy-hero.jpg" width="800" height="450" />
        </body></html>"#;
        let found = extract_first_content_image(&base, lazy_data_uri).expect("lazy data-src");
        assert!(found.contains("lazy-hero.jpg"), "got {found}");

        // Case-insensitive `DATA:` and empty `src=""` must fall through to `data-original` / `data-lazy-src`
        let uppercase_data = r#"<html><body>
            <img src="DATA:image/svg+xml,<svg/>" data-original="https://cdn.example.com/orig-cover.png" />
        </body></html>"#;
        let found_orig = extract_first_content_image(&base, uppercase_data).expect("data-original");
        assert!(found_orig.contains("orig-cover.png"), "got {found_orig}");

        let empty_src = r#"<html><body>
            <img src="" data-src="   " data-lazy-src="https://cdn.example.com/lazy-cover.webp" />
        </body></html>"#;
        let found_lazy = extract_first_content_image(&base, empty_src).expect("data-lazy-src");
        assert!(found_lazy.contains("lazy-cover.webp"), "got {found_lazy}");

        // `0x0` and `0px` tracking pixels must be rejected
        let zero_pixels = r#"<html><body>
            <img src="https://cdn.example.com/track-zero.png" width="0" height="0" />
            <img src="https://cdn.example.com/track-zero-px.png" width="0px" height="200" />
            <img src="https://cdn.example.com/track-zero-h.png" width="300" height="0PX" />
            <img src="https://cdn.example.com/real-banner.jpg" width="640" height="360" />
        </body></html>"#;
        let found_real = extract_first_content_image(&base, zero_pixels).expect("real banner");
        assert!(found_real.contains("real-banner.jpg"), "got {found_real}");

        let only_zero = r#"<html><body><img src="https://cdn.example.com/zero.png" width="0" height="0" /></body></html>"#;
        assert!(extract_first_content_image(&base, only_zero).is_none());
    }

    #[test]
    fn reddit_post_json_url_limits_comment_tree_and_syndication_token_matches_js() {
        let reddit = reqwest::Url::parse(
            "https://www.reddit.com/r/rust/comments/1b0p5q9/example/?utm_source=share#comments",
        )
        .unwrap();
        let json_url = build_reddit_post_json_url(&reddit);
        assert_eq!(
            json_url.as_str(),
            "https://www.reddit.com/r/rust/comments/1b0p5q9/example.json?raw_json=1&limit=0&depth=0"
        );

        let already_json =
            reqwest::Url::parse("https://old.reddit.com/r/rust/comments/1b0p5q9/example.json")
                .unwrap();
        assert_eq!(
            build_reddit_post_json_url(&already_json).as_str(),
            "https://old.reddit.com/r/rust/comments/1b0p5q9/example.json?raw_json=1&limit=0&depth=0"
        );

        // Reference outputs verified against Node.js/V8:
        // `((Number(id) / 1e15) * Math.PI).toString(36).replace(/(0+|\.)/g, '')`
        for (id, expected) in [
            ("1", "bhi2ay3f28n"),
            ("20", "6dq1a2xwd93"),
            ("100", "vwm6eephu8"),
            ("1000000", "6u6shudm3l"),
            ("1899001122", "aqfto4qfy3"),
            ("1349129669258448897", "39qeyy97t9x"),
            ("1628832338187636740", "3y54libozsy"),
            ("1900000000000000000", "4ltxr9b3f"),
            ("2135183356396732534", "56bvjqtn3uu"),
            ("9999999999999999999", "o8nxcsgioad"),
        ] {
            assert_eq!(
                twitter_syndication_token(id).as_deref(),
                Some(expected),
                "token mismatch for tweet id {id}"
            );
        }
        assert!(twitter_syndication_token("0").is_none());
        assert!(twitter_syndication_token("-20").is_none());
        assert!(twitter_syndication_token("abc").is_none());
    }

    #[tokio::test]
    async fn preview_image_fetch_bails_without_retries_and_rejects_bad_ct_or_oversize_early() {
        use axum::{
            Router,
            body::Body,
            extract::Path as AxumPath,
            http::{HeaderMap, StatusCode},
            routing::get,
        };
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        fn allow_loopback_for_test(raw: &str) -> Result<reqwest::Url, FetchFailure> {
            reqwest::Url::parse(raw).map_err(|_| FetchFailure::InvalidUrl)
        }

        // Content-Type classifier unit assertions
        for ok_ct in [
            "",
            "image/png",
            "image/webp; charset=binary",
            "application/octet-stream",
        ] {
            assert!(
                is_acceptable_preview_image_content_type(ok_ct),
                "expected {ok_ct} accepted"
            );
        }
        for bad_ct in [
            "video/mp4",
            "text/html; charset=utf-8",
            "text/plain",
            "application/json",
            "application/pdf",
            "image/svg+xml",
        ] {
            assert!(
                !is_acceptable_preview_image_content_type(bad_ct),
                "expected {bad_ct} rejected"
            );
        }

        let hits = Arc::new(AtomicUsize::new(0));
        let streamed_chunks = Arc::new(AtomicUsize::new(0));
        let transient_hits = Arc::new(AtomicUsize::new(0));

        let hits_status = hits.clone();
        let hits_ssrf = hits.clone();
        let hits_timeout = hits.clone();
        let hits_ct = hits.clone();
        let hits_cl = hits.clone();
        let hits_stream = hits.clone();
        let streamed_for_ct = streamed_chunks.clone();
        let streamed_for_over = streamed_chunks.clone();
        let transient_counter = transient_hits.clone();

        let router = Router::new()
            .route(
                "/status/{code}",
                get(move |AxumPath(code): AxumPath<u16>| {
                    let c = hits_status.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        StatusCode::from_u16(code).unwrap_or(StatusCode::BAD_REQUEST)
                    }
                }),
            )
            .route(
                "/redirect-ssrf",
                get(move || {
                    let c = hits_ssrf.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            axum::http::header::LOCATION,
                            "http://127.0.0.1/internal".parse().unwrap(),
                        );
                        (StatusCode::FOUND, headers)
                    }
                }),
            )
            .route(
                "/timeout",
                get(move || {
                    let c = hits_timeout.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        (StatusCode::OK, "late")
                    }
                }),
            )
            .route(
                "/bad-ct/{kind}",
                get(move |AxumPath(kind): AxumPath<String>| {
                    let c = hits_ct.clone();
                    let sc = streamed_for_ct.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        let ct = match kind.as_str() {
                            "video" => "video/mp4",
                            "html" => "text/html; charset=utf-8",
                            "json" => "application/json",
                            _ => "image/svg+xml",
                        };
                        let mut headers = HeaderMap::new();
                        headers.insert(axum::http::header::CONTENT_TYPE, ct.parse().unwrap());
                        let body =
                            Body::from_stream(futures_util::stream::unfold(0usize, move |n| {
                                let sc = sc.clone();
                                async move {
                                    if n >= 32 {
                                        return None;
                                    }
                                    sc.fetch_add(1, Ordering::SeqCst);
                                    tokio::time::sleep(Duration::from_millis(20)).await;
                                    Some((Ok::<_, std::io::Error>(vec![b'x'; 4096]), n + 1))
                                }
                            }));
                        (StatusCode::OK, headers, body)
                    }
                }),
            )
            .route(
                "/oversized-header",
                get(move || {
                    let c = hits_cl.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            "image/png".parse().unwrap(),
                        );
                        headers.insert(
                            axum::http::header::CONTENT_LENGTH,
                            "16777216".parse().unwrap(),
                        );
                        // Stream never finishes unless drained; client must reject immediately on Content-Length.
                        let body = Body::from_stream(futures_util::stream::pending::<
                            Result<Vec<u8>, std::io::Error>,
                        >());
                        (StatusCode::OK, headers, body)
                    }
                }),
            )
            .route(
                "/oversized-stream",
                get(move || {
                    let c = hits_stream.clone();
                    let sc = streamed_for_over.clone();
                    async move {
                        c.fetch_add(1, Ordering::SeqCst);
                        let mut headers = HeaderMap::new();
                        headers.insert(
                            axum::http::header::CONTENT_TYPE,
                            "image/png".parse().unwrap(),
                        );
                        let body =
                            Body::from_stream(futures_util::stream::unfold(0usize, move |n| {
                                let sc = sc.clone();
                                async move {
                                    if n >= 64 {
                                        return None;
                                    }
                                    sc.fetch_add(1, Ordering::SeqCst);
                                    Some((Ok::<_, std::io::Error>(vec![b'a'; 512]), n + 1))
                                }
                            }));
                        (StatusCode::OK, headers, body)
                    }
                }),
            )
            .route(
                "/transient-503",
                get(move || {
                    let c = transient_counter.clone();
                    async move {
                        let attempt = c.fetch_add(1, Ordering::SeqCst);
                        if attempt == 0 {
                            (
                                StatusCode::SERVICE_UNAVAILABLE,
                                HeaderMap::new(),
                                Vec::new(),
                            )
                        } else {
                            let mut headers = HeaderMap::new();
                            headers.insert(
                                axum::http::header::CONTENT_TYPE,
                                "image/png".parse().unwrap(),
                            );
                            (StatusCode::OK, headers, b"png-bytes".to_vec())
                        }
                    }
                }),
            );

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(120))
            .no_proxy()
            .build()
            .unwrap();

        // 1. Non-retryable 4xx statuses bail out after exactly 1 request (no 4x loop).
        for code in [400u16, 401, 404, 410, 415, 422] {
            hits.store(0, Ordering::SeqCst);
            let url = reqwest::Url::parse(&format!("http://{addr}/status/{code}")).unwrap();
            let err = fetch_preview_image_bytes(
                &client,
                &url,
                Some("https://example.com/"),
                1024,
                allow_loopback_for_test,
            )
            .await
            .unwrap_err();
            assert_eq!(err, FetchFailure::HttpStatus(code));
            assert_eq!(hits.load(Ordering::SeqCst), 1, "HTTP {code} must not retry");
        }
        // 403 without Referer bails out in 1 request; 403 WITH a verified page Referer retries ONCE.
        hits.store(0, Ordering::SeqCst);
        let url_403 = reqwest::Url::parse(&format!("http://{addr}/status/403")).unwrap();
        let err_no_ref =
            fetch_preview_image_bytes(&client, &url_403, None, 1024, allow_loopback_for_test)
                .await
                .unwrap_err();
        assert_eq!(err_no_ref, FetchFailure::HttpStatus(403));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "HTTP 403 without Referer must not retry"
        );
        hits.store(0, Ordering::SeqCst);
        let err_with_ref = fetch_preview_image_bytes(
            &client,
            &url_403,
            Some("https://example.com/"),
            1024,
            allow_loopback_for_test,
        )
        .await
        .unwrap_err();
        assert_eq!(err_with_ref, FetchFailure::HttpStatus(403));
        assert_eq!(
            hits.load(Ordering::SeqCst),
            2,
            "HTTP 403 with verified Referer must retry exactly once"
        );

        // 2. SSRF redirect block bails out after exactly 1 request.
        hits.store(0, Ordering::SeqCst);
        let ssrf_url = reqwest::Url::parse(&format!("http://{addr}/redirect-ssrf")).unwrap();
        let ssrf_err = fetch_preview_image_bytes(
            &client,
            &ssrf_url,
            Some("https://example.com/"),
            1024,
            validate_target_url_for_fetch,
        )
        .await
        .unwrap_err();
        assert_eq!(ssrf_err, FetchFailure::SsrfBlocked);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "SSRF block must not retry");

        // 3. Timeout bails out after exactly 1 request.
        hits.store(0, Ordering::SeqCst);
        let timeout_url = reqwest::Url::parse(&format!("http://{addr}/timeout")).unwrap();
        let timeout_err = fetch_preview_image_bytes(
            &client,
            &timeout_url,
            Some("https://example.com/"),
            1024,
            allow_loopback_for_test,
        )
        .await
        .unwrap_err();
        assert_eq!(timeout_err, FetchFailure::Timeout);
        assert_eq!(hits.load(Ordering::SeqCst), 1, "timeout must not retry");

        // 4. Invalid Content-Type rejects before buffering and never retries.
        for kind in ["video", "html", "json", "svg"] {
            hits.store(0, Ordering::SeqCst);
            streamed_chunks.store(0, Ordering::SeqCst);
            let url = reqwest::Url::parse(&format!("http://{addr}/bad-ct/{kind}")).unwrap();
            let err = fetch_preview_image_bytes(
                &client,
                &url,
                Some("https://example.com/"),
                1024,
                allow_loopback_for_test,
            )
            .await
            .unwrap_err();
            assert_eq!(err, FetchFailure::InvalidContentType);
            assert_eq!(
                hits.load(Ordering::SeqCst),
                1,
                "bad CT {kind} must not retry"
            );
            assert!(
                streamed_chunks.load(Ordering::SeqCst) <= 1,
                "bad CT {kind} should reject before draining stream"
            );
        }

        // 5. Oversized Content-Length rejects immediately before reading body and never retries.
        hits.store(0, Ordering::SeqCst);
        let cl_url = reqwest::Url::parse(&format!("http://{addr}/oversized-header")).unwrap();
        let cl_err = fetch_preview_image_bytes(
            &client,
            &cl_url,
            Some("https://example.com/"),
            1024,
            allow_loopback_for_test,
        )
        .await
        .unwrap_err();
        assert_eq!(cl_err, FetchFailure::PayloadTooLarge);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "oversized header must not retry"
        );

        // 6. Oversized chunked stream aborts as soon as max_b is exceeded and never retries.
        hits.store(0, Ordering::SeqCst);
        streamed_chunks.store(0, Ordering::SeqCst);
        let over_url = reqwest::Url::parse(&format!("http://{addr}/oversized-stream")).unwrap();
        let over_err = fetch_preview_image_bytes(
            &client,
            &over_url,
            Some("https://example.com/"),
            1024,
            allow_loopback_for_test,
        )
        .await
        .unwrap_err();
        assert_eq!(over_err, FetchFailure::PayloadTooLarge);
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "oversized stream must not retry"
        );

        // 7. Transient 5xx still retries with fallback attempt and succeeds.
        let retry_url = reqwest::Url::parse(&format!("http://{addr}/transient-503")).unwrap();
        let (_, ct, bytes) = fetch_preview_image_bytes(
            &client,
            &retry_url,
            Some("https://example.com/"),
            1024,
            allow_loopback_for_test,
        )
        .await
        .expect("transient 503 should recover on retry");
        assert_eq!(ct, "image/png");
        assert_eq!(bytes, b"png-bytes");
        assert_eq!(transient_hits.load(Ordering::SeqCst), 2);

        server.abort();
    }

    #[tokio::test]
    async fn preview_image_fetch_sends_identity_accept_encoding_and_concurrency_is_bounded() {
        use axum::{Router, http::HeaderMap, http::StatusCode, routing::get};
        use std::sync::Arc;

        fn allow_loopback_for_test(raw: &str) -> Result<reqwest::Url, FetchFailure> {
            reqwest::Url::parse(raw).map_err(|_| FetchFailure::InvalidUrl)
        }

        let captured_ae = Arc::new(Mutex::new(Option::<String>::None));
        let ae_clone = captured_ae.clone();
        let app = Router::new().route(
            "/img.png",
            get(move |headers: HeaderMap| {
                let ae_clone = ae_clone.clone();
                async move {
                    *ae_clone.lock().unwrap() = headers
                        .get(axum::http::header::ACCEPT_ENCODING)
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    (
                        StatusCode::OK,
                        [(axum::http::header::CONTENT_TYPE, "image/png")],
                        b"png-bytes".to_vec(),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://{addr}/img.png")).unwrap();
        let (_, ct, bytes) = fetch_bounded_with_client(
            &client,
            url,
            "image/*",
            1024,
            FetchMode::PreviewImage,
            None,
            None,
            allow_loopback_for_test,
        )
        .await
        .expect("preview image fetch");
        assert_eq!(ct, "image/png");
        assert_eq!(bytes, b"png-bytes");
        assert_eq!(
            captured_ae.lock().unwrap().as_deref(),
            Some("identity"),
            "PreviewImage fetch must request Accept-Encoding: identity"
        );

        // Verify global preview image and unfurl fetch concurrency semaphores are strictly bounded.
        let img_sem = shared_preview_image_fetch_semaphore();
        let mut img_permits = Vec::new();
        for _ in 0..MAX_CONCURRENT_PREVIEW_IMAGE_FETCHES {
            img_permits.push(img_sem.try_acquire().expect("permit within cap"));
        }
        assert!(
            img_sem.try_acquire().is_err(),
            "preview image fetch semaphore must block beyond MAX_CONCURRENT_PREVIEW_IMAGE_FETCHES"
        );
        drop(img_permits);

        let unfurl_sem = shared_unfurl_fetch_semaphore();
        let mut unfurl_permits = Vec::new();
        for _ in 0..MAX_CONCURRENT_UNFURL_FETCHES {
            unfurl_permits.push(unfurl_sem.try_acquire().expect("permit within cap"));
        }
        assert!(
            unfurl_sem.try_acquire().is_err(),
            "unfurl fetch semaphore must block beyond MAX_CONCURRENT_UNFURL_FETCHES"
        );
        drop(unfurl_permits);

        server.abort();
    }

    #[test]
    fn parses_x_ssr_profiles_tweets_and_modern_platform_apis() {
        // 1. X profile with banner + avatar (`https://x.com/OpenBot_`)
        let ob_url = reqwest::Url::parse("https://x.com/OpenBot_").unwrap();
        let ob_html = r#"<html><head>
            <meta property="og:type" content="profile"/>
            <meta property="og:site_name" content="X (formerly Twitter)"/>
            <meta property="og:title" content="OpenBot (@OpenBot_) on X"/>
            <meta property="og:description" content="One workspace for your team and AI coworkers."/>
            <meta name="twitter:card" content="summary_large_image"/>
            <meta name="twitter:image" content="https://pbs.twimg.com/profile_banners/1934944907241656320/1798730794"/>
            <meta property="og:image" content="https://pbs.twimg.com/profile_images/2138649722977964033/tJBM2U8x_400x400.png"/>
        </head><body></body></html>"#;
        let ob = parse_html_metadata(&ob_url, ob_html).expect("OpenBot_ profile");
        assert_eq!(ob.provider, "x");
        assert_eq!(ob.image_kind.as_deref(), Some("banner"));
        assert!(
            ob.image_path
                .as_deref()
                .is_some_and(|p| p.contains("profile_banners")),
            "expected banner in image_path, got {:?}",
            ob.image_path
        );
        assert!(
            ob.avatar_path
                .as_deref()
                .is_some_and(|p| p.contains("profile_images")),
            "expected avatar in avatar_path, got {:?}",
            ob.avatar_path
        );

        // 2. X photo tweet -> image_kind = "media"
        let photo_url =
            reqwest::Url::parse("https://x.com/TheEllenShow/status/440322224407314432").unwrap();
        let photo_html = r#"<html><head>
            <meta property="og:type" content="article"/>
            <meta property="og:title" content="The Ellen Show (@TheEllenShow) on X"/>
            <meta property="og:description" content="Best photo ever."/>
            <meta property="og:image" content="https://pbs.twimg.com/media/BhxWutnCEAAtEQ6?format=webp&amp;name=large"/>
            <meta name="twitter:card" content="summary_large_image"/>
        </head><body></body></html>"#;
        let photo = parse_html_metadata(&photo_url, photo_html).expect("photo tweet");
        assert_eq!(photo.image_kind.as_deref(), Some("media"));
        assert!(
            photo
                .image_path
                .as_deref()
                .is_some_and(|p| p.contains("pbs.twimg.com"))
        );

        // 3. X text-only tweet with author 400x400 avatar -> image_kind = "avatar"
        let txt_url =
            reqwest::Url::parse("https://x.com/ShenHuang/status/2138398262608757211").unwrap();
        let txt_html = r#"<html><head>
            <meta property="og:type" content="article"/>
            <meta property="og:title" content="Shen Huang (@ShenHuang) on X"/>
            <meta property="og:description" content="很多独立开发者以为网站套了 Cloudflare 就安全了。"/>
            <meta property="og:image" content="https://pbs.twimg.com/profile_images/2060885514283364352/tfCBZeGU_400x400.jpg"/>
            <meta name="twitter:card" content="summary"/>
        </head><body></body></html>"#;
        let txt = parse_html_metadata(&txt_url, txt_html).expect("text tweet");
        assert_eq!(txt.image_kind.as_deref(), Some("avatar"));

        // 4. X blank shell `<title>X</title>` and 404 error page with default-og must return None
        assert!(
            parse_html_metadata(
                &ob_url,
                "<html><head><title>X</title></head><body></body></html>"
            )
            .is_none()
        );
        let not_found_html = r#"<html><head>
            <meta property="og:title" content="Post Not Found - X | 404 Error"/>
            <meta property="og:description" content="The post could not be found."/>
            <meta property="og:image" content="https://abs.twimg.com/x-web/assets/og/default-og.a2e144f0cf66.jpg"/>
        </head><body></body></html>"#;
        assert!(parse_html_metadata(&txt_url, not_found_html).is_none());

        // 5. X tracking query stripping canonicalizer
        let noisy_x = reqwest::Url::parse(
            "https://x.com/ShenHuang/status/2138398262608757211?I9=sF9P9CX&s=46",
        )
        .unwrap();
        assert_eq!(
            canonicalize_x_fetch_url(&noisy_x).as_str(),
            "https://x.com/ShenHuang/status/2138398262608757211"
        );
        let noisy_prof = reqwest::Url::parse("https://mobile.twitter.com/OpenBot_?t=abc").unwrap();
        assert_eq!(
            canonicalize_x_fetch_url(&noisy_prof).as_str(),
            "https://x.com/OpenBot_"
        );

        // 6. Bluesky, Hacker News, Apple App Store, PyPI, TikTok, V2EX extractors & parsers
        let bsky_post_u =
            reqwest::Url::parse("https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l").unwrap();
        assert_eq!(
            extract_bluesky_target(&bsky_post_u),
            Some(BlueskyTarget::Post {
                actor: "bsky.app".into(),
                rkey: "3l6oveex3ii2l".into()
            })
        );
        let bsky_prof_u = reqwest::Url::parse("https://bsky.app/profile/bsky.app").unwrap();
        let bsky_prof = parse_bluesky_profile_json(
            &bsky_prof_u,
            br#"{"handle":"bsky.app","displayName":"Bluesky","description":"official","banner":"https://cdn.bsky.app/banner.jpg","avatar":"https://cdn.bsky.app/av.jpg"}"#,
        )
        .expect("bsky profile");
        assert_eq!(bsky_prof.provider, "bluesky");
        assert_eq!(bsky_prof.image_kind.as_deref(), Some("banner"));
        assert!(bsky_prof.avatar_path.is_some());

        let hn_u = reqwest::Url::parse("https://news.ycombinator.com/item?id=8863").unwrap();
        assert_eq!(extract_hackernews_item_id(&hn_u).as_deref(), Some("8863"));
        let hn = parse_hackernews_json(
            &hn_u,
            br#"{"id":8863,"by":"dhouston","score":111,"descendants":71,"title":"My YC app: Dropbox","url":"http://www.getdropbox.com/u/2/screencast.html"}"#,
        )
        .expect("hn item");
        assert_eq!(hn.provider, "hackernews");
        assert!(
            hn.description
                .as_deref()
                .is_some_and(|d| d.contains("▲ 111") && d.contains("71 comments"))
        );

        let app_u = reqwest::Url::parse("https://apps.apple.com/us/app/slack/id618783545").unwrap();
        assert_eq!(
            extract_apple_app_store_id(&app_u),
            Some((Some("us".into()), "618783545".into()))
        );
        let app = parse_apple_app_store_json(
            &app_u,
            br#"{"resultCount":1,"results":[{"trackName":"Slack","sellerName":"Slack Technologies","primaryGenreName":"Business","averageUserRating":4.7,"description":"Team chat","artworkUrl512":"https://is1-ssl.mzstatic.com/icon.jpg"}]}"#,
        )
        .expect("app store");
        assert_eq!(app.provider, "apple");
        assert_eq!(app.image_kind.as_deref(), Some("icon"));

        let pypi_u = reqwest::Url::parse("https://pypi.org/project/requests/").unwrap();
        assert_eq!(extract_pypi_package(&pypi_u).as_deref(), Some("requests"));
        let pypi = parse_pypi_json(
            &pypi_u,
            br#"{"info":{"name":"requests","version":"2.32.3","summary":"Python HTTP for Humans."}}"#,
        )
        .expect("pypi");
        assert_eq!(pypi.title.as_deref(), Some("requests v2.32.3"));
        assert_eq!(pypi.provider, "pypi");

        let tt_u =
            reqwest::Url::parse("https://www.tiktok.com/@scout2015/video/6718335390845095173")
                .unwrap();
        assert!(is_tiktok_video_url(&tt_u));
        assert!(prefers_card_bot_ua(&tt_u));
        assert!(prefers_card_bot_ua(
            &reqwest::Url::parse("https://www.twitch.tv/shroud").unwrap()
        ));
        assert!(prefers_card_bot_ua(
            &reqwest::Url::parse("https://discord.com/invite/rust-lang").unwrap()
        ));
        assert_eq!(
            rewrite_netease_music_hash_url(
                &reqwest::Url::parse("https://music.163.com/#/song?id=186016").unwrap()
            )
            .map(|u| u.to_string())
            .as_deref(),
            Some("https://music.163.com/song?id=186016")
        );
        assert_eq!(
            classify_non_x_image_kind(
                "https://media.licdn.com/dms/image/v2/company-logo_200_200/logo",
                None,
                None,
                "linkedin"
            )
            .as_deref(),
            Some("icon")
        );
        assert_eq!(
            classify_non_x_image_kind(
                "https://scontent.cdninstagram.com/v/pic.jpg?stp=dst-jpg_s640x640_tt6",
                None,
                None,
                "threads"
            )
            .as_deref(),
            Some("avatar")
        );
        assert!(is_blocked_security_wall_host(
            &reqwest::Url::parse("https://sec.douban.com/c?r=1").unwrap()
        ));
        assert!(is_blocked_security_wall_host(
            &reqwest::Url::parse("https://visitor.passport.weibo.cn/visitor").unwrap()
        ));

        // Empty or interstitial verification shells that only have `<link rel="apple-touch-icon">`
        // must NEVER produce a titleless icon-only card.
        let wx_u = reqwest::Url::parse("https://mp.weixin.qq.com/s/test").unwrap();
        assert!(
            parse_html_metadata(
                &wx_u,
                r#"<html><head><title></title><link rel="apple-touch-icon" href="https://res.wx.qq.com/icon.png"/></head><body></body></html>"#,
            )
            .is_none()
        );
        assert!(
            parse_html_metadata(
                &wx_u,
                r#"<html><head><title>环境异常</title><link rel="apple-touch-icon" href="https://res.wx.qq.com/icon.png"/></head><body></body></html>"#,
            )
            .is_none()
        );
    }

    #[tokio::test]
    #[ignore = "requires live internet access"]
    async fn live_unfurl_smoke_major_sites() {
        // Test-only client without SsrfSafeDnsResolver so live smoke works on dev machines
        // whose local TUN/fake-IP DNS resolves public hosts to RFC 2544 (198.18.0.0/15).
        // Every URL still passes production `validate_target_url` and exercises production
        // `fetch_bounded_with_client`, `HtmlStopScanner`, `parse_html_metadata`, all structured
        // JSON parsers, `fetch_preview_image_bytes`, and `generate_bounded_webp_thumbnail`.
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(FETCH_TIMEOUT)
            .user_agent(USER_AGENT)
            .build()
            .expect("live test client");
        let html_accept = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

        async fn live_unfurl_with_client(
            client: &reqwest::Client,
            raw_url: &str,
            html_accept: &str,
        ) -> Option<LinkPreviewDto> {
            let validated = validate_target_url(raw_url).expect("valid public URL");
            let get_json = |endpoint: String, referer: Option<&'static str>| async move {
                let u = validate_target_url_for_fetch(&endpoint).ok()?;
                let (_, _, bytes) = fetch_bounded_with_client(
                    client,
                    u,
                    "application/json",
                    MAX_OEMBED_BYTES * 2,
                    FetchMode::StructuredApi,
                    referer,
                    None,
                    validate_target_url_for_fetch,
                )
                .await
                .ok()?;
                Some(bytes)
            };

            if is_youtube_watch_or_short(&validated) {
                let ep = format!(
                    "https://www.youtube.com/oembed?url={}&format=json",
                    percent_encode_query(validated.as_str())
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) =
                        parse_oembed_json(&validated, &b, Some("youtube"), Some("YouTube"))
                {
                    return Some(p);
                }
            }
            if is_vimeo_video_url(&validated) {
                let ep = format!(
                    "https://vimeo.com/api/oembed.json?url={}",
                    percent_encode_query(validated.as_str())
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_oembed_json(&validated, &b, Some("vimeo"), Some("Vimeo"))
                {
                    return Some(p);
                }
            }
            if is_spotify_share_url(&validated) {
                let ep = format!(
                    "https://open.spotify.com/oembed?url={}",
                    percent_encode_query(validated.as_str())
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) =
                        parse_oembed_json(&validated, &b, Some("spotify"), Some("Spotify"))
                {
                    return Some(p);
                }
            }
            if is_soundcloud_track_url(&validated) {
                let ep = format!(
                    "https://soundcloud.com/oembed?format=json&url={}",
                    percent_encode_query(validated.as_str())
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) =
                        parse_oembed_json(&validated, &b, Some("soundcloud"), Some("SoundCloud"))
                {
                    return Some(p);
                }
            }
            if is_tiktok_video_url(&validated) {
                let ep = format!(
                    "https://www.tiktok.com/oembed?url={}",
                    percent_encode_query(validated.as_str())
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) =
                        parse_oembed_json(&validated, &b, Some("tiktok"), Some("TikTok"))
                {
                    return Some(p);
                }
            }
            if let Some(bsky) = extract_bluesky_target(&validated) {
                match bsky {
                    BlueskyTarget::Profile { actor } => {
                        let ep = format!(
                            "https://public.api.bsky.app/xrpc/app.bsky.actor.getProfile?actor={}",
                            percent_encode_query(&actor)
                        );
                        if let Some(b) = get_json(ep, None).await
                            && let Some(p) = parse_bluesky_profile_json(&validated, &b)
                        {
                            return Some(p);
                        }
                    }
                    BlueskyTarget::Post { actor, rkey } => {
                        let at_uri = format!("at://{actor}/app.bsky.feed.post/{rkey}");
                        let ep = format!(
                            "https://public.api.bsky.app/xrpc/app.bsky.feed.getPostThread?uri={}&depth=0&parentHeight=0",
                            percent_encode_query(&at_uri)
                        );
                        if let Some(b) = get_json(ep, None).await
                            && let Some(p) = parse_bluesky_post_json(&validated, &b)
                        {
                            return Some(p);
                        }
                    }
                }
            }
            if let Some(hn_id) = extract_hackernews_item_id(&validated) {
                let ep = format!("https://hacker-news.firebaseio.com/v0/item/{hn_id}.json");
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_hackernews_json(&validated, &b)
                {
                    return Some(p);
                }
            }
            if let Some((cc, app_id)) = extract_apple_app_store_id(&validated) {
                let ep = match cc {
                    Some(c) => format!("https://itunes.apple.com/lookup?id={app_id}&country={c}"),
                    None => format!("https://itunes.apple.com/lookup?id={app_id}"),
                };
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_apple_app_store_json(&validated, &b)
                {
                    return Some(p);
                }
            }
            if let Some((site, qid, site_name)) = extract_stackexchange_question(&validated) {
                let ep = format!(
                    "https://api.stackexchange.com/2.3/questions/{qid}?site={}",
                    percent_encode_query(&site)
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_stackexchange_json(&validated, &b, site_name)
                {
                    return Some(p);
                }
            }
            if let Some(pkg) = extract_npm_package(&validated) {
                let enc = if pkg.starts_with('@') {
                    percent_encode_query(&pkg)
                } else {
                    pkg
                };
                let ep = format!("https://registry.npmjs.org/{enc}/latest");
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_npm_registry_json(&validated, &b)
                {
                    return Some(p);
                }
            }
            if let Some(pkg) = extract_pypi_package(&validated) {
                let ep = format!("https://pypi.org/pypi/{}/json", percent_encode_query(&pkg));
                if let Ok(u) = validate_target_url_for_fetch(&ep)
                    && let Ok((_, _, b)) = fetch_bounded_with_client(
                        client,
                        u,
                        "application/json",
                        MAX_HTML_BYTES,
                        FetchMode::StructuredApi,
                        None,
                        None,
                        validate_target_url_for_fetch,
                    )
                    .await
                    && let Some(p) = parse_pypi_json(&validated, &b)
                {
                    return Some(p);
                }
            }
            if let Some(cn) = extract_crates_io_name(&validated) {
                let ep = format!(
                    "https://crates.io/api/v1/crates/{}?include=",
                    percent_encode_query(&cn)
                );
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_crates_io_json(&validated, &b)
                {
                    return Some(p);
                }
            }
            if let Some((lang, wt)) = extract_wikipedia_article(&validated) {
                let ep = format!("https://{lang}.wikipedia.org/api/rest_v1/page/summary/{wt}");
                if let Some(b) = get_json(ep, None).await
                    && let Some(p) = parse_wikipedia_summary_json(&validated, &lang, &b)
                {
                    return Some(p);
                }
            }
            if let Some(vid) = extract_bilibili_video_id(&validated) {
                let ep = match vid {
                    BilibiliVideoId::Bvid(bv) => format!(
                        "https://api.bilibili.com/x/web-interface/view?bvid={}",
                        percent_encode_query(&bv)
                    ),
                    BilibiliVideoId::Aid(aid) => {
                        format!("https://api.bilibili.com/x/web-interface/view?aid={aid}")
                    }
                };
                if let Some(b) = get_json(ep, Some("https://www.bilibili.com/")).await
                    && let Some(p) = parse_bilibili_api_json(&validated, &b)
                {
                    return Some(p);
                }
            }

            let fetch_u = if is_x_official_host(&validated) {
                canonicalize_x_fetch_url(&validated)
            } else {
                rewrite_arxiv_pdf_url(&validated)
                    .or_else(|| rewrite_netease_music_hash_url(&validated))
                    .unwrap_or_else(|| validated.clone())
            };
            let ua = prefers_card_bot_ua(&fetch_u).then_some(CARD_BOT_USER_AGENT);
            let Ok((final_url, ct, bytes)) = fetch_bounded_with_client(
                client,
                fetch_u.clone(),
                html_accept,
                MAX_HTML_BYTES,
                FetchMode::HtmlUnfurl,
                None,
                ua,
                validate_target_url_for_fetch,
            )
            .await
            else {
                if let Some(v2ex_id) = extract_v2ex_topic_id(&validated) {
                    let ep = format!("https://www.v2ex.com/api/topics/show.json?id={v2ex_id}");
                    if let Some(b) = get_json(ep, None).await
                        && let Some(p) = parse_v2ex_topic_json(&validated, &b)
                    {
                        return Some(p);
                    }
                }
                return None;
            };
            if is_blocked_security_wall_host(&final_url) {
                return None;
            }
            if final_url.as_str() != fetch_u.as_str()
                && let Some(vid) = extract_bilibili_video_id(&final_url)
            {
                let ep = match vid {
                    BilibiliVideoId::Bvid(bv) => format!(
                        "https://api.bilibili.com/x/web-interface/view?bvid={}",
                        percent_encode_query(&bv)
                    ),
                    BilibiliVideoId::Aid(aid) => {
                        format!("https://api.bilibili.com/x/web-interface/view?aid={aid}")
                    }
                };
                if let Some(b) = get_json(ep, Some("https://www.bilibili.com/")).await
                    && let Some(mut p) = parse_bilibili_api_json(&final_url, &b)
                {
                    p.url = validated.as_str().to_string();
                    return Some(p);
                }
            }
            if !is_html_like_content_type(&ct) {
                return None;
            }
            let html = decode_html_bytes(&bytes, &ct);
            let mut parsed = parse_html_metadata(&final_url, &html);
            if parsed.is_none()
                && ua.is_none()
                && detect_provider(final_url.host_str().unwrap_or_default()) == "wechat"
                && let Ok((wx_final, wx_ct, wx_bytes)) = fetch_bounded_with_client(
                    client,
                    fetch_u.clone(),
                    html_accept,
                    MAX_HTML_BYTES,
                    FetchMode::HtmlUnfurl,
                    None,
                    Some(BROWSER_USER_AGENT),
                    validate_target_url_for_fetch,
                )
                .await
                && is_html_like_content_type(&wx_ct)
            {
                let wx_html = decode_html_bytes(&wx_bytes, &wx_ct);
                parsed = parse_html_metadata(&wx_final, &wx_html);
            }
            if parsed.is_none()
                && let Some(v2ex_id) = extract_v2ex_topic_id(&validated)
            {
                let ep = format!("https://www.v2ex.com/api/topics/show.json?id={v2ex_id}");
                if let Some(b) = get_json(ep, None).await {
                    parsed = parse_v2ex_topic_json(&validated, &b);
                }
            }
            if let Some(ref mut p) = parsed {
                p.url = validated.as_str().to_string();
            }
            parsed
        }

        // 1. Core real URLs across 30+ major global & Chinese platforms (46 live URLs!)
        let cases: &[(&str, bool, Option<&str>)] = &[
            // X / Twitter: profile with banner, profile without banner, photo tweet, user's 3 real tweets with tracking params
            ("https://x.com/OpenBot_", true, Some("banner")),
            ("https://x.com/dotey", true, Some("avatar")),
            (
                "https://x.com/TheEllenShow/status/440322224407314432",
                true,
                Some("media"),
            ),
            (
                "https://x.com/ShenHuang/status/2138398262608757211?I9=sF9P9CX",
                true,
                Some("avatar"),
            ),
            (
                "https://x.com/dotey/status/2138373951344853121?SJ=N3Uw0jEOiRY",
                true,
                Some("avatar"),
            ),
            (
                "https://x.com/meathill1/status/2138203448910967200?P7=0EjcSg4",
                true,
                Some("avatar"),
            ),
            ("https://x.com/jack/status/20", true, None),
            // YouTube video & YouTube channel
            ("https://youtu.be/dQw4w9WgXcQ", true, Some("media")),
            ("https://www.youtube.com/@OpenAI", true, None),
            // Bilibili video & b23.tv shortlink
            (
                "https://www.bilibili.com/video/BV1GJ411x7h7",
                true,
                Some("media"),
            ),
            ("https://b23.tv/BV1GJ411x7h7", true, Some("media")),
            // WeChat article
            (
                "https://mp.weixin.qq.com/s/s_ECnncx8eUo5XnfRcZwOg",
                true,
                None,
            ),
            // GitHub repo, issue, gist & GitLab
            ("https://github.com/rust-lang/rust", true, None),
            ("https://github.com/rust-lang/rust/issues/1", true, None),
            (
                "https://gist.github.com/octocat/6cad326836d38bd3a7ae",
                true,
                None,
            ),
            ("https://gitlab.com/gitlab-org/gitlab", true, None),
            // Social: Bluesky post & profile, TikTok x2, Threads, Instagram, Reddit, LinkedIn, Twitch, Discord
            (
                "https://bsky.app/profile/bsky.app/post/3l6oveex3ii2l",
                true,
                None,
            ),
            ("https://bsky.app/profile/bsky.app", true, None),
            (
                "https://www.tiktok.com/@scout2015/video/6718335390845095173",
                true,
                Some("media"),
            ),
            (
                "https://www.tiktok.com/@tiktok/video/7106594312292453675",
                true,
                Some("media"),
            ),
            ("https://www.threads.net/@zuck", true, Some("avatar")),
            ("https://www.instagram.com/instagram/", true, Some("avatar")),
            ("https://www.reddit.com/r/rust/comments/100000/", true, None),
            (
                "https://www.linkedin.com/company/openai/",
                true,
                Some("icon"),
            ),
            ("https://www.twitch.tv/shroud", true, Some("avatar")),
            ("https://discord.com/invite/rust-lang", true, None),
            // Dev & Knowledge: HN, StackOverflow, npm, PyPI, crates.io, ArXiv abs+pdf, HuggingFace, Wikipedia, V2EX
            ("https://news.ycombinator.com/item?id=8863", false, None),
            ("https://stackoverflow.com/questions/11227809", false, None),
            ("https://www.npmjs.com/package/react", false, None),
            ("https://pypi.org/project/requests/", false, None),
            ("https://crates.io/crates/serde", true, Some("media")),
            ("https://arxiv.org/abs/1706.03762", false, None),
            ("https://arxiv.org/pdf/1706.03762.pdf", false, None),
            ("https://huggingface.co/deepseek-ai/DeepSeek-R1", true, None),
            ("https://zh.wikipedia.org/wiki/Rust", false, None),
            ("https://www.v2ex.com/t/1", true, Some("avatar")),
            // Apps, Music, Video, Gaming, Productivity & Shortlinks
            (
                "https://apps.apple.com/us/app/slack/id618783545",
                true,
                Some("icon"),
            ),
            (
                "https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT",
                true,
                Some("media"),
            ),
            (
                "https://soundcloud.com/forss/flickermood",
                true,
                Some("media"),
            ),
            ("https://music.163.com/#/song?id=186016", true, None),
            ("https://vimeo.com/76979871", true, Some("media")),
            (
                "https://store.steampowered.com/app/1091500/Cyberpunk_2077/",
                true,
                None,
            ),
            ("https://linear.app/", true, None),
            ("https://www.notion.so/", true, None),
            ("https://www.yuque.com/", true, None),
            ("https://t.co/dJGr6LgzPA", true, None),
        ];

        let mut img_proxy_checked = 0usize;
        for &(url, require_img, expect_kind) in cases {
            let p = live_unfurl_with_client(&client, url, html_accept)
                .await
                .unwrap_or_else(|| panic!("expected Some(preview) for {url}"));
            eprintln!(
                "LIVE OK  {url}\n   provider={} site={:?} title={:?} img_kind={:?} img={} av={}",
                p.provider,
                p.site_name,
                p.title,
                p.image_kind,
                p.image_path.is_some(),
                p.avatar_path.is_some(),
            );
            assert!(
                p.title.as_deref().is_some_and(|t| !t.is_empty()),
                "expected non-empty title for {url}"
            );
            if url.contains("crates.io/crates/serde") {
                assert!(
                    p.title.as_deref().is_some_and(|t| t.starts_with("serde v")),
                    "expected structured crates.io title, got {:?}",
                    p.title
                );
            }
            if url.contains("pypi.org/project/requests") {
                assert!(
                    p.title
                        .as_deref()
                        .is_some_and(|t| t.starts_with("requests v")),
                    "expected structured PyPI title, got {:?}",
                    p.title
                );
            }
            if url.contains("notion.so") {
                assert_eq!(
                    p.provider, "notion",
                    "expected notion provider after notion.com redirect"
                );
            }
            if require_img {
                assert!(
                    p.image_path.is_some(),
                    "expected image_path for {url}, got {p:#?}"
                );
            }
            if let Some(kind) = expect_kind {
                assert_eq!(
                    p.image_kind.as_deref(),
                    Some(kind),
                    "expected image_kind={kind:?} for {url}, got {:?}",
                    p.image_kind
                );
            }
            // Verify real proxied image download & WebP transcode across 10+ major CDNs!
            if (url.contains("x.com/OpenBot_")
                || url.contains("TheEllenShow")
                || url.contains("ShenHuang")
                || url.contains("mp.weixin.qq.com")
                || url.contains("apps.apple.com")
                || url.contains("bilibili.com")
                || url.contains("bsky.app/profile/bsky.app/post")
                || url.contains("tiktok.com/@tiktok")
                || url.contains("reddit.com/r/rust")
                || url.contains("music.163.com"))
                && let Some(img_path) = p.image_path.as_deref()
            {
                let encoded = img_path
                    .strip_prefix("/v1/links/image?url=")
                    .expect("proxied image path");
                let decoded_url = reqwest::Url::parse(&url_decode_percent(encoded)).unwrap();
                let (_, _, raw_bytes) = fetch_preview_image_bytes(
                    &client,
                    &decoded_url,
                    origin_string(&reqwest::Url::parse(url).unwrap()).as_deref(),
                    MAX_IMAGE_BYTES,
                    validate_target_url_for_fetch,
                )
                .await
                .unwrap_or_else(|e| panic!("image proxy failed for {url} -> {decoded_url}: {e:?}"));
                let (webp, _) = generate_bounded_webp_thumbnail(
                    &raw_bytes,
                    crate::files::DEFAULT_THUMBNAIL_MAX_DIM,
                )
                .unwrap_or_else(|| panic!("WebP decode failed for {url} -> {decoded_url}"));
                assert!(
                    webp.len() > 200,
                    "expected non-trivial WebP for {url}, got {} bytes",
                    webp.len()
                );
                img_proxy_checked += 1;
                eprintln!("   IMG PROXY + WEBP OK => {} bytes", webp.len());
            }
            if url.contains("x.com/OpenBot_")
                && let Some(av_path) = p.avatar_path.as_deref()
            {
                let encoded = av_path
                    .strip_prefix("/v1/links/image?url=")
                    .expect("proxied avatar path");
                let decoded_url = reqwest::Url::parse(&url_decode_percent(encoded)).unwrap();
                let (_, _, raw_bytes) = fetch_preview_image_bytes(
                    &client,
                    &decoded_url,
                    Some("https://x.com/"),
                    MAX_IMAGE_BYTES,
                    validate_target_url_for_fetch,
                )
                .await
                .expect("OpenBot_ avatar proxy");
                let (webp, _) = generate_bounded_webp_thumbnail(
                    &raw_bytes,
                    crate::files::DEFAULT_THUMBNAIL_MAX_DIM,
                )
                .expect("OpenBot_ avatar WebP decode");
                assert!(webp.len() > 200, "expected valid OpenBot_ avatar WebP");
                eprintln!("   AVATAR PROXY + WEBP OK => {} bytes", webp.len());
            }
        }
        assert!(
            img_proxy_checked >= 10,
            "expected >=10 live image proxy checks, got {img_proxy_checked}"
        );

        // 2. Negative checks: deleted X post & Douban security wall must NOT produce broken/garbage cards
        for bad_url in [
            "https://x.com/SpaceX/status/1768273558405194127",
            "https://movie.douban.com/subject/1292052/",
        ] {
            let res = live_unfurl_with_client(&client, bad_url, html_accept).await;
            eprintln!("LIVE NEG {bad_url} => {res:#?}");
            assert!(
                res.is_none(),
                "expected None (no garbage card) for {bad_url}, got {res:#?}"
            );
        }
    }
}
