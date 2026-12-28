//! OarChat Pulse Public Ingest Router (Dual-Topology: `:8091/_pulse/*` + optional `:8092/*`),
//! Site-Bound Proxy Token Verification (P0-2), Anti-Replay `/v` AdGuard Verifier (P0-4),
//! Per-Site Rate Limiting + Bounded `mpsc` Batch Writer with Graceful Drain (P0-5),
//! and Redis ZSET / In-Memory `/realtime` Tracking.

use crate::analytics::crawler_ip::{
    normalize_referrer_host_for_domains, normalize_source_label, parse_user_agent,
};
use crate::analytics::geoip::{
    canonicalize_ip, hash_visitor_ip, ip_subnet_key, pseudonymize_fp_hash, pseudonymize_value,
};
use crate::analytics::scoring::{
    ClientSignalWire, RequestContext, ScoringPolicy, TrafficVerdict, adguard_allow_for_score,
    classify_channel_group, issue_pv_v_token, score_request, scrub_url_path_pii,
    truncate_clean_text, verify_pv_v_token,
};
use crate::analytics::{
    QueuedAnalyticsEvent, SiteRuntimeMeta, TRACKER_JS, ct_eq, origin_matches_site,
};
use crate::state::AppState;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::header::{
    ACCESS_CONTROL_ALLOW_HEADERS, ACCESS_CONTROL_ALLOW_METHODS, ACCESS_CONTROL_ALLOW_ORIGIN,
    ACCESS_CONTROL_MAX_AGE, CACHE_CONTROL, CONTENT_TYPE, HeaderName, HeaderValue, ORIGIN, REFERER,
    USER_AGENT, VARY,
};
use axum::http::{HeaderMap, StatusCode, Version};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Router};
use chrono::{DateTime, Timelike, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const PULSE_INGEST_BODY_LIMIT: usize = 64 * 1024;
const BATCH_MAX_EVENTS: usize = 256;
const BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Default, Deserialize)]
pub struct FirstTouchWire {
    #[serde(default)]
    pub s: Option<String>,
    #[serde(default)]
    pub m: Option<String>,
    #[serde(default)]
    pub c: Option<String>,
    #[serde(default)]
    pub r: Option<String>,
}

/// Wire event matching `backend/assets/analytics_sdk/f.js`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct WireEvent {
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub vid: Option<String>,
    #[serde(default)]
    pub sid: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default, alias = "referrer")]
    pub r#ref: Option<String>,
    #[serde(default)]
    pub sw: Option<i32>,
    #[serde(default)]
    pub sh: Option<i32>,
    #[serde(default)]
    pub utm_s: Option<String>,
    #[serde(default)]
    pub utm_c: Option<String>,
    #[serde(default)]
    pub utm_m: Option<String>,
    #[serde(default)]
    pub ft: Option<FirstTouchWire>,
    #[serde(default)]
    pub cid: Option<String>,
    #[serde(default)]
    pub fp: Option<String>,
    #[serde(default)]
    pub x: Option<ClientSignalWire>,
    #[serde(default)]
    pub hi: Option<i32>,
    #[serde(default)]
    pub cf: Option<i32>,
    #[serde(default)]
    pub eng: Option<i32>,
    #[serde(default)]
    pub scr: Option<i16>,
    #[serde(default)]
    pub rc: Option<i16>,
    #[serde(default)]
    pub dc: Option<i16>,
    #[serde(default)]
    pub je: Option<i16>,
    #[serde(default)]
    pub lcp: Option<f64>,
    #[serde(default)]
    pub inp: Option<f64>,
    #[serde(default)]
    pub cls: Option<f64>,
    #[serde(default)]
    pub fcp: Option<f64>,
    #[serde(default)]
    pub ttfb: Option<f64>,
    #[serde(default)]
    pub ev: Option<String>,
    #[serde(default)]
    pub rev: Option<i64>,
    #[serde(default)]
    pub uid: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct IngestEnvelope {
    #[serde(default)]
    pub site_id: Option<String>,
    #[serde(default)]
    pub events: Vec<WireEvent>,
    /// Also allow single-event flat payloads for convenience.
    #[serde(flatten)]
    pub single: WireEvent,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VerifyPayload {
    #[serde(default)]
    pub site_id: Option<String>,
    #[serde(default)]
    pub vid: Option<String>,
    #[serde(default)]
    pub fp: Option<String>,
    /// Anti-replay `_pv_v` signed state carried in POST JSON body `state` (zero third-party cookies, P0-4).
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default)]
    pub x: Option<ClientSignalWire>,
    #[serde(default)]
    pub hi: Option<i32>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EdgeIngestBatch {
    #[serde(default)]
    pub html_requests: i64,
    #[serde(default)]
    pub agents: Vec<EdgeAgentHit>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct EdgeAgentHit {
    pub ua: String,
    pub requests: i64,
}

/// Independent credential-free public ingest router mounted under `/_pulse/*` on `:8091`
/// (OUTSIDE main IM `build_cors_layer` so external websites work on single-port PaaS).
pub fn single_port_pulse_router(state: AppState) -> Router {
    Router::new()
        .route("/_pulse/f.js", get(serve_tracker_js))
        .route("/_pulse/in", post(ingest_body_site).options(cors_preflight))
        .route("/_pulse/v", post(verify_body_site).options(cors_preflight))
        .route(
            "/_pulse/{site_id}/in",
            post(ingest_path_site).options(cors_preflight),
        )
        .route(
            "/_pulse/{site_id}/v",
            post(verify_path_site).options(cors_preflight),
        )
        .route(
            "/_pulse/{site_id}/edge-ingest",
            post(edge_ingest_handler).options(cors_preflight),
        )
        .layer(DefaultBodyLimit::max(PULSE_INGEST_BODY_LIMIT))
        .with_state(state)
}

/// Optional dedicated-port ingest router (`ANALYTICS_INGEST_BIND=0.0.0.0:8092`).
pub fn dedicated_ingest_router(state: AppState) -> Router {
    let base = Router::new()
        .route("/f.js", get(serve_tracker_js))
        .route("/in", post(ingest_body_site).options(cors_preflight))
        .route("/v", post(verify_body_site).options(cors_preflight))
        .route(
            "/_p/{site_id}/in",
            post(ingest_path_site).options(cors_preflight),
        )
        .route(
            "/_p/{site_id}/v",
            post(verify_path_site).options(cors_preflight),
        )
        .route(
            "/_p/{site_id}/edge-ingest",
            post(edge_ingest_handler).options(cors_preflight),
        )
        .route("/healthz", get(|| async { (StatusCode::OK, "ok") }))
        .layer(DefaultBodyLimit::max(PULSE_INGEST_BODY_LIMIT))
        .with_state(state.clone());

    Router::new()
        .merge(base)
        .merge(single_port_pulse_router(state.clone()))
        .merge(crate::analytics::public_share::public_share_router(
            state.clone(),
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::api::enforce_global_ip_blacklist,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state,
            crate::api::strip_untrusted_forwarded_headers,
        ))
}

async fn serve_tracker_js() -> Response {
    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("application/javascript; charset=utf-8"),
            ),
            (
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=3600, stale-while-revalidate=86400"),
            ),
            (ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*")),
            (
                HeaderName::from_static("x-content-type-options"),
                HeaderValue::from_static("nosniff"),
            ),
        ],
        TRACKER_JS,
    )
        .into_response()
}

fn attach_credential_free_cors(mut resp: Response, origin: Option<&str>) -> Response {
    let h = resp.headers_mut();
    if let Some(orig) = origin
        && let Ok(val) = HeaderValue::from_str(orig)
    {
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, val);
    } else {
        h.insert(ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    }
    h.insert(
        ACCESS_CONTROL_ALLOW_METHODS,
        HeaderValue::from_static("POST, OPTIONS"),
    );
    h.insert(
        ACCESS_CONTROL_ALLOW_HEADERS,
        HeaderValue::from_static(
            "Content-Type, X-Oar-Proxy-Token, X-Oar-Client-IP, X-Oar-Client-HTTP-Version",
        ),
    );
    h.insert(ACCESS_CONTROL_MAX_AGE, HeaderValue::from_static("86400"));
    h.insert(VARY, HeaderValue::from_static("Origin"));
    // Explicitly NEVER emits Access-Control-Allow-Credentials!
    resp
}

async fn cors_preflight(headers: HeaderMap) -> Response {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    attach_credential_free_cors(StatusCode::NO_CONTENT.into_response(), origin)
}

pub fn resolve_outer_caller_ip(
    state: &AppState,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
) -> Option<IpAddr> {
    let peer_is_trusted_proxy = state.trust_proxy_headers
        && peer_ip.is_some_and(|ip| {
            state.trusted_proxy_cidrs.is_empty()
                || crate::dynamic_config::ip_matches_any_cidr(
                    &ip.to_string(),
                    &state.trusted_proxy_cidrs,
                )
        });
    if peer_is_trusted_proxy {
        crate::audit::resolve_trusted_client_ip(headers, &state.trusted_proxy_cidrs)
            .map(canonicalize_ip)
            .or_else(|| peer_ip.map(canonicalize_ip))
    } else {
        peer_ip.map(canonicalize_ip)
    }
}

pub fn resolve_caller_miss_subnet(
    state: &AppState,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
) -> String {
    resolve_outer_caller_ip(state, headers, peer_ip)
        .map(ip_subnet_key)
        .unwrap_or_else(|| "local".to_string())
}

