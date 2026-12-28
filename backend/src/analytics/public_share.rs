//! Isolated Public Read-Only Share Page (`/p/{site_id}/{token}`).
//!
//! Security guarantees (P0-2, P0-5, P1-6, P1-10):
//! 1. Strictly enforces `Host == ANALYTICS_PUBLIC_HOST` — NEVER serves on `APP_BASE_URL` same-origin!
//! 2. Constant-time SHA-256 verification of the site's `public_token_hash`.
//! 3. 30-second singleflight in-memory cache so public refreshes NEVER hammer PostgreSQL.
//! 4. Strict `Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'` with ZERO
//!    inline JavaScript and full HTML escaping of every site name / path / referrer.
//! 5. Displays `IP Geolocation by DB-IP` CC-BY-4.0 attribution whenever DB-IP Lite is active.

use crate::analytics::config::{check_public_host_collision, normalize_authority_host};
use crate::analytics::query::{AnalyticsFilter, compute_breakdown, compute_overview};
use crate::analytics::{
    PublicShareCache, PublicSiteLookup, SingleflightSlot, ct_eq, is_valid_site_id_format,
};
use crate::state::AppState;
use axum::Extension;
use axum::Router;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HOST, HeaderName, HeaderValue};
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Deserialize)]
pub struct PublicShareQuery {
    #[serde(default)]
    pub period: Option<String>,
}

pub fn public_share_router(state: AppState) -> Router {
    Router::new()
        .route("/p/{site_id}/{token}", get(render_public_share_page))
        .route("/p/{site_id}/{token}/data", get(public_share_json))
        .with_state(state)
}

fn verify_public_host(state: &AppState, headers: &HeaderMap, uri: &Uri) -> Result<(), Response> {
    let Some(expected_host) = state.analytics.config.public_share_host.as_deref() else {
        return Err((
            StatusCode::NOT_FOUND,
            "Public analytics sharing is disabled until ANALYTICS_PUBLIC_HOST is configured.",
        )
            .into_response());
    };
    // Guard against DB-managed `app_base_url` / `public_api_base_url` colliding with `public_share_host` (Item #29).
    let snap = state.runtime.load();
    if check_public_host_collision(
        expected_host,
        &snap.release.app_base_url,
        Some(snap.release.public_api_base_url.as_str()),
    )
    .is_err()
    {
        return Err((
            StatusCode::MISDIRECTED_REQUEST,
            "Public share host conflicts with primary app/API origin",
        )
            .into_response());
    }
    let req_host = headers
        .get(HOST)
        .and_then(|v| v.to_str().ok())
        .and_then(normalize_authority_host)
        .or_else(|| {
            uri.host()
                .map(crate::net_guard::normalize_host)
                .or_else(|| {
                    uri.authority()
                        .map(|a| crate::net_guard::normalize_host(a.host()))
                })
        })
        .unwrap_or_default();
    let expected_bare = expected_host.trim_matches(['[', ']']);
    let host_matches = !req_host.is_empty()
        && (req_host == expected_host || req_host.trim_matches(['[', ']']) == expected_bare);
    if !host_matches {
        return Err((StatusCode::MISDIRECTED_REQUEST, "Invalid public share host").into_response());
    }
    Ok(())
}