/// Resolves client IP, HTTP protocol version, and `is_proxied`.
///
/// Security invariants (P0-2 & P1-7):
/// 1. Public `X-Forwarded-For` / `X-Real-IP` are NEVER trusted unless socket peer is in `TRUSTED_PROXY_CIDRS`.
/// 2. Customer first-party Caddy `X-Oar-Client-IP` / `X-Oar-Client-HTTP-Version` are ONLY trusted
///    when `X-Oar-Proxy-Token` matches THIS specific `site`'s `proxy_secret` in constant time!
///    Tenant A's proxy secret can NEVER forge IPs for Tenant B's `site_id`!
/// 3. Uses `.rsplit(',').next()` (rightmost entry appended by the authenticated edge proxy) so a
///    misconfigured Nginx `$proxy_add_x_forwarded_for` cannot let an attacker spoof a leftmost IP,
///    and falls back to `resolve_outer_caller_ip` when `X-Oar-Client-IP` is omitted.
/// 4. Any proxied traffic sets `is_proxied = true` so `HTTP1_MODERN_BROWSER` and `tls_fp` are skipped.
pub fn resolve_ingest_client_network(
    state: &AppState,
    site: &SiteRuntimeMeta,
    headers: &HeaderMap,
    peer_ip: Option<IpAddr>,
    req_version: Version,
) -> (IpAddr, String, bool) {
    let default_proto = match req_version {
        Version::HTTP_3 => "HTTP/3.0",
        Version::HTTP_2 => "HTTP/2.0",
        Version::HTTP_11 => "HTTP/1.1",
        Version::HTTP_10 => "HTTP/1.0",
        _ => "HTTP/1.1",
    }
    .to_string();

    let outer_ip = resolve_outer_caller_ip(state, headers, peer_ip);

    if let Some(got_token) = headers
        .get("x-oar-proxy-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        && !site.proxy_secret.is_empty()
        && ct_eq(got_token.as_bytes(), site.proxy_secret.as_bytes())
    {
        let client_ip = headers
            .get("x-oar-client-ip")
            .and_then(|v| v.to_str().ok())
            .and_then(|raw| {
                raw.rsplit(',')
                    .map(str::trim)
                    .find_map(|part| part.parse::<IpAddr>().ok())
            })
            .map(canonicalize_ip)
            .or(outer_ip)
            .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        let proto = headers
            .get("x-oar-client-http-version")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= 24)
            .map(ToString::to_string)
            .unwrap_or(default_proto);
        return (client_ip, proto, true);
    }

    let peer_is_trusted_proxy = state.trust_proxy_headers
        && peer_ip.is_some_and(|ip| {
            state.trusted_proxy_cidrs.is_empty()
                || crate::dynamic_config::ip_matches_any_cidr(
                    &ip.to_string(),
                    &state.trusted_proxy_cidrs,
                )
        });
    if peer_is_trusted_proxy {
        let ip = outer_ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
        return (ip, default_proto, true);
    }

    let ip = peer_ip
        .map(canonicalize_ip)
        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    (ip, default_proto, false)
}

fn is_prefetch_request(headers: &HeaderMap) -> bool {
    let check = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().contains("prefetch"))
    };
    check("purpose") || check("sec-purpose") || check("x-purpose") || check("x-moz")
}

fn subnet_kind_for_ip(ip: IpAddr) -> &'static str {
    match canonicalize_ip(ip) {
        IpAddr::V4(_) => "v4_24",
        IpAddr::V6(_) => "v6_64",
    }
}

async fn ingest_body_site(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_ingest(
        state,
        None,
        connect_info.map(|Extension(ci)| ci),
        version,
        headers,
        body,
    )
    .await
}

async fn ingest_path_site(
    State(state): State<AppState>,
    Path(site_id): Path<String>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_ingest(
        state,
        Some(site_id),
        connect_info.map(|Extension(ci)| ci),
        version,
        headers,
        body,
    )
    .await
}

async fn handle_ingest(
    state: AppState,
    path_site_id: Option<String>,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Ok(_permit) = state.analytics.ingest_semaphore.clone().try_acquire_owned() else {
        return attach_credential_free_cors(
            (StatusCode::SERVICE_UNAVAILABLE, "ingest_busy").into_response(),
            origin,
        );
    };

    let envelope: IngestEnvelope = match serde_json::from_slice(&body) {
        Ok(e) => e,
        Err(_) => {
            return attach_credential_free_cors(
                (StatusCode::BAD_REQUEST, "invalid_json").into_response(),
                origin,
            );
        }
    };

    let site_id = match path_site_id
        .or(envelope.site_id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 64)
    {
        Some(id) => id,
        None => {
            return attach_credential_free_cors(
                (StatusCode::BAD_REQUEST, "missing_site_id").into_response(),
                origin,
            );
        }
    };

    let wire_events: Vec<WireEvent> = if envelope.events.is_empty() {
        vec![envelope.single]
    } else {
        envelope.events.into_iter().take(20).collect()
    };
    let batch_cost = wire_events.len().max(1) as u32;

    // Validate site_id format and resolve via cache + pre-DB miss limiter BEFORE allocating per-site
    // buckets or querying `query_pool` (Round-2 High #3 & Round-3 High #1).
    if !crate::analytics::is_valid_site_id_format(&site_id) {
        if !state
            .analytics
            .rate_limiter
            .allow_n("__unknown__", 60, batch_cost)
        {
            return attach_credential_free_cors(
                StatusCode::TOO_MANY_REQUESTS.into_response(),
                origin,
            );
        }
        return attach_credential_free_cors(
            (StatusCode::BAD_REQUEST, "invalid_site_id").into_response(),
            origin,
        );
    }

    let peer_ip = connect_info.map(|ConnectInfo(addr)| addr.ip());
    let caller_miss_subnet = resolve_caller_miss_subnet(&state, &headers, peer_ip);

    let site = match state
        .analytics
        .get_site_meta_public(
            &site_id,
            &state.config_crypto,
            &caller_miss_subnet,
            "__unknown__",
            60,
            batch_cost,
        )
        .await
    {
        crate::analytics::PublicSiteLookup::Found(s) => *s,
        crate::analytics::PublicSiteLookup::RateLimited => {
            return attach_credential_free_cors(
                StatusCode::TOO_MANY_REQUESTS.into_response(),
                origin,
            );
        }
        crate::analytics::PublicSiteLookup::NotFound => {
            return attach_credential_free_cors(StatusCode::NOT_FOUND.into_response(), origin);
        }
        crate::analytics::PublicSiteLookup::Unavailable => {
            return attach_credential_free_cors(
                (StatusCode::SERVICE_UNAVAILABLE, "db_unavailable").into_response(),
                origin,
            );
        }
    };

    if !state.analytics.rate_limiter.allow_n(
        &site.id,
        state.analytics.config.site_rps_limit,
        batch_cost,
    ) {
        state
            .analytics
            .counters
            .events_dropped_rate_limited
            .fetch_add(u64::from(batch_cost), Ordering::Relaxed);
        return attach_credential_free_cors(StatusCode::TOO_MANY_REQUESTS.into_response(), origin);
    }

    if let Some(orig) = origin
        && state.is_deployed_env()
        && !origin_matches_site(&site, orig)
    {
        return attach_credential_free_cors(StatusCode::FORBIDDEN.into_response(), None);
    }

    let (client_ip, http_proto, is_proxied) =
        resolve_ingest_client_network(&state, &site, &headers, peer_ip, version);
    if crate::api::check_ip_blacklist(&state, &client_ip.to_string()).is_err() {
        return attach_credential_free_cors(StatusCode::FORBIDDEN.into_response(), origin);
    }
    let ua = headers
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let parsed_ua = parse_user_agent(&ua);
    let geo = state.analytics.geoip.lookup(client_ip);
    let crawler = state.analytics.crawlers.match_crawler(client_ip, &ua);
    let is_prefetch = is_prefetch_request(&headers);
    let asn_label = match (geo.asn, geo.asn_org.as_deref()) {
        (Some(n), Some(org)) => truncate_clean_text(&format!("AS{n} {org}"), 96),
        (Some(n), None) => format!("AS{n}"),
        (None, Some(org)) => truncate_clean_text(org, 96),
        (None, None) => String::new(),
    };

    let policy = ScoringPolicy {
        adguard_mode: site.adguard_mode,
        shadow_active: site.is_shadow_active(),
        consent_free: site.consent_free,
        honeypot_enabled: site.honeypot_enabled,
        android_sensors_enabled: site.android_sensors_enabled,
        env_corroboration_enabled: site.env_corroboration_enabled,
        clean_max_score: site.clean_max_score,
        suspect_max_score: site.suspect_max_score,
    };

    let total_events = wire_events.len();
    let mut accepted = 0usize;
    let mut rt_redis_visitors: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut rt_redis_pv_count: i64 = 0;
    let now_ts = Utc::now().timestamp();
    let skind_str = subnet_kind_for_ip(client_ip);

    for (idx, ev) in wire_events.into_iter().enumerate() {
        // Server-configured `site.consent_free` is the sole authoritative switch for anti-cheat,
        // blocklist, scoring, and Layer-3 clustering; untrusted client `ev.cf` MUST NEVER
        // downgrade server-side risk controls.
        let consent_free = site.consent_free;
        let (ip_hash, ip_subnet_hash) = hash_visitor_ip(&site.site_pepper, client_ip, consent_free);
        let subnet_kind = (!consent_free).then(|| skind_str.to_string());
        // Always HMAC-pseudonymize `fp_hash` with `site_pepper` so stored identifiers are
        // site-isolated and cryptographically shreddable on site deletion!
        let fp_hash = if consent_free {
            None
        } else {
            ev.fp
                .as_deref()
                .map(|s| truncate_clean_text(s, 64))
                .filter(|s| !s.is_empty() && s != "—" && s != "-" && s != "*")
                .map(|raw_fp| pseudonymize_fp_hash(&site.site_pepper, &raw_fp))
        };
        let matched_blocklist = state.analytics.is_composite_blocklisted(
            &site.id,
            ip_subnet_hash.as_deref(),
            fp_hash.as_deref(),
        );
        let burst_key = ip_subnet_hash.as_deref().unwrap_or(ip_hash.as_str());
        let burst_count = if idx == 0 {
            state
                .analytics
                .burst_tracker
                .record_and_count(&site.id, burst_key)
        } else {
            state
                .analytics
                .burst_tracker
                .peek_count(&site.id, burst_key)
                .max(1)
        };

        let sig = ev.x.clone().unwrap_or_default();
        let req_ctx = RequestContext {
            ua: ua.clone(),
            parsed_ua: parsed_ua.clone(),
            accept_language_present: headers.contains_key("accept-language"),
            accept_header_present: headers.contains_key("accept"),
            sec_fetch_present: headers.contains_key("sec-fetch-site")
                || headers.contains_key("sec-fetch-mode"),
            http_version: http_proto.clone(),
            is_proxied,
            is_prefetch,
            geo: geo.clone(),
            crawler: crawler.clone(),
            matched_composite_blocklist: matched_blocklist,
            recent_subnet_burst_count: burst_count,
            has_interaction: ev.hi.unwrap_or(0) > 0,
            engaged_ms: ev.eng.unwrap_or(0).clamp(0, 86_400_000),
            scroll_pct: ev.scr.unwrap_or(0).clamp(0, 100),
        };
        let outcome = score_request(&req_ctx, &sig, &policy);

        // Auto-add short-TTL composite blocklist on non-prefetch honeypot hit ONLY when BOTH
        // server-observed `ip_subnet_hash` AND non-empty, non-wildcard `fp_hash` are present
        // (NEVER `"*"` -> High #10 & Round-2 High #2).
        let auto_blocklist = if policy.honeypot_enabled
            && sig.x8 > 0
            && !is_prefetch
            && let (Some(sub_hash), Some(fp_key)) = (&ip_subnet_hash, &fp_hash)
            && !fp_key.is_empty()
            && fp_key != "*"
        {
            let exp = Utc::now() + chrono::Duration::hours(24);
            state
                .analytics
                .cache_blocklist_entry(&site.id, sub_hash.clone(), fp_key.clone(), exp);
            Some((
                subnet_kind_for_ip(client_ip).to_string(),
                sub_hash.clone(),
                fp_key.clone(),
            ))
        } else {
            None
        };

        let kind = match ev.kind.as_deref().unwrap_or("pageview") {
            "pageview" => "pageview",
            "event" => "event",
            "leave" => "leave",
            "vitals" => "vitals",
            _ => "event",
        }
        .to_string();
        let path = scrub_url_path_pii(ev.path.as_deref().unwrap_or("/"));
        let raw_ref = ev
            .r#ref
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| headers.get(REFERER).and_then(|v| v.to_str().ok()));
        let (mut ref_host, mut is_ai_ref) = normalize_referrer_host_for_domains(
            raw_ref,
            &site.allowed_domains,
            site.primary_domain(),
        );
        let utm_source = ev
            .utm_s
            .as_deref()
            .and_then(|raw_s| {
                normalize_source_label(raw_s, &site.allowed_domains, site.primary_domain())
            })
            .map(|(label, is_ai)| {
                if ref_host == "Direct" {
                    ref_host = label.clone();
                    is_ai_ref = is_ai;
                }
                truncate_clean_text(&label, 96)
            })
            .filter(|s| !s.is_empty());
        let utm_medium = ev.utm_medium_clean().filter(|s| !s.is_empty());
        // Pseudonymize raw ad-click token (`gclid`/`fbclid`) with `site_pepper` (or omit under consent_free)
        // so plaintext click tokens never persist after GDPR crypto-shredding!
        let click_id = if consent_free {
            ev.cid
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|_| "paid_click".to_string())
        } else {
            ev.cid
                .as_deref()
                .map(|s| truncate_clean_text(s, 64))
                .filter(|s| !s.is_empty())
                .map(|raw_cid| {
                    format!(
                        "cid_{}",
                        pseudonymize_value(&site.site_pepper, "cid", &raw_cid, false)
                    )
                })
        };
        let channel_group = classify_channel_group(
            &ref_host,
            is_ai_ref,
            utm_medium.as_deref(),
            click_id.as_deref(),
        )
        .to_string();

        let ft_source = if consent_free {
            None
        } else {
            ev.ft.as_ref().and_then(|f| {
                if let Some(raw_s) = f.s.as_deref().filter(|s| !s.trim().is_empty()) {
                    normalize_source_label(raw_s, &site.allowed_domains, site.primary_domain())
                        .map(|(h, _)| truncate_clean_text(&h, 96))
                        .filter(|s| !s.is_empty())
                } else if let Some(raw_r) = f.r.as_deref().filter(|s| !s.trim().is_empty()) {
                    let (h, _) = normalize_referrer_host_for_domains(
                        Some(raw_r),
                        &site.allowed_domains,
                        site.primary_domain(),
                    );
                    let clean = truncate_clean_text(&h, 96);
                    (!clean.is_empty()).then_some(clean)
                } else {
                    None
                }
            })
        };

        let visitor_id = if consent_free {
            pseudonymize_value(
                &site.site_pepper,
                "cf_vid",
                &format!("{ip_hash}:{ua}"),
                true,
            )
        } else {
            let raw_vid = ev
                .vid
                .as_deref()
                .map(|s| truncate_clean_text(s, 64))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| ip_hash.clone());
            pseudonymize_value(&site.site_pepper, "vid", &raw_vid, false)
        };
        let session_id = if consent_free {
            // Under consent_free, group multi-page (MPA & SPA) human visits within a 30-minute
            // sliding window into a daily-salted session pseudonym with ZERO client cookies or storage!
            // Bots/crawlers use stateless `now_ts / 1800` so floods never touch in-memory maps.
            let epoch = if matches!(
                outcome.verdict,
                TrafficVerdict::Bot | TrafficVerdict::Crawler
            ) {
                now_ts / 1800
            } else {
                state
                    .analytics
                    .realtime_mem
                    .resolve_consent_free_session_epoch(&site.id, &visitor_id, now_ts)
            };
            pseudonymize_value(
                &site.site_pepper,
                "cf_sid",
                &format!("{visitor_id}:{epoch}"),
                true,
            )
        } else {
            let raw_sid = ev
                .sid
                .as_deref()
                .map(|s| truncate_clean_text(s, 64))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{visitor_id}:s"));
            pseudonymize_value(&site.site_pepper, "sid", &raw_sid, false)
        };

        // Update realtime online presence for clean human traffic (and suspect only when not bot/crawler;
        // restrict online count & 30m sparkline to `Clean` so bots/scrapers don't inflate online visitors!)
        if outcome.verdict == TrafficVerdict::Clean {
            let is_pv = kind == "pageview";
            state
                .analytics
                .realtime_mem
                .touch(&site.id, &visitor_id, &path, now_ts, is_pv);
            if state.redis.is_some() {
                rt_redis_visitors.insert(visitor_id.clone());
                if is_pv {
                    rt_redis_pv_count += 1;
                }
            }
        }

        let screen_size = match (ev.sw, ev.sh) {
            (Some(w), Some(h)) if w > 0 && h > 0 => format!("{}x{}", w.min(9999), h.min(9999)),
            _ => String::new(),
        };

        let queued = QueuedAnalyticsEvent {
            site_id: site.id.clone(),
            received_at: Utc::now(), // Strictly server receive time as partition key (P1-8)
            kind,
            visitor_id,
            session_id,
            path,
            referrer_host: Some(ref_host),
            channel_group,
            country: geo.country.clone().unwrap_or_default(),
            region: geo.region.clone().unwrap_or_default(),
            city: geo.city.clone().unwrap_or_default(),
            asn_label: asn_label.clone(),
            browser: parsed_ua.browser.clone(),
            os: parsed_ua.os.clone(),
            device: parsed_ua.device.clone(),
            screen_size,
            utm_source,
            utm_campaign: ev
                .utm_c
                .as_deref()
                .map(|s| truncate_clean_text(s, 96))
                .filter(|s| !s.is_empty()),
            utm_medium,
            ft_source,
            click_id,
            event_name: ev
                .ev
                .as_deref()
                .map(|s| truncate_clean_text(s, 64))
                .filter(|s| !s.is_empty()),
            revenue_cents: ev.rev.unwrap_or(0).clamp(0, 100_000_000_000),
            engaged_ms: ev.eng.unwrap_or(0).clamp(0, 86_400_000),
            scroll_pct: ev.scr.unwrap_or(0).clamp(0, 100),
            rage_clicks: ev.rc.unwrap_or(0).clamp(0, 1000),
            dead_clicks: ev.dc.unwrap_or(0).clamp(0, 1000),
            js_errors: ev.je.unwrap_or(0).clamp(0, 1000),
            lcp_ms: ev
                .lcp
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 120_000.0),
            inp_ms: ev
                .inp
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 60_000.0),
            cls_score: ev.cls.filter(|v| v.is_finite() && *v >= 0.0 && *v <= 10.0),
            fcp_ms: ev
                .fcp
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 120_000.0),
            ttfb_ms: ev
                .ttfb
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 120_000.0),
            ip_subnet_hash,
            fp_hash,
            subnet_kind,
            user_agent: if consent_free {
                String::new()
            } else {
                truncate_clean_text(&ua, 240)
            },
            verdict: outcome.verdict.as_str().to_string(),
            crawler_category: outcome.crawler_category,
            crawler_verified: outcome.crawler_verified,
            bot_score: outcome.score,
            bot_flags: outcome.flags_mask,
            proxied: is_proxied,
            auto_blocklist,
        };

        if state.analytics.ingest_tx.try_send(queued).is_ok() {
            state
                .analytics
                .counters
                .events_ingested
                .fetch_add(1, Ordering::Relaxed);
            accepted += 1;
        } else {
            // Count ALL remaining events in this batch that could not be enqueued (High #12).
            let dropped = total_events.saturating_sub(idx) as u64;
            state
                .analytics
                .counters
                .events_dropped_queue_full
                .fetch_add(dropped, Ordering::Relaxed);
            return attach_credential_free_cors(
                (StatusCode::SERVICE_UNAVAILABLE, "queue_full").into_response(),
                origin,
            );
        }
    }

    // Single bounded, deduplicated Redis realtime pipeline per HTTP request (High #10).
    if !rt_redis_visitors.is_empty()
        && let Some(mut redis) = state.redis.clone()
        && let Ok(rt_permit) = state
            .analytics
            .redis_rt_semaphore
            .clone()
            .try_acquire_owned()
    {
        let key = format!("pulse:rt:{}", site.id);
        let pv_key = format!("pulse:rt_pv:{}", site.id);
        let minute_bucket = now_ts / 60;
        let cutoff = now_ts - 300;
        let members: Vec<String> = rt_redis_visitors.into_iter().collect();
        tokio::spawn(async move {
            let _permit = rt_permit;
            let mut pipe = redis::pipe();
            for member in &members {
                pipe.cmd("ZADD").arg(&key).arg(now_ts).arg(member).ignore();
            }
            pipe.cmd("ZREMRANGEBYSCORE")
                .arg(&key)
                .arg("-inf")
                .arg(cutoff)
                .ignore()
                .cmd("EXPIRE")
                .arg(&key)
                .arg(600)
                .ignore();
            if rt_redis_pv_count > 0 {
                // Atomically increment the current minute bucket, refresh the 40m TTL, and prune
                // expired minute fields whenever `HLEN > 45` so `pulse:rt_pv:{site_id}` stays O(1)
                // bounded even on high-traffic sites whose dashboard is never opened.
                const RT_PV_HINCRBY_PRUNE_LUA: &str = "\
                    redis.call('HINCRBY', KEYS[1], ARGV[1], ARGV[2]) \
                    redis.call('EXPIRE', KEYS[1], 2400) \
                    if redis.call('HLEN', KEYS[1]) > 45 then \
                        local cutoff = tonumber(ARGV[1]) - 35 \
                        local stale = {} \
                        for _, f in ipairs(redis.call('HKEYS', KEYS[1])) do \
                            local n = tonumber(f) \
                            if not n or n < cutoff then \
                                stale[#stale + 1] = f \
                            end \
                        end \
                        for i = 1, #stale, 1000 do \
                            redis.call('HDEL', KEYS[1], unpack(stale, i, math.min(i + 999, #stale))) \
                        end \
                    end \
                    return 1";
                pipe.cmd("EVAL")
                    .arg(RT_PV_HINCRBY_PRUNE_LUA)
                    .arg(1)
                    .arg(&pv_key)
                    .arg(minute_bucket)
                    .arg(rt_redis_pv_count)
                    .ignore();
            }
            let _: Result<(), _> = pipe.query_async(&mut redis).await;
        });
    }

    attach_credential_free_cors(
        (
            StatusCode::ACCEPTED,
            axum::Json(json!({ "accepted": accepted })),
        )
            .into_response(),
        origin,
    )
}