async fn validate_share_token(
    state: &AppState,
    site_id: &str,
    token: &str,
    caller_miss_subnet: &str,
) -> Result<crate::analytics::SiteRuntimeMeta, Response> {
    let site = match state
        .analytics
        .get_site_meta_public(
            site_id,
            &state.config_crypto,
            caller_miss_subnet,
            "pub:__unknown__",
            60,
            1,
        )
        .await
    {
        PublicSiteLookup::Found(s) => *s,
        PublicSiteLookup::RateLimited => {
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        PublicSiteLookup::NotFound => {
            return Err(StatusCode::NOT_FOUND.into_response());
        }
        PublicSiteLookup::Unavailable => {
            return Err(StatusCode::SERVICE_UNAVAILABLE.into_response());
        }
    };
    let Some(expected_hash) = site.public_token_hash.as_deref() else {
        if !state.analytics.rate_limiter.allow("pub:__unknown__", 60) {
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        return Err(StatusCode::NOT_FOUND.into_response());
    };
    let got_hash = hex::encode(Sha256::digest(token.trim().as_bytes()));
    if !ct_eq(got_hash.as_bytes(), expected_hash.as_bytes()) {
        if !state.analytics.rate_limiter.allow("pub:__unknown__", 60) {
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    Ok(site)
}

/// Ensures singleflight waiters are ALWAYS released even if the leader errors or is cancelled.
struct SingleflightLeaderGuard {
    cache: Arc<PublicShareCache>,
    key: String,
    finished: bool,
}

impl SingleflightLeaderGuard {
    fn complete(mut self, payload: serde_json::Value, ttl: Duration) {
        self.cache.finish_leader(&self.key, Some((payload, ttl)));
        self.finished = true;
    }
}

impl Drop for SingleflightLeaderGuard {
    fn drop(&mut self) {
        if !self.finished {
            self.cache.finish_leader(&self.key, None);
        }
    }
}

async fn load_cached_share_snapshot(
    state: &AppState,
    site: &crate::analytics::SiteRuntimeMeta,
    period: &str,
) -> Result<serde_json::Value, Response> {
    let norm_period = match period {
        "today" | "24h" | "7d" | "30d" => period,
        _ => "7d",
    };
    let cache_key = format!("{}:{norm_period}", site.id);

    // Serve warm cache hits directly without acquiring the slow-path semaphore.
    if let Some(hit) = state.analytics.public_share_cache.get(&cache_key) {
        return Ok((*hit).clone());
    }

    // Acquire a dedicated public-share slow-path permit (NEVER `ingest_semaphore`) so
    // multi-second DB queries / singleflight waits cannot starve `/in` or `/v`.
    let Ok(_permit) = state
        .analytics
        .public_share_semaphore
        .clone()
        .try_acquire_owned()
    else {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into_response());
    };

    // True singleflight coalescing via level-triggered watch channel (High #15 & Round-2 High #4).
    for _ in 0..3 {
        match state.analytics.public_share_cache.acquire_slot(&cache_key) {
            SingleflightSlot::Hit(v) => return Ok((*v).clone()),
            SingleflightSlot::Follower(mut rx) => {
                let _ =
                    tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|&done| done)).await;
                if let Some(hit) = state.analytics.public_share_cache.get(&cache_key) {
                    return Ok((*hit).clone());
                }
                continue;
            }
            SingleflightSlot::Leader => {
                let guard = SingleflightLeaderGuard {
                    cache: Arc::clone(&state.analytics.public_share_cache),
                    key: cache_key.clone(),
                    finished: false,
                };
                let filter = AnalyticsFilter {
                    period: norm_period.to_string(),
                    ..Default::default()
                };
                let overview = compute_overview(
                    &state.analytics.query_pool,
                    &state.analytics,
                    state.redis.clone(),
                    &site.id,
                    &filter,
                )
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())?;
                let pages = compute_breakdown(
                    &state.analytics.query_pool,
                    &site.id,
                    site.consent_free,
                    "page",
                    &filter,
                    8,
                )
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())?;
                let sources = compute_breakdown(
                    &state.analytics.query_pool,
                    &site.id,
                    site.consent_free,
                    "source",
                    &filter,
                    8,
                )
                .await
                .map_err(|_| StatusCode::SERVICE_UNAVAILABLE.into_response())?;

                let payload = serde_json::json!({
                    "site_name": site.name,
                    "domain": site.primary_domain(),
                    "period": norm_period,
                    "overview": overview,
                    "top_pages": pages.rows,
                    "top_sources": sources.rows,
                    "dbip_attribution": state.analytics.geoip.status().requires_dbip_attribution,
                });
                guard.complete(payload.clone(), Duration::from_secs(30));
                return Ok(payload);
            }
        }
    }
    Err(StatusCode::SERVICE_UNAVAILABLE.into_response())
}