impl WireEvent {
    fn utm_medium_clean(&self) -> Option<String> {
        self.utm_m
            .as_deref()
            .map(|s| truncate_clean_text(s, 64))
            .filter(|s| !s.is_empty())
    }
}

async fn verify_body_site(
    State(state): State<AppState>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_verify(
        state,
        None,
        connect_info.map(|Extension(ci)| ci),
        version,
        headers,
        body,
    )
    .await
}

async fn verify_path_site(
    State(state): State<AppState>,
    Path(site_id): Path<String>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    handle_verify(
        state,
        Some(site_id),
        connect_info.map(|Extension(ci)| ci),
        version,
        headers,
        body,
    )
    .await
}

async fn handle_verify(
    state: AppState,
    path_site_id: Option<String>,
    connect_info: Option<ConnectInfo<SocketAddr>>,
    version: Version,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let origin = headers
        .get(ORIGIN)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let Ok(_permit) = state.analytics.ingest_semaphore.clone().try_acquire_owned() else {
        return attach_credential_free_cors(
            (
                StatusCode::SERVICE_UNAVAILABLE,
                axum::Json(json!({ "ok": true, "reason": "ingest_busy" })),
            )
                .into_response(),
            origin,
        );
    };

    state
        .analytics
        .counters
        .verify_requests
        .fetch_add(1, Ordering::Relaxed);

    let payload: VerifyPayload = match serde_json::from_slice(&body) {
        Ok(p) => p,
        Err(_) => {
            return attach_credential_free_cors(
                (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({ "ok": true, "reason": "bad_request" })),
                )
                    .into_response(),
                origin,
            );
        }
    };

    let site_id = match path_site_id
        .or(payload.site_id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s.len() <= 64)
    {
        Some(id) => id,
        None => {
            return attach_credential_free_cors(
                (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({ "ok": true, "reason": "missing_site_id" })),
                )
                    .into_response(),
                origin,
            );
        }
    };

    if !crate::analytics::is_valid_site_id_format(&site_id) {
        if !state.analytics.rate_limiter.allow("__unknown__", 60) {
            return attach_credential_free_cors(
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    axum::Json(json!({ "ok": true, "reason": "rate_limited" })),
                )
                    .into_response(),
                origin,
            );
        }
        return attach_credential_free_cors(
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({ "ok": true, "reason": "invalid_site_id" })),
            )
                .into_response(),
            origin,
        );
    }

    let peer_ip = connect_info.map(|ConnectInfo(addr)| addr.ip());
    let caller_miss_subnet = resolve_caller_miss_subnet(&state, &headers, peer_ip);

    let site = match state
        .analytics
        .get_site_meta_public(
            &site_id,
            &state.config_crypto,
            &caller_miss_subnet,
            "__unknown__",
            60,
            1,
        )
        .await
    {
        crate::analytics::PublicSiteLookup::Found(s) => *s,
        crate::analytics::PublicSiteLookup::RateLimited => {
            return attach_credential_free_cors(
                (
                    StatusCode::TOO_MANY_REQUESTS,
                    axum::Json(json!({ "ok": true, "reason": "rate_limited" })),
                )
                    .into_response(),
                origin,
            );
        }
        crate::analytics::PublicSiteLookup::NotFound => {
            return attach_credential_free_cors(
                (
                    StatusCode::NOT_FOUND,
                    axum::Json(json!({ "ok": true, "reason": "site_not_found" })),
                )
                    .into_response(),
                origin,
            );
        }
        crate::analytics::PublicSiteLookup::Unavailable => {
            return attach_credential_free_cors(
                (
                    StatusCode::SERVICE_UNAVAILABLE,
                    axum::Json(json!({ "ok": true, "reason": "db_unavailable" })),
                )
                    .into_response(),
                origin,
            );
        }
    };

    if !state
        .analytics
        .rate_limiter
        .allow(&site.id, state.analytics.config.site_rps_limit)
    {
        return attach_credential_free_cors(
            (
                StatusCode::TOO_MANY_REQUESTS,
                axum::Json(json!({ "ok": true, "reason": "rate_limited" })),
            )
                .into_response(),
            origin,
        );
    }

    if let Some(orig) = origin
        && state.is_deployed_env()
        && !origin_matches_site(&site, orig)
    {
        return attach_credential_free_cors(StatusCode::FORBIDDEN.into_response(), None);
    }

    let (client_ip, http_proto, is_proxied) =
        resolve_ingest_client_network(&state, &site, &headers, peer_ip, version);
    if crate::api::check_ip_blacklist(&state, &client_ip.to_string()).is_err() {
        return attach_credential_free_cors(StatusCode::FORBIDDEN.into_response(), origin);
    }
    let ua = headers
        .get(USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let parsed_ua = parse_user_agent(&ua);
    let geo = state.analytics.geoip.lookup(client_ip);
    let crawler = state.analytics.crawlers.match_crawler(client_ip, &ua);
    let is_prefetch = is_prefetch_request(&headers);
    let net_binding = ip_subnet_key(client_ip);
    let (ip_hash, ip_subnet_hash) =
        hash_visitor_ip(&site.site_pepper, client_ip, site.consent_free);
    let fp_hash = if site.consent_free {
        None
    } else {
        payload
            .fp
            .as_deref()
            .map(|s| truncate_clean_text(s, 64))
            .filter(|s| !s.is_empty() && s != "—" && s != "-" && s != "*")
            .map(|raw_fp| pseudonymize_fp_hash(&site.site_pepper, &raw_fp))
    };
    let blocked = state.analytics.is_composite_blocklisted(
        &site.id,
        ip_subnet_hash.as_deref(),
        fp_hash.as_deref(),
    );

    let burst_key = ip_subnet_hash.as_deref().unwrap_or(ip_hash.as_str());
    let verify_burst = state
        .analytics
        .burst_tracker
        .record_and_count(&site.id, &format!("v:{burst_key}"));
    let ingest_burst = state
        .analytics
        .burst_tracker
        .peek_count(&site.id, burst_key);
    let burst_count = verify_burst.max(ingest_burst);

    let sig = payload.x.unwrap_or_default();
    let has_active_automation_tell = parsed_ua.is_automation_ua
        || sig.x1 > 0
        || sig.x2 > 0
        || sig.x10 == Some(1)
        || (site.honeypot_enabled && sig.x8 > 0 && !is_prefetch)
        || burst_count >= 15;

    let shadow_active = site.is_shadow_active();

    // Fast path: verify bound anti-replay `_pv_v` state token (P0-4), re-evaluating
    // `verified.sc` against the site's CURRENT `adguard_mode` and `shadow_active` (Item #37).
    // Crawlers, active automation tells (`x1`/`x2`/`x8`/`x10`), and burst subnets NEVER take fast-path!
    if !blocked
        && !site.consent_free
        && crawler.is_none()
        && !has_active_automation_tell
        && let Some(ref state_tok) = payload.state
        && !state_tok.is_empty()
        && let Some(verified) =
            verify_pv_v_token(&site.site_pepper, state_tok, &site.id, &net_binding, &ua)
        && !verified.cr
    {
        let has_hi = payload.hi.unwrap_or(0) > 0;
        let allow_now = adguard_allow_for_score(
            site.adguard_mode,
            verified.sc,
            shadow_active,
            geo.is_datacenter,
            has_hi,
        );
        if !allow_now {
            state
                .analytics
                .counters
                .verify_blocked
                .fetch_add(1, Ordering::Relaxed);
        } else if shadow_active
            && site.adguard_mode != crate::analytics::scoring::AdGuardMode::Off
            && !adguard_allow_for_score(
                site.adguard_mode,
                verified.sc,
                false,
                geo.is_datacenter,
                has_hi,
            )
        {
            state
                .analytics
                .counters
                .verify_shadow_flagged
                .fetch_add(1, Ordering::Relaxed);
        }
        return attach_credential_free_cors(
            (
                StatusCode::OK,
                axum::Json(json!({
                    "ok": allow_now,
                    "shadow": shadow_active,
                    "score": verified.sc,
                    "cached": true,
                    "state": state_tok,
                })),
            )
                .into_response(),
            origin,
        );
    }

    let req_ctx = RequestContext {
        ua: ua.clone(),
        parsed_ua,
        accept_language_present: headers.contains_key("accept-language"),
        accept_header_present: headers.contains_key("accept"),
        sec_fetch_present: headers.contains_key("sec-fetch-site")
            || headers.contains_key("sec-fetch-mode"),
        http_version: http_proto,
        is_proxied,
        is_prefetch,
        geo,
        crawler,
        matched_composite_blocklist: blocked,
        recent_subnet_burst_count: burst_count,
        has_interaction: payload.hi.unwrap_or(0) > 0,
        engaged_ms: 0,
        scroll_pct: 0,
    };
    let policy = ScoringPolicy {
        adguard_mode: site.adguard_mode,
        shadow_active,
        consent_free: site.consent_free,
        honeypot_enabled: site.honeypot_enabled,
        android_sensors_enabled: site.android_sensors_enabled,
        env_corroboration_enabled: site.env_corroboration_enabled,
        clean_max_score: site.clean_max_score,
        suspect_max_score: site.suspect_max_score,
    };
    let outcome = score_request(&req_ctx, &sig, &policy);

    if !outcome.ad_allow {
        state
            .analytics
            .counters
            .verify_blocked
            .fetch_add(1, Ordering::Relaxed);
    } else if outcome.ad_shadow
        && outcome.ad_reason != "clean"
        && outcome.ad_reason != "adguard_off"
    {
        state
            .analytics
            .counters
            .verify_shadow_flagged
            .fetch_add(1, Ordering::Relaxed);
    }

    // Refuse to issue `_pv_v` tokens for any detected crawler (including declared crawlers that
    // fell through to standard IVT scoring) so they can never obtain or replay a pass token.
    let issued_state = if site.consent_free
        || req_ctx.crawler.is_some()
        || outcome.verdict == crate::analytics::scoring::TrafficVerdict::Crawler
    {
        None
    } else {
        Some(issue_pv_v_token(
            &site.site_pepper,
            &site.id,
            &net_binding,
            &ua,
            outcome.score,
            outcome.ad_allow,
            false,
            1800,
        ))
    };

    attach_credential_free_cors(
        (
            StatusCode::OK,
            axum::Json(json!({
                "ok": outcome.ad_allow,
                "shadow": outcome.ad_shadow,
                "score": outcome.score,
                "verdict": outcome.verdict.as_str(),
                "reason": outcome.ad_reason,
                "cached": false,
                "state": issued_state,
            })),
        )
            .into_response(),
        origin,
    )
}

/// Server-side Nginx / Caddy edge HTML/crawler batch ingestion (`/_pulse/{site_id}/edge-ingest`).
/// Requires that specific site's `X-Oar-Proxy-Token` (constant-time comparison).
async fn edge_ingest_handler(
    State(state): State<AppState>,
    Path(site_id): Path<String>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    axum::Json(batch): axum::Json<EdgeIngestBatch>,
) -> Response {
    let Ok(_permit) = state.analytics.ingest_semaphore.clone().try_acquire_owned() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    // Require non-empty `X-Oar-Proxy-Token` BEFORE DB lookup or per-site bucket charge, and
    // verify `ct_eq` BEFORE debiting `"edge:{site.id}"` (Round-3 High #1 & Medium #4).
    let Some(got_token) = headers
        .get("x-oar-proxy-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    else {
        if !state.analytics.rate_limiter.allow("edge:__unknown__", 30) {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !crate::analytics::is_valid_site_id_format(&site_id) {
        if !state.analytics.rate_limiter.allow("edge:__unknown__", 30) {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let peer_ip = connect_info.map(|Extension(ConnectInfo(addr))| addr.ip());
    let caller_miss_subnet = resolve_caller_miss_subnet(&state, &headers, peer_ip);
    let site = match state
        .analytics
        .get_site_meta_public(
            &site_id,
            &state.config_crypto,
            &caller_miss_subnet,
            "edge:__unknown__",
            30,
            1,
        )
        .await
    {
        crate::analytics::PublicSiteLookup::Found(s) => *s,
        crate::analytics::PublicSiteLookup::RateLimited => {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        crate::analytics::PublicSiteLookup::NotFound => {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        crate::analytics::PublicSiteLookup::Unavailable => {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    if !ct_eq(got_token.as_bytes(), site.proxy_secret.as_bytes()) {
        if !state.analytics.rate_limiter.allow("edge:__unknown__", 30) {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if !state
        .analytics
        .rate_limiter
        .allow(&format!("edge:{}", site.id), 30)
    {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }

    let now = Utc::now();
    let bucket_hour = now
        .with_minute(0)
        .and_then(|d| d.with_second(0))
        .and_then(|d| d.with_nanosecond(0))
        .unwrap_or(now);
    let html_reqs = batch.html_requests.clamp(0, 100_000_000);

    // Seed row first so concurrent first-of-hour requests serialize on `SELECT ... FOR UPDATE`
    // and never lose `top_agents` (Round-2 Medium #11).
    let mut tx = match state.analytics.ingest_pool.begin().await {
        Ok(t) => t,
        Err(err) => {
            tracing::warn!(%err, site_id = %site.id, "edge_ingest begin tx failed");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };
    if let Err(err) = sqlx::query(
        "INSERT INTO analytics_edge_hourly (site_id, bucket_hour, html_requests, top_agents, updated_at)
         VALUES ($1, $2, 0, '[]'::jsonb, now())
         ON CONFLICT (site_id, bucket_hour) DO NOTHING",
    )
    .bind(&site.id)
    .bind(bucket_hour)
    .execute(&mut *tx)
    .await
    {
        tracing::warn!(%err, site_id = %site.id, "edge_ingest seed row failed");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let existing_agents: Option<Value> = match sqlx::query_scalar(
        "SELECT top_agents FROM analytics_edge_hourly
         WHERE site_id = $1 AND bucket_hour = $2
         FOR UPDATE",
    )
    .bind(&site.id)
    .bind(bucket_hour)
    .fetch_optional(&mut *tx)
    .await
    {
        Ok(v) => v,
        Err(err) => {
            tracing::warn!(%err, site_id = %site.id, "edge_ingest select failed");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    };

    let mut merged_counts: std::collections::HashMap<String, i64> =
        std::collections::HashMap::new();
    if let Some(Value::Array(arr)) = existing_agents {
        for item in arr {
            if let Some(ua) = item.get("user_agent").and_then(Value::as_str) {
                let reqs = item.get("requests").and_then(Value::as_i64).unwrap_or(0);
                *merged_counts.entry(ua.to_string()).or_insert(0) += reqs;
            }
        }
    }
    for a in batch.agents.into_iter().take(50) {
        let ua = truncate_clean_text(&a.ua, 200);
        if !ua.is_empty() {
            *merged_counts.entry(ua).or_insert(0) += a.requests.clamp(0, 100_000_000);
        }
    }
    let mut merged_vec: Vec<(String, i64)> = merged_counts.into_iter().collect();
    merged_vec.sort_by_key(|a| std::cmp::Reverse(a.1));
    merged_vec.truncate(50);
    let clean_agents: Vec<Value> = merged_vec
        .into_iter()
        .map(|(ua, reqs)| json!({ "user_agent": ua, "requests": reqs }))
        .collect();

    if let Err(err) = sqlx::query(
        "UPDATE analytics_edge_hourly
         SET html_requests = html_requests + $3,
             top_agents = $4,
             updated_at = now()
         WHERE site_id = $1 AND bucket_hour = $2",
    )
    .bind(&site.id)
    .bind(bucket_hour)
    .bind(html_reqs)
    .bind(Value::Array(clean_agents))
    .execute(&mut *tx)
    .await
    {
        tracing::warn!(%err, site_id = %site.id, "edge_ingest update failed");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if let Err(err) = tx.commit().await {
        tracing::warn!(%err, site_id = %site.id, "edge_ingest commit failed");
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }

    (StatusCode::ACCEPTED, axum::Json(json!({ "ok": true }))).into_response()
}

/// Spawns the background batch writer that drains `mpsc::Receiver<QueuedAnalyticsEvent>`
/// into daily-partitioned `analytics_events` using the dedicated `ingest_pool`, with
/// `analytics_events_quarantine` fallback and full drain on `shutdown_rx`.
pub fn spawn_batch_writer(
    runtime: crate::analytics::AnalyticsRuntime,
    mut rx: mpsc::Receiver<QueuedAnalyticsEvent>,
    mut shutdown_rx: watch::Receiver<bool>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut buf: Vec<QueuedAnalyticsEvent> = Vec::with_capacity(BATCH_MAX_EVENTS);
        let mut interval = tokio::time::interval(BATCH_FLUSH_INTERVAL);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                maybe_ev = rx.recv() => {
                    match maybe_ev {
                        Some(ev) => {
                            buf.push(ev);
                            while buf.len() < BATCH_MAX_EVENTS {
                                match rx.try_recv() {
                                    Ok(next) => buf.push(next),
                                    Err(_) => break,
                                }
                            }
                            if buf.len() >= BATCH_MAX_EVENTS {
                                flush_batch(&runtime, &mut buf).await;
                            }
                        }
                        None => break,
                    }
                }
                _ = interval.tick() => {
                    if !buf.is_empty() {
                        flush_batch(&runtime, &mut buf).await;
                    }
                }
                () = crate::state::wait_for_shutdown(&mut shutdown_rx) => {
                    while let Ok(ev) = rx.try_recv() {
                        buf.push(ev);
                        if buf.len() >= BATCH_MAX_EVENTS {
                            flush_batch(&runtime, &mut buf).await;
                        }
                    }
                    if !buf.is_empty() {
                        flush_batch(&runtime, &mut buf).await;
                    }
                    tracing::info!("analytics batch writer drained cleanly on shutdown");
                    break;
                }
            }
        }
    })
}

async fn flush_batch(
    runtime: &crate::analytics::AnalyticsRuntime,
    buf: &mut Vec<QueuedAnalyticsEvent>,
) {
    if buf.is_empty() {
        return;
    }
    let batch: Vec<QueuedAnalyticsEvent> = std::mem::take(buf);
    let mut dirty_buckets: std::collections::HashSet<(String, DateTime<Utc>)> =
        std::collections::HashSet::new();
    let mut active_sites: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut auto_blocks: std::collections::HashMap<(String, String, String), String> =
        std::collections::HashMap::new();

    for ev in &batch {
        if let Some((ref skind, ref sub_hash, ref fp_key)) = ev.auto_blocklist {
            auto_blocks.insert(
                (ev.site_id.clone(), sub_hash.clone(), fp_key.clone()),
                skind.clone(),
            );
        }
    }

    // Fast path: single transactional bulk UNNEST INSERT filtered to active sites only (High #12).
    if let Some(rows_written) = insert_batch_events_tx(&runtime.ingest_pool, &batch).await {
        runtime
            .counters
            .events_written
            .fetch_add(rows_written, Ordering::Relaxed);
        for ev in &batch {
            let hour = ev
                .received_at
                .with_minute(0)
                .and_then(|d| d.with_second(0))
                .and_then(|d| d.with_nanosecond(0))
                .unwrap_or(ev.received_at);
            dirty_buckets.insert((ev.site_id.clone(), hour));
            active_sites.insert(ev.site_id.clone());
        }
    } else {
        // Fallback: isolate failing events individually into quarantine without losing healthy rows.
        for ev in &batch {
            match insert_single_event(&runtime.ingest_pool, ev).await {
                Ok(rows_written) => {
                    if rows_written > 0 {
                        runtime
                            .counters
                            .events_written
                            .fetch_add(rows_written, Ordering::Relaxed);
                        let hour = ev
                            .received_at
                            .with_minute(0)
                            .and_then(|d| d.with_second(0))
                            .and_then(|d| d.with_nanosecond(0))
                            .unwrap_or(ev.received_at);
                        dirty_buckets.insert((ev.site_id.clone(), hour));
                        active_sites.insert(ev.site_id.clone());
                    }
                }
                Err(()) => {
                    match sqlx::query(
                        "INSERT INTO analytics_events_quarantine (site_id, received_at, payload)
                         VALUES ($1, $2, $3)",
                    )
                    .bind(&ev.site_id)
                    .bind(ev.received_at)
                    .bind(json!({
                        "kind": ev.kind,
                        "path": ev.path,
                        "verdict": ev.verdict,
                        "bot_score": ev.bot_score,
                    }))
                    .execute(&runtime.ingest_pool)
                    .await
                    {
                        Ok(_) => {
                            runtime
                                .counters
                                .events_quarantined
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        Err(err) => {
                            tracing::warn!(%err, site_id = %ev.site_id, "analytics quarantine insert failed; event dropped");
                            runtime
                                .counters
                                .events_dropped_queue_full
                                .fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
        }
    }

    // Batch upsert dirty buckets in ONE query, strictly filtered to active non-deleted sites
    // so a hard-deleted workspace cannot cause FK `23503` and soft-deleted sites never resurrect
    // rollups. Uses monotonic `clock_timestamp()` so `marked_at` never moves backwards.
    if !dirty_buckets.is_empty() {
        let mut sids = Vec::with_capacity(dirty_buckets.len());
        let mut hours = Vec::with_capacity(dirty_buckets.len());
        for (sid, hr) in dirty_buckets {
            sids.push(sid);
            hours.push(hr);
        }
        if let Err(err) = sqlx::query(
            "INSERT INTO analytics_rollup_dirty (site_id, bucket_hour, marked_at)
             SELECT t.s, t.h, clock_timestamp()
             FROM UNNEST($1::text[], $2::timestamptz[]) AS t(s, h)
             JOIN analytics_sites st ON st.id = t.s AND st.deleted_at IS NULL
             JOIN workspaces w ON w.id = st.workspace_id AND w.suspended_at IS NULL
             ON CONFLICT (site_id, bucket_hour) DO UPDATE
             SET marked_at = GREATEST(analytics_rollup_dirty.marked_at + interval '1 microsecond', clock_timestamp())",
        )
        .bind(&sids)
        .bind(&hours)
        .execute(&runtime.ingest_pool)
        .await
        {
            tracing::warn!(%err, "failed to batch upsert analytics_rollup_dirty");
        }
    }

    // Batch mark `has_data = true` in ONE query for active non-deleted, non-suspended sites only.
    if !active_sites.is_empty() {
        let site_vec: Vec<String> = active_sites.into_iter().collect();
        if let Err(err) = sqlx::query(
            "UPDATE analytics_sites st SET has_data = true, updated_at = now()
             FROM workspaces w
             WHERE st.id = ANY($1)
               AND st.workspace_id = w.id
               AND w.suspended_at IS NULL
               AND st.has_data = false
               AND st.deleted_at IS NULL",
        )
        .bind(&site_vec)
        .execute(&runtime.ingest_pool)
        .await
        {
            tracing::warn!(%err, "failed to update analytics_sites.has_data");
        }
    }

    // Batch persist deduplicated auto-honeypot composite blocklist entries strictly filtered to
    // active non-deleted sites (prevents FK `23503` on hard-deleted sites & resurrection on
    // soft-deleted sites), using PG `now()` + `updated_at` (High #7 & #10).
    if !auto_blocks.is_empty() {
        let mut sids = Vec::with_capacity(auto_blocks.len());
        let mut skinds = Vec::with_capacity(auto_blocks.len());
        let mut sub_hashes = Vec::with_capacity(auto_blocks.len());
        let mut fp_keys = Vec::with_capacity(auto_blocks.len());
        for ((sid, sub_hash, fp_key), skind) in auto_blocks {
            if fp_key.is_empty() || fp_key == "*" {
                continue;
            }
            sids.push(sid);
            skinds.push(skind);
            sub_hashes.push(sub_hash);
            fp_keys.push(fp_key);
        }
        if !sids.is_empty()
            && let Err(err) = sqlx::query(
                "INSERT INTO analytics_blocklist (site_id, subnet_kind, ip_subnet_hash, fp_hash, reason, updated_at, expires_at)
                 SELECT t.s, t.sk, t.sub, t.fp, 'honeypot_auto', now(), now() + interval '24 hours'
                 FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[]) AS t(s, sk, sub, fp)
                 JOIN analytics_sites st ON st.id = t.s AND st.deleted_at IS NULL
                 JOIN workspaces w ON w.id = st.workspace_id AND w.suspended_at IS NULL
                 ON CONFLICT (site_id, ip_subnet_hash, fp_hash)
                 DO UPDATE SET updated_at = now(),
                               expires_at = GREATEST(analytics_blocklist.expires_at, now() + interval '24 hours'),
                               hits = analytics_blocklist.hits + 1",
            )
            .bind(&sids)
            .bind(&skinds)
            .bind(&sub_hashes)
            .bind(&fp_keys)
            .execute(&runtime.ingest_pool)
            .await
        {
            tracing::warn!(%err, "failed to batch persist auto-honeypot composite blocklist entries");
        }
    }
}

async fn insert_batch_events_tx(pool: &PgPool, batch: &[QueuedAnalyticsEvent]) -> Option<u64> {
    let Ok(mut tx) = pool.begin().await else {
        return None;
    };
    let n = batch.len();
    let mut site_ids = Vec::with_capacity(n);
    let mut received_ats = Vec::with_capacity(n);
    let mut kinds = Vec::with_capacity(n);
    let mut visitor_ids = Vec::with_capacity(n);
    let mut session_ids = Vec::with_capacity(n);
    let mut paths = Vec::with_capacity(n);
    let mut referrer_hosts = Vec::with_capacity(n);
    let mut channel_groups = Vec::with_capacity(n);
    let mut countries = Vec::with_capacity(n);
    let mut regions = Vec::with_capacity(n);
    let mut cities = Vec::with_capacity(n);
    let mut asn_labels = Vec::with_capacity(n);
    let mut browsers = Vec::with_capacity(n);
    let mut oss = Vec::with_capacity(n);
    let mut devices = Vec::with_capacity(n);
    let mut screen_sizes = Vec::with_capacity(n);
    let mut utm_sources = Vec::with_capacity(n);
    let mut utm_campaigns = Vec::with_capacity(n);
    let mut utm_mediums = Vec::with_capacity(n);
    let mut ft_sources = Vec::with_capacity(n);
    let mut click_ids = Vec::with_capacity(n);
    let mut event_names = Vec::with_capacity(n);
    let mut revenue_cents = Vec::with_capacity(n);
    let mut engaged_mss = Vec::with_capacity(n);
    let mut scroll_pcts = Vec::with_capacity(n);
    let mut rage_clickss = Vec::with_capacity(n);
    let mut dead_clickss = Vec::with_capacity(n);
    let mut js_errorss = Vec::with_capacity(n);
    let mut lcp_mss = Vec::with_capacity(n);
    let mut inp_mss = Vec::with_capacity(n);
    let mut cls_scores = Vec::with_capacity(n);
    let mut fcp_mss = Vec::with_capacity(n);
    let mut ttfb_mss = Vec::with_capacity(n);
    let mut ip_subnet_hashes = Vec::with_capacity(n);
    let mut fp_hashes = Vec::with_capacity(n);
    let mut subnet_kinds = Vec::with_capacity(n);
    let mut user_agents = Vec::with_capacity(n);
    let mut verdicts = Vec::with_capacity(n);
    let mut crawler_categories = Vec::with_capacity(n);
    let mut crawler_verifieds = Vec::with_capacity(n);
    let mut bot_scores = Vec::with_capacity(n);
    let mut bot_flagss = Vec::with_capacity(n);
    let mut proxieds = Vec::with_capacity(n);

    for ev in batch {
        site_ids.push(ev.site_id.as_str());
        received_ats.push(ev.received_at);
        kinds.push(ev.kind.as_str());
        visitor_ids.push(ev.visitor_id.as_str());
        session_ids.push(ev.session_id.as_str());
        paths.push(ev.path.as_str());
        referrer_hosts.push(ev.referrer_host.as_deref());
        channel_groups.push(ev.channel_group.as_str());
        countries.push(ev.country.as_str());
        regions.push(ev.region.as_str());
        cities.push(ev.city.as_str());
        asn_labels.push(ev.asn_label.as_str());
        browsers.push(ev.browser.as_str());
        oss.push(ev.os.as_str());
        devices.push(ev.device.as_str());
        screen_sizes.push(ev.screen_size.as_str());
        utm_sources.push(ev.utm_source.as_deref());
        utm_campaigns.push(ev.utm_campaign.as_deref());
        utm_mediums.push(ev.utm_medium.as_deref());
        ft_sources.push(ev.ft_source.as_deref());
        click_ids.push(ev.click_id.as_deref());
        event_names.push(ev.event_name.as_deref());
        revenue_cents.push(ev.revenue_cents);
        engaged_mss.push(ev.engaged_ms);
        scroll_pcts.push(ev.scroll_pct);
        rage_clickss.push(ev.rage_clicks);
        dead_clickss.push(ev.dead_clicks);
        js_errorss.push(ev.js_errors);
        lcp_mss.push(ev.lcp_ms);
        inp_mss.push(ev.inp_ms);
        cls_scores.push(ev.cls_score);
        fcp_mss.push(ev.fcp_ms);
        ttfb_mss.push(ev.ttfb_ms);
        ip_subnet_hashes.push(ev.ip_subnet_hash.as_deref());
        fp_hashes.push(ev.fp_hash.as_deref());
        subnet_kinds.push(ev.subnet_kind.as_deref());
        user_agents.push(ev.user_agent.as_str());
        verdicts.push(ev.verdict.as_str());
        crawler_categories.push(ev.crawler_category.as_deref());
        crawler_verifieds.push(ev.crawler_verified);
        bot_scores.push(ev.bot_score);
        bot_flagss.push(ev.bot_flags);
        proxieds.push(ev.proxied);
    }

    let res = sqlx::query(
        "INSERT INTO analytics_events (
            site_id, received_at, kind, visitor_id, session_id, path,
            referrer_host, channel_group, country, region, city, asn_label,
            browser, os, device, screen_size,
            utm_source, utm_campaign, utm_medium, ft_source, click_id,
            event_name, revenue_cents, engaged_ms, scroll_pct,
            rage_clicks, dead_clicks, js_errors,
            lcp_ms, inp_ms, cls_score, fcp_ms, ttfb_ms,
            ip_subnet_hash, fp_hash, subnet_kind, user_agent,
            verdict, crawler_category, crawler_verified, bot_score, bot_flags, proxied
        )
        SELECT
            t.site_id, t.received_at, t.kind, t.visitor_id, t.session_id, t.path,
            t.referrer_host, t.channel_group, t.country, t.region, t.city, t.asn_label,
            t.browser, t.os, t.device, t.screen_size,
            t.utm_source, t.utm_campaign, t.utm_medium, t.ft_source, t.click_id,
            t.event_name, t.revenue_cents, t.engaged_ms, t.scroll_pct,
            t.rage_clicks, t.dead_clicks, t.js_errors,
            t.lcp_ms, t.inp_ms, t.cls_score, t.fcp_ms, t.ttfb_ms,
            t.ip_subnet_hash, t.fp_hash, t.subnet_kind, t.user_agent,
            t.verdict, t.crawler_category, t.crawler_verified, t.bot_score, t.bot_flags, t.proxied
        FROM UNNEST(
            $1::text[], $2::timestamptz[], $3::text[], $4::text[], $5::text[], $6::text[],
            $7::text[], $8::text[], $9::text[], $10::text[], $11::text[], $12::text[],
            $13::text[], $14::text[], $15::text[], $16::text[],
            $17::text[], $18::text[], $19::text[], $20::text[], $21::text[],
            $22::text[], $23::bigint[], $24::integer[], $25::smallint[],
            $26::smallint[], $27::smallint[], $28::smallint[],
            $29::double precision[], $30::double precision[], $31::double precision[], $32::double precision[], $33::double precision[],
            $34::text[], $35::text[], $36::text[], $37::text[],
            $38::text[], $39::text[], $40::boolean[], $41::smallint[], $42::integer[], $43::boolean[]
        ) WITH ORDINALITY AS t(
            site_id, received_at, kind, visitor_id, session_id, path,
            referrer_host, channel_group, country, region, city, asn_label,
            browser, os, device, screen_size,
            utm_source, utm_campaign, utm_medium, ft_source, click_id,
            event_name, revenue_cents, engaged_ms, scroll_pct,
            rage_clicks, dead_clicks, js_errors,
            lcp_ms, inp_ms, cls_score, fcp_ms, ttfb_ms,
            ip_subnet_hash, fp_hash, subnet_kind, user_agent,
            verdict, crawler_category, crawler_verified, bot_score, bot_flags, proxied,
            ord
        )
        JOIN analytics_sites st ON st.id = t.site_id AND st.deleted_at IS NULL
        JOIN workspaces w ON w.id = st.workspace_id AND w.suspended_at IS NULL
        ORDER BY t.ord ASC",
    )
    .bind(&site_ids)
    .bind(&received_ats)
    .bind(&kinds)
    .bind(&visitor_ids)
    .bind(&session_ids)
    .bind(&paths)
    .bind(&referrer_hosts)
    .bind(&channel_groups)
    .bind(&countries)
    .bind(&regions)
    .bind(&cities)
    .bind(&asn_labels)
    .bind(&browsers)
    .bind(&oss)
    .bind(&devices)
    .bind(&screen_sizes)
    .bind(&utm_sources)
    .bind(&utm_campaigns)
    .bind(&utm_mediums)
    .bind(&ft_sources)
    .bind(&click_ids)
    .bind(&event_names)
    .bind(&revenue_cents)
    .bind(&engaged_mss)
    .bind(&scroll_pcts)
    .bind(&rage_clickss)
    .bind(&dead_clickss)
    .bind(&js_errorss)
    .bind(&lcp_mss)
    .bind(&inp_mss)
    .bind(&cls_scores)
    .bind(&fcp_mss)
    .bind(&ttfb_mss)
    .bind(&ip_subnet_hashes)
    .bind(&fp_hashes)
    .bind(&subnet_kinds)
    .bind(&user_agents)
    .bind(&verdicts)
    .bind(&crawler_categories)
    .bind(&crawler_verifieds)
    .bind(&bot_scores)
    .bind(&bot_flagss)
    .bind(&proxieds)
    .execute(&mut *tx)
    .await;

    match res {
        Ok(done) => tx.commit().await.ok().map(|()| done.rows_affected()),
        Err(err) => {
            tracing::warn!(%err, batch_len = n, "bulk analytics_events UNNEST insert failed; falling back to per-event quarantine");
            None
        }
    }
}

async fn insert_single_event(pool: &PgPool, ev: &QueuedAnalyticsEvent) -> Result<u64, ()> {
    let res = sqlx::query(
        "INSERT INTO analytics_events (
            site_id, received_at, kind, visitor_id, session_id, path,
            referrer_host, channel_group, country, region, city, asn_label,
            browser, os, device, screen_size,
            utm_source, utm_campaign, utm_medium, ft_source, click_id,
            event_name, revenue_cents, engaged_ms, scroll_pct,
            rage_clicks, dead_clicks, js_errors,
            lcp_ms, inp_ms, cls_score, fcp_ms, ttfb_ms,
            ip_subnet_hash, fp_hash, subnet_kind, user_agent,
            verdict, crawler_category, crawler_verified, bot_score, bot_flags, proxied
        )
        SELECT
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9, $10, $11, $12,
            $13, $14, $15, $16,
            $17, $18, $19, $20, $21,
            $22, $23, $24, $25,
            $26, $27, $28,
            $29, $30, $31, $32, $33,
            $34, $35, $36, $37,
            $38, $39, $40, $41, $42, $43
        FROM analytics_sites st
        JOIN workspaces w ON w.id = st.workspace_id AND w.suspended_at IS NULL
        WHERE st.id = $1 AND st.deleted_at IS NULL",
    )
    .bind(&ev.site_id)
    .bind(ev.received_at)
    .bind(&ev.kind)
    .bind(&ev.visitor_id)
    .bind(&ev.session_id)
    .bind(&ev.path)
    .bind(&ev.referrer_host)
    .bind(&ev.channel_group)
    .bind(&ev.country)
    .bind(&ev.region)
    .bind(&ev.city)
    .bind(&ev.asn_label)
    .bind(&ev.browser)
    .bind(&ev.os)
    .bind(&ev.device)
    .bind(&ev.screen_size)
    .bind(&ev.utm_source)
    .bind(&ev.utm_campaign)
    .bind(&ev.utm_medium)
    .bind(&ev.ft_source)
    .bind(&ev.click_id)
    .bind(&ev.event_name)
    .bind(ev.revenue_cents)
    .bind(ev.engaged_ms)
    .bind(ev.scroll_pct)
    .bind(ev.rage_clicks)
    .bind(ev.dead_clicks)
    .bind(ev.js_errors)
    .bind(ev.lcp_ms)
    .bind(ev.inp_ms)
    .bind(ev.cls_score)
    .bind(ev.fcp_ms)
    .bind(ev.ttfb_ms)
    .bind(&ev.ip_subnet_hash)
    .bind(&ev.fp_hash)
    .bind(&ev.subnet_kind)
    .bind(&ev.user_agent)
    .bind(&ev.verdict)
    .bind(&ev.crawler_category)
    .bind(ev.crawler_verified)
    .bind(ev.bot_score)
    .bind(ev.bot_flags)
    .bind(ev.proxied)
    .execute(pool)
    .await;

    match res {
        Ok(done) => Ok(done.rows_affected()),
        Err(err) => {
            tracing::warn!(?err, site_id = %ev.site_id, "analytics_events insert failed; routing to quarantine");
            Err(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::PerSiteTokenBuckets;
    use crate::analytics::scoring::AdGuardMode;
    use crate::oauth::OAuthConfig;
    use crate::storage::LocalStorage;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Instant;
    use tokio::sync::broadcast;
    use uuid::Uuid;

    fn test_state(trust_proxy: bool, trusted_cidrs: Vec<String>) -> AppState {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let pool = rt.block_on(async {
            sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
                .unwrap()
        });
        let (hub, _) = broadcast::channel(8);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(LocalStorage::new(PathBuf::from(".data/test_analytics")));
        AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef0123456789".to_string(),
            hub,
            storage,
            "https://app.oarchat.com".to_string(),
            trust_proxy,
            OAuthConfig::default(),
            rx,
        )
        .with_trusted_proxy_cidrs(trusted_cidrs)
    }

    fn site_meta(id: &str, proxy_secret: &str) -> SiteRuntimeMeta {
        SiteRuntimeMeta {
            id: id.to_string(),
            workspace_id: Uuid::new_v4(),
            name: id.to_string(),
            allowed_domains: vec!["example.com".to_string()],
            timezone: "UTC".to_string(),
            proxy_secret: proxy_secret.to_string(),
            site_pepper: vec![0x42; 32],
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
            cached_at: Instant::now(),
        }
    }

    #[test]
    fn cross_tenant_proxy_secret_cannot_forge_client_ip() {
        let state = test_state(false, Vec::new());
        let site_b = site_meta("site-b", "prx_tenant_b_secret_32bytes_strong_token");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-oar-proxy-token",
            HeaderValue::from_static("prx_tenant_a_wrong_secret"),
        );
        headers.insert("x-oar-client-ip", HeaderValue::from_static("8.8.8.8"));
        headers.insert(
            "x-oar-client-http-version",
            HeaderValue::from_static("HTTP/2.0"),
        );
        headers.insert("x-forwarded-for", HeaderValue::from_static("1.1.1.1"));

        let peer: IpAddr = "203.0.113.50".parse().unwrap();
        let (ip, proto, proxied) =
            resolve_ingest_client_network(&state, &site_b, &headers, Some(peer), Version::HTTP_11);
        assert_eq!(
            ip, peer,
            "mismatched site proxy secret must fall back to socket peer IP"
        );
        assert_eq!(proto, "HTTP/1.1");
        assert!(!proxied);
    }

    #[test]
    fn matching_site_proxy_secret_trusts_client_ip_and_marks_proxied() {
        let state = test_state(false, Vec::new());
        let site_a = site_meta("site-a", "prx_tenant_a_secret_32bytes_strong_token");
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-oar-proxy-token",
            HeaderValue::from_static("prx_tenant_a_secret_32bytes_strong_token"),
        );
        headers.insert("x-oar-client-ip", HeaderValue::from_static("198.51.100.77"));
        headers.insert(
            "x-oar-client-http-version",
            HeaderValue::from_static("HTTP/2.0"),
        );

        let peer: IpAddr = "203.0.113.50".parse().unwrap();
        let (ip, proto, proxied) =
            resolve_ingest_client_network(&state, &site_a, &headers, Some(peer), Version::HTTP_11);
        assert_eq!(ip, "198.51.100.77".parse::<IpAddr>().unwrap());
        assert_eq!(proto, "HTTP/2.0");
        assert!(
            proxied,
            "first-party proxied request must set proxied=true to skip HTTP/1.x false positives"
        );
    }

    #[test]
    fn x_oar_client_ip_uses_rightmost_entry_and_falls_back_to_trusted_proxy_ip() {
        let state = test_state(true, vec!["10.0.0.0/8".to_string()]);
        let site_a = site_meta("site-a", "prx_tenant_a_secret_32bytes_strong_token");

        // Misconfigured upstream `$proxy_add_x_forwarded_for` (`attacker_spoof, real_visitor`):
        // MUST extract rightmost `198.51.100.88`, NEVER attacker-prepended `66.249.66.1`!
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-oar-proxy-token",
            HeaderValue::from_static("prx_tenant_a_secret_32bytes_strong_token"),
        );
        headers.insert(
            "x-oar-client-ip",
            HeaderValue::from_static("66.249.66.1, 198.51.100.88"),
        );
        let peer: IpAddr = "10.0.0.5".parse().unwrap();
        let (ip, _, proxied) =
            resolve_ingest_client_network(&state, &site_a, &headers, Some(peer), Version::HTTP_11);
        assert_eq!(ip, "198.51.100.88".parse::<IpAddr>().unwrap());
        assert!(proxied);

        // Missing `X-Oar-Client-IP` behind trusted outer reverse proxy falls back to `X-Forwarded-For`
        // client IP (`203.0.113.99`) rather than `10.0.0.5` / `127.0.0.1`.
        let mut headers_no_oar_ip = HeaderMap::new();
        headers_no_oar_ip.insert(
            "x-oar-proxy-token",
            HeaderValue::from_static("prx_tenant_a_secret_32bytes_strong_token"),
        );
        headers_no_oar_ip.insert("x-forwarded-for", HeaderValue::from_static("203.0.113.99"));
        let (fallback_ip, _, _) = resolve_ingest_client_network(
            &state,
            &site_a,
            &headers_no_oar_ip,
            Some(peer),
            Version::HTTP_11,
        );
        assert_eq!(fallback_ip, "203.0.113.99".parse::<IpAddr>().unwrap());
    }

    #[test]
    fn per_site_rate_limiter_isolates_noisy_neighbor_from_healthy_site() {
        let buckets = PerSiteTokenBuckets::default();
        // Exhaust site-flood burst (30 tokens at rps=10)
        for _ in 0..35 {
            let _ = buckets.allow("site-flood", 10);
        }
        assert!(!buckets.allow("site-flood", 10));
        // Healthy tenant site must remain completely unaffected
        assert!(buckets.allow("site-healthy", 10));
    }

    #[tokio::test]
    async fn untrusted_client_cf_1_cannot_bypass_server_anticheat_blocklist_or_clustering() {
        use crate::analytics::AnalyticsRuntime;
        use crate::analytics::config::AnalyticsConfig;
        use crate::analytics::scoring::{
            FLAG_ANDROID_SENSOR_STATIC, FLAG_CANVAS_UNIFORM, FLAG_COMPOSITE_BLOCKLIST,
            FLAG_HONEYPOT, FLAG_SWIFTSHADER,
        };

        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
            .unwrap();
        let (analytics, mut ingest_rx) =
            AnalyticsRuntime::new(AnalyticsConfig::default(), pool.clone(), pool.clone());

        let mut site = site_meta("site-non-cf", "prx_secret");
        site.consent_free = false;
        let peer_ip: IpAddr = "198.51.100.42".parse().unwrap();
        let (_, expected_subnet_hash) = hash_visitor_ip(&site.site_pepper, peer_ip, false);
        let expected_subnet_hash = expected_subnet_hash.expect("non-cf subnet hash");
        let expected_fp_hash = pseudonymize_fp_hash(&site.site_pepper, "fp_attacker");
        analytics.cache_blocklist_entry(
            &site.id,
            expected_subnet_hash.clone(),
            expected_fp_hash.clone(),
            Utc::now() + chrono::Duration::hours(2),
        );
        analytics.insert_site_meta_for_test(site.clone());

        let (hub, _) = broadcast::channel(8);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(LocalStorage::new(PathBuf::from(".data/test_analytics_cf")));
        let state = AppState::with_optional_redis(
            pool,
            None,
            "test-jwt-secret-0123456789abcdef0123456789".to_string(),
            hub,
            storage,
            "https://app.oarchat.com".to_string(),
            false,
            OAuthConfig::default(),
            rx,
        )
        .with_analytics(analytics);

        let mut headers = HeaderMap::new();
        headers.insert(
            USER_AGENT,
            HeaderValue::from_static(
                "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 Chrome/131.0.0.0 Mobile Safari/537.36",
            ),
        );
        headers.insert("accept-language", HeaderValue::from_static("en-US"));
        headers.insert("accept", HeaderValue::from_static("*/*"));
        headers.insert("sec-fetch-site", HeaderValue::from_static("same-origin"));

        let body = serde_json::to_vec(&json!({
            "site_id": "site-non-cf",
            "events": [{
                "kind": "pageview",
                "cf": 1,
                "vid": "vid_bot_1",
                "sid": "sid_bot_1",
                "path": "/ads",
                "fp": "fp_attacker",
                "x": { "x7": 1, "x8": 1, "x10": 1, "x13": 1 }
            }]
        }))
        .unwrap();

        let resp = handle_ingest(
            state.clone(),
            None,
            Some(ConnectInfo(SocketAddr::new(peer_ip, 50000))),
            Version::HTTP_2,
            headers,
            axum::body::Bytes::from(body),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::ACCEPTED);

        let ev = ingest_rx
            .try_recv()
            .expect("queued analytics event must be emitted");
        assert_eq!(
            ev.ip_subnet_hash.as_deref(),
            Some(expected_subnet_hash.as_str()),
            "client cf=1 MUST NOT strip server ip_subnet_hash on non-consent_free site"
        );
        assert_eq!(
            ev.fp_hash.as_deref(),
            Some(expected_fp_hash.as_str()),
            "client cf=1 MUST NOT strip fp_hash on non-consent_free site"
        );
        assert_ne!(ev.bot_flags & FLAG_COMPOSITE_BLOCKLIST, 0);
        assert_ne!(ev.bot_flags & FLAG_SWIFTSHADER, 0);
        assert_ne!(ev.bot_flags & FLAG_CANVAS_UNIFORM, 0);
        assert_ne!(ev.bot_flags & FLAG_ANDROID_SENSOR_STATIC, 0);
        assert_ne!(ev.bot_flags & FLAG_HONEYPOT, 0);
        assert!(
            ev.auto_blocklist.is_some(),
            "honeypot auto-blocklist MUST still trigger when client sends cf=1 on non-cf site"
        );
        assert_eq!(ev.verdict, "bot");
    }
}