async fn authorize_public_share_request(
    state: &AppState,
    site_id: &str,
    token: &str,
    headers: &HeaderMap,
    uri: &Uri,
    connect_info: Option<ConnectInfo<SocketAddr>>,
) -> Result<crate::analytics::SiteRuntimeMeta, Response> {
    verify_public_host(state, headers, uri)?;
    if !is_valid_site_id_format(site_id) {
        if !state.analytics.rate_limiter.allow("pub:__unknown__", 60) {
            return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
        }
        return Err(StatusCode::NOT_FOUND.into_response());
    }
    let peer_ip = connect_info.map(|ConnectInfo(a)| a.ip());
    let caller_miss_subnet =
        crate::analytics::ingest::resolve_caller_miss_subnet(state, headers, peer_ip);
    let site = validate_share_token(state, site_id, token, &caller_miss_subnet).await?;
    if !state
        .analytics
        .rate_limiter
        .allow(&format!("pub:{}", site.id), 60)
    {
        return Err(StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    Ok(site)
}

async fn public_share_json(
    State(state): State<AppState>,
    Path((site_id, token)): Path<(String, String)>,
    Query(q): Query<PublicShareQuery>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let site = match authorize_public_share_request(
        &state,
        &site_id,
        &token,
        &headers,
        &uri,
        connect_info.map(|Extension(ci)| ci),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let period = q.period.as_deref().unwrap_or("7d");
    let data = match load_cached_share_snapshot(&state, &site, period).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    (
        StatusCode::OK,
        [
            (
                CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=30"),
            ),
            (
                HeaderName::from_static("content-security-policy"),
                HeaderValue::from_static("default-src 'none'"),
            ),
            (
                HeaderName::from_static("x-content-type-options"),
                HeaderValue::from_static("nosniff"),
            ),
        ],
        axum::Json(data),
    )
        .into_response()
}

/// Strictly escapes HTML special characters to prevent stored/reflected XSS on public pages.
pub fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

async fn render_public_share_page(
    State(state): State<AppState>,
    Path((site_id, token)): Path<(String, String)>,
    Query(q): Query<PublicShareQuery>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    uri: Uri,
) -> Response {
    let site = match authorize_public_share_request(
        &state,
        &site_id,
        &token,
        &headers,
        &uri,
        connect_info.map(|Extension(ci)| ci),
    )
    .await
    {
        Ok(s) => s,
        Err(resp) => return resp,
    };
    let period = q.period.as_deref().unwrap_or("7d");
    let data = match load_cached_share_snapshot(&state, &site, period).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };

    let site_name = html_escape(&site.name);
    let domain = html_escape(site.primary_domain());
    // Render ONLY the normalized period from `data["period"]`, never raw user input (Item #41).
    let norm_period_display = html_escape(data["period"].as_str().unwrap_or("7d"));
    let ov = &data["overview"];
    let uv = ov["uv"].as_i64().unwrap_or(0);
    let clean_pv = ov["clean_pv"].as_i64().unwrap_or(0);
    let total_pv = ov["pv"].as_i64().unwrap_or(0);
    let clean_pct = ov["clean_ratio"].as_f64().unwrap_or(1.0) * 100.0;
    let bounce_pct = ov["bounce_engaged_ratio"].as_f64().unwrap_or(0.0) * 100.0;
    let depth = ov["clean_pages_per_visitor"].as_f64().unwrap_or(0.0);

    let mut pages_html = String::new();
    if let Some(arr) = data["top_pages"].as_array() {
        for r in arr {
            let k = html_escape(r["key"].as_str().unwrap_or("/"));
            let c = r["clean_pv"].as_i64().unwrap_or(0);
            pages_html.push_str(&format!(
                "<tr><td><code>{k}</code></td><td class=\"num\">{c}</td></tr>"
            ));
        }
    }
    let mut sources_html = String::new();
    if let Some(arr) = data["top_sources"].as_array() {
        for r in arr {
            let k = html_escape(r["key"].as_str().unwrap_or("Direct"));
            let c = r["clean_pv"].as_i64().unwrap_or(0);
            sources_html.push_str(&format!("<tr><td>{k}</td><td class=\"num\">{c}</td></tr>"));
        }
    }

    let dbip_footer = if data["dbip_attribution"].as_bool().unwrap_or(false) {
        r#" · <a href="https://db-ip.com" rel="noopener noreferrer">IP Geolocation by DB-IP</a>"#
    } else {
        ""
    };

    let html = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{site_name} · OarChat Pulse Public Report</title>
<style>
  :root {{ color-scheme: light dark; --bg:#f8fafc; --card:#ffffff; --fg:#0f172a; --muted:#64748b; --line:#e2e8f0; --accent:#0b57d0; }}
  @media (prefers-color-scheme: dark) {{ :root {{ --bg:#0b0f17; --card:#111827; --fg:#f1f5f9; --muted:#94a3b8; --line:#1f2937; --accent:#60a5fa; }} }}
  body {{ margin:0; font:14px/1.5 -apple-system,BlinkMacSystemFont,"Segoe UI",sans-serif; background:var(--bg); color:var(--fg); padding:24px; }}
  .wrap {{ max-width:920px; margin:0 auto; }}
  header {{ display:flex; justify-content:space-between; align-items:center; flex-wrap:wrap; gap:12px; margin-bottom:20px; }}
  h1 {{ margin:0; font-size:20px; }}
  .sub {{ color:var(--muted); font-size:13px; }}
  .kpis {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(170px,1fr)); gap:12px; margin-bottom:20px; }}
  .card {{ background:var(--card); border:1px solid var(--line); border-radius:12px; padding:14px 16px; }}
  .lbl {{ font-size:12px; color:var(--muted); }}
  .val {{ font-size:24px; font-weight:700; margin-top:4px; font-variant-numeric:tabular-nums; }}
  .grid2 {{ display:grid; grid-template-columns:repeat(auto-fit,minmax(300px,1fr)); gap:16px; }}
  table {{ width:100%; border-collapse:collapse; margin-top:8px; }}
  td {{ padding:8px 4px; border-bottom:1px solid var(--line); }}
  td.num {{ text-align:right; font-variant-numeric:tabular-nums; font-weight:600; }}
  footer {{ margin-top:24px; font-size:12px; color:var(--muted); text-align:center; }}
  a {{ color:var(--accent); text-decoration:none; }}
</style>
</head>
<body>
<div class="wrap">
  <header>
    <div>
      <h1>{site_name}</h1>
      <div class="sub">{domain} · Read-only Public Snapshot ({norm_period_display})</div>
    </div>
    <div class="sub">Powered by OarChat Pulse</div>
  </header>
  <section class="kpis">
    <div class="card"><div class="lbl">Clean Visitors (UV)</div><div class="val">{uv}</div></div>
    <div class="card"><div class="lbl">Clean Pageviews</div><div class="val">{clean_pv}</div><div class="sub">Total: {total_pv}</div></div>
    <div class="card"><div class="lbl">Human Rate</div><div class="val">{clean_pct:.1}%</div></div>
    <div class="card"><div class="lbl">Clean Depth / Bounce</div><div class="val">{depth:.2}</div><div class="sub">Bounce {bounce_pct:.1}%</div></div>
  </section>
  <section class="grid2">
    <div class="card"><strong>Top Pages</strong><table>{pages_html}</table></div>
    <div class="card"><strong>Top Sources</strong><table>{sources_html}</table></div>
  </section>
  <footer>Isolated read-only public share (zero cookies · zero inline scripts){dbip_footer}</footer>
</div>
</body>
</html>"#,
    );

    (
        StatusCode::OK,
        [
            (
                CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (CACHE_CONTROL, HeaderValue::from_static("public, max-age=30")),
            (
                HeaderName::from_static("content-security-policy"),
                HeaderValue::from_static(
                    "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; frame-ancestors 'none'",
                ),
            ),
            (
                HeaderName::from_static("x-content-type-options"),
                HeaderValue::from_static("nosniff"),
            ),
            (
                HeaderName::from_static("referrer-policy"),
                HeaderValue::from_static("no-referrer"),
            ),
        ],
        html,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::config::AnalyticsConfig;
    use crate::analytics::scoring::AdGuardMode;
    use crate::analytics::{AnalyticsRuntime, SiteRuntimeMeta};
    use crate::oauth::OAuthConfig;
    use crate::storage::LocalStorage;
    use std::path::PathBuf;
    use std::time::Instant;
    use tokio::sync::{broadcast, watch};
    use uuid::Uuid;

    fn test_public_share_state() -> (AppState, String) {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://oarchat:test@127.0.0.1:5432/oarchat")
            .unwrap();
        let (hub, _) = broadcast::channel(8);
        let (_tx, rx) = watch::channel(false);
        let storage: Arc<dyn crate::storage::Storage> =
            Arc::new(LocalStorage::new(PathBuf::from(".data/test_analytics_pub")));
        let cfg = AnalyticsConfig {
            public_share_host: Some("share.oarchat.test".to_string()),
            ..AnalyticsConfig::default()
        };
        let (analytics, _ingest_rx) = AnalyticsRuntime::new(cfg, pool.clone(), pool.clone());

        let token = "tok_public_share_test_123456";
        let token_hash = hex::encode(Sha256::digest(token.as_bytes()));
        analytics.insert_site_meta_for_test(SiteRuntimeMeta {
            id: "site-pub-1".to_string(),
            workspace_id: Uuid::new_v4(),
            name: "Public Site".to_string(),
            allowed_domains: vec!["example.com".to_string()],
            timezone: "UTC".to_string(),
            proxy_secret: "prx_secret".to_string(),
            site_pepper: vec![0x33; 32],
            adguard_mode: AdGuardMode::Balanced,
            shadow_until: None,
            consent_free: false,
            honeypot_enabled: true,
            android_sensors_enabled: true,
            env_corroboration_enabled: true,
            clean_max_score: 29,
            suspect_max_score: 69,
            raw_retain_days: 90,
            public_token_hash: Some(token_hash),
            linked_channel_id: None,
            cached_at: Instant::now(),
        });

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
        (state, token.to_string())
    }

    fn share_headers() -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(HOST, HeaderValue::from_static("share.oarchat.test"));
        h
    }

    #[test]
    fn html_escape_neutralizes_xss_payloads() {
        assert_eq!(
            html_escape(r#"<script>alert('xss')</script>&"test""#),
            "&lt;script&gt;alert(&#39;xss&#39;)&lt;/script&gt;&amp;&quot;test&quot;"
        );
    }

    #[tokio::test]
    async fn public_share_uses_dedicated_semaphore_validates_first_and_serves_warm_cache() {
        let (state, token) = test_public_share_state();
        let uri: Uri = "/p/site-pub-1/tok/data?period=7d".parse().unwrap();

        // Exhaust ALL public_share_semaphore permits.
        let held_pub = state
            .analytics
            .public_share_semaphore
            .clone()
            .acquire_many_owned(64)
            .await
            .unwrap();
        assert_eq!(
            state.analytics.public_share_semaphore.available_permits(),
            0
        );
        // `ingest_semaphore` must remain completely untouched (256 permits).
        assert_eq!(state.analytics.ingest_semaphore.available_permits(), 256);

        // 1. Invalid site_id / bad token is rejected BEFORE touching public_share_semaphore -> 404.
        let bad_id_resp = public_share_json(
            State(state.clone()),
            Path(("bad/id!".to_string(), token.clone())),
            Query(PublicShareQuery { period: None }),
            None,
            share_headers(),
            uri.clone(),
        )
        .await;
        assert_eq!(bad_id_resp.status(), StatusCode::NOT_FOUND);

        let bad_tok_resp = public_share_json(
            State(state.clone()),
            Path(("site-pub-1".to_string(), "wrong_token".to_string())),
            Query(PublicShareQuery { period: None }),
            None,
            share_headers(),
            uri.clone(),
        )
        .await;
        assert_eq!(bad_tok_resp.status(), StatusCode::NOT_FOUND);

        // 2. Cache miss when public_share_semaphore is saturated returns 503 without touching ingest_semaphore.
        let miss_resp = public_share_json(
            State(state.clone()),
            Path(("site-pub-1".to_string(), token.clone())),
            Query(PublicShareQuery {
                period: Some("7d".to_string()),
            }),
            None,
            share_headers(),
            uri.clone(),
        )
        .await;
        assert_eq!(miss_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(state.analytics.ingest_semaphore.available_permits(), 256);

        // 3. Warm cache hit succeeds with 200 OK even when BOTH public_share_semaphore AND
        //    ingest_semaphore are completely saturated!
        let held_ingest = state
            .analytics
            .ingest_semaphore
            .clone()
            .acquire_many_owned(256)
            .await
            .unwrap();
        assert!(matches!(
            state
                .analytics
                .public_share_cache
                .acquire_slot("site-pub-1:7d"),
            SingleflightSlot::Leader
        ));
        state.analytics.public_share_cache.finish_leader(
            "site-pub-1:7d",
            Some((
                serde_json::json!({
                    "site_name": "Public Site",
                    "domain": "example.com",
                    "period": "7d",
                    "overview": { "uv": 42, "clean_pv": 99, "pv": 100 },
                    "top_pages": [],
                    "top_sources": [],
                    "dbip_attribution": false
                }),
                Duration::from_secs(30),
            )),
        );

        let warm_json_resp = public_share_json(
            State(state.clone()),
            Path(("site-pub-1".to_string(), token.clone())),
            Query(PublicShareQuery {
                period: Some("7d".to_string()),
            }),
            None,
            share_headers(),
            uri.clone(),
        )
        .await;
        assert_eq!(warm_json_resp.status(), StatusCode::OK);

        let warm_html_resp = render_public_share_page(
            State(state.clone()),
            Path(("site-pub-1".to_string(), token)),
            Query(PublicShareQuery {
                period: Some("7d".to_string()),
            }),
            None,
            share_headers(),
            uri,
        )
        .await;
        assert_eq!(warm_html_resp.status(), StatusCode::OK);

        drop(held_ingest);
        drop(held_pub);
    }
}
