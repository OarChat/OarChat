use crate::audit;
use crate::auth::{
    hash_password, hash_password_for_state, normalize_email, token_sha256,
    validate_password_with_policy, verify_password_for_state,
};
use crate::dynamic_config::{
    ALL_DOMAINS, NOTIFY_CHANNEL, build_masked_map, generate_random_hex, render_mail_template,
    validate_domain_config_with_prev,
};
use crate::email_tokens;
use crate::error::{ApiError, ApiResult};
use crate::files;
use crate::ratelimit;
use crate::realtime;
use crate::state::AppState;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State};
use axum::http::header::{
    CACHE_CONTROL, CONTENT_ENCODING, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, SET_COOKIE,
    USER_AGENT,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Row, postgres::PgRow};
use std::collections::{BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use uuid::Uuid;

type St = State<AppState>;
type ApiJson<T = Value> = ApiResult<Json<T>>;

const ADMIN_SESSION_COOKIE: &str = "oarchat_ops_session";
mod ops_console_embedded {
    include!(concat!(env!("OUT_DIR"), "/ops_console_embedded.rs"));
}
const OPS_WASM_STRICT_CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; img-src 'self' blob: data:; font-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; object-src 'none'";
const OPS_FONT_INTER_LATIN: &[u8] = include_bytes!("../assets/ops_fonts/inter-latin-var.woff2");
const OPS_FONT_INTER_EXT: &[u8] = include_bytes!("../assets/ops_fonts/inter-ext-var.woff2");
const OPS_FONT_MONO_400: &[u8] = include_bytes!("../assets/ops_fonts/ibm-plex-mono-400.woff2");
const OPS_FONT_MONO_500: &[u8] = include_bytes!("../assets/ops_fonts/ibm-plex-mono-500.woff2");
const OPS_FONT_MONO_600: &[u8] = include_bytes!("../assets/ops_fonts/ibm-plex-mono-600.woff2");

macro_rules! priv_items {
    ($($i:item)*) => { $($i)* };
}

macro_rules! jmap {
    ($($k:literal : $v:expr),* $(,)?) => {{
        let mut m = Map::new();
        $(m.insert(($k).to_string(), json!($v));)*
        Value::Object(m)
    }};
}
macro_rules! sql_q { ($sql:expr $(, $b:expr)* $(,)?) => { sqlx::query($sql)$(.bind($b))* }; }
macro_rules! sql_s { ($sql:expr $(, $b:expr)* $(,)?) => { sqlx::query_scalar($sql)$(.bind($b))* }; }
macro_rules! routes { ($app:ident; $($path:literal => $route:expr),+ $(,)?) => {{ $( $app = $app.route($path, $route); )+ }}; }
macro_rules! op_audit {
    ($ex:expr, $auth:expr, $tkt:expr, $act:expr, $tt:expr, $tid:expr, $rsn:expr, $diff:expr) => {
        write_operator_audit($ex, $auth, $tkt, $act, $tt, $tid, $rsn, $diff).await?
    };
}
macro_rules! ops_ep {
    ($name:ident ($st:ident, $auth:ident, $method:ident, $perm:expr $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, headers: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $auth = require_operator(&headers, &$st, Method::$method, $perm, false).await?;
            $body
        }
    };
}
macro_rules! ops_auth_ep {
    ($name:ident ($st:ident, $auth:ident, $method:ident $(; $($args:tt)+)?) -> $ret:ty $body:block) => {
        async fn $name(State($st): St, headers: HeaderMap $(, $($args)+)?) -> ApiResult<$ret> {
            let $auth = require_operator(&headers, &$st, Method::$method, None, true).await?;
            $body
        }
    };
}

pub fn router(state: AppState) -> Router {
    let proxy_state = state.clone();
    let mut app = Router::new();
    for p in [
        "/",
        "/login",
        "/overview",
        "/config",
        "/config/{tab}",
        "/license",
        "/mail-outbox",
        "/tenants",
        "/users-recovery",
        "/security-ops",
        "/staff-admins",
    ] {
        app = app.route(p, get(serve_admin_spa));
    }
    routes! { app;
        "/ops/assets/fonts/{file}" => get(serve_ops_font), "/ops/assets/app/{*path}" => get(serve_ops_console_asset),
        "/ops/v1/auth/bootstrap-status" => get(bootstrap_status), "/ops/v1/auth/setup-dev" => post(setup_dev_first_operator),
        "/ops/v1/auth/login" => post(admin_login), "/ops/v1/auth/logout" => post(admin_logout), "/ops/v1/auth/me" => get(admin_me),
        "/ops/v1/auth/totp/setup" => post(setup_totp), "/ops/v1/auth/totp/enable" => post(enable_totp), "/ops/v1/auth/totp/disable" => post(disable_totp),
        "/ops/v1/overview" => get(ops_overview), "/ops/v1/config" => get(get_all_configs),
        "/ops/v1/config/{domain}" => put(update_domain_config), "/ops/v1/config/{domain}/rollback" => post(rollback_domain_config),
        "/ops/v1/config/mail/test-send" => post(test_send_mail), "/ops/v1/config/auth/rotate-jwt" => post(rotate_jwt_key),
        "/ops/v1/config/auth/retire-prev-jwt" => post(retire_prev_jwt_key), "/ops/v1/config/storage/probe" => post(probe_storage),
        "/ops/v1/config/billing/probe" => post(probe_billing), "/ops/v1/config/push/test" => post(test_push_apns), "/ops/v1/config/push/test-fcm" => post(test_push_fcm),
        "/ops/v1/mail-outbox" => get(list_mail_outbox), "/ops/v1/mail-outbox/retry-all" => post(retry_all_mail_outbox),
        "/ops/v1/mail-outbox/{id}/retry" => post(retry_mail_item), "/ops/v1/workspaces" => get(list_workspaces),
        "/ops/v1/workspaces/suspend-approvals" => get(list_suspend_approvals),
        "/ops/v1/workspaces/suspend-approvals/{id}/approve" => post(approve_suspend_request),
        "/ops/v1/workspaces/suspend-approvals/{id}/reject" => post(reject_suspend_request),
        "/ops/v1/workspaces/{id}/quota" => put(update_workspace_quota), "/ops/v1/workspaces/{id}/sponsor" => post(set_workspace_sponsored), "/ops/v1/workspaces/{id}/suspend" => post(suspend_workspace),
        "/ops/v1/workspaces/{id}/unsuspend" => post(unsuspend_workspace), "/ops/v1/workspaces/{id}/revoke-webhooks" => post(revoke_workspace_webhooks),
        "/ops/v1/users" => get(list_users), "/ops/v1/users/recovery-approvals" => get(list_recovery_approvals),
        "/ops/v1/users/recovery-approvals/{id}/approve" => post(approve_recovery_request),
        "/ops/v1/users/recovery-approvals/{id}/reject" => post(reject_recovery_request),
        "/ops/v1/users/{id}/recovery-token" => post(issue_user_recovery_token),
        "/ops/v1/users/{id}/revoke-sessions" => post(revoke_user_sessions), "/ops/v1/users/{id}/deactivation" => post(set_user_deactivation),
        "/ops/v1/security" => get(get_security_ops), "/ops/v1/security/block-ip" => post(block_ip_address),
        "/ops/v1/webhooks/{id}/revoke" => post(emergency_revoke_webhook), "/ops/v1/storage/gc" => post(run_storage_gc),
        "/ops/v1/operators" => get(list_operators).post(create_operator), "/ops/v1/operators/{id}" => patch(patch_operator),
        "/ops/v1/license" => get(get_license_panel).post(install_license).delete(remove_license),
        "/ops/v1/license/issue" => post(issue_license),
        "/ops/v1/license/{jti}/revoke" => post(revoke_license),
        "/ops/v1/audit-logs" => get(list_operator_audit_logs),
    }
    app.layer(axum::middleware::from_fn_with_state(
        proxy_state,
        sanitize_admin_headers,
    ))
    .layer(DefaultBodyLimit::max(512 * 1024))
    .with_state(state)
}

#[derive(Debug, Clone, Serialize)]
pub struct OperatorDto {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub role: String,
    pub passkey_label: Option<String>,
    pub mfa_enabled: bool,
    pub deactivated_at: Option<DateTime<Utc>>,
    pub last_login_at: Option<DateTime<Utc>>,
    pub last_login_ip: Option<String>,
    pub created_at: DateTime<Utc>,
}

pub fn role_permissions(role: &str) -> Vec<&'static str> {
    match role {
        "owner" => vec![
            "overview_read",
            "cfg_read",
            "cfg",
            "cfg_trust",
            "drain",
            "mail_read",
            "mail_retry",
            "ws_read",
            "ws",
            "user_read",
            "user",
            "security_read",
            "security",
            "staff_read",
            "staff",
            "audit_read",
        ],
        "sre" => vec![
            "overview_read",
            "cfg_read",
            "cfg",
            "drain",
            "mail_read",
            "mail_retry",
            "security_read",
            "security",
            "audit_read",
        ],
        "support" => vec![
            "overview_read",
            "mail_read",
            "mail_retry",
            "ws_read",
            "ws",
            "user_read",
            "user",
        ],
        "auditor" => vec!["overview_read", "audit_read"],
        _ => Vec::new(),
    }
}

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn totp_base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits_left: u8 = 0;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits_left += 8;
        while bits_left >= 5 {
            bits_left -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits_left) & 0x1f) as usize] as char);
        }
    }
    if bits_left > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits_left)) & 0x1f) as usize] as char);
    }
    out
}

pub fn totp_base32_decode(encoded: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut buffer: u32 = 0;
    let mut bits_left: u8 = 0;
    for b in encoded.bytes() {
        if matches!(b, b'=' | b' ' | b'-' | b'\t' | b'\r' | b'\n') {
            continue;
        }
        let val: u32 = match b.to_ascii_uppercase() {
            b'A'..=b'Z' => u32::from(b.to_ascii_uppercase() - b'A'),
            b'2'..=b'7' => u32::from(b - b'2' + 26),
            _ => return None,
        };
        buffer = (buffer << 5) | val;
        bits_left += 5;
        if bits_left >= 8 {
            bits_left -= 8;
            out.push(((buffer >> bits_left) & 0xff) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

fn totp_code_for_step(secret: &[u8], step: i64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let counter = (step.max(0) as u64).to_be_bytes();
    let tag = ring::hmac::sign(&key, &counter);
    let digest = tag.as_ref();
    let offset = (digest[digest.len() - 1] & 0x0f) as usize;
    let bin_code = ((u32::from(digest[offset]) & 0x7f) << 24)
        | (u32::from(digest[offset + 1]) << 16)
        | (u32::from(digest[offset + 2]) << 8)
        | u32::from(digest[offset + 3]);
    format!("{:06}", bin_code % 1_000_000)
}

pub fn generate_totp_code_for_secret(secret_b32: &str, now_secs: i64) -> Option<String> {
    let secret = totp_base32_decode(secret_b32)?;
    Some(totp_code_for_step(&secret, now_secs.div_euclid(30)))
}

fn verify_totp_code(
    secret: &[u8],
    supplied_raw: &str,
    now_secs: i64,
    last_step: Option<i64>,
) -> Option<i64> {
    let supplied: String = supplied_raw
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .collect();
    if supplied.len() != 6 || !supplied.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cur_step = now_secs.div_euclid(30);
    for delta in -1_i64..=1_i64 {
        let cand_step = cur_step.saturating_add(delta);
        if last_step.is_some_and(|prev| cand_step <= prev) {
            continue;
        }
        let expected = totp_code_for_step(secret, cand_step);
        if constant_time_eq(supplied.as_bytes(), expected.as_bytes()) {
            return Some(cand_step);
        }
    }
    None
}

pub async fn bootstrap_initial_admin_if_empty(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    password: &str,
) -> anyhow::Result<Option<Uuid>> {
    let normalized =
        normalize_email(email).ok_or_else(|| anyhow::anyhow!("invalid admin email `{email}`"))?;
    validate_password_with_policy(password, 8, false)
        .map_err(|_| anyhow::anyhow!("admin password must be at least 8 characters"))?;
    let password_hash = hash_password(password)?;
    let mut tx = pool.begin().await?;
    sql_q!("SELECT pg_advisory_xact_lock(90910033)")
        .execute(&mut *tx)
        .await?;
    let existing_cnt: i64 = sql_s!("SELECT count(*) FROM admin_operators")
        .fetch_one(&mut *tx)
        .await?;
    if existing_cnt > 0 {
        return Ok(None);
    }
    let id = Uuid::new_v4();
    sql_q!(
        "INSERT INTO admin_operators (id, email, display_name, password_hash, role, passkey_label) VALUES ($1, $2, $3, $4, 'owner', 'Password Only (MFA Pending)')",
        id, &normalized, non_empty(display_name, "Official Super Admin"), &password_hash,
    ).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Some(id))
}

pub async fn upsert_admin_operator(
    pool: &PgPool,
    email: &str,
    display_name: &str,
    password: &str,
    role: &str,
) -> anyhow::Result<Uuid> {
    let normalized =
        normalize_email(email).ok_or_else(|| anyhow::anyhow!("invalid admin email `{email}`"))?;
    if !valid_operator_role(role) {
        anyhow::bail!("invalid operator role `{role}` (expected owner, sre, support, or auditor)");
    }
    validate_password_with_policy(password, 8, false)
        .map_err(|_| anyhow::anyhow!("admin password must be at least 8 characters"))?;
    let password_hash = hash_password(password)?;
    let mut tx = pool.begin().await?;
    let id: Uuid = sql_s!(
        "INSERT INTO admin_operators (id, email, display_name, password_hash, role, passkey_label) VALUES ($1, $2, $3, $4, $5, 'Password Only (MFA Pending)') ON CONFLICT ((lower(email))) DO UPDATE SET display_name = EXCLUDED.display_name, password_hash = EXCLUDED.password_hash, role = EXCLUDED.role, deactivated_at = NULL, token_version = admin_operators.token_version + 1 RETURNING id",
        Uuid::new_v4(), &normalized, non_empty(display_name, "Official Admin"), &password_hash, role,
    ).fetch_one(&mut *tx).await?;
    sql_q!("DELETE FROM admin_web_sessions WHERE operator_id = $1", id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(id)
}

pub async fn reconcile_stranded_gc_jobs(pool: &PgPool) -> anyhow::Result<usize> {
    let mut tx = pool.begin().await?;
    let stranded_ids: Vec<Uuid> = sql_s!(SQL_FIND_STRANDED_GC_JOBS)
        .fetch_all(&mut *tx)
        .await?;
    if stranded_ids.is_empty() {
        return Ok(0);
    }
    let settled = settle_gc_jobs_in_tx(&mut tx, &stranded_ids).await?;
    tx.commit().await?;
    Ok(settled.len())
}

priv_items! {
fn bad_req(code: &'static str, msg: impl Into<String>) -> ApiError { ApiError::bad_request(code, msg) }
fn conflict_err(code: &'static str, msg: impl Into<String>) -> ApiError { ApiError::conflict(code, msg) }
fn internal_err(e: impl Into<anyhow::Error>) -> ApiError { ApiError::Internal(e.into()) }
fn non_empty<'a>(s: &'a str, fallback: &'a str) -> &'a str { let t = s.trim(); if t.is_empty() { fallback } else { t } }
fn valid_operator_role(role: &str) -> bool { matches!(role, "owner" | "sre" | "support" | "auditor") }
fn ops_base_url<'a>(state: &'a AppState, snap: &'a crate::dynamic_config::RuntimeSnapshot) -> &'a str {
    non_empty(&snap.release.app_base_url, &state.app_base_url).trim_end_matches('/')
}
fn require_name_len<'a>(raw: &'a str, msg: &'static str) -> ApiResult<&'a str> {
    let t = raw.trim();
    if t.is_empty() || t.chars().count() > 50 { Err(bad_req("name_length", msg)) } else { Ok(t) }
}
fn admin_auth_payload(state: &AppState, operator: OperatorDto, csrf_token: String) -> Value {
    let perms = role_permissions(&operator.role);
    let mfa_enrollment_required = state.is_deployed_env() && !operator.mfa_enabled;
    jmap! {
        "operator": operator,
        "csrf_token": csrf_token,
        "permissions": perms,
        "app_env": state.app_env,
        "mfa_enrollment_required": mfa_enrollment_required,
    }
}

async fn sanitize_admin_headers(State(state): St, mut req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let is_ops_api = req.uri().path().starts_with("/ops/v1/");
    let peer_ip = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|ConnectInfo(a)| a.ip());
    audit::sanitize_forwarded_headers_with_trusted_proxies(
        req.headers_mut(),
        peer_ip,
        state.trust_proxy_headers,
        &state.trusted_proxy_cidrs,
    );
    let mut resp = next.run(req).await;
    if is_ops_api {
        resp.headers_mut()
            .insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
        resp.headers_mut()
            .insert("pragma", HeaderValue::from_static("no-cache"));
    }
    resp
}

fn set_static_headers(resp: &mut Response, pairs: &[(&'static str, &'static str)]) {
    let h = resp.headers_mut();
    for &(k, v) in pairs {
        h.insert(k, HeaderValue::from_static(v));
    }
}

async fn serve_ops_font(Path(file): Path<String>) -> Response {
    let bytes: &'static [u8] = match file.as_str() {
        "inter-latin-var.woff2" => OPS_FONT_INTER_LATIN,
        "inter-ext-var.woff2" => OPS_FONT_INTER_EXT,
        "ibm-plex-mono-400.woff2" => OPS_FONT_MONO_400,
        "ibm-plex-mono-500.woff2" => OPS_FONT_MONO_500,
        "ibm-plex-mono-600.woff2" => OPS_FONT_MONO_600,
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    let mut resp = ([(CONTENT_TYPE, "font/woff2"), (CACHE_CONTROL, "public, max-age=31536000, immutable")], bytes).into_response();
    set_static_headers(&mut resp, &[("x-content-type-options", "nosniff")]);
    resp
}

async fn serve_ops_console_asset(Path(path): Path<String>, headers: HeaderMap) -> Response {
    let trimmed = path.trim_start_matches('/');
    let Some((mime, raw, brotli)) = ops_console_embedded::lookup_ops_console_asset(trimmed) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let accepts_br = crate::web_client::accepts_brotli(&headers);
    let (body, is_br) = match (accepts_br, brotli) { (true, Some(br_bytes)) => (br_bytes, true), _ => (raw, false) };
    let cc = if trimmed == "manifest.webmanifest" || trimmed.ends_with(".webmanifest") || trimmed == "manifest.json" {
        "public, max-age=300"
    } else {
        "public, max-age=31536000, immutable"
    };
    let mut resp = ([(CONTENT_TYPE, mime), (CACHE_CONTROL, cc)], body).into_response();
    set_static_headers(&mut resp, &[("x-content-type-options", "nosniff"), ("x-frame-options", "DENY"), ("referrer-policy", "no-referrer"), ("vary", "Accept-Encoding")]);
    if is_br {
        resp.headers_mut().insert(CONTENT_ENCODING, HeaderValue::from_static("br"));
    }
    resp
}

async fn serve_admin_spa() -> Response {
    if !ops_console_embedded::OPS_CONSOLE_EMBEDDED {
        return (StatusCode::SERVICE_UNAVAILABLE, "Pure Rust NSH ops_console dist is not embedded; package apps/ops_console and rebuild.").into_response();
    }
    let mut resp = ([(CONTENT_TYPE, "text/html; charset=utf-8"), (CACHE_CONTROL, "no-store"), (CONTENT_SECURITY_POLICY, OPS_WASM_STRICT_CSP)], ops_console_embedded::OPS_CONSOLE_INDEX_HTML).into_response();
    set_static_headers(&mut resp, &[("x-frame-options", "DENY"), ("x-content-type-options", "nosniff"), ("referrer-policy", "no-referrer")]);
    resp
}

fn row_to_operator(r: &PgRow) -> OperatorDto {
    OperatorDto {
        id: r.get("id"), email: r.get("email"), display_name: r.get("display_name"), role: r.get("role"),
        passkey_label: r.get("passkey_label"),
        mfa_enabled: r.get::<bool, _>("mfa_enabled"),
        deactivated_at: r.get("deactivated_at"),
        last_login_at: r.get("last_login_at"), last_login_ip: r.get("last_login_ip"), created_at: r.get("created_at"),
    }
}

struct AuthenticatedOperator { operator: OperatorDto, csrf_token: String, session_hash: String, peer_ip: Option<String> }

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (&x, &y)| d | (x ^ y)) == 0
}

fn extract_cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    for val in headers.get_all(COOKIE) {
        let Ok(raw) = val.to_str() else { continue };
        for pair in raw.split(';') {
            if let Some((k, v)) = pair.trim().split_once('=') && k.trim() == name && !v.trim().is_empty() {
                return Some(v.trim().to_string());
            }
        }
    }
    None
}

fn build_session_cookie(token: &str, max_age_secs: i64, secure: bool) -> String {
    let secure_attr = if secure { "; Secure" } else { "" };
    format!("{ADMIN_SESSION_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age_secs}{secure_attr}")
}

fn cookie_json_response(status: StatusCode, cookie: &str, body: Value) -> Response {
    let mut resp = (status, Json(body)).into_response();
    if let Ok(val) = HeaderValue::from_str(cookie) {
        resp.headers_mut().insert(SET_COOKIE, val);
    }
    resp
}

fn enforce_admin_cidr(headers: &HeaderMap, state: &AppState) -> ApiResult<Option<String>> {
    let peer_ip = audit::client_ip(headers);
    if !crate::dynamic_config::admin_ip_allowed(peer_ip.as_deref(), &state.runtime.load().ops_self.admin_allowed_cidrs) {
        return Err(ApiError::Forbidden);
    }
    Ok(peer_ip)
}

async fn require_operator(headers: &HeaderMap, state: &AppState, method: Method, required_perm: Option<&str>, allow_without_mfa: bool) -> ApiResult<AuthenticatedOperator> {
    let peer_ip = enforce_admin_cidr(headers, state)?;
    let raw_token = extract_cookie(headers, ADMIN_SESSION_COOKIE).ok_or(ApiError::Unauthorized)?;
    let session_hash = token_sha256(&raw_token);
    let row = sql_q!(
        "SELECT s.csrf_token, s.mfa_verified_at, s.token_version AS session_token_version, o.token_version AS operator_token_version, o.id, o.email, o.display_name, o.role, o.passkey_label, (o.totp_enabled_at IS NOT NULL) AS mfa_enabled, o.deactivated_at, o.last_login_at, o.last_login_ip, o.created_at FROM admin_web_sessions s JOIN admin_operators o ON o.id = s.operator_id WHERE s.session_hash = $1 AND s.expires_at > now() AND o.deactivated_at IS NULL",
        &session_hash,
    ).fetch_optional(&state.db).await?.ok_or(ApiError::Unauthorized)?;
    if row.get::<i32, _>("session_token_version") != row.get::<i32, _>("operator_token_version") {
        return Err(ApiError::Unauthorized);
    }
    let csrf_token: String = row.get("csrf_token");
    if matches!(method, Method::POST | Method::PUT | Method::PATCH | Method::DELETE) {
        let supplied = headers.get("x-csrf-token").and_then(|v| v.to_str().ok()).map(str::trim).unwrap_or("");
        if !constant_time_eq(supplied.as_bytes(), csrf_token.as_bytes()) {
            return Err(ApiError::Forbidden);
        }
    }
    let operator = row_to_operator(&row);
    let session_mfa_verified = row.get::<Option<DateTime<Utc>>, _>("mfa_verified_at").is_some();
    if operator.mfa_enabled && !session_mfa_verified {
        return Err(ApiError::Unauthorized);
    }
    if !allow_without_mfa && state.is_deployed_env() && !operator.mfa_enabled {
        return Err(ApiError::forbidden(
            "mfa_enrollment_required",
            "生产/预发环境要求先完成 TOTP 双因素认证绑定后再访问运维控制台",
        ));
    }
    if let Some(perm) = required_perm && !role_permissions(&operator.role).contains(&perm) {
        return Err(ApiError::Forbidden);
    }
    Ok(AuthenticatedOperator { operator, csrf_token, session_hash, peer_ip })
}

#[allow(clippy::too_many_arguments)]
async fn write_operator_audit(
    executor: impl sqlx::Executor<'_, Database = sqlx::Postgres>,
    auth: &AuthenticatedOperator,
    ticket_id: &str,
    action: &str,
    target_type: &str,
    target_id: &str,
    reason: &str,
    diff: Value,
) -> ApiResult<()> {
    sql_q!(
        "INSERT INTO operator_audit_logs (operator_id, operator_email, operator_role, ticket_id, action, target_type, target_id, reason, diff, peer_ip) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
        auth.operator.id, &auth.operator.email, &auth.operator.role, non_empty(ticket_id, "OPS-WEB"),
        action, target_type, target_id, non_empty(reason, action), diff, auth.peer_ip.as_deref(),
    ).execute(executor).await?;
    Ok(())
}

async fn publish_realtime_event(state: &AppState, event: Value) {
    if let Some(mut redis) = state.redis.clone() {
        if let Err(error) = realtime::publish(&mut redis, &event).await {
            tracing::warn!(?error, "redis publish failed in ops_web; delivering locally");
            let _ = state.hub.send(event);
        }
    } else {
        let _ = state.hub.send(event);
    }
}

/// Per-operator throttle shared by TOTP setup/enable/disable: each attempt runs a full Argon2
/// password verification (and a TOTP check), so bound online password/code guessing from a held
/// (possibly pre-MFA) session and the authenticated CPU cost. Generous enough for setup + enable
/// plus a few mistyped codes.
async fn enforce_ops_mfa_rate(state: &AppState, operator_id: Uuid) -> ApiResult<()> {
    enforce_ops_rate_bucket(state, "ops_mfa", &operator_id.to_string(), 10, 300).await
}

async fn enforce_ops_rate_bucket(state: &AppState, scope: &str, id: &str, limit: u32, window_secs: u64) -> ApiResult<()> {
    if let Some(mut redis) = state.redis.clone() {
        match ratelimit::check(&mut redis, scope, id, limit, window_secs).await {
            Ok(d) if !d.allowed => return Err(ApiError::rate_limited(d.retry_after)),
            Ok(_) => {}
            Err(error) => {
                // Degrade gracefully to the bounded local in-memory limiter with a conservative
                // per-node limit so transient Redis outages never lock operators out of Ops Console.
                let fallback_limit = (limit / 2).max(1);
                tracing::error!(
                    ?error,
                    scope,
                    fallback_limit,
                    "ops redis rate limit check failed; degrading to local in-memory limiter"
                );
                let d = state.memory.rate_limiter.check(scope, id, fallback_limit, window_secs);
                if !d.allowed {
                    return Err(ApiError::rate_limited(d.retry_after));
                }
            }
        }
    } else {
        let d = state.memory.rate_limiter.check(scope, id, limit, window_secs);
        if !d.allowed {
            return Err(ApiError::rate_limited(d.retry_after));
        }
    }
    Ok(())
}

async fn enforce_ops_login_rate(state: &AppState, ip: &str, email_norm: &str) -> ApiResult<()> {
    enforce_ops_rate_bucket(state, "ops_login", ip, 10, 60).await?;
    if !email_norm.is_empty() {
        let acct_hash = token_sha256(email_norm);
        enforce_ops_rate_bucket(state, "ops_login_account", &acct_hash, 12, 300).await?;
        enforce_ops_rate_bucket(state, "ops_login_pair", &format!("{ip}:{acct_hash}"), 6, 300).await?;
    }
    Ok(())
}

fn decrypt_secrets_opt(state: &AppState, domain: &str, enc: Option<&[u8]>) -> ApiResult<Map<String, Value>> {
    match enc {
        Some(bytes) if !bytes.is_empty() => state.config_crypto.decrypt_json(domain, bytes).map_err(ApiError::Internal),
        _ => Ok(Map::new()),
    }
}

fn merge_unmasked_secrets(dst: &mut Map<String, Value>, incoming: &Map<String, Value>) -> Vec<String> {
    let mut keys = Vec::new();
    for (k, v) in incoming {
        if let Some(s) = v.as_str().map(str::trim)
            && !s.is_empty()
            && !s.contains("••••")
        {
            dst.insert(k.clone(), Value::String(s.to_string()));
            keys.push(k.clone());
        }
    }
    keys
}

async fn load_merged_domain_secrets(state: &AppState, domain: &str, incoming: Option<&Map<String, Value>>) -> ApiResult<Map<String, Value>> {
    let enc: Option<Vec<u8>> = sql_s!("SELECT secrets_enc FROM platform_settings WHERE domain = $1", domain).fetch_optional(&state.db).await?.flatten();
    let mut secrets = decrypt_secrets_opt(state, domain, enc.as_deref())?;
    if let Some(inc) = incoming {
        merge_unmasked_secrets(&mut secrets, inc);
    }
    Ok(secrets)
}

async fn bootstrap_status(State(state): St, headers: HeaderMap) -> ApiJson {
    enforce_admin_cidr(&headers, &state)?;
    let count: i64 = sql_s!("SELECT count(*) FROM admin_operators").fetch_one(&state.db).await?;
    Ok(Json(jmap! { "has_operators": count > 0, "allow_dev_setup": count == 0 && !state.is_deployed_env(), "app_env": state.app_env }))
}

#[derive(Deserialize)]
struct SetupDevOperatorRequest { email: String, display_name: String, password: String }

async fn insert_admin_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    state: &AppState,
    headers: &HeaderMap,
    op_id: Uuid,
    token_version: i32,
    mfa_verified: bool,
    peer_ip: Option<&str>,
) -> ApiResult<(String, String, i64)> {
    let (raw_session, csrf_token) = (generate_random_hex(32), generate_random_hex(32));
    let ttl_hours = state.runtime.load().ops_self.admin_session_ttl_hours.clamp(1, 72);
    let ua = headers.get(USER_AGENT).and_then(|v| v.to_str().ok());
    let mfa_verified_at = mfa_verified.then(Utc::now);
    sql_q!(
        "INSERT INTO admin_web_sessions (session_hash, operator_id, csrf_token, peer_ip, user_agent, expires_at, mfa_verified_at, token_version) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
        token_sha256(&raw_session), op_id, &csrf_token, peer_ip, ua, Utc::now() + Duration::hours(ttl_hours), mfa_verified_at, token_version,
    ).execute(&mut **tx).await?;
    Ok((raw_session, csrf_token, ttl_hours))
}

async fn setup_dev_first_operator(State(state): St, headers: HeaderMap, Json(body): Json<SetupDevOperatorRequest>) -> ApiResult<Response> {
    let peer_ip = enforce_admin_cidr(&headers, &state)?;
    if state.is_deployed_env() { return Err(ApiError::Forbidden); }
    let email = normalize_email(&body.email).ok_or_else(|| bad_req("invalid_email", "请输入有效的官方管理员邮箱"))?;
    validate_password_with_policy(&body.password, 8, true)?;
    let display_name = require_name_len(&body.display_name, "管理员姓名需在 1–50 字之间")?;
    let password_hash = hash_password_for_state(&state, &body.password).await?;
    let mut tx = state.db.begin().await?;
    sql_q!("SELECT pg_advisory_xact_lock(90910033)").execute(&mut *tx).await?;
    let existing_cnt: i64 = sql_s!("SELECT count(*) FROM admin_operators").fetch_one(&mut *tx).await?;
    if existing_cnt > 0 {
        return Err(conflict_err("already_bootstrapped", "官方管理员账号已初始化，请直接登录"));
    }
    let op_id = Uuid::new_v4();
    let row = sql_q!(
        "INSERT INTO admin_operators (id, email, display_name, password_hash, role, passkey_label, last_login_at, last_login_ip) VALUES ($1, $2, $3, $4, 'owner', 'Password Only (MFA Pending)', now(), $5) RETURNING id, email, display_name, role, passkey_label, (totp_enabled_at IS NOT NULL) AS mfa_enabled, deactivated_at, last_login_at, last_login_ip, created_at, token_version",
        op_id, &email, display_name, &password_hash, peer_ip.as_deref(),
    ).fetch_one(&mut *tx).await?;
    let op_tv: i32 = row.get("token_version");
    let (raw_session, csrf_token, ttl_hours) = insert_admin_session(&mut tx, &state, &headers, op_id, op_tv, false, peer_ip.as_deref()).await?;
    tx.commit().await?;
    let cookie = build_session_cookie(&raw_session, ttl_hours * 3600, false);
    Ok(cookie_json_response(StatusCode::CREATED, &cookie, admin_auth_payload(&state, row_to_operator(&row), csrf_token)))
}

#[derive(Deserialize)]
struct AdminLoginRequest {
    email: String,
    password: String,
    #[serde(default)]
    totp_code: Option<String>,
}

async fn admin_login(State(state): St, headers: HeaderMap, Json(body): Json<AdminLoginRequest>) -> ApiResult<Response> {
    let peer_ip = enforce_admin_cidr(&headers, &state)?;
    let trimmed_email = body.email.trim();
    if trimmed_email.is_empty() || trimmed_email.len() > 254 || trimmed_email.chars().any(char::is_control) {
        enforce_ops_login_rate(&state, peer_ip.as_deref().unwrap_or("unknown"), "").await?;
        let _ = verify_password_for_state(&state, &body.password, crate::auth::dummy_password_hash()).await;
        return Err(ApiError::InvalidLogin);
    }
    let email_norm = trimmed_email.to_ascii_lowercase();
    enforce_ops_login_rate(&state, peer_ip.as_deref().unwrap_or("unknown"), &email_norm).await?;
    let Some(row) = sql_q!(
        "SELECT id, email, display_name, password_hash, role, passkey_label, totp_secret_enc, totp_enabled_at, totp_last_step, deactivated_at, created_at, token_version FROM admin_operators WHERE lower(email) = $1",
        &email_norm,
    ).fetch_optional(&state.db).await? else {
        // Run an equivalent Argon2 verification on a dummy hash to prevent email enumeration timing leaks.
        let _ = verify_password_for_state(&state, &body.password, crate::auth::dummy_password_hash()).await;
        return Err(ApiError::InvalidLogin);
    };
    if !verify_password_for_state(&state, &body.password, row.get("password_hash")).await? { return Err(ApiError::InvalidLogin); }
    if row.get::<Option<DateTime<Utc>>, _>("deactivated_at").is_some() { return Err(ApiError::Forbidden); }

    let (op_id, role, op_tv, now): (Uuid, String, i32, _) = (row.get("id"), row.get("role"), row.get("token_version"), Utc::now());
    let totp_enabled_at: Option<DateTime<Utc>> = row.get("totp_enabled_at");
    let mfa_enabled = totp_enabled_at.is_some();
    let mut matched_totp_step: Option<i64> = None;
    if mfa_enabled {
        let enc_opt: Option<Vec<u8>> = row.get("totp_secret_enc");
        let enc_bytes = enc_opt.filter(|b| !b.is_empty()).ok_or_else(|| {
            ApiError::Internal(anyhow::anyhow!("operator MFA enabled but secret missing"))
        })?;
        let secret_b32 = state.config_crypto.decrypt_text("ops_totp", &enc_bytes).map_err(ApiError::Internal)?;
        let secret_raw = totp_base32_decode(&secret_b32)
            .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("invalid stored TOTP secret")))?;
        let supplied = body.totp_code.as_deref().map(str::trim).filter(|s| !s.is_empty())
            .ok_or_else(|| ApiError::unauthorized("mfa_required", "请输入 6 位 TOTP 双因素验证码"))?;
        let last_step: Option<i64> = row.get("totp_last_step");
        let Some(step) = verify_totp_code(&secret_raw, supplied, now.timestamp(), last_step) else {
            return Err(ApiError::unauthorized("invalid_mfa_code", "双因素验证码无效或已使用"));
        };
        matched_totp_step = Some(step);
    }

    let mut tx = state.db.begin().await?;
    sql_q!("DELETE FROM admin_web_sessions WHERE expires_at <= now()").execute(&mut *tx).await?;
    if let Some(step) = matched_totp_step {
        let updated = sql_q!(
            "UPDATE admin_operators SET last_login_at = $2, last_login_ip = $3, totp_last_step = $4 WHERE id = $1 AND (totp_last_step IS NULL OR totp_last_step < $4)",
            op_id, now, peer_ip.as_deref(), step,
        ).execute(&mut *tx).await?.rows_affected();
        if updated == 0 {
            return Err(ApiError::unauthorized("invalid_mfa_code", "双因素验证码已被使用，请等待下一个 30 秒周期"));
        }
    } else {
        sql_q!("UPDATE admin_operators SET last_login_at = $2, last_login_ip = $3 WHERE id = $1", op_id, now, peer_ip.as_deref()).execute(&mut *tx).await?;
    }
    let (raw_session, csrf_token, ttl_hours) = insert_admin_session(&mut tx, &state, &headers, op_id, op_tv, matched_totp_step.is_some(), peer_ip.as_deref()).await?;
    tx.commit().await?;
    let operator = OperatorDto {
        id: op_id, email: row.get("email"), display_name: row.get("display_name"), role,
        passkey_label: row.get("passkey_label"), mfa_enabled, deactivated_at: None, last_login_at: Some(now),
        last_login_ip: peer_ip, created_at: row.get("created_at"),
    };
    let cookie = build_session_cookie(&raw_session, ttl_hours * 3600, state.is_deployed_env());
    Ok(cookie_json_response(StatusCode::OK, &cookie, admin_auth_payload(&state, operator, csrf_token)))
}

ops_auth_ep! { admin_logout(st, auth, POST) -> Response {
    let clear = build_session_cookie("", 0, st.is_deployed_env());
    match sql_q!("DELETE FROM admin_web_sessions WHERE session_hash = $1", &auth.session_hash).execute(&st.db).await {
        Ok(_) => Ok(cookie_json_response(StatusCode::OK, &clear, json!({ "ok": true }))),
        Err(error) => {
            tracing::error!(?error, operator_id = %auth.operator.id, "failed to revoke admin web session on logout");
            Ok(cookie_json_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                &clear,
                json!({ "code": "logout_revocation_failed", "message": "服务端撤销运维会话失败，请重试" }),
            ))
        }
    }
} }
ops_auth_ep! { admin_me(st, auth, GET) -> Json<Value> {
    Ok(Json(admin_auth_payload(&st, auth.operator, auth.csrf_token)))
} }

#[derive(Deserialize)]
struct SetupTotpRequest { password: String }

async fn setup_totp(State(st): St, headers: HeaderMap, Json(body): Json<SetupTotpRequest>) -> ApiResult<Json<Value>> {
    let auth = require_operator(&headers, &st, Method::POST, None, true).await?;
    enforce_ops_mfa_rate(&st, auth.operator.id).await?;
    if auth.operator.mfa_enabled {
        return Err(conflict_err("mfa_already_enabled", "当前账号已启用 TOTP 双因素认证"));
    }
    let pw_hash: String = sql_s!(
        "SELECT password_hash FROM admin_operators WHERE id = $1 AND deactivated_at IS NULL",
        auth.operator.id,
    ).fetch_optional(&st.db).await?.ok_or(ApiError::Unauthorized)?;
    if !verify_password_for_state(&st, &body.password, &pw_hash).await? {
        return Err(ApiError::InvalidLogin);
    }
    let mut raw = [0u8; 20];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut raw);
    let secret_b32 = totp_base32_encode(&raw);
    let enc = st.config_crypto.encrypt_text("ops_totp", &secret_b32).map_err(ApiError::Internal)?;
    let updated = sql_q!(
        "UPDATE admin_web_sessions s SET pending_totp_secret_enc = $3 FROM admin_operators o WHERE s.session_hash = $1 AND s.operator_id = $2 AND o.id = s.operator_id AND o.totp_enabled_at IS NULL",
        &auth.session_hash, auth.operator.id, &enc,
    ).execute(&st.db).await?.rows_affected();
    if updated == 0 {
        return Err(conflict_err("mfa_already_enabled", "当前账号已启用 TOTP 双因素认证或会话已失效"));
    }
    let label = format!("OarChat%20Ops:{}", auth.operator.email.replace('@', "%40"));
    let otpauth_uri = format!("otpauth://totp/{label}?secret={secret_b32}&issuer=OarChat%20Ops&digits=6&period=30");
    Ok(Json(jmap! {
        "secret_base32": secret_b32,
        "otpauth_uri": otpauth_uri,
        "issuer": "OarChat Ops",
        "digits": 6,
        "period": 30,
    }))
}

#[derive(Deserialize)]
struct EnableTotpRequest { password: String, code: String }

async fn enable_totp(State(st): St, headers: HeaderMap, Json(body): Json<EnableTotpRequest>) -> ApiResult<Response> {
    let auth = require_operator(&headers, &st, Method::POST, None, true).await?;
    enforce_ops_mfa_rate(&st, auth.operator.id).await?;
    let mut tx = st.db.begin().await?;
    let row = sql_q!(
        "SELECT password_hash, totp_enabled_at, token_version FROM admin_operators WHERE id = $1 AND deactivated_at IS NULL FOR UPDATE",
        auth.operator.id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::Unauthorized)?;
    if !verify_password_for_state(&st, &body.password, row.get("password_hash")).await? {
        return Err(ApiError::InvalidLogin);
    }
    if row.get::<Option<DateTime<Utc>>, _>("totp_enabled_at").is_some() {
        return Err(conflict_err("mfa_already_enabled", "当前账号已启用 TOTP 双因素认证"));
    }
    let op_tv: i32 = row.get("token_version");
    let pending_enc: Option<Vec<u8>> = sql_s!(
        "SELECT pending_totp_secret_enc FROM admin_web_sessions WHERE session_hash = $1 AND operator_id = $2 AND expires_at > now() FOR UPDATE",
        &auth.session_hash, auth.operator.id,
    ).fetch_optional(&mut *tx).await?.flatten();
    let enc = pending_enc
        .filter(|b| !b.is_empty())
        .ok_or_else(|| bad_req("mfa_setup_required", "请先在当前会话中调用 TOTP 初始化生成密钥"))?;
    let secret_b32 = st.config_crypto.decrypt_text("ops_totp", &enc).map_err(ApiError::Internal)?;
    let secret_raw = totp_base32_decode(&secret_b32)
        .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("invalid pending TOTP secret")))?;
    let now = Utc::now();
    let Some(step) = verify_totp_code(&secret_raw, &body.code, now.timestamp(), None) else {
        return Err(bad_req("invalid_mfa_code", "6 位 TOTP 验证码校验失败，请确认设备时间准确后重试"));
    };
    sql_q!(
        "UPDATE admin_operators SET totp_secret_enc = $2, totp_enabled_at = now(), totp_last_step = $3, passkey_label = 'TOTP MFA Enabled' WHERE id = $1",
        auth.operator.id, &enc, step,
    ).execute(&mut *tx).await?;
    // Revoke all pre-enrollment sessions (including any stolen copies of the pre-MFA cookie) and mint a fresh MFA-verified session.
    sql_q!("DELETE FROM admin_web_sessions WHERE operator_id = $1", auth.operator.id)
        .execute(&mut *tx)
        .await?;
    let (raw_session, csrf_token, ttl_hours) = insert_admin_session(
        &mut tx,
        &st,
        &headers,
        auth.operator.id,
        op_tv,
        true,
        auth.peer_ip.as_deref(),
    ).await?;
    op_audit!(&mut *tx, &auth, "SEC-MFA-ENABLE", "admin_operator.totp_enabled", "admin_operator", &auth.operator.email, "官方运维员完成 TOTP 双因素认证绑定", json!({ "mfa_enabled": true }));
    tx.commit().await?;
    let cookie = build_session_cookie(&raw_session, ttl_hours * 3600, st.is_deployed_env());
    Ok(cookie_json_response(
        StatusCode::OK,
        &cookie,
        jmap! { "ok": true, "mfa_enabled": true, "csrf_token": csrf_token },
    ))
}

#[derive(Deserialize)]
struct DisableTotpRequest { password: String, code: String }

ops_ep! { disable_totp(st, auth, POST, None; Json(body): Json<DisableTotpRequest>) -> Json<Value> {
    if st.is_deployed_env() {
        return Err(ApiError::forbidden("mfa_required_in_production", "生产/预发环境禁止关闭运维账号 TOTP 双因素认证"));
    }
    enforce_ops_mfa_rate(&st, auth.operator.id).await?;
    let mut tx = st.db.begin().await?;
    let row = sql_q!(
        "SELECT password_hash, totp_secret_enc, totp_enabled_at, totp_last_step FROM admin_operators WHERE id = $1 FOR UPDATE",
        auth.operator.id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::Unauthorized)?;
    if !verify_password_for_state(&st, &body.password, row.get("password_hash")).await? {
        return Err(ApiError::InvalidLogin);
    }
    if row.get::<Option<DateTime<Utc>>, _>("totp_enabled_at").is_none() {
        return Err(bad_req("mfa_not_enabled", "当前账号尚未启用 TOTP 双因素认证"));
    }
    let enc: Vec<u8> = row.get::<Option<Vec<u8>>, _>("totp_secret_enc").unwrap_or_default();
    let secret_b32 = st.config_crypto.decrypt_text("ops_totp", &enc).map_err(ApiError::Internal)?;
    let secret_raw = totp_base32_decode(&secret_b32)
        .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("invalid TOTP secret")))?;
    let last_step: Option<i64> = row.get("totp_last_step");
    if verify_totp_code(&secret_raw, &body.code, Utc::now().timestamp(), last_step).is_none() {
        return Err(bad_req("invalid_mfa_code", "双因素验证码无效"));
    }
    sql_q!(
        "UPDATE admin_operators SET totp_secret_enc = NULL, totp_enabled_at = NULL, totp_last_step = NULL, passkey_label = 'Password Only (MFA Pending)' WHERE id = $1",
        auth.operator.id,
    ).execute(&mut *tx).await?;
    op_audit!(&mut *tx, &auth, "SEC-MFA-DISABLE", "admin_operator.totp_disabled", "admin_operator", &auth.operator.email, "非生产环境关闭运维员 TOTP 双因素认证", json!({ "mfa_enabled": false }));
    tx.commit().await?;
    Ok(Json(jmap! { "ok": true, "mfa_enabled": false }))
} }

ops_ep! { ops_overview(st, _auth, GET, Some("overview_read")) -> Json<Value> {
    let snap = st.runtime.load();
    let ws_counts = sql_q!("SELECT count(*)::bigint AS total, count(*) FILTER (WHERE suspended_at IS NOT NULL)::bigint AS suspended, (SELECT count(*)::bigint FROM workspace_quotas WHERE plan_tier IN ('team', 'business', 'pro', 'enterprise', 'official')) AS paid FROM workspaces").fetch_one(&st.db).await?;
    let user_counts = sql_q!("SELECT count(*)::bigint AS total, count(*) FILTER (WHERE email_reset_blocked AND deactivated_at IS NULL)::bigint AS locked, count(*) FILTER (WHERE deactivated_at IS NOT NULL)::bigint AS deactivated FROM users").fetch_one(&st.db).await?;
    let mail_counts = sql_q!("SELECT count(*) FILTER (WHERE sent_at IS NULL AND abandoned_at IS NULL AND attempts = 0)::bigint AS pending, count(*) FILTER (WHERE sent_at IS NULL AND abandoned_at IS NULL AND attempts > 0)::bigint AS retrying, count(*) FILTER (WHERE abandoned_at IS NOT NULL)::bigint AS abandoned, count(*) FILTER (WHERE sent_at > now() - interval '24 hours')::bigint AS sent_24h FROM mail_outbox").fetch_one(&st.db).await?;
    let storage_counts = sql_q!("SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE uploaded_at IS NOT NULL GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE uploaded_at IS NOT NULL) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments))::bigint AS bytes, ((SELECT count(*)::bigint FROM files WHERE uploaded_at IS NOT NULL) + (SELECT count(*)::bigint FROM notebook_blobs WHERE uploaded_at IS NOT NULL) + (SELECT count(*)::bigint FROM support_attachments))::bigint AS committed, (SELECT count(*)::bigint FROM (SELECT id AS file_id FROM files WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) UNION SELECT id AS file_id FROM notebook_blobs WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) UNION SELECT file_id FROM storage_gc_job_items WHERE deleted_at IS NULL) gc_pending) AS stale_leases").fetch_one(&st.db).await?;
    let messages_24h: i64 = sql_s!("SELECT count(*)::bigint FROM messages WHERE created_at > now() - interval '24 hours'").fetch_one(&st.db).await?;
    let operators_active: i64 = sql_s!("SELECT count(*)::bigint FROM admin_operators WHERE deactivated_at IS NULL").fetch_one(&st.db).await?;

    let active_storage = st.active_storage();
    let workspaces = jmap! { "total": ws_counts.get::<i64, _>("total"), "paid": ws_counts.get::<i64, _>("paid"), "suspended": ws_counts.get::<i64, _>("suspended") };
    let users = jmap! { "total": user_counts.get::<i64, _>("total"), "reset_blocked": user_counts.get::<i64, _>("locked"), "deactivated": user_counts.get::<i64, _>("deactivated") };
    let mail_outbox = jmap! { "pending": mail_counts.get::<i64, _>("pending"), "retrying": mail_counts.get::<i64, _>("retrying"), "abandoned": mail_counts.get::<i64, _>("abandoned"), "sent_24h": mail_counts.get::<i64, _>("sent_24h") };
    let storage = jmap! {
        "total_bytes": storage_counts.get::<i64, _>("bytes"), "committed_files": storage_counts.get::<i64, _>("committed"),
        "stale_leases": storage_counts.get::<i64, _>("stale_leases"), "active_backend": active_storage.backend_kind(), "active_target": active_storage.target_label(),
    };
    let config_summary = jmap! {
        "revision_max": snap.revision_max(), "domain_versions": snap.domain_versions, "mail_transport": snap.mail.transport,
        "mail_ready": snap.mailer.is_ready(), "mail_from": snap.mail.mail_from, "public_registration": snap.auth.public_registration,
        "active_jwt_kid": snap.auth.active_jwt_kid, "google_enabled": snap.oauth.google_enabled, "apple_enabled": snap.oauth.apple_enabled,
        "storage_backend": active_storage.backend_kind(), "storage_target": active_storage.target_label(), "storage_bucket": snap.storage.bucket,
        "max_file_size_mb": snap.storage.max_file_size_mb, "drain_mode": snap.release.drain_mode, "maintenance_banner": snap.release.maintenance_banner,
        "slow_ack_threshold_ms": snap.ops_self.slow_ack_threshold_ms, "billing_enabled": snap.billing.enabled && snap.waffo_client.is_some(),
        "billing_provider": snap.billing.provider, "billing_environment": snap.billing.environment, "billing_store_id": snap.billing.store_id,
        "apns_ready": snap.push.apns_enabled && snap.apns_client.is_some(), "apns_env": snap.push.apns_env,
        "fcm_ready": snap.push.fcm_enabled && snap.fcm_client.is_some(), "fcm_project_id": snap.push.fcm_project_id,
    };
    Ok(Json(jmap! {
        "ws_connections_active": st.metrics.active_ws_connections(), "messages_24h": messages_24h,
        "workspaces": workspaces, "users": users, "mail_outbox": mail_outbox, "storage": storage,
        "abuse_hits_count": st.memory.abuse_tracker.top_hits(50).len(), "operators_active": operators_active, "config_summary": config_summary,
    }))
} }

ops_ep! { get_all_configs(st, _auth, GET, Some("cfg_read")) -> Json<Value> {
    let rows = sql_q!("SELECT domain, config_public, secrets_masked, version, updated_at FROM platform_settings ORDER BY domain ASC").fetch_all(&st.db).await?;
    let mut domains = Map::new();
    for row in rows {
        let dom: String = row.get("domain");
        let mut config_public: Value = row.get("config_public");
        if dom == "plans"
            && let Ok(norm) = crate::dynamic_config::PlansDomainConfig::from_json_value(&config_public)
            && let Ok(val) = serde_json::to_value(norm)
        {
            config_public = val;
        }
        domains.insert(dom, jmap! {
            "config_public": config_public, "secrets_masked": row.get::<Value, _>("secrets_masked"),
            "version": row.get::<i64, _>("version"), "updated_at": row.get::<DateTime<Utc>, _>("updated_at"),
        });
    }

    let revisions: Vec<Value> = sql_q!("SELECT r.id, r.domain, r.version, r.change_note, r.created_at, o.display_name AS operator_name FROM platform_setting_revisions r LEFT JOIN admin_operators o ON o.id = r.operator_id ORDER BY r.id DESC LIMIT 30")
        .fetch_all(&st.db).await?.into_iter().map(|r| jmap! {
            "id": r.get::<i64, _>("id"), "domain": r.get::<String, _>("domain"), "version": r.get::<i64, _>("version"),
            "change_note": r.get::<String, _>("change_note"), "operator_name": r.get::<Option<String>, _>("operator_name"),
            "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        }).collect();

    let active_storage = st.active_storage();
    let snap = st.runtime.load();
    let push_device_count: i64 = sql_s!("SELECT count(*)::bigint FROM push_devices WHERE provider = 'apns'").fetch_one(&st.db).await.unwrap_or(0);
    let fcm_device_count: i64 = sql_s!("SELECT count(*)::bigint FROM push_devices WHERE provider = 'fcm'").fetch_one(&st.db).await.unwrap_or(0);
    let (push_pending, push_sent_24h, push_abandoned_24h) = sql_q!(
        "SELECT count(*) FILTER (WHERE sent_at IS NULL AND abandoned_at IS NULL)::bigint AS pending, count(*) FILTER (WHERE sent_at > now() - interval '24 hours')::bigint AS sent_24h, count(*) FILTER (WHERE abandoned_at > now() - interval '24 hours')::bigint AS abandoned_24h FROM push_outbox"
    ).fetch_optional(&st.db).await.ok().flatten().map(|r| (r.get::<i64, _>("pending"), r.get::<i64, _>("sent_24h"), r.get::<i64, _>("abandoned_24h"))).unwrap_or((0, 0, 0));

    let active_storage_json = jmap! { "backend": active_storage.backend_kind(), "target": active_storage.target_label() };
    let push_status = jmap! {
        "apns_ready": snap.push.apns_enabled && snap.apns_client.is_some(), "apns_env": snap.push.apns_env,
        "apns_bundle_id": snap.push.apns_bundle_id, "ios_devices": push_device_count,
        "fcm_ready": snap.push.fcm_enabled && snap.fcm_client.is_some(), "fcm_project_id": snap.push.fcm_project_id,
        "android_fcm_devices": fcm_device_count,
        "pending": push_pending, "sent_24h": push_sent_24h, "abandoned_24h": push_abandoned_24h,
    };
    Ok(Json(jmap! { "domains": domains, "revisions": revisions, "active_storage": active_storage_json, "push_status": push_status }))
} }

#[derive(Deserialize)]
struct UpdateDomainConfigRequest {
    expected_version: Option<i64>,
    config_public: Value,
    #[serde(default)]
    secrets: Map<String, Value>,
    #[serde(default)]
    ticket_id: String,
    #[serde(default)]
    reason: String,
}

fn ensure_ops_self_cidr_allows_caller(peer_ip: Option<&str>, ops_self_public: &Value) -> ApiResult<()> {
    let cfg: crate::dynamic_config::OpsSelfDomainConfig = serde_json::from_value(ops_self_public.clone())
        .map_err(|e| bad_req("invalid_ops_self_config", e.to_string()))?;
    if !crate::dynamic_config::admin_ip_allowed(peer_ip, &cfg.admin_allowed_cidrs) {
        let caller_ip = peer_ip.map(str::trim).filter(|ip| !ip.is_empty()).unwrap_or("unknown / 当前连接未解析到源 IP");
        return Err(bad_req(
            "admin_cidr_self_lockout",
            format!("目标后台访问白名单（admin_allowed_cidrs）未覆盖当前操作员 IP（{caller_ip}），生效后会将当前会话锁死在后台之外"),
        ));
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn persist_domain_setting_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    domain: &str,
    next_ver: i64,
    config_public: &Value,
    secrets_enc: &Option<Vec<u8>>,
    secrets_masked: &Value,
    operator_id: Uuid,
    note: &str,
) -> ApiResult<()> {
    sql_q!(
        "INSERT INTO platform_settings (domain, config_public, secrets_enc, secrets_masked, version, updated_by, updated_at) VALUES ($1, $2, $3, $4, $5, $6, now()) ON CONFLICT (domain) DO UPDATE SET config_public = EXCLUDED.config_public, secrets_enc = EXCLUDED.secrets_enc, secrets_masked = EXCLUDED.secrets_masked, version = EXCLUDED.version, updated_by = EXCLUDED.updated_by, updated_at = now()",
        domain, config_public, secrets_enc, secrets_masked, next_ver, operator_id,
    ).execute(&mut **tx).await?;
    sql_q!(
        "INSERT INTO platform_setting_revisions (domain, version, config_public, secrets_enc, secrets_masked, operator_id, change_note) VALUES ($1, $2, $3, $4, $5, $6, $7)",
        domain, next_ver, config_public, secrets_enc, secrets_masked, operator_id, note,
    ).execute(&mut **tx).await?;
    Ok(())
}

async fn notify_and_reload_domain(mut tx: sqlx::Transaction<'_, sqlx::Postgres>, state: &AppState, domain: &str) -> ApiResult<()> {
    sql_q!("SELECT pg_notify($1, $2)", NOTIFY_CHANNEL, domain).execute(&mut *tx).await?;
    tx.commit().await?;
    state.reload_runtime_from_db().await.map_err(ApiError::Internal)?;
    if domain == "ratelimit" {
        publish_realtime_event(state, json!({ "type": "ip.blacklist_updated" })).await;
    }
    Ok(())
}

async fn maybe_recompute_billing_env_in_tx(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, domain: &str, prev_public: &Value, next_public: &Value) -> ApiResult<()> {
    if domain == "billing" {
        let prev_env = prev_public.get("environment").and_then(Value::as_str).unwrap_or("test");
        let next_env = next_public.get("environment").and_then(Value::as_str).unwrap_or("test");
        if !prev_env.eq_ignore_ascii_case(next_env) {
            crate::billing::recompute_all_billing_quotas_for_env_in_tx(tx, next_env).await?;
        }
    }
    Ok(())
}

fn norm_url_str(raw: &str, default: &str) -> String {
    let t = raw.trim().trim_end_matches('/');
    if t.is_empty() { default.to_string() } else { t.to_string() }
}

fn secret_map_updates_key(secrets: Option<&Map<String, Value>>, key: &str) -> bool {
    secrets
        .and_then(|m| m.get(key))
        .and_then(Value::as_str)
        .map(str::trim)
        .is_some_and(|s| !s.is_empty() && !s.contains("••••"))
}

fn secret_map_updates_any(incoming: Option<&Map<String, Value>>) -> bool {
    incoming.is_some_and(|map| {
        map.values().any(|v| {
            v.as_str()
                .map(str::trim)
                .is_some_and(|s| !s.is_empty() && !s.contains("••••"))
        })
    })
}

fn secrets_differ_ignoring_archive(
    current: &Map<String, Value>,
    target: &Map<String, Value>,
) -> bool {
    let strip = |m: &Map<String, Value>| -> Map<String, Value> {
        m.iter()
            .filter(|(k, _)| k.as_str() != "archived_s3_targets")
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    };
    strip(current) != strip(target)
}

fn detect_trust_boundary_changes(
    domain: &str,
    prev_public: &Value,
    next_public: &Value,
    incoming_secrets: Option<&Map<String, Value>>,
) -> (bool, Vec<&'static str>) {
    use crate::dynamic_config::{
        BillingDomainConfig, GOOGLE_AUTHORIZE_URL_OFFICIAL, GOOGLE_TOKEN_URL_OFFICIAL,
        GOOGLE_USERINFO_URL_OFFICIAL, MailDomainConfig, OAuthDomainConfig, StorageDomainConfig,
        WAFFO_API_BASE_URL_OFFICIAL,
    };
    let mut requires_trust = secret_map_updates_any(incoming_secrets);
    let mut drop_secrets = Vec::new();
    match domain {
        "oauth" => {
            requires_trust = true;
            match (
                serde_json::from_value::<OAuthDomainConfig>(prev_public.clone()),
                serde_json::from_value::<OAuthDomainConfig>(next_public.clone()),
            ) {
                (Ok(p), Ok(n)) => {
                    let client_changed = p.google_client_id.trim() != n.google_client_id.trim();
                    let endpoint_changed = norm_url_str(&p.google_authorize_url, GOOGLE_AUTHORIZE_URL_OFFICIAL)
                        != norm_url_str(&n.google_authorize_url, GOOGLE_AUTHORIZE_URL_OFFICIAL)
                        || norm_url_str(&p.google_token_url, GOOGLE_TOKEN_URL_OFFICIAL)
                            != norm_url_str(&n.google_token_url, GOOGLE_TOKEN_URL_OFFICIAL)
                        || norm_url_str(&p.google_userinfo_url, GOOGLE_USERINFO_URL_OFFICIAL)
                            != norm_url_str(&n.google_userinfo_url, GOOGLE_USERINFO_URL_OFFICIAL);
                    if client_changed || endpoint_changed {
                        drop_secrets.push("google_client_secret");
                    }
                }
                _ => drop_secrets.push("google_client_secret"),
            }
        }
        "mail" => {
            match (
                serde_json::from_value::<MailDomainConfig>(prev_public.clone()),
                serde_json::from_value::<MailDomainConfig>(next_public.clone()),
            ) {
                (Ok(p), Ok(n)) => {
                    if norm_url_str(&p.resend_api_url, email_tokens::RESEND_API_URL)
                        != norm_url_str(&n.resend_api_url, email_tokens::RESEND_API_URL)
                    {
                        requires_trust = true;
                        drop_secrets.push("resend_api_key");
                    }
                    if prev_public != next_public
                        || secret_map_updates_key(incoming_secrets, "resend_api_key")
                    {
                        requires_trust = true;
                    }
                }
                _ => {
                    requires_trust = true;
                    drop_secrets.push("resend_api_key");
                }
            }
        }
        "billing" => {
            requires_trust = true;
            match (
                serde_json::from_value::<BillingDomainConfig>(prev_public.clone()),
                serde_json::from_value::<BillingDomainConfig>(next_public.clone()),
            ) {
                (Ok(p), Ok(n)) => {
                    if norm_url_str(&p.api_base_url, WAFFO_API_BASE_URL_OFFICIAL)
                        != norm_url_str(&n.api_base_url, WAFFO_API_BASE_URL_OFFICIAL)
                        || !p.provider.trim().eq_ignore_ascii_case(n.provider.trim())
                    {
                        drop_secrets.push("waffo_private_key");
                    }
                }
                _ => drop_secrets.push("waffo_private_key"),
            }
        }
        "plans" => {
            requires_trust = true;
        }
        "storage" => {
            match (
                serde_json::from_value::<StorageDomainConfig>(prev_public.clone()),
                serde_json::from_value::<StorageDomainConfig>(next_public.clone()),
            ) {
                (Ok(p), Ok(n)) => {
                    let target_changed = norm_url_str(&p.endpoint, "") != norm_url_str(&n.endpoint, "")
                        || p.bucket.trim() != n.bucket.trim()
                        || p.access_key_id.trim() != n.access_key_id.trim();
                    if target_changed {
                        requires_trust = true;
                        drop_secrets.push("s3_secret_access_key");
                    }
                    if prev_public != next_public
                        || secret_map_updates_key(incoming_secrets, "s3_secret_access_key")
                    {
                        requires_trust = true;
                    }
                }
                _ => {
                    requires_trust = true;
                    drop_secrets.push("s3_secret_access_key");
                }
            }
        }
        "release" => {
            match (
                serde_json::from_value::<crate::dynamic_config::ReleaseDomainConfig>(
                    prev_public.clone(),
                ),
                serde_json::from_value::<crate::dynamic_config::ReleaseDomainConfig>(
                    next_public.clone(),
                ),
            ) {
                (Ok(mut p), Ok(mut n)) => {
                    // Operators with `drain` (e.g. SRE) may toggle `drain_mode` and/or
                    // `maintenance_banner` without `cfg_trust`; all other release fields
                    // (download URLs, versions, app/api base URLs, flags, legal URLs)
                    // strictly require `cfg_trust`.
                    p.drain_mode = false;
                    n.drain_mode = false;
                    p.maintenance_banner.clear();
                    n.maintenance_banner.clear();
                    let p_rest = serde_json::to_value(&p).ok();
                    let n_rest = serde_json::to_value(&n).ok();
                    if p_rest.is_none() || p_rest != n_rest {
                        requires_trust = true;
                    }
                }
                _ if prev_public != next_public => {
                    requires_trust = true;
                }
                _ => {}
            }
        }
        "ops_self" | "auth" | "ratelimit" if prev_public != next_public => {
            requires_trust = true;
        }
        "push" => {
            match (
                serde_json::from_value::<crate::dynamic_config::PushDomainConfig>(prev_public.clone()),
                serde_json::from_value::<crate::dynamic_config::PushDomainConfig>(next_public.clone()),
            ) {
                (Ok(p), Ok(n)) => {
                    let url_changed = norm_url_str(&p.relay_url, "") != norm_url_str(&n.relay_url, "");
                    let inst_changed = p.relay_instance_id.trim() != n.relay_instance_id.trim();
                    if url_changed || inst_changed {
                        requires_trust = true;
                        drop_secrets.push("relay_auth_secret");
                    }
                    if inst_changed {
                        drop_secrets.push("relay_ed25519_pkcs8");
                    }
                }
                _ => {
                    requires_trust = true;
                    drop_secrets.push("relay_auth_secret");
                    drop_secrets.push("relay_ed25519_pkcs8");
                }
            }
            if prev_public != next_public
                || secret_map_updates_key(incoming_secrets, "apns_p8_key")
                || secret_map_updates_key(incoming_secrets, "apns_sandbox_p8_key")
                || secret_map_updates_key(incoming_secrets, "fcm_service_account_json")
                || secret_map_updates_key(incoming_secrets, "relay_auth_secret")
                || secret_map_updates_key(incoming_secrets, "relay_ed25519_pkcs8")
                || secret_map_updates_key(incoming_secrets, "vapid_private_key_pkcs8")
            {
                requires_trust = true;
            }
        }
        _ => {}
    }
    (requires_trust, drop_secrets)
}

ops_ep! { update_domain_config(st, auth, PUT, Some("cfg"); Path(domain): Path<String>, Json(body): Json<UpdateDomainConfigRequest>) -> Json<Value> {
    let domain = domain.trim().to_ascii_lowercase();
    if !ALL_DOMAINS.contains(&domain.as_str()) {
        return Err(bad_req("unknown_domain", "未知的配置域"));
    }
    let mut tx = st.db.begin().await?;
    let existing = sql_q!("SELECT config_public, secrets_enc, version FROM platform_settings WHERE domain = $1 FOR UPDATE", &domain).fetch_optional(&mut *tx).await?;

    let (prev_public, mut merged_secrets, next_ver) = match existing {
        Some(row) => {
            let ver: i64 = row.get("version");
            if body.expected_version != Some(ver) {
                return Err(conflict_err("config_version_conflict", format!("配置域 `{domain}` 当前最新生效版本为 v{ver}（提交基准版本不匹配或缺失），请先刷新页面合并最新配置后再保存，以免覆盖其他管理员的变更")));
            }
            let enc: Option<Vec<u8>> = row.get("secrets_enc");
            (row.get("config_public"), decrypt_secrets_opt(&st, &domain, enc.as_deref())?, ver + 1)
        }
        None => {
            if let Some(exp) = body.expected_version
                && exp != 0
            {
                return Err(conflict_err("config_version_conflict", format!("配置域 `{domain}` 尚未初始化，基准版本 v{exp} 不匹配")));
            }
            (json!({}), Map::new(), 1)
        }
    };

    if domain == "auth" {
        if body.secrets.contains_key("active_jwt_secret") || body.secrets.contains_key("previous_jwt_secret") {
            return Err(bad_req("jwt_secret_use_rotate_endpoint", "JWT 签名密钥禁止通过通用配置接口直接写入，请使用专用密钥轮换与停用接口"));
        }
        merged_secrets.entry("active_jwt_secret".to_string()).or_insert_with(|| Value::String(st.runtime.load().active_jwt_secret.clone()));
    }
    if domain == "storage" {
        crate::dynamic_config::archive_s3_target_in_secrets(&prev_public, &mut merged_secrets);
    }

    let (requires_trust, drop_secrets) = detect_trust_boundary_changes(
        &domain,
        &prev_public,
        &body.config_public,
        Some(&body.secrets),
    );
    let perms = role_permissions(&auth.operator.role);
    if requires_trust && !perms.contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "修改 OAuth、账单支付、邮件通道、存储目标、安全策略或站点基础 URL 仅限 owner 超级管理员执行",
        ));
    }
    if domain == "release"
        && !requires_trust
        && prev_public != body.config_public
        && !perms.contains(&"drain")
        && !perms.contains(&"cfg_trust")
    {
        return Err(ApiError::forbidden(
            "drain_permission_required",
            "修改维护排水模式或维护公告需要 drain 权限",
        ));
    }
    // Never silently forward an existing encrypted secret to a newly changed endpoint URL.
    for secret_key in drop_secrets {
        merged_secrets.remove(secret_key);
    }

    let updated_secret_keys = merge_unmasked_secrets(&mut merged_secrets, &body.secrets);

    let mut incoming_public = body.config_public.clone();
    if domain == "auth"
        && let (Some(dst), Some(src)) = (incoming_public.as_object_mut(), prev_public.as_object())
    {
        for key in ["active_jwt_kid", "prev_jwt_kid", "prev_jwt_expires_at"] {
            if let Some(val) = src.get(key) {
                dst.insert(key.to_string(), val.clone());
            }
        }
    }
    let validated_public = validate_domain_config_with_prev(
        &domain,
        &incoming_public,
        Some(&prev_public),
        &merged_secrets,
        &st.app_env,
    )?;
    if domain == "release" {
        crate::dynamic_config::validate_release_app_base_hosts(&validated_public, &st.allowed_app_base_hosts(), &st.app_env)?;
    }
    if domain == "ops_self" {
        ensure_ops_self_cidr_allows_caller(auth.peer_ip.as_deref(), &validated_public)?;
    }
    let secrets_masked = build_masked_map(&merged_secrets);
    let secrets_enc = (!merged_secrets.is_empty()).then(|| st.config_crypto.encrypt_json(&domain, &merged_secrets).map_err(ApiError::Internal)).transpose()?;

    let default_note = format!("Updated domain `{domain}` to v{next_ver}");
    let note = non_empty(&body.reason, &default_note);
    persist_domain_setting_in_tx(&mut tx, &domain, next_ver, &validated_public, &secrets_enc, &secrets_masked, auth.operator.id, note).await?;
    maybe_recompute_billing_env_in_tx(&mut tx, &domain, &prev_public, &validated_public).await?;
    op_audit!(&mut *tx, &auth, &body.ticket_id, &format!("config.{domain}.updated"), "platform_settings", &format!("{domain}:v{next_ver}"), note, jmap! { "before": prev_public, "after": validated_public, "rotated_secrets": updated_secret_keys });
    notify_and_reload_domain(tx, &st, &domain).await?;
    Ok(Json(jmap! { "domain": domain, "version": next_ver, "config_public": validated_public, "secrets_masked": secrets_masked }))
} }

ops_ep! { rollback_domain_config(st, auth, POST, Some("cfg"); Path(domain): Path<String>, Json(body): Json<oarchat_protocol::ops::OpsRollbackConfigRequest>) -> Json<Value> {
    let domain = domain.trim().to_ascii_lowercase();
    if !ALL_DOMAINS.contains(&domain.as_str()) {
        return Err(bad_req("unknown_domain", "未知的配置域"));
    }
    let mut tx = st.db.begin().await?;
    let current_row = sql_q!("SELECT config_public, secrets_enc, secrets_masked, version FROM platform_settings WHERE domain = $1 FOR UPDATE", &domain).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let current_ver: i64 = current_row.get("version");
    if let Some(expected_ver) = body.expected_version
        && expected_ver != current_ver
    {
        return Err(conflict_err("config_version_conflict", format!("配置域 `{domain}` 当前版本已变更为 v{current_ver}（并非 v{expected_ver}），请刷新后再决定是否回滚")));
    }
    let target_ver = body.target_version.unwrap_or(current_ver - 1);
    if target_ver < 1 || target_ver >= current_ver {
        return Err(bad_req("invalid_rollback_version", "没有可回滚的更早历史版本"));
    }
    let rev = sql_q!("SELECT config_public, secrets_enc, secrets_masked FROM platform_setting_revisions WHERE domain = $1 AND version = $2", &domain, target_ver).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;

    let current_public: Value = current_row.get("config_public");
    let mut restored_public: Value = rev.get("config_public");
    let mut restored_enc: Option<Vec<u8>> = rev.get("secrets_enc");
    let mut restored_masked: Value = rev.get("secrets_masked");

    if domain == "auth" {
        if let (Some(dst), Some(src)) = (restored_public.as_object_mut(), current_public.as_object()) {
            for key_meta in ["active_jwt_kid", "prev_jwt_kid", "prev_jwt_expires_at"] {
                match src.get(key_meta) {
                    Some(val) => { dst.insert(key_meta.to_string(), val.clone()); }
                    None => { dst.remove(key_meta); }
                }
            }
        }
        restored_enc = current_row.get("secrets_enc");
        restored_masked = current_row.get("secrets_masked");
    } else if domain == "storage" {
        let cur_enc: Option<Vec<u8>> = current_row.get("secrets_enc");
        let mut cur_secrets = decrypt_secrets_opt(&st, "storage", cur_enc.as_deref())?;
        crate::dynamic_config::archive_s3_target_in_secrets(&current_public, &mut cur_secrets);
        if let Some(archived_from_cur) = cur_secrets.get("archived_s3_targets").and_then(Value::as_object) {
            let mut target_secrets = decrypt_secrets_opt(&st, "storage", restored_enc.as_deref())?;
            let mut combined = target_secrets.get("archived_s3_targets").and_then(Value::as_object).cloned().unwrap_or_default();
            for (k, v) in archived_from_cur {
                combined.insert(k.clone(), v.clone());
            }
            target_secrets.insert("archived_s3_targets".to_string(), Value::Object(combined));
            restored_enc = (!target_secrets.is_empty()).then(|| st.config_crypto.encrypt_json("storage", &target_secrets).map_err(ApiError::Internal)).transpose()?;
        }
    }

    let cur_enc: Option<Vec<u8>> = current_row.get("secrets_enc");
    let cur_secrets = decrypt_secrets_opt(&st, &domain, cur_enc.as_deref())?;
    let mut target_secrets = decrypt_secrets_opt(&st, &domain, restored_enc.as_deref())?;
    let (mut requires_trust, _) = detect_trust_boundary_changes(&domain, &current_public, &restored_public, None);
    if secrets_differ_ignoring_archive(&cur_secrets, &target_secrets) {
        requires_trust = true;
    }
    let perms = role_permissions(&auth.operator.role);
    if requires_trust && !perms.contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "回滚涉及 OAuth、账单支付、邮件通道、存储目标、安全策略、密钥凭据或站点基础 URL 的配置版本仅限 owner 超级管理员执行",
        ));
    }
    if domain == "release"
        && !requires_trust
        && current_public != restored_public
        && !perms.contains(&"drain")
        && !perms.contains(&"cfg_trust")
    {
        return Err(ApiError::forbidden(
            "drain_permission_required",
            "回滚维护排水模式或维护公告需要 drain 权限",
        ));
    }

    if domain == "auth" {
        target_secrets.entry("active_jwt_secret".to_string()).or_insert_with(|| Value::String(st.runtime.load().active_jwt_secret.clone()));
    }
    restored_public = validate_domain_config_with_prev(
        &domain,
        &restored_public,
        Some(&restored_public),
        &target_secrets,
        &st.app_env,
    )?;
    if domain == "release" {
        crate::dynamic_config::validate_release_app_base_hosts(&restored_public, &st.allowed_app_base_hosts(), &st.app_env)?;
    }
    if domain == "ops_self" {
        ensure_ops_self_cidr_allows_caller(auth.peer_ip.as_deref(), &restored_public)?;
    }

    let next_ver = current_ver + 1;
    let default_note = format!("Rolled back `{domain}` from v{current_ver} to v{target_ver} snapshot");
    let note = non_empty(&body.reason, &default_note);
    persist_domain_setting_in_tx(&mut tx, &domain, next_ver, &restored_public, &restored_enc, &restored_masked, auth.operator.id, note).await?;
    maybe_recompute_billing_env_in_tx(&mut tx, &domain, &current_public, &restored_public).await?;
    op_audit!(&mut *tx, &auth, &body.ticket_id, &format!("config.{domain}.rolled_back"), "platform_settings", &format!("{domain}:v{next_ver}"), note, jmap! { "from_version": current_ver, "restored_snapshot_version": target_ver, "new_version": next_ver });
    notify_and_reload_domain(tx, &st, &domain).await?;
    Ok(Json(jmap! { "domain": domain, "version": next_ver, "restored_from": target_ver, "config_public": restored_public, "secrets_masked": restored_masked }))
} }

#[derive(Deserialize)]
struct TestSendMailRequest {
    to: String,
    #[serde(default)]
    kind: String,
}

ops_ep! { test_send_mail(st, auth, POST, Some("cfg"); Json(body): Json<TestSendMailRequest>) -> Json<Value> {
    let to = normalize_email(&body.to).ok_or_else(|| bad_req("invalid_email", "请输入有效的测试收件人邮箱"))?;
    let snap = st.runtime.load();
    let kind = non_empty(&body.kind, "probe");
    let sample_base = ops_base_url(&st, &snap);
    let op_name = &auth.operator.display_name;
    let subj_with = |s: &str| email_tokens::format_mail_subject(&snap.mail.subject_prefix, s);

    let (subject, rendered) = match kind {
        "password_change" => {
            let ttl = snap.mail.password_change_ttl_minutes.clamp(3, 60);
            let text = email_tokens::format_mail_otp_body(&snap.mail.password_change_body_zh, op_name, "482916", ttl);
            (subj_with(&format!("[测试示例] {}", snap.mail.password_change_subject_zh)), crate::mail_templates::render_password_change_otp(op_name, &to, "482916", ttl, text))
        }
        "verify" => {
            let ttl = snap.mail.verify_ttl_minutes.clamp(3, 60);
            let text = email_tokens::format_mail_otp_body_compat(&snap.mail.verify_body_zh, op_name, "830619", ttl, false);
            (subj_with(&format!("[测试示例] {}", snap.mail.verify_subject_zh)), crate::mail_templates::render_verify_email_otp(op_name, &to, "830619", ttl, text))
        }
        "password_reset" => {
            let ttl = snap.mail.reset_ttl_minutes.clamp(5, email_tokens::PASSWORD_RESET_OTP_MAX_TTL_MINUTES);
            let text = email_tokens::format_mail_otp_body_compat(&snap.mail.reset_body_zh, op_name, "591428", ttl, true);
            (subj_with(&format!("[测试示例] {}", snap.mail.reset_subject_zh)), crate::mail_templates::render_password_reset_otp(&to, "591428", ttl, text))
        }
        "workspace_invite" => {
            let link = format!("{sample_base}/#/invite/K8P29X4M");
            let text = format!("林一 邀请你以「成员」身份加入 OarChat 工作区「Acme Studio」。\n\n附言：欢迎加入产品与研发协作频道。\n\n点击链接立即加入：\n{link}\n\n或打开 OarChat 输入邀请码：K8P29X4M\n");
            (subj_with("[测试示例] 林一 邀请你加入工作区 Acme Studio"), crate::mail_templates::render_workspace_invite("Acme Studio", "林一", "成员", Some("欢迎加入产品与研发协作频道。"), &link, "K8P29X4M", text))
        }
        "password_changed_notice" => (
            subj_with("[测试示例] 你的登录密码已修改"),
            crate::mail_templates::render_password_changed_notice(op_name, &to, Utc::now(), "邮箱验证码修改", "iPhone · iOS (测试预览)", &format!("{sample_base}/#/forgot")),
        ),
        "recovery" => {
            let ttl = snap.mail.reset_ttl_minutes.clamp(5, 1440);
            let link = format!("{sample_base}/#/reset?token=sample_recovery_preview_only");
            let text = email_tokens::format_mail_body(&snap.mail.recovery_body_zh, op_name, &link, ttl, "ttl_minutes");
            (subj_with(&format!("[测试示例] {}", snap.mail.recovery_subject_zh)), crate::mail_templates::render_official_recovery(&to, &link, ttl, text))
        }
        _ => (
            subj_with(&format!("官方邮件通道连通性测试 ({kind})")),
            crate::mail_templates::render_mail_probe(kind, &snap.mail.transport, &snap.mail.mail_from, op_name, &auth.operator.email),
        ),
    };

    let started = Instant::now();
    snap.mailer.send_html(&to, &subject, &rendered.text, &rendered.html).await.map_err(|e| bad_req("mail_probe_failed", format!("测试发信失败：{e}")))?;
    let elapsed_ms = started.elapsed().as_millis() as u64;
    op_audit!(&st.db, &auth, "OPS-MAIL-TEST", "config.mail.test_send", "mail_probe", &to, "执行官方网页后台发信通道连通性测试", jmap! { "transport": snap.mail.transport, "elapsed_ms": elapsed_ms, "kind": kind });
    Ok(Json(jmap! { "ok": true, "transport": snap.mail.transport, "mail_from": snap.mail.mail_from, "to": to, "elapsed_ms": elapsed_ms }))
} }

#[derive(Deserialize, Default)]
struct TestPushApnsRequest {
    #[serde(default)]
    email: String,
    #[serde(default)]
    device_token: String,
    #[serde(default)]
    environment: String,
    #[serde(default)]
    config_public: Option<Value>,
    #[serde(default)]
    secrets: Option<Map<String, Value>>,
}

fn check_apns_probe_trust_permission(
    role: &str,
    config_public: Option<&Value>,
    secrets: Option<&Map<String, Value>>,
) -> ApiResult<()> {
    let has_candidate_override =
        config_public.is_some() || secrets.is_some_and(|m| !m.is_empty());
    if has_candidate_override && !role_permissions(role).contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "使用候选参数或凭证探测 APNs 推送通道仅限 owner 超级管理员执行",
        ));
    }
    Ok(())
}

fn resolve_apns_probe_secrets(
    active: &crate::dynamic_config::PushDomainConfig,
    candidate: &crate::dynamic_config::PushDomainConfig,
    persisted: &Map<String, Value>,
    incoming: Option<&Map<String, Value>>,
) -> Map<String, Value> {
    let team_or_bundle_changed = candidate.apns_team_id.trim() != active.apns_team_id.trim()
        || candidate.apns_bundle_id.trim() != active.apns_bundle_id.trim();
    let primary_changed =
        team_or_bundle_changed || candidate.apns_key_id.trim() != active.apns_key_id.trim();
    let sandbox_changed = team_or_bundle_changed
        || candidate.apns_sandbox_key_id.trim() != active.apns_sandbox_key_id.trim();

    let mut out = Map::new();
    if !primary_changed && let Some(v) = persisted.get("apns_p8_key") {
        out.insert("apns_p8_key".to_string(), v.clone());
    }
    if !sandbox_changed && let Some(v) = persisted.get("apns_sandbox_p8_key") {
        out.insert("apns_sandbox_p8_key".to_string(), v.clone());
    }
    if let Some(inc) = incoming {
        merge_unmasked_secrets(&mut out, inc);
    }
    out
}

ops_ep! { test_push_apns(st, auth, POST, Some("cfg"); body: Option<Json<TestPushApnsRequest>>) -> Json<Value> {
    let snap = st.runtime.load();
    let req = body.map(|Json(v)| v).unwrap_or_default();
    check_apns_probe_trust_permission(&auth.operator.role, req.config_public.as_ref(), req.secrets.as_ref())?;
    // Security (F-b76f710b8c): Gate raw device_token targeting behind `cfg_trust` and user email
    // lookup / device-list push behind `user_read` or `user` so cfg-only SRE operators cannot
    // enumerate users or target arbitrary iOS devices.
    let perms = role_permissions(&auth.operator.role);
    let raw_token = req.device_token.trim().to_ascii_lowercase();
    if !raw_token.is_empty() && !perms.contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "向指定设备 Token 发送 APNs 测试推送仅限 owner 超级管理员执行",
        ));
    }
    let email_raw = req.email.trim();
    if !email_raw.is_empty() && !perms.contains(&"user_read") && !perms.contains(&"user") {
        return Err(ApiError::forbidden(
            "user_permission_required",
            "按用户邮箱查询设备并发送 APNs 测试推送需要用户管理权限（user_read / user）",
        ));
    }
    let candidate_cfg = match req.config_public {
        Some(pub_val) => serde_json::from_value::<crate::dynamic_config::PushDomainConfig>(pub_val).map_err(|e| bad_req("invalid_push_config", e.to_string()))?,
        None => snap.push.clone(),
    };
    let persisted_secrets = load_merged_domain_secrets(&st, "push", None).await?;
    let merged_secrets = resolve_apns_probe_secrets(
        &snap.push,
        &candidate_cfg,
        &persisted_secrets,
        req.secrets.as_ref(),
    );
    let env_mode = crate::push::ApnsEnvMode::parse(&candidate_cfg.apns_env).ok_or_else(|| bad_req("invalid_apns_env", "APNs 环境仅支持 auto、production 或 sandbox"))?;
    let (team_id, key_id, sandbox_key_id, bundle_id) = (
        candidate_cfg.apns_team_id.trim().to_string(),
        candidate_cfg.apns_key_id.trim().to_string(),
        candidate_cfg.apns_sandbox_key_id.trim().to_string(),
        candidate_cfg.apns_bundle_id.trim().to_string(),
    );
    let p8_key = merged_secrets.get("apns_p8_key").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let sandbox_p8_key = merged_secrets.get("apns_sandbox_p8_key").and_then(Value::as_str).map(str::trim).unwrap_or("");
    let primary_creds = (!key_id.is_empty() && !p8_key.is_empty()).then_some((key_id, p8_key));
    let sandbox_creds = (!sandbox_key_id.is_empty() && !sandbox_p8_key.is_empty()).then_some((sandbox_key_id, sandbox_p8_key));
    if team_id.is_empty() || bundle_id.is_empty() || (primary_creds.is_none() && sandbox_creds.is_none()) {
        return Err(bad_req("apns_config_incomplete", "测试 APNs 需要完整填写 Team ID、Bundle ID 和至少一组 Key ID + .p8 私钥"));
    }
    let client = crate::push::ApnsClient::new_with_optional_sandbox(env_mode, bundle_id.clone(), team_id, primary_creds, sandbox_creds).map_err(|m| bad_req("invalid_apns_p8_key", m))?;
    let _jwt = client.provider_jwt().map_err(|m| bad_req("apns_jwt_failed", m))?;

    let apns_test_payload = |en: bool| {
        let (title, text) = if en {
            ("OarChat Push Test", "Offline APNs push notifications are working on your iOS device.")
        } else {
            ("OarChat APNs 测试通知", "恭喜！你的 iOS 设备已成功连通 OarChat 离线推送。")
        };
        json!({ "aps": { "alert": { "title": title, "body": text }, "sound": "default", "badge": 1 } })
    };

    let started = Instant::now();
    if !raw_token.is_empty() {
        let env_str = if req.environment.trim().eq_ignore_ascii_case("sandbox") { "sandbox" } else { "production" };
        let res = client.send_alert(&crate::push::ApnsSendRequest {
            device_token: raw_token, device_environment: env_str.to_string(),
            device_bundle_id: bundle_id.clone(), payload: apns_test_payload(false), collapse_id: None,
        }).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        return match res {
            crate::push::ApnsDeliveryResult::Delivered { apns_id } => {
                op_audit!(&st.db, &auth, "OPS-PUSH-TEST", "config.push.test", "apns_probe", &bundle_id, "执行 APNs 指定设备 Token 测试推送成功", jmap! { "env_mode": env_mode.as_str(), "elapsed_ms": elapsed_ms });
                Ok(Json(jmap! { "ok": true, "mode": "device_token", "sent": 1, "failed": 0, "apns_id": apns_id, "elapsed_ms": elapsed_ms }))
            }
            other => Err(bad_req("apns_probe_failed", format!("APNs 投递失败：{other:?}"))),
        };
    }

    if !email_raw.is_empty() {
        let target_email = normalize_email(email_raw).ok_or_else(|| bad_req("invalid_email", "请输入有效的用户邮箱"))?;
        let user_id: Uuid = sql_s!("SELECT id FROM users WHERE lower(email) = $1", &target_email).fetch_optional(&st.db).await?
            .ok_or_else(|| bad_req("user_not_found", format!("未找到邮箱为 {target_email} 的用户")))?;
        let devices = crate::push::list_user_apns_devices(&st.db, user_id, &crate::auth::valid_jwt_kids(&snap)).await?;
        if devices.is_empty() {
            return Err(bad_req("no_ios_devices", format!("用户 {target_email} 尚未注册任何 iOS APNs 设备，请先在 iPhone 上登录并允许通知权限")));
        }
        let (mut sent, mut failed, mut details) = (0usize, 0usize, Vec::new());
        for dev in devices {
            let target_env = if client.is_sandbox_target(&dev.environment) { "sandbox" } else { "production" };
            let topic = client.effective_topic(&dev.bundle_id).to_string();
            let res = client.send_alert(&crate::push::ApnsSendRequest {
                device_token: dev.token, device_environment: dev.environment.clone(),
                device_bundle_id: dev.bundle_id.clone(), payload: apns_test_payload(dev.locale == "en"), collapse_id: None,
            }).await;
            match res {
                crate::push::ApnsDeliveryResult::Delivered { apns_id } => {
                    sent += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "environment": dev.environment, "target_environment": target_env, "topic": topic, "status": "delivered", "apns_id": apns_id });
                }
                crate::push::ApnsDeliveryResult::InvalidToken { status, reason } => {
                    failed += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "environment": dev.environment, "target_environment": target_env, "topic": topic, "device_bundle_id": dev.bundle_id, "status": "invalid_token", "error": format!("APNs {status}: {reason}") });
                }
                other => {
                    failed += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "environment": dev.environment, "target_environment": target_env, "topic": topic, "device_bundle_id": dev.bundle_id, "status": "failed", "error": format!("{other:?}") });
                }
            }
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        op_audit!(&st.db, &auth, "OPS-PUSH-TEST", "config.push.test", "apns_probe", &target_email, "向指定用户已注册 iOS 设备发送 APNs 测试推送", jmap! { "sent": sent, "failed": failed, "elapsed_ms": elapsed_ms });
        return Ok(Json(jmap! { "ok": sent > 0 && failed == 0, "mode": "user_devices", "email": target_email, "sent": sent, "failed": failed, "results": details, "elapsed_ms": elapsed_ms }));
    }

    Ok(Json(jmap! { "ok": true, "mode": "credentials_only", "env_mode": env_mode.as_str(), "bundle_id": bundle_id, "elapsed_ms": started.elapsed().as_millis() as u64 }))
} }

fn resolve_fcm_probe_secrets(
    active: &crate::dynamic_config::PushDomainConfig,
    candidate: &crate::dynamic_config::PushDomainConfig,
    persisted: &Map<String, Value>,
    incoming: Option<&Map<String, Value>>,
) -> Map<String, Value> {
    let project_changed = !candidate.fcm_project_id.trim().is_empty()
        && candidate.fcm_project_id.trim() != active.fcm_project_id.trim();
    let mut out = Map::new();
    if !project_changed && let Some(v) = persisted.get("fcm_service_account_json") {
        out.insert("fcm_service_account_json".to_string(), v.clone());
    }
    if let Some(inc) = incoming {
        merge_unmasked_secrets(&mut out, inc);
    }
    out
}

ops_ep! { test_push_fcm(st, auth, POST, Some("cfg"); body: Option<Json<TestPushApnsRequest>>) -> Json<Value> {
    let snap = st.runtime.load();
    let req = body.map(|Json(v)| v).unwrap_or_default();
    check_apns_probe_trust_permission(&auth.operator.role, req.config_public.as_ref(), req.secrets.as_ref())?;
    // Security: align with `test_push_apns` — gate raw `device_token` targeting behind
    // `cfg_trust` and user `email` lookup/push behind `user_read` or `user` BEFORE any
    // OAuth probe, DB lookup, or FCM send.
    let perms = role_permissions(&auth.operator.role);
    let raw_token = req.device_token.trim().to_string();
    if !raw_token.is_empty() && !perms.contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "向指定设备 Token 发送 FCM 测试推送仅限 owner 超级管理员执行",
        ));
    }
    let email_raw = req.email.trim();
    if !email_raw.is_empty() && !perms.contains(&"user_read") && !perms.contains(&"user") {
        return Err(ApiError::forbidden(
            "user_permission_required",
            "按用户邮箱查询设备并发送 FCM 测试推送需要用户管理权限（user_read / user）",
        ));
    }
    let candidate_cfg = match req.config_public {
        Some(pub_val) => serde_json::from_value::<crate::dynamic_config::PushDomainConfig>(pub_val).map_err(|e| bad_req("invalid_push_config", e.to_string()))?,
        None => snap.push.clone(),
    };
    let persisted_secrets = load_merged_domain_secrets(&st, "push", None).await?;
    let merged_secrets = resolve_fcm_probe_secrets(
        &snap.push,
        &candidate_cfg,
        &persisted_secrets,
        req.secrets.as_ref(),
    );
    let sa_json = merged_secrets
        .get("fcm_service_account_json")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if sa_json.is_empty() {
        return Err(bad_req("fcm_config_incomplete", "测试 Google FCM 需要配置 Firebase Service Account JSON 私钥凭据"));
    }
    let project_override = (!candidate_cfg.fcm_project_id.trim().is_empty())
        .then_some(candidate_cfg.fcm_project_id.trim());
    let client = crate::push::FcmClient::from_service_account_json_for_env(
        sa_json,
        project_override,
        &st.app_env,
    )
    .map_err(|m| bad_req("invalid_fcm_service_account", m))?;

    let started = Instant::now();
    client
        .probe_oauth_token()
        .await
        .map_err(|m| bad_req("fcm_oauth_probe_failed", format!("FCM OAuth2 凭据校验失败：{m}")))?;

    let fcm_test_payload = |en: bool| {
        let (title, text) = if en {
            ("OarChat Push Test", "Offline Google FCM push notifications are working on your Android device.")
        } else {
            ("OarChat FCM 测试通知", "恭喜！你的 Android 设备已成功连通 OarChat Google FCM 离线推送。")
        };
        json!({ "aps": { "alert": { "title": title, "body": text } } })
    };

    if !raw_token.is_empty() {
        let probe_id = Uuid::new_v4();
        let res = client.send_alert(&raw_token, &fcm_test_payload(false), probe_id, probe_id, probe_id).await;
        let elapsed_ms = started.elapsed().as_millis() as u64;
        return match res {
            crate::push::ApnsDeliveryResult::Delivered { apns_id } => {
                op_audit!(&st.db, &auth, "OPS-FCM-TEST", "config.push.test_fcm", "fcm_probe", client.project_id(), "执行 Google FCM 指定设备 Token 测试推送成功", jmap! { "project_id": client.project_id(), "elapsed_ms": elapsed_ms });
                Ok(Json(jmap! { "ok": true, "mode": "device_token", "sent": 1, "failed": 0, "message_name": apns_id, "project_id": client.project_id(), "elapsed_ms": elapsed_ms }))
            }
            other => Err(bad_req("fcm_probe_failed", format!("FCM 投递失败：{other:?}"))),
        };
    }

    if !email_raw.is_empty() {
        let target_email = normalize_email(email_raw).ok_or_else(|| bad_req("invalid_email", "请输入有效的用户邮箱"))?;
        let user_id: Uuid = sql_s!("SELECT id FROM users WHERE lower(email) = $1", &target_email).fetch_optional(&st.db).await?
            .ok_or_else(|| bad_req("user_not_found", format!("未找到邮箱为 {target_email} 的用户")))?;
        let devices = crate::push::list_user_fcm_devices(&st.db, user_id, &crate::auth::valid_jwt_kids(&snap)).await?;
        if devices.is_empty() {
            return Err(bad_req("no_android_fcm_devices", format!("用户 {target_email} 尚未注册任何 Android FCM 设备，请先在 Android 客户端登录并允许通知权限")));
        }
        let (mut sent, mut failed, mut details) = (0usize, 0usize, Vec::new());
        let probe_id = Uuid::new_v4();
        for dev in devices {
            let res = client.send_alert(&dev.token, &fcm_test_payload(dev.locale == "en"), probe_id, probe_id, probe_id).await;
            match res {
                crate::push::ApnsDeliveryResult::Delivered { apns_id } => {
                    sent += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "status": "delivered", "message_name": apns_id });
                }
                crate::push::ApnsDeliveryResult::InvalidToken { status, reason } => {
                    failed += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "status": "invalid_token", "error": format!("FCM {status}: {reason}") });
                }
                other => {
                    failed += 1;
                    details.push(jmap! { "device_id": dev.id, "device_name": dev.device_name, "status": "failed", "error": format!("{other:?}") });
                }
            }
        }
        let elapsed_ms = started.elapsed().as_millis() as u64;
        op_audit!(&st.db, &auth, "OPS-FCM-TEST", "config.push.test_fcm", "fcm_probe", &target_email, "向指定用户已注册 Android 设备发送 Google FCM 测试推送", jmap! { "project_id": client.project_id(), "sent": sent, "failed": failed, "elapsed_ms": elapsed_ms });
        return Ok(Json(jmap! { "ok": sent > 0 && failed == 0, "mode": "user_devices", "email": target_email, "project_id": client.project_id(), "sent": sent, "failed": failed, "results": details, "elapsed_ms": elapsed_ms }));
    }

    let elapsed_ms = started.elapsed().as_millis() as u64;
    op_audit!(&st.db, &auth, "OPS-FCM-TEST", "config.push.test_fcm", "fcm_probe", client.project_id(), "校验 Google FCM OAuth2 服务账号凭据成功", jmap! { "project_id": client.project_id(), "client_email": client.client_email(), "elapsed_ms": elapsed_ms });
    Ok(Json(jmap! { "ok": true, "mode": "credentials_only", "project_id": client.project_id(), "client_email": client.client_email(), "elapsed_ms": elapsed_ms }))
} }

async fn mutate_auth_jwt_keys<F>(state: &AppState, auth: &AuthenticatedOperator, mutate: F) -> ApiJson
where
    F: FnOnce(&mut crate::dynamic_config::AuthDomainConfig, &mut Map<String, Value>, i64) -> (String, &'static str, &'static str, String, &'static str, Value, Value),
{
    let mut tx = state.db.begin().await?;
    let row = sql_q!("SELECT config_public, secrets_enc, version FROM platform_settings WHERE domain = 'auth' FOR UPDATE").fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let mut cfg: crate::dynamic_config::AuthDomainConfig = serde_json::from_value(row.get("config_public")).map_err(internal_err)?;
    let enc: Option<Vec<u8>> = row.get("secrets_enc");
    let mut secrets = decrypt_secrets_opt(state, "auth", enc.as_deref())?;
    let next_ver: i64 = row.get::<i64, _>("version") + 1;

    let (note, ticket, action, target_id, reason, diff, resp_body) = mutate(&mut cfg, &mut secrets, next_ver);
    let pub_val = serde_json::to_value(&cfg).map_err(internal_err)?;
    let masked = build_masked_map(&secrets);
    let enc_bytes = Some(state.config_crypto.encrypt_json("auth", &secrets).map_err(ApiError::Internal)?);
    persist_domain_setting_in_tx(&mut tx, "auth", next_ver, &pub_val, &enc_bytes, &masked, auth.operator.id, &note).await?;

    let mut valid_kids = vec![cfg.active_jwt_kid.clone()];
    if let Some(ref prev_kid) = cfg.prev_jwt_kid
        && !prev_kid.is_empty()
    {
        valid_kids.push(prev_kid.clone());
    }
    sql_q!("DELETE FROM push_devices WHERE session_id IS NULL AND (session_jwt_kid IS NULL OR NOT (session_jwt_kid = ANY($1::text[])))", &valid_kids).execute(&mut *tx).await?;
    op_audit!(&mut *tx, auth, ticket, action, "platform_settings", &target_id, reason, diff);
    notify_and_reload_domain(tx, state, "auth").await?;
    publish_realtime_event(state, json!({ "type": "jwt.keys_changed" })).await;
    Ok(Json(resp_body))
}

ops_ep! { rotate_jwt_key(st, auth, POST, Some("cfg_trust")) -> Json<Value> {
    let fallback_secret = (*st.jwt_secret).clone();
    mutate_auth_jwt_keys(&st, &auth, move |cfg, secrets, next_ver| {
        let old_active = secrets.get("active_jwt_secret").and_then(Value::as_str).unwrap_or(&fallback_secret).to_string();
        let old_kid = cfg.active_jwt_kid.clone();
        let new_kid = format!("kid_{}", generate_random_hex(4));
        let grace_hours = cfg.prev_jwt_grace_hours.clamp(0, 24 * 90);
        secrets.insert("active_jwt_secret".to_string(), Value::String(generate_random_hex(32)));
        cfg.active_jwt_kid = new_kid.clone();
        if grace_hours > 0 {
            secrets.insert("previous_jwt_secret".to_string(), Value::String(old_active));
            cfg.prev_jwt_kid = Some(old_kid);
            cfg.prev_jwt_expires_at = Some(Utc::now() + Duration::hours(grace_hours));
        } else {
            secrets.remove("previous_jwt_secret");
            cfg.prev_jwt_kid = None;
            cfg.prev_jwt_expires_at = None;
        }
        (
            format!("Rotated JWT primary signing key to {new_kid}"), "SEC-JWT-ROTATE", "config.auth.jwt_rotated", new_kid.clone(),
            "平滑轮换 JWT 主签名密钥，旧密钥设置明确退役时间",
            jmap! { "previous_kid": cfg.prev_jwt_kid, "prev_jwt_expires_at": cfg.prev_jwt_expires_at, "active_kid": new_kid, "version": next_ver },
            jmap! { "active_jwt_kid": new_kid, "prev_jwt_kid": cfg.prev_jwt_kid, "prev_jwt_expires_at": cfg.prev_jwt_expires_at, "version": next_ver },
        )
    }).await
} }

ops_ep! { retire_prev_jwt_key(st, auth, POST, Some("cfg_trust")) -> Json<Value> {
    let fallback_secret = (*st.jwt_secret).clone();
    mutate_auth_jwt_keys(&st, &auth, move |cfg, secrets, next_ver| {
        secrets.entry("active_jwt_secret".to_string()).or_insert(Value::String(fallback_secret));
        let retired_kid = cfg.prev_jwt_kid.take();
        cfg.prev_jwt_expires_at = None;
        secrets.remove("previous_jwt_secret");
        (
            "Immediately retired previous JWT signing key".to_string(), "SEC-JWT-RETIRE", "config.auth.prev_jwt_retired",
            retired_kid.as_deref().unwrap_or("none").to_string(),
            "立即停用上一把 JWT 旧密钥，所有旧密钥签发的令牌即刻失效",
            jmap! { "retired_kid": retired_kid, "active_kid": cfg.active_jwt_kid, "version": next_ver },
            jmap! { "active_jwt_kid": cfg.active_jwt_kid, "retired_kid": retired_kid, "prev_jwt_kid": Value::Null, "prev_jwt_expires_at": Value::Null, "version": next_ver },
        )
    }).await
} }

#[derive(Deserialize, Default)]
struct ProbeStorageRequest {
    config_public: Option<Value>,
    #[serde(default)]
    secrets: Map<String, Value>,
}

ops_ep! { probe_storage(st, auth, POST, Some("cfg"); body: Option<Json<ProbeStorageRequest>>) -> Json<Value> {
    let req = body.map(|Json(b)| b).unwrap_or_default();
    let snap = st.runtime.load();
    let active_storage = st.active_storage();
    let deployed = st.is_deployed_env();

    let candidate_storage: Arc<dyn crate::storage::Storage> = match req.config_public {
        Some(ref pub_val) => {
            let candidate_cfg: crate::dynamic_config::StorageDomainConfig = serde_json::from_value(pub_val.clone())
                .map_err(|e| bad_req("invalid_storage_config", format!("存储配置格式无效: {e}")))?;
            match candidate_cfg.backend.trim().to_ascii_lowercase().as_str() {
                "local" if st.storage.backend_kind() == "local" => st.storage.clone(),
                "local" => Arc::new(crate::storage::LocalStorage::new(st.files_dir.clone())),
                "r2" | "s3" => {
                    let target_changed = candidate_cfg.endpoint.trim().trim_end_matches('/')
                        != snap.storage.endpoint.trim().trim_end_matches('/')
                        || candidate_cfg.bucket.trim() != snap.storage.bucket.trim()
                        || candidate_cfg.access_key_id.trim() != snap.storage.access_key_id.trim();
                    let supplies_secret = secret_map_updates_key(Some(&req.secrets), "s3_secret_access_key");
                    if (target_changed || supplies_secret)
                        && !role_permissions(&auth.operator.role).contains(&"cfg_trust")
                    {
                        return Err(ApiError::forbidden(
                            "cfg_trust_required",
                            "探测候选对象存储端点或凭证仅限 owner 超级管理员执行",
                        ));
                    }
                    let merged_secrets = if target_changed {
                        // Never merge stored S3 secret access key into a different candidate target.
                        let mut fresh = Map::new();
                        merge_unmasked_secrets(&mut fresh, &req.secrets);
                        fresh
                    } else {
                        load_merged_domain_secrets(&st, "storage", Some(&req.secrets)).await?
                    };
                    let allow_private_s3 = crate::storage::S3Storage::allow_private_endpoint_from_env();
                    let parsed = crate::dynamic_config::validate_endpoint_ssrf_static_with_private_lan(
                        &candidate_cfg.endpoint,
                        "S3_ENDPOINT",
                        &st.app_env,
                        true,
                        allow_private_s3,
                    )?;
                    crate::dynamic_config::validate_storage_endpoint_allowed(&parsed, &st.app_env)?;
                    let secret_key = merged_secrets
                        .get("s3_secret_access_key")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let s3 = crate::storage::S3Storage::from_config_ssrf_safe(
                        crate::storage::S3Config {
                            endpoint: candidate_cfg.endpoint.clone(),
                            bucket: candidate_cfg.bucket.clone(),
                            region: candidate_cfg.region.clone(),
                            access_key_id: candidate_cfg.access_key_id.clone(),
                            secret_access_key: secret_key,
                        },
                        deployed,
                        !deployed,
                    )
                    .await
                    .map_err(|e| bad_req("storage_probe_invalid_config", format!("候选 S3/R2 配置无效或被 SSRF 策略拒绝: {e}")))?;
                    Arc::new(s3)
                }
                other => return Err(bad_req("invalid_storage_backend", format!("不支持的存储后端 `{other}`"))),
            }
        }
        None => {
            if matches!(snap.storage.backend.trim().to_ascii_lowercase().as_str(), "r2" | "s3") {
                let allow_private_s3 = crate::storage::S3Storage::allow_private_endpoint_from_env();
                let parsed = crate::dynamic_config::validate_endpoint_ssrf_static_with_private_lan(
                    &snap.storage.endpoint,
                    "S3_ENDPOINT",
                    &st.app_env,
                    true,
                    allow_private_s3,
                )?;
                crate::dynamic_config::validate_storage_endpoint_allowed(&parsed, &st.app_env)?;
                let merged_secrets = load_merged_domain_secrets(&st, "storage", None).await?;
                let secret_key = merged_secrets
                    .get("s3_secret_access_key")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let s3 = crate::storage::S3Storage::from_config_ssrf_safe(
                    crate::storage::S3Config {
                        endpoint: snap.storage.endpoint.clone(),
                        bucket: snap.storage.bucket.clone(),
                        region: snap.storage.region.clone(),
                        access_key_id: snap.storage.access_key_id.clone(),
                        secret_access_key: secret_key,
                    },
                    deployed,
                    !deployed,
                )
                .await
                .map_err(|e| bad_req("storage_probe_invalid_config", format!("当前 S3/R2 存储端点未通过 SSRF 校验: {e}")))?;
                Arc::new(s3)
            } else {
                active_storage.clone()
            }
        }
    };

    let probe_key = format!("ops-probe-{}", Uuid::new_v4().simple());
    let payload = b"oarchat-storage-health-probe";
    let started = Instant::now();
    candidate_storage.put(&probe_key, payload).await.map_err(|e| bad_req("storage_probe_failed", format!("PUT 失败: {e}")))?;
    let read_back = match candidate_storage.get(&probe_key).await {
        Ok(bytes) => bytes,
        Err(e) => {
            let _ = candidate_storage.delete(&probe_key).await;
            return Err(bad_req("storage_probe_failed", format!("GET 失败: {e}")));
        }
    };
    if read_back != payload {
        let _ = candidate_storage.delete(&probe_key).await;
        return Err(bad_req("storage_probe_corrupt", "读取回包字节校验不一致"));
    }
    candidate_storage.delete(&probe_key).await.map_err(|e| bad_req("storage_probe_failed", format!("DELETE 失败: {e}")))?;
    Ok(Json(jmap! {
        "ok": true, "backend": candidate_storage.backend_kind(), "probed_backend": candidate_storage.backend_kind(),
        "probed_target": candidate_storage.target_label(), "active_backend": active_storage.backend_kind(),
        "active_target": active_storage.target_label(), "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
} }

#[derive(Deserialize, Default)]
struct ProbeBillingRequest {
    #[serde(default)]
    config_public: Option<Value>,
    #[serde(default)]
    secrets: Option<Map<String, Value>>,
}

ops_ep! { probe_billing(st, auth, POST, Some("cfg"); body: Option<Json<ProbeBillingRequest>>) -> Json<Value> {
    let snap = st.runtime.load();
    let req = body.map(|Json(v)| v).unwrap_or_default();
    let has_candidate_override =
        req.config_public.is_some() || req.secrets.as_ref().is_some_and(|m| !m.is_empty());
    if has_candidate_override && !role_permissions(&auth.operator.role).contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "使用候选参数或凭证探测计费通道仅限 owner 超级管理员执行",
        ));
    }
    let mut candidate_cfg = match req.config_public {
        Some(pub_val) => serde_json::from_value::<crate::dynamic_config::BillingDomainConfig>(pub_val).map_err(|e| bad_req("invalid_billing_config", e.to_string()))?,
        None => snap.billing.clone(),
    };
    candidate_cfg.enabled = true;
    let effective_base = if candidate_cfg.api_base_url.trim().is_empty() {
        crate::dynamic_config::WAFFO_API_BASE_URL_OFFICIAL
    } else {
        candidate_cfg.api_base_url.trim().trim_end_matches('/')
    };
    let saved_base = if snap.billing.api_base_url.trim().is_empty() {
        crate::dynamic_config::WAFFO_API_BASE_URL_OFFICIAL
    } else {
        snap.billing.api_base_url.trim().trim_end_matches('/')
    };
    let parsed_billing = crate::dynamic_config::validate_endpoint_ssrf_static(
        effective_base,
        "WAFFO_API_BASE_URL",
        &st.app_env,
        true,
    )?;
    if st.is_deployed_env() {
        let host = crate::net_guard::normalize_host(parsed_billing.host_str().unwrap_or_default());
        if host != "api.waffo.ai" && !host.ends_with(".waffo.ai") {
            return Err(bad_req(
                "billing_endpoint_immutable",
                "生产/预发环境禁止向非 Waffo 官方域名发送计费签名探测请求",
            ));
        }
    }
    crate::net_guard::resolve_ssrf_safe_addrs(&parsed_billing, !st.is_deployed_env())
        .await
        .map_err(|e| bad_req("billing_probe_ssrf_blocked", format!("计费端点未通过 SSRF DNS 校验：{e}")))?;

    let target_changed = effective_base != saved_base
        || !candidate_cfg.environment.trim().eq_ignore_ascii_case(snap.billing.environment.trim())
        || candidate_cfg.merchant_id.trim() != snap.billing.merchant_id.trim()
        || candidate_cfg.store_id.trim() != snap.billing.store_id.trim();
    let merged_secrets = if target_changed {
        // Never reuse saved RSA private key as a signing oracle against a different target.
        let mut fresh = Map::new();
        if let Some(inc) = req.secrets.as_ref() {
            merge_unmasked_secrets(&mut fresh, inc);
        }
        fresh
    } else {
        load_merged_domain_secrets(&st, "billing", req.secrets.as_ref()).await?
    };
    let private_key = merged_secrets.get("waffo_private_key").and_then(Value::as_str).map(str::trim).unwrap_or("");
    if !candidate_cfg.merchant_id.trim().starts_with("MER_") || !candidate_cfg.store_id.trim().starts_with("STO_") || private_key.is_empty() {
        return Err(bad_req("waffo_config_incomplete", "连通性探测需要有效的 Merchant ID（MER_）、Store ID（STO_）与已配置的 RSA 私钥"));
    }
    let client = crate::billing::WaffoClient::from_config_for_env(&candidate_cfg, private_key, &st.app_env)
        .map_err(|e| bad_req("invalid_waffo_private_key", format!("Waffo 私钥无效：{e}")))?
        .ok_or_else(|| bad_req("waffo_config_incomplete", "Waffo 客户端初始化失败"))?;

    let started = Instant::now();
    let probe = client.probe_store(candidate_cfg.store_id.trim()).await?;
    Ok(Json(jmap! {
        "ok": true, "store_id": probe.store_id, "store_name": probe.store_name, "store_slug": probe.store_slug,
        "store_status": probe.store_status, "environment": probe.environment,
        "subscription_product_count": probe.subscription_product_count, "elapsed_ms": started.elapsed().as_millis() as u64,
    }))
} }

ops_ep! { list_mail_outbox(st, _auth, GET, Some("mail_read")) -> Json<Value> {
    let items: Vec<Value> = sql_q!("SELECT m.id, m.kind, COALESCE(m.email, u.email) AS recipient, m.attempts, m.next_attempt_at, m.sent_at, m.abandoned_at, m.last_error, m.created_at FROM mail_outbox m LEFT JOIN users u ON u.id = m.user_id ORDER BY m.created_at DESC LIMIT 100")
        .fetch_all(&st.db).await?.into_iter().map(|r| {
            let (sent_at, abandoned_at, attempts): (Option<DateTime<Utc>>, Option<DateTime<Utc>>, i32) = (r.get("sent_at"), r.get("abandoned_at"), r.get("attempts"));
            let status = if sent_at.is_some() { "sent" } else if abandoned_at.is_some() { "abandoned" } else if attempts > 0 { "retrying" } else { "pending" };
            jmap! {
                "id": r.get::<Uuid, _>("id"), "kind": r.get::<String, _>("kind"),
                "recipient": r.get::<Option<String>, _>("recipient").unwrap_or_else(|| "(unknown)".to_string()),
                "attempts": attempts, "next_attempt_at": r.get::<DateTime<Utc>, _>("next_attempt_at"),
                "sent_at": sent_at, "abandoned_at": abandoned_at, "last_error": r.get::<Option<String>, _>("last_error"),
                "created_at": r.get::<DateTime<Utc>, _>("created_at"), "status": status,
            }
        }).collect();
    Ok(Json(json!({ "items": items })))
} }

async fn flush_ops_mail_outbox(state: &AppState) -> usize {
    let mailer = crate::dynamic_config::DynamicMailer { runtime: state.runtime.clone() };
    email_tokens::process_mail_outbox_batch_with_crypto(&state.db, &mailer, Some(&state.config_crypto)).await.unwrap_or(0)
}

ops_ep! { retry_mail_item(st, auth, POST, Some("mail_retry"); Path(item_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let row = sql_q!("SELECT sent_at, (claim_lease IS NOT NULL AND next_attempt_at > now()) AS in_flight FROM mail_outbox WHERE id = $1 FOR UPDATE", item_id)
        .fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    if row.get::<Option<DateTime<Utc>>, _>("sent_at").is_some() {
        return Err(bad_req("mail_already_sent", "该邮件已投递成功，无需重推"));
    }
    if row.get::<bool, _>("in_flight") {
        return Err(conflict_err("mail_delivery_in_progress", "该邮件正在由后台协程投递中，请等待当前租约结束后再重试"));
    }
    sql_q!("UPDATE mail_outbox SET attempts = 0, abandoned_at = NULL, claim_lease = NULL, next_attempt_at = now() WHERE id = $1 AND sent_at IS NULL AND (claim_lease IS NULL OR next_attempt_at <= now())", item_id).execute(&mut *tx).await?;
    op_audit!(&mut *tx, &auth, "OPS-MAIL-RETRY", "mail_outbox.item_retry", "mail_outbox", &item_id.to_string(), "手动重置并立即重推失败邮件", json!({ "item_id": item_id }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "processed": flush_ops_mail_outbox(&st).await })))
} }

ops_ep! { retry_all_mail_outbox(st, auth, POST, Some("mail_retry")) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let reset_count = sql_q!("UPDATE mail_outbox SET attempts = 0, abandoned_at = NULL, claim_lease = NULL, next_attempt_at = now() WHERE sent_at IS NULL AND (abandoned_at IS NOT NULL OR attempts > 0) AND (claim_lease IS NULL OR next_attempt_at <= now())")
        .execute(&mut *tx).await?.rows_affected();
    op_audit!(&mut *tx, &auth, "OPS-MAIL-BATCH", "mail_outbox.batch_retry", "mail_outbox", "all_failed", "批量重推全部退避与已放弃的邮件（跳过投递租约未过期的在途任务）", json!({ "reset_count": reset_count }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "reset_count": reset_count, "processed": flush_ops_mail_outbox(&st).await })))
} }

ops_ep! { list_workspaces(st, _auth, GET, Some("ws_read")) -> Json<Value> {
    let snap = st.runtime.load();
    let (plans, default_msg_per_min, pack_gb) = (snap.plans.clone(), snap.ratelimit.msg_per_user_min as i32, snap.billing.extra_storage_pack_gb.clamp(1, 10_000));
    let rows = sql_q!(
        "SELECT w.id, w.name, w.slug, w.created_at, w.suspended_at, w.suspended_reason, (SELECT u.email FROM memberships m_o JOIN users u ON u.id = m_o.user_id WHERE m_o.workspace_id = w.id AND m_o.role = 'owner' ORDER BY m_o.joined_at ASC LIMIT 1) AS owner_email, (SELECT count(*)::bigint FROM memberships m_a WHERE m_a.workspace_id = w.id AND m_a.deactivated_at IS NULL) AS active_members, (SELECT count(*)::bigint FROM memberships m_d WHERE m_d.workspace_id = w.id AND m_d.deactivated_at IS NOT NULL) AS deactivated_members, (SELECT count(*)::bigint FROM channels c_pub WHERE c_pub.workspace_id = w.id AND c_pub.kind = 'public') AS pub_channels, (SELECT count(*)::bigint FROM channels c_priv WHERE c_priv.workspace_id = w.id AND c_priv.kind = 'private') AS priv_channels, (SELECT count(*)::bigint FROM channels c_dm WHERE c_dm.workspace_id = w.id AND c_dm.kind = 'direct') AS dm_channels, (SELECT count(*)::bigint FROM messages msg JOIN channels c_m ON c_m.id = msg.channel_id WHERE c_m.workspace_id = w.id AND msg.created_at > now() - interval '30 days') AS msg_30d, ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(f.size) AS obj_size FROM files f WHERE f.workspace_id = w.id AND f.uploaded_at IS NOT NULL GROUP BY f.object_key, COALESCE(f.storage_backend, ''), COALESCE(f.storage_endpoint, ''), COALESCE(f.storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(nb.size_bytes), 0)::bigint FROM notebook_blobs nb WHERE nb.workspace_id = w.id AND nb.uploaded_at IS NOT NULL) + (SELECT COALESCE(SUM(nn.content_size_bytes), 0)::bigint FROM notebook_notes nn WHERE nn.workspace_id = w.id) + (SELECT COALESCE(SUM(sa.size_bytes), 0)::bigint FROM support_attachments sa WHERE sa.workspace_id = w.id))::bigint AS storage_bytes, (SELECT count(*)::bigint FROM incoming_webhooks wh WHERE wh.workspace_id = w.id AND wh.revoked_at IS NULL AND wh.quota_suspended_at IS NULL) AS active_webhooks, (SELECT count(*)::bigint FROM workspace_invites wi WHERE wi.workspace_id = w.id AND wi.revoked_at IS NULL AND wi.expires_at > now()) AS active_invites, wq.plan_tier, wq.seat_limit, wq.storage_quota_bytes, wq.max_upload_bytes, wq.webhook_limit, wq.msg_per_min_override, COALESCE(wq.extra_storage_packs, 0) AS extra_storage_packs, COALESCE(wq.founding_lock, false) AS founding_lock, COALESCE(wq.lifecycle_status, 'active') AS lifecycle_status, wq.trial_ends_at, wq.grace_ends_at, wq.frozen_at, wq.cleanup_warned_at, wq.storage_cleaned_at, wq.sponsored_reason, wq.sponsored_at FROM workspaces w LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id ORDER BY w.created_at DESC LIMIT 200"
    ).fetch_all(&st.db).await?;

    let items: Vec<Value> = rows.into_iter().map(|r| {
        let plan = r.get::<Option<String>, _>("plan_tier").unwrap_or_else(|| "free".to_string());
        let lifecycle_status = crate::billing::normalize_lifecycle_status(Some(&r.get::<String, _>("lifecycle_status")));
        let tpl = plans.tier(&plan);
        let (seat_ov, quota_ov, upload_ov, wh_ov, msg_ov) = (
            r.get::<Option<i32>, _>("seat_limit"), r.get::<Option<i64>, _>("storage_quota_bytes"),
            r.get::<Option<i64>, _>("max_upload_bytes"), r.get::<Option<i32>, _>("webhook_limit"), r.get::<Option<i32>, _>("msg_per_min_override"),
        );
        let extra_packs = r.get::<i32, _>("extra_storage_packs").max(0);
        let eff = crate::billing::effective_workspace_quota_limits(&plan, lifecycle_status, &plans, seat_ov, quota_ov, upload_ov, wh_ov, extra_packs, pack_gb, i64::MAX);
        let quota_bytes = eff.storage_quota_bytes;
        let (suspended_at, storage_bytes): (Option<DateTime<Utc>>, i64) = (r.get("suspended_at"), r.get("storage_bytes"));
        let status = if suspended_at.is_some() { "suspended" } else if lifecycle_status == "read_only_frozen" { "read_only_frozen" } else if quota_bytes > 0 && (storage_bytes as f64 / quota_bytes as f64) >= 0.85 { "quota_warn" } else { "active" };
        jmap! {
            "id": r.get::<Uuid, _>("id"), "name": r.get::<String, _>("name"), "slug": r.get::<String, _>("slug"),
            "owner_email": r.get::<Option<String>, _>("owner_email").unwrap_or_default(), "plan_tier": plan,
            "active_members": r.get::<i64, _>("active_members"), "deactivated_members": r.get::<i64, _>("deactivated_members"),
            "seat_limit": seat_ov.or(tpl.seats), "seat_limit_override": seat_ov,
            "pub_channels": r.get::<i64, _>("pub_channels"), "priv_channels": r.get::<i64, _>("priv_channels"),
            "dm_channels": r.get::<i64, _>("dm_channels"), "msg_30d": r.get::<i64, _>("msg_30d"),
            "storage_bytes": storage_bytes, "storage_quota_bytes": quota_bytes, "storage_quota_bytes_override": quota_ov,
            "extra_storage_packs": extra_packs, "founding_lock": r.get::<bool, _>("founding_lock"),
            "max_upload_bytes": eff.max_upload_bytes, "max_upload_bytes_override": upload_ov,
            "webhook_limit": eff.webhook_limit, "webhook_limit_override": wh_ov,
            "msg_per_min": msg_ov.unwrap_or(default_msg_per_min), "msg_per_min_override": msg_ov,
            "active_webhooks": r.get::<i64, _>("active_webhooks"), "active_invites": r.get::<i64, _>("active_invites"),
            "suspended_at": suspended_at, "suspended_reason": r.get::<Option<String>, _>("suspended_reason"),
            "created_at": r.get::<DateTime<Utc>, _>("created_at"), "status": status,
            "lifecycle_status": lifecycle_status,
            "trial_ends_at": r.get::<Option<DateTime<Utc>>, _>("trial_ends_at"),
            "grace_ends_at": r.get::<Option<DateTime<Utc>>, _>("grace_ends_at"),
            "frozen_at": r.get::<Option<DateTime<Utc>>, _>("frozen_at"),
            "cleanup_warned_at": r.get::<Option<DateTime<Utc>>, _>("cleanup_warned_at"),
            "storage_cleaned_at": r.get::<Option<DateTime<Utc>>, _>("storage_cleaned_at"),
            "sponsored_reason": r.get::<Option<String>, _>("sponsored_reason"),
            "sponsored_at": r.get::<Option<DateTime<Utc>>, _>("sponsored_at"),
        }
    }).collect();
    Ok(Json(json!({ "items": items })))
} }

fn deserialize_double_option<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Option<T>>, D::Error> {
    Deserialize::deserialize(deserializer).map(Some)
}

#[derive(Deserialize)]
struct UpdateWorkspaceQuotaRequest {
    plan_tier: String,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    seat_limit: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    storage_quota_gb: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    max_upload_mb: Option<Option<i64>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    webhook_limit: Option<Option<i32>>,
    #[serde(default, deserialize_with = "deserialize_double_option")]
    msg_per_min_override: Option<Option<i32>>,
    #[serde(default)]
    ticket_id: String,
    #[serde(default)]
    reason: String,
}

ops_ep! { update_workspace_quota(st, auth, PUT, Some("ws"); Path(workspace_id): Path<Uuid>, Json(body): Json<UpdateWorkspaceQuotaRequest>) -> Json<Value> {
    let plan = body.plan_tier.trim().to_ascii_lowercase();
    if !matches!(plan.as_str(), "free" | "team" | "business" | "pro" | "enterprise" | "official") {
        return Err(bad_req("invalid_plan", "套餐等级无效"));
    }
    let (upd_seat, seat_limit) = (body.seat_limit.is_some(), body.seat_limit.flatten().map(|s| s.clamp(1, 100_000)));
    let (upd_quota, quota_bytes) = (body.storage_quota_gb.is_some(), body.storage_quota_gb.flatten().map(|gb| gb.clamp(1, 50_000) * 1024 * 1024 * 1024));
    let (upd_upload, max_upload_bytes) = (body.max_upload_mb.is_some(), body.max_upload_mb.flatten().map(|mb| mb.clamp(1, 2_048) * 1024 * 1024));
    let (upd_wh, webhook_limit) = (body.webhook_limit.is_some(), body.webhook_limit.flatten().map(|w| w.clamp(0, 10_000)));
    let (upd_msg, msg_per_min_override) = (body.msg_per_min_override.is_some(), body.msg_per_min_override.flatten().map(|m| m.clamp(1, 100_000)));

    let billing_env = st.runtime.load().billing.environment.clone();
    let mut tx = st.db.begin().await?;
    let ws_name: String = sql_s!("SELECT name FROM workspaces WHERE id = $1 FOR UPDATE", workspace_id).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let has_active_waffo_plan: bool = sql_s!(
        "SELECT EXISTS(SELECT 1 FROM workspace_subscriptions WHERE workspace_id = $1 AND provider = 'waffo' AND environment = $2 AND kind = 'plan' AND status IN ('active', 'canceling', 'past_due'))",
        workspace_id, &billing_env,
    ).fetch_one(&mut *tx).await?;
    let plan_source = if plan == "free" && !has_active_waffo_plan { "system" } else { "manual" };

    sql_q!(
        "INSERT INTO workspace_quotas (workspace_id, plan_tier, plan_source, seat_limit, storage_quota_bytes, max_upload_bytes, webhook_limit, msg_per_min_override, founding_lock, lifecycle_status, updated_at)
         VALUES ($1, $2, $10, $3, $4, $5, $6, $7, FALSE, 'active', now())
         ON CONFLICT (workspace_id) DO UPDATE SET
             plan_tier = EXCLUDED.plan_tier,
             plan_source = CASE WHEN workspace_quotas.lifecycle_status = 'sponsored' THEN 'sponsored' ELSE EXCLUDED.plan_source END,
             seat_limit = CASE WHEN $11 THEN EXCLUDED.seat_limit ELSE workspace_quotas.seat_limit END,
             storage_quota_bytes = CASE WHEN $12 THEN EXCLUDED.storage_quota_bytes ELSE workspace_quotas.storage_quota_bytes END,
             max_upload_bytes = CASE WHEN $13 THEN EXCLUDED.max_upload_bytes ELSE workspace_quotas.max_upload_bytes END,
             webhook_limit = CASE WHEN $8 THEN EXCLUDED.webhook_limit ELSE workspace_quotas.webhook_limit END,
             msg_per_min_override = CASE WHEN $9 THEN EXCLUDED.msg_per_min_override ELSE workspace_quotas.msg_per_min_override END,
             founding_lock = CASE WHEN EXCLUDED.plan_tier IN ('team', 'pro') THEN workspace_quotas.founding_lock ELSE FALSE END,
             lifecycle_status = CASE
                 WHEN workspace_quotas.lifecycle_status = 'sponsored' THEN 'sponsored'
                 WHEN EXCLUDED.plan_tier <> 'free' THEN 'active'
                 ELSE workspace_quotas.lifecycle_status
             END,
             trial_ends_at = CASE WHEN EXCLUDED.plan_tier <> 'free' THEN NULL ELSE workspace_quotas.trial_ends_at END,
             grace_ends_at = CASE WHEN EXCLUDED.plan_tier <> 'free' THEN NULL ELSE workspace_quotas.grace_ends_at END,
             frozen_at = CASE WHEN EXCLUDED.plan_tier <> 'free' THEN NULL ELSE workspace_quotas.frozen_at END,
             cleanup_warned_at = CASE WHEN EXCLUDED.plan_tier <> 'free' THEN NULL ELSE workspace_quotas.cleanup_warned_at END,
             updated_at = now()",
        workspace_id, &plan, seat_limit, quota_bytes, max_upload_bytes, webhook_limit, msg_per_min_override,
        upd_wh, upd_msg, plan_source, upd_seat, upd_quota, upd_upload,
    ).execute(&mut *tx).await?;
    let plans_cfg = st.runtime.load().plans.clone();
    let _ = crate::webhooks::enforce_workspace_webhook_limit_in_tx(&mut tx, workspace_id, &plans_cfg).await?;

    let opt_diff = |upd: bool, val: Value| if upd { val } else { json!("unchanged") };
    op_audit!(
        &mut *tx, &auth, &body.ticket_id, "workspace.quota.updated", "workspace", &format!("{workspace_id} ({ws_name})"),
        non_empty(&body.reason, "更新租户套餐等级与配额覆写"),
        jmap! {
            "plan_tier": plan, "seat_limit": opt_diff(upd_seat, json!(seat_limit)),
            "storage_quota_gb": opt_diff(upd_quota, json!(body.storage_quota_gb.flatten())),
            "max_upload_mb": opt_diff(upd_upload, json!(body.max_upload_mb.flatten())),
            "webhook_limit": opt_diff(upd_wh, json!(webhook_limit)),
            "msg_per_min_override": opt_diff(upd_msg, json!(msg_per_min_override)),
        }
    );
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
} }

ops_ep! { set_workspace_sponsored(st, auth, POST, Some("ws"); Path(workspace_id): Path<Uuid>, Json(body): Json<oarchat_protocol::ops::OpsSponsorWorkspaceRequest>) -> Json<Value> {
    let reason = body.reason.trim();
    if reason.chars().count() < 2 || reason.chars().count() > 500 {
        return Err(bad_req("reason_required", "请填写 2–500 字的审核备注"));
    }
    let snap = st.runtime.load();
    let billing_env = snap.billing.environment.clone();
    let plans_cfg = snap.plans.clone();
    let mut tx = st.db.begin().await?;
    let ws_name: String = sql_s!("SELECT name FROM workspaces WHERE id = $1 FOR UPDATE", workspace_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;

    let next_lifecycle = if body.sponsored {
        sql_q!(
            "INSERT INTO workspace_quotas (
                workspace_id, plan_tier, plan_source, lifecycle_status,
                trial_ends_at, grace_ends_at, frozen_at, cleanup_warned_at,
                sponsored_reason, sponsored_at, sponsored_by, updated_at
             )
             VALUES ($1, 'team', 'sponsored', 'sponsored', NULL, NULL, NULL, NULL, $2, now(), $3, now())
             ON CONFLICT (workspace_id) DO UPDATE SET
                plan_tier = CASE
                    WHEN workspace_quotas.plan_tier IN ('business', 'enterprise', 'official') THEN workspace_quotas.plan_tier
                    ELSE 'team'
                END,
                plan_source = 'sponsored',
                lifecycle_status = 'sponsored',
                trial_ends_at = NULL,
                grace_ends_at = NULL,
                frozen_at = NULL,
                cleanup_warned_at = NULL,
                sponsored_reason = $2,
                sponsored_at = now(),
                sponsored_by = $3,
                updated_at = now()",
            workspace_id, reason, auth.operator.id
        )
        .execute(&mut *tx)
        .await?;
        let _ = crate::webhooks::enforce_workspace_webhook_limit_in_tx(&mut tx, workspace_id, &plans_cfg).await?;
        op_audit!(
            &mut *tx, &auth, &body.ticket_id, "workspace.sponsored.granted", "workspace", &format!("{workspace_id} ({ws_name})"),
            reason,
            jmap! { "sponsored": true, "lifecycle_status": "sponsored", "reason": reason }
        );
        "sponsored".to_string()
    } else {
        sql_q!(
            "UPDATE workspace_quotas
             SET plan_source = CASE WHEN plan_source = 'sponsored' THEN 'system' ELSE plan_source END,
                 lifecycle_status = CASE WHEN lifecycle_status = 'sponsored' THEN 'active' ELSE lifecycle_status END,
                 sponsored_reason = NULL,
                 sponsored_at = NULL,
                 sponsored_by = NULL,
                 updated_at = now()
             WHERE workspace_id = $1",
            workspace_id
        )
        .execute(&mut *tx)
        .await?;
        crate::billing::recompute_workspace_quota_from_subscriptions_in_tx(&mut tx, workspace_id, &billing_env, false).await?;
        let cur_ls: String = sql_s!("SELECT COALESCE(lifecycle_status, 'active') FROM workspace_quotas WHERE workspace_id = $1", workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or_else(|| "active".to_string());
        op_audit!(
            &mut *tx, &auth, &body.ticket_id, "workspace.sponsored.revoked", "workspace", &format!("{workspace_id} ({ws_name})"),
            reason,
            jmap! { "sponsored": false, "lifecycle_status": cur_ls, "reason": reason }
        );
        cur_ls
    };

    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "sponsored": body.sponsored, "lifecycle_status": next_lifecycle })))
} }

#[derive(Deserialize, Default)]
struct SuspendActionRequest {
    #[serde(default)]
    ticket_id: String,
    #[serde(default)]
    reason: String,
}

async fn execute_workspace_suspend_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    auth: &AuthenticatedOperator,
    workspace_id: Uuid,
    ticket_id: &str,
    reason: &str,
    extra_approval: Option<(Uuid, &str)>,
) -> ApiResult<(Vec<Uuid>, Value)> {
    let ws_name: String = sql_s!("UPDATE workspaces SET suspended_at = COALESCE(suspended_at, now()), suspended_reason = $2 WHERE id = $1 RETURNING name", workspace_id, reason)
        .fetch_optional(&mut **tx).await?.ok_or(ApiError::NotFound)?;
    let invites_revoked = sql_q!("UPDATE workspace_invites SET revoked_at = now() WHERE workspace_id = $1 AND revoked_at IS NULL", workspace_id).execute(&mut **tx).await?.rows_affected();
    let member_ids: Vec<Uuid> = sql_s!("SELECT user_id FROM memberships WHERE workspace_id = $1", workspace_id).fetch_all(&mut **tx).await?;
    let mut diff = jmap! { "members_revoked_ws": member_ids.len(), "invites_revoked": invites_revoked };
    if let (Some(obj), Some((appr_id, req_email))) = (diff.as_object_mut(), extra_approval) {
        obj.insert("approval_id".into(), json!(appr_id));
        obj.insert("requested_by_email".into(), json!(req_email));
    }
    op_audit!(&mut **tx, auth, ticket_id, "workspace.suspended", "workspace", &format!("{workspace_id} ({ws_name})"), reason, diff);
    let revoked_members = member_ids.len();
    Ok((member_ids, jmap! { "ok": true, "requires_approval": false, "revoked_members": revoked_members, "invites_revoked": invites_revoked }))
}

async fn publish_workspace_revoked_to_members(st: &AppState, workspace_id: Uuid, member_ids: &[Uuid]) {
    st.analytics.invalidate_workspace_sites(workspace_id);
    for uid in member_ids {
        publish_realtime_event(st, json!({ "type": "workspace.revoked", "workspace_id": workspace_id, "target_user_id": uid })).await;
    }
}

async fn execute_workspace_suspend(
    st: &AppState,
    auth: &AuthenticatedOperator,
    workspace_id: Uuid,
    ticket_id: &str,
    reason: &str,
    extra_approval: Option<(Uuid, &str)>,
) -> ApiResult<Value> {
    let mut tx = st.db.begin().await?;
    let (member_ids, payload) = execute_workspace_suspend_in_tx(&mut tx, auth, workspace_id, ticket_id, reason, extra_approval).await?;
    tx.commit().await?;
    publish_workspace_revoked_to_members(st, workspace_id, &member_ids).await;
    Ok(payload)
}

ops_ep! { suspend_workspace(st, auth, POST, Some("ws"); Path(workspace_id): Path<Uuid>, Json(body): Json<SuspendActionRequest>) -> (StatusCode, Json<Value>) {
    let reason = non_empty(&body.reason, "违反官方服务条款，已被官方管理员冻结");
    let require_four_eyes = st.runtime.load().ops_self.require_four_eyes_on_suspend;
    if require_four_eyes {
        // Security (X-3664e02921): Fail closed with four-eyes approval; permit sole-owner direct
        // suspend ONLY when the actor is `owner` and fewer than 2 active owner/support operators exist.
        let mut tx = st.db.begin().await?;
        let active_ws_ops: i64 = sql_s!(
            "SELECT count(*)::bigint FROM admin_operators WHERE deactivated_at IS NULL AND role IN ('owner', 'support')"
        ).fetch_one(&mut *tx).await?;
        let allow_sole_owner_direct = auth.operator.role == "owner" && active_ws_ops < 2;
        if !allow_sole_owner_direct {
            let approval_id = Uuid::new_v4();
            let expires_at = Utc::now() + Duration::hours(24);
            let ws_name: String = sql_s!("SELECT name FROM workspaces WHERE id = $1", workspace_id)
                .fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
            let ticket = non_empty(&body.ticket_id, "OPS-SUSPEND");
            sql_q!(
                "INSERT INTO operator_suspend_approvals (id, workspace_id, ticket_id, reason, requested_by, requested_by_email, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7)",
                approval_id, workspace_id, ticket, reason, auth.operator.id, &auth.operator.email, expires_at,
            ).execute(&mut *tx).await?;
            op_audit!(
                &mut *tx, &auth, ticket, "workspace.suspend.approval_requested", "workspace",
                &format!("{workspace_id} ({ws_name})"), reason,
                jmap! { "approval_id": approval_id, "expires_at": expires_at }
            );
            tx.commit().await?;
            return Ok((StatusCode::ACCEPTED, Json(jmap! {
                "ok": true,
                "requires_approval": true,
                "approval_id": approval_id,
                "status": "pending",
                "workspace_id": workspace_id,
                "expires_at": expires_at,
            })));
        }
        let (member_ids, payload) = execute_workspace_suspend_in_tx(&mut tx, &auth, workspace_id, &body.ticket_id, reason, None).await?;
        tx.commit().await?;
        publish_workspace_revoked_to_members(&st, workspace_id, &member_ids).await;
        return Ok((StatusCode::OK, Json(payload)));
    }
    let payload = execute_workspace_suspend(&st, &auth, workspace_id, &body.ticket_id, reason, None).await?;
    Ok((StatusCode::OK, Json(payload)))
} }

ops_ep! { list_suspend_approvals(st, _auth, GET, Some("ws_read")) -> Json<Value> {
    let rows = sql_q!(
        "SELECT a.id, a.workspace_id, w.name AS workspace_name, w.slug AS workspace_slug, a.ticket_id, a.reason, a.requested_by, a.requested_by_email, a.approved_by_email, a.status, a.expires_at, a.created_at, a.decided_at FROM operator_suspend_approvals a JOIN workspaces w ON w.id = a.workspace_id ORDER BY a.created_at DESC LIMIT 100"
    ).fetch_all(&st.db).await?;
    let items: Vec<Value> = rows.into_iter().map(|r| jmap! {
        "id": r.get::<Uuid, _>("id"),
        "workspace_id": r.get::<Uuid, _>("workspace_id"),
        "workspace_name": r.get::<String, _>("workspace_name"),
        "workspace_slug": r.get::<String, _>("workspace_slug"),
        "ticket_id": r.get::<String, _>("ticket_id"),
        "reason": r.get::<String, _>("reason"),
        "requested_by": r.get::<Uuid, _>("requested_by"),
        "requested_by_email": r.get::<String, _>("requested_by_email"),
        "approved_by_email": r.get::<Option<String>, _>("approved_by_email"),
        "status": r.get::<String, _>("status"),
        "expires_at": r.get::<DateTime<Utc>, _>("expires_at"),
        "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        "decided_at": r.get::<Option<DateTime<Utc>>, _>("decided_at"),
    }).collect();
    Ok(Json(json!({ "items": items })))
} }

ops_ep! { approve_suspend_request(st, auth, POST, Some("ws"); Path(approval_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    // Security (X-bdaf05e308 & X-8c6b63b4a1): Lock requester `admin_operators` row `FOR SHARE`
    // BEFORE locking `operator_suspend_approvals` `FOR UPDATE` (matching `patch_operator`'s
    // `admin_operators -> approvals` lock order) and verify requester is still active & authorized.
    let pre_requested_by: Uuid = sql_s!(
        "SELECT requested_by FROM operator_suspend_approvals WHERE id = $1",
        approval_id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let req_op_row = sql_q!(
        "SELECT role, deactivated_at FROM admin_operators WHERE id = $1 FOR SHARE",
        pre_requested_by,
    ).fetch_optional(&mut *tx).await?;
    let row = sql_q!(
        "SELECT a.workspace_id, a.ticket_id, a.reason, a.requested_by, a.requested_by_email, a.status, a.expires_at FROM operator_suspend_approvals a WHERE a.id = $1 FOR UPDATE OF a",
        approval_id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let status: String = row.get("status");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    if status != "pending" {
        return Err(conflict_err("approval_already_decided", format!("该冻结审批单当前状态为 `{status}`，不可重复审批")));
    }
    if expires_at <= Utc::now() {
        sql_q!("UPDATE operator_suspend_approvals SET status = 'expired', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(bad_req("approval_expired", "该工作区冻结四眼审批单已过期，请重新发起申请"));
    }
    let Some(req_op_row) = req_op_row else {
        sql_q!("UPDATE operator_suspend_approvals SET status = 'rejected', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(ApiError::forbidden("requester_no_longer_authorized", "该审批单的申请人已失效，审批单已自动作废"));
    };
    let requester_role: String = req_op_row.get("role");
    let requester_deactivated: Option<DateTime<Utc>> = req_op_row.get("deactivated_at");
    if requester_deactivated.is_some() || !role_permissions(&requester_role).contains(&"ws") {
        sql_q!("UPDATE operator_suspend_approvals SET status = 'rejected', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(ApiError::forbidden("requester_no_longer_authorized", "该审批单的申请人已被停用或不再具备工作区管理权限，审批单已自动作废"));
    }
    let requested_by: Uuid = row.get("requested_by");
    if requested_by == auth.operator.id {
        return Err(ApiError::forbidden("four_eyes_distinct_operator_required", "四眼审批禁止申请人自行批准自己的工作区冻结请求"));
    }
    if requester_role != "owner" && auth.operator.role != "owner" {
        return Err(ApiError::forbidden("owner_approval_required", "由 support 发起的工作区冻结申请必须由 owner 超级管理员复核批准"));
    }
    let workspace_id: Uuid = row.get("workspace_id");
    let ticket_id: String = row.get("ticket_id");
    let reason: String = row.get("reason");
    let requested_by_email: String = row.get("requested_by_email");
    sql_q!(
        "UPDATE operator_suspend_approvals SET status = 'approved', approved_by = $2, approved_by_email = $3, decided_at = now() WHERE id = $1",
        approval_id, auth.operator.id, &auth.operator.email,
    ).execute(&mut *tx).await?;
    let (member_ids, payload) = execute_workspace_suspend_in_tx(
        &mut tx,
        &auth,
        workspace_id,
        &ticket_id,
        &reason,
        Some((approval_id, &requested_by_email)),
    ).await?;
    tx.commit().await?;
    publish_workspace_revoked_to_members(&st, workspace_id, &member_ids).await;
    Ok(Json(payload))
} }

ops_ep! { reject_suspend_request(st, auth, POST, Some("ws"); Path(approval_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let affected = sql_q!(
        "UPDATE operator_suspend_approvals SET status = 'rejected', approved_by = $2, approved_by_email = $3, decided_at = now() WHERE id = $1 AND status = 'pending'",
        approval_id, auth.operator.id, &auth.operator.email,
    ).execute(&mut *tx).await?.rows_affected();
    if affected == 0 {
        return Err(ApiError::NotFound);
    }
    op_audit!(&mut *tx, &auth, "OPS-SUSPEND-REJECT", "workspace.suspend.rejected", "operator_suspend_approval", &approval_id.to_string(), "拒绝工作区冻结四眼审批单", json!({ "approval_id": approval_id }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "status": "rejected" })))
} }

ops_ep! { unsuspend_workspace(st, auth, POST, Some("ws"); Path(workspace_id): Path<Uuid>, Json(body): Json<SuspendActionRequest>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let ws_name: String = sql_s!("UPDATE workspaces SET suspended_at = NULL, suspended_reason = NULL WHERE id = $1 RETURNING name", workspace_id)
        .fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    op_audit!(&mut *tx, &auth, &body.ticket_id, "workspace.unsuspended", "workspace", &format!("{workspace_id} ({ws_name})"), non_empty(&body.reason, "官方管理员解除工作区冻结"), json!({ "status": "active" }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
} }

ops_ep! { revoke_workspace_webhooks(st, auth, POST, Some("ws"); Path(workspace_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let revoked = sql_q!("UPDATE incoming_webhooks SET revoked_at = now() WHERE workspace_id = $1 AND revoked_at IS NULL", workspace_id).execute(&mut *tx).await?.rows_affected();
    op_audit!(&mut *tx, &auth, "SEC-WHK-REVOKE", "workspace.webhooks.revoked_all", "workspace", &workspace_id.to_string(), "紧急吊销工作区下全部活跃 Incoming Webhooks", json!({ "revoked_count": revoked }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "revoked": revoked })))
} }

#[derive(Deserialize, Default)]
struct UserSearchQuery {
    filter: Option<String>,
    q: Option<String>,
}

const LIST_USERS_SQL: &str = "SELECT u.id, u.email, u.display_name, u.email_verified, u.email_version, u.email_reset_blocked, u.recovery_email, u.deactivated_at, u.created_at, (u.password_hash NOT IN ('!oauth', '!recovery')) AS has_password, ARRAY(SELECT oi.provider FROM oauth_identities oi WHERE oi.user_id = u.id ORDER BY oi.provider) AS oauth_providers, (SELECT count(*)::bigint FROM memberships m WHERE m.user_id = u.id AND m.deactivated_at IS NULL) AS workspace_count FROM users u WHERE ($1::text IS NULL OR lower(u.email) LIKE $1 OR lower(u.display_name) LIKE $1 OR u.id::text LIKE $1) AND ($2 = 'all' OR ($2 = 'active' AND NOT u.email_reset_blocked AND u.deactivated_at IS NULL) OR ($2 = 'locked' AND u.email_reset_blocked AND u.deactivated_at IS NULL) OR ($2 = 'github' AND EXISTS (SELECT 1 FROM oauth_identities oi WHERE oi.user_id = u.id AND oi.provider = 'github')) OR ($2 = 'deactivated' AND u.deactivated_at IS NOT NULL)) ORDER BY u.email_reset_blocked DESC, u.created_at DESC LIMIT 200";

fn normalize_user_list_filter(raw: Option<&str>) -> &'static str {
    match raw.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("active") => "active",
        Some("locked") => "locked",
        Some("github") => "github",
        Some("deactivated") => "deactivated",
        _ => "all",
    }
}

ops_ep! { list_users(st, _auth, GET, Some("user_read"); Query(query): Query<UserSearchQuery>) -> Json<Value> {
    let filter = normalize_user_list_filter(query.filter.as_deref());
    let needle = query.q.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(|s| format!("%{}%", s.to_ascii_lowercase()));
    let rows = sql_q!(LIST_USERS_SQL, needle, filter).fetch_all(&st.db).await?;

    let items: Vec<Value> = rows.into_iter().map(|r| {
        let (has_pwd, providers): (bool, Vec<String>) = (r.get("has_password"), r.get("oauth_providers"));
        let auth_kind = match (has_pwd, providers.is_empty()) {
            (true, true) => "Password".to_string(),
            (true, false) => format!("Password + {}", providers.join("/")),
            (false, false) => format!("OAuth ({})", providers.join("/")),
            (false, true) => "Passwordless (!oauth)".to_string(),
        };
        jmap! {
            "id": r.get::<Uuid, _>("id"), "email": r.get::<String, _>("email"), "display_name": r.get::<String, _>("display_name"),
            "email_verified": r.get::<bool, _>("email_verified"), "email_version": r.get::<i32, _>("email_version"),
            "email_reset_blocked": r.get::<bool, _>("email_reset_blocked"), "recovery_email": r.get::<Option<String>, _>("recovery_email"),
            "deactivated_at": r.get::<Option<DateTime<Utc>>, _>("deactivated_at"), "auth_kind": auth_kind,
            "oauth_providers": providers, "workspace_count": r.get::<i64, _>("workspace_count"), "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        }
    }).collect();
    Ok(Json(json!({ "items": items })))
} }

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct IssueRecoveryRequest {
    new_email: Option<String>,
    #[serde(default = "default_true")]
    send_email: bool,
    ticket_id: String,
    reason: String,
}

fn validate_recovery_ticket_and_reason(ticket_raw: &str, reason_raw: &str) -> ApiResult<(String, String)> {
    let ticket = ticket_raw.trim();
    let reason = reason_raw.trim();
    if ticket.is_empty() || reason.is_empty() {
        return Err(bad_req("ticket_required", "签发 0032 官方救援令牌必须填写客服核验工单号与核验说明"));
    }
    let valid_chars = ticket.len() >= 4
        && ticket.len() <= 64
        && ticket.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && (ticket.contains('-') || ticket.bytes().any(|b| b.is_ascii_digit()));
    if !valid_chars || matches!(ticket.to_ascii_uppercase().as_str(), "OPS-WEB" | "OPS-TICKET" | "TEST" | "NONE") {
        return Err(bad_req(
            "invalid_ticket_id",
            "工单号格式无效（需填写类似 SUP-2026-001 的真实客服核验工单号，不能使用默认占位符）",
        ));
    }
    if reason.chars().count() < 6 {
        return Err(bad_req("reason_too_short", "核验说明至少需 6 个字符并写明身份核验依据"));
    }
    Ok((ticket.to_string(), reason.to_string()))
}

#[allow(clippy::too_many_arguments)]
async fn issue_recovery_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    auth: &AuthenticatedOperator,
    user_id: Uuid,
    new_email: Option<&str>,
    clamped_ttl: i64,
    ticket_id: &str,
    reason: &str,
    audit_action: &str,
    extra_audit: Option<(&str, Uuid, &str)>,
) -> ApiResult<(oarchat_protocol::UserDto, String, DateTime<Utc>, i32, crate::db::UserEmailStatus)> {
    let (user, token, expires_at, updated_ver, email_status) =
        email_tokens::issue_recovery_token_in_tx(tx, user_id, new_email, clamped_ttl).await?;
    let mut diff = jmap! {
        "bound_email": user.email,
        "email_version": updated_ver,
        "email_reset_blocked": email_status.email_reset_blocked,
        "delivery_channel": "email",
        "token": "[REDACTED_ONE_TIME_RECOVERY_TOKEN]",
    };
    if let (Some(obj), Some((k, appr_id, req_email))) = (diff.as_object_mut(), extra_audit) {
        obj.insert(k.to_string(), json!(appr_id));
        obj.insert("requested_by_email".to_string(), json!(req_email));
    }
    op_audit!(
        &mut **tx, auth, ticket_id, audit_action, "user",
        &format!("{} ({})", user.id, user.email), reason, diff
    );
    Ok((user, token, expires_at, updated_ver, email_status))
}

#[allow(clippy::too_many_arguments)]
async fn deliver_recovery_email(
    st: &AppState,
    snap: &crate::dynamic_config::RuntimeSnapshot,
    clamped_ttl: i64,
    user: oarchat_protocol::UserDto,
    token: String,
    expires_at: DateTime<Utc>,
    updated_ver: i32,
    email_status: crate::db::UserEmailStatus,
) -> Value {
    let link = format!("{}/#/reset?token={token}", ops_base_url(st, snap));
    let raw_subject = render_mail_template(&snap.mail.recovery_subject_zh, &[("display_name", &user.display_name)]);
    let subject = email_tokens::format_mail_subject(&snap.mail.subject_prefix, &raw_subject);
    let text = email_tokens::format_mail_body(&snap.mail.recovery_body_zh, &user.display_name, &link, clamped_ttl, "ttl_minutes");
    let rendered = crate::mail_templates::render_official_recovery(&user.email, &link, clamped_ttl, text);
    let (email_sent, email_error) = match snap.mailer.send_html(&user.email, &subject, &rendered.text, &rendered.html).await {
        Ok(()) => (true, None),
        Err(err) => (false, Some(err.to_string())),
    };
    // Security invariant: NEVER return raw one-time recovery token or reset link in the HTTP response.
    jmap! {
        "user": user,
        "email_version": updated_ver,
        "email_reset_blocked": email_status.email_reset_blocked,
        "expires_at": expires_at,
        "delivery_channel": "email",
        "email_sent": email_sent,
        "email_error": email_error,
        "requires_approval": false,
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_and_deliver_recovery(
    st: &AppState,
    auth: &AuthenticatedOperator,
    user_id: Uuid,
    new_email: Option<&str>,
    ticket_id: &str,
    reason: &str,
    audit_action: &str,
    extra_audit: Option<(&str, Uuid, &str)>,
) -> ApiResult<Value> {
    let snap = st.runtime.load();
    let clamped_ttl = snap.mail.reset_ttl_minutes.clamp(5, 1440);
    let mut tx = st.db.begin().await?;
    let (user, token, expires_at, updated_ver, email_status) = issue_recovery_in_tx(
        &mut tx, auth, user_id, new_email, clamped_ttl, ticket_id, reason, audit_action, extra_audit,
    ).await?;
    let bumped_tv: Option<i32> = if new_email.is_some() {
        sql_s!("SELECT token_version FROM users WHERE id = $1", user_id)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        None
    };
    tx.commit().await?;
    if let Some(min_tv) = bumped_tv {
        publish_realtime_event(st, json!({ "type": "session.revoked", "target_user_id": user_id, "min_token_version": min_tv, "reason": "recovery_email_rebound" })).await;
    }
    Ok(deliver_recovery_email(st, &snap, clamped_ttl, user, token, expires_at, updated_ver, email_status).await)
}

ops_ep! { issue_user_recovery_token(st, auth, POST, Some("user"); Path(user_id): Path<Uuid>, Json(body): Json<IssueRecoveryRequest>) -> (StatusCode, Json<Value>) {
    if !body.send_email {
        return Err(bad_req(
            "recovery_email_delivery_required",
            "安全策略禁止关闭邮件投递并向操作员直接展示一次性救援链接；救援令牌只能通过官方邮件通道投递给用户",
        ));
    }
    let (ticket_id, reason) = validate_recovery_ticket_and_reason(&body.ticket_id, &body.reason)?;
    let new_email = body.new_email.as_deref().map(str::trim).filter(|s| !s.is_empty());
    if let Some(candidate) = new_email {
        let normalized = normalize_email(candidate).ok_or_else(|| bad_req("invalid_email", "请输入有效的新恢复邮箱"))?;
        let active_user_ops: i64 = sql_s!(
            "SELECT count(*)::bigint FROM admin_operators WHERE deactivated_at IS NULL AND role IN ('owner', 'support')"
        ).fetch_one(&st.db).await?;
        let needs_four_eyes = auth.operator.role != "owner" || active_user_ops >= 2;
        if needs_four_eyes {
            let approval_id = Uuid::new_v4();
            let expires_at = Utc::now() + Duration::hours(24);
            let mut tx = st.db.begin().await?;
            let user_exists: bool = sql_s!("SELECT EXISTS(SELECT 1 FROM users WHERE id = $1 AND deactivated_at IS NULL AND platform_deactivated_at IS NULL)", user_id)
                .fetch_one(&mut *tx).await?;
            if !user_exists {
                return Err(ApiError::NotFound);
            }
            sql_q!(
                "INSERT INTO operator_recovery_approvals (id, target_user_id, new_email, ticket_id, reason, requested_by, requested_by_email, expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
                approval_id, user_id, &normalized, &ticket_id, &reason, auth.operator.id, &auth.operator.email, expires_at,
            ).execute(&mut *tx).await?;
            op_audit!(
                &mut *tx, &auth, &ticket_id, "user.recovery_token.approval_requested", "user",
                &user_id.to_string(), &reason,
                jmap! { "approval_id": approval_id, "requested_new_email": normalized, "expires_at": expires_at }
            );
            tx.commit().await?;
            return Ok((StatusCode::ACCEPTED, Json(jmap! {
                "ok": true,
                "requires_approval": true,
                "approval_id": approval_id,
                "status": "pending",
                "target_user_id": user_id,
                "new_email": normalized,
                "expires_at": expires_at,
            })));
        }
        let payload = execute_and_deliver_recovery(
            &st, &auth, user_id, Some(&normalized), &ticket_id, &reason, "user.recovery_token.issued", None,
        ).await?;
        return Ok((StatusCode::OK, Json(payload)));
    }

    let payload = execute_and_deliver_recovery(
        &st, &auth, user_id, None, &ticket_id, &reason, "user.recovery_token.issued", None,
    ).await?;
    Ok((StatusCode::OK, Json(payload)))
} }

ops_ep! { list_recovery_approvals(st, _auth, GET, Some("user_read")) -> Json<Value> {
    let rows = sql_q!(
        "SELECT a.id, a.target_user_id, u.email AS current_email, u.display_name, a.new_email, a.ticket_id, a.reason, a.requested_by, a.requested_by_email, a.approved_by_email, a.status, a.expires_at, a.created_at, a.decided_at FROM operator_recovery_approvals a JOIN users u ON u.id = a.target_user_id ORDER BY a.created_at DESC LIMIT 100"
    ).fetch_all(&st.db).await?;
    let items: Vec<Value> = rows.into_iter().map(|r| jmap! {
        "id": r.get::<Uuid, _>("id"),
        "target_user_id": r.get::<Uuid, _>("target_user_id"),
        "current_email": r.get::<String, _>("current_email"),
        "display_name": r.get::<String, _>("display_name"),
        "new_email": r.get::<Option<String>, _>("new_email"),
        "ticket_id": r.get::<String, _>("ticket_id"),
        "reason": r.get::<String, _>("reason"),
        "requested_by": r.get::<Uuid, _>("requested_by"),
        "requested_by_email": r.get::<String, _>("requested_by_email"),
        "approved_by_email": r.get::<Option<String>, _>("approved_by_email"),
        "status": r.get::<String, _>("status"),
        "expires_at": r.get::<DateTime<Utc>, _>("expires_at"),
        "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        "decided_at": r.get::<Option<DateTime<Utc>>, _>("decided_at"),
    }).collect();
    Ok(Json(json!({ "items": items })))
} }

ops_ep! { approve_recovery_request(st, auth, POST, Some("user"); Path(approval_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    // Security (X-bdaf05e308 & X-8c6b63b4a1): Lock requester `admin_operators` row `FOR SHARE`
    // BEFORE locking `operator_recovery_approvals` `FOR UPDATE` (matching `patch_operator`'s
    // `admin_operators -> approvals` lock order) and verify requester is still active & authorized.
    let pre_requested_by: Uuid = sql_s!(
        "SELECT requested_by FROM operator_recovery_approvals WHERE id = $1",
        approval_id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let req_op_row = sql_q!(
        "SELECT role, deactivated_at FROM admin_operators WHERE id = $1 FOR SHARE",
        pre_requested_by,
    ).fetch_optional(&mut *tx).await?;
    let row = sql_q!(
        "SELECT a.target_user_id, a.new_email, a.ticket_id, a.reason, a.requested_by, a.requested_by_email, a.status, a.expires_at FROM operator_recovery_approvals a WHERE a.id = $1 FOR UPDATE OF a",
        approval_id,
    ).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
    let status: String = row.get("status");
    let expires_at: DateTime<Utc> = row.get("expires_at");
    if status != "pending" {
        return Err(conflict_err("approval_already_decided", format!("该审批单当前状态为 `{status}`，不可重复审批")));
    }
    if expires_at <= Utc::now() {
        sql_q!("UPDATE operator_recovery_approvals SET status = 'expired', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(bad_req("approval_expired", "该四眼审批单已过期，请重新发起申请"));
    }
    let Some(req_op_row) = req_op_row else {
        sql_q!("UPDATE operator_recovery_approvals SET status = 'rejected', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(ApiError::forbidden("requester_no_longer_authorized", "该审批单的申请人已失效，审批单已自动作废"));
    };
    let requester_role: String = req_op_row.get("role");
    let requester_deactivated: Option<DateTime<Utc>> = req_op_row.get("deactivated_at");
    if requester_deactivated.is_some() || !role_permissions(&requester_role).contains(&"user") {
        sql_q!("UPDATE operator_recovery_approvals SET status = 'rejected', decided_at = now() WHERE id = $1", approval_id).execute(&mut *tx).await?;
        tx.commit().await?;
        return Err(ApiError::forbidden("requester_no_longer_authorized", "该审批单的申请人已被停用或不再具备用户恢复权限，审批单已自动作废"));
    }
    let requested_by: Uuid = row.get("requested_by");
    if requested_by == auth.operator.id {
        return Err(ApiError::forbidden("four_eyes_distinct_operator_required", "四眼审批禁止申请人自行批准自己的邮箱换绑救援请求"));
    }
    if requester_role != "owner" && auth.operator.role != "owner" {
        return Err(ApiError::forbidden("owner_approval_required", "由 support 发起的主邮箱换绑救援申请必须由 owner 超级管理员复核批准"));
    }
    let target_user_id: Uuid = row.get("target_user_id");
    let new_email: Option<String> = row.get("new_email");
    let ticket_id: String = row.get("ticket_id");
    let reason: String = row.get("reason");
    let requested_by_email: String = row.get("requested_by_email");

    let snap = st.runtime.load();
    let clamped_ttl = snap.mail.reset_ttl_minutes.clamp(5, 1440);
    sql_q!(
        "UPDATE operator_recovery_approvals SET status = 'approved', approved_by = $2, approved_by_email = $3, decided_at = now() WHERE id = $1",
        approval_id, auth.operator.id, &auth.operator.email,
    ).execute(&mut *tx).await?;
    let (user, token, expires_at, updated_ver, email_status) = issue_recovery_in_tx(
        &mut tx,
        &auth,
        target_user_id,
        new_email.as_deref(),
        clamped_ttl,
        &ticket_id,
        &reason,
        "user.recovery_token.approved_and_issued",
        Some(("approval_id", approval_id, &requested_by_email)),
    ).await?;
    let bumped_tv: Option<i32> = if new_email.is_some() {
        sql_s!("SELECT token_version FROM users WHERE id = $1", target_user_id)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        None
    };
    tx.commit().await?;
    if let Some(min_tv) = bumped_tv {
        publish_realtime_event(&st, json!({ "type": "session.revoked", "target_user_id": target_user_id, "min_token_version": min_tv, "reason": "recovery_email_rebound" })).await;
    }

    let payload = deliver_recovery_email(
        &st,
        &snap,
        clamped_ttl,
        user,
        token,
        expires_at,
        updated_ver,
        email_status,
    ).await;
    Ok(Json(payload))
} }

ops_ep! { reject_recovery_request(st, auth, POST, Some("user"); Path(approval_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let affected = sql_q!(
        "UPDATE operator_recovery_approvals SET status = 'rejected', approved_by = $2, approved_by_email = $3, decided_at = now() WHERE id = $1 AND status = 'pending'",
        approval_id, auth.operator.id, &auth.operator.email,
    ).execute(&mut *tx).await?.rows_affected();
    if affected == 0 {
        return Err(ApiError::NotFound);
    }
    op_audit!(&mut *tx, &auth, "OPS-RECOVERY-REJECT", "user.recovery_token.rejected", "operator_recovery_approval", &approval_id.to_string(), "拒绝账户救援换绑审批单", json!({ "approval_id": approval_id }));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true, "status": "rejected" })))
} }

ops_ep! { revoke_user_sessions(st, auth, POST, Some("user"); Path(user_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let Some((next_ver, email_lower)): Option<(i32, String)> = sqlx::query_as(
        "UPDATE users SET token_version = token_version + 1, auth_revoked_at = clock_timestamp() WHERE id = $1 RETURNING token_version, lower(email)",
    )
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await? else {
        return Err(ApiError::NotFound);
    };
    sql_q!("DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1", &email_lower).execute(&mut *tx).await?;
    sql_q!("DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1", &email_lower).execute(&mut *tx).await?;
    crate::auth::revoke_all_user_sessions_in_tx(&mut tx, user_id).await?;
    op_audit!(&mut *tx, &auth, "SEC-SESS-REVOKE", "user.sessions.revoked_all", "user", &user_id.to_string(), "官方管理员强制吊销该用户全部已签发 JWT 并断开活跃 WebSocket", json!({ "new_token_version": next_ver }));
    tx.commit().await?;
    publish_realtime_event(&st, json!({ "type": "session.revoked", "target_user_id": user_id, "min_token_version": next_ver, "reason": "operator_revoked" })).await;
    Ok(Json(json!({ "ok": true, "token_version": next_ver })))
} }

#[derive(Deserialize)]
struct UserDeactivationRequest {
    deactivated: bool,
    #[serde(default)]
    ticket_id: String,
    #[serde(default)]
    reason: String,
}

ops_ep! { set_user_deactivation(st, auth, POST, Some("user"); Path(user_id): Path<Uuid>, Json(body): Json<UserDeactivationRequest>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    let next_ver: i32 = if body.deactivated {
        // Canonical lock order (`workspace_invites -> siem_audit_tokens -> guest_magic_links ->
        // data_export_jobs -> data_import_jobs -> users -> email_tokens -> oauth_login_attempts ->
        // user_sessions`, strictly matching `db.rs` and `scim.rs`) to eliminate AB-BA deadlocks
        // with member removal/deactivation, invite acceptance, guest redemption, SCIM offboarding,
        // personal exports, and active import jobs (REG-ops-deact-deadlock).
        let Some(pre_email): Option<String> = sql_s!("SELECT lower(email) FROM users WHERE id = $1", user_id).fetch_optional(&mut *tx).await? else {
            return Err(ApiError::NotFound);
        };
        // Security (X-e3cc81a690 & X-03740e0111): Durably revoke workspace invites, SIEM tokens,
        // unconsumed guest magic links, active personal exports, and active imports BEFORE locking
        // `users` (any error rolls back cleanly).
        sql_q!("UPDATE workspace_invites SET revoked_at = now() WHERE created_by = $1 AND revoked_at IS NULL", user_id).execute(&mut *tx).await?;
        sql_q!("UPDATE siem_audit_tokens SET revoked_at = now() WHERE created_by = $1 AND revoked_at IS NULL", user_id).execute(&mut *tx).await?;
        sql_q!("UPDATE analytics_api_tokens SET revoked_at = now() WHERE created_by = $1 AND revoked_at IS NULL", user_id).execute(&mut *tx).await?;
        sql_q!(
            "UPDATE guest_magic_links SET revoked_at = now() WHERE consumed_at IS NULL AND revoked_at IS NULL AND (created_by = $1 OR user_id = $1 OR lower(email) = $2)",
            user_id, &pre_email,
        ).execute(&mut *tx).await?;
        sql_q!(
            "UPDATE data_export_jobs SET status = 'canceled', error_message = COALESCE(error_message, 'account_deactivated'), completed_at = COALESCE(completed_at, now()) WHERE scope = 'personal' AND requested_by = $1 AND status IN ('queued', 'running', 'ready')",
            user_id
        ).execute(&mut *tx).await?;
        sql_q!(
            "UPDATE data_import_jobs SET status = 'canceled', stage = 'failed', progress_detail = 'user_deactivated', completed_at = COALESCE(completed_at, now()) WHERE requested_by = $1 AND status IN ('previewed', 'queued', 'running')",
            user_id
        ).execute(&mut *tx).await?;
        crate::schedules::cancel_all_user_scheduled_messages_in_tx(
            &mut tx,
            user_id,
            "account_deactivated",
        )
        .await?;
        let Some((ver, locked_email)): Option<(i32, String)> = sqlx::query_as(
            "UPDATE users SET platform_deactivated_at = COALESCE(platform_deactivated_at, now()), deactivated_at = COALESCE(deactivated_at, now()), token_version = token_version + 1, auth_revoked_at = clock_timestamp() WHERE id = $1 RETURNING token_version, lower(email)",
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await? else {
            return Err(ApiError::NotFound);
        };
        if locked_email != pre_email {
            return Err(ApiError::conflict(
                "user_email_changed_concurrently",
                "用户邮箱在停用操作期间发生并发变更，请重试",
            ));
        }
        sql_q!("UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL", user_id).execute(&mut *tx).await?;
        sql_q!("DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1", &locked_email).execute(&mut *tx).await?;
        sql_q!("DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1", &locked_email).execute(&mut *tx).await?;
        crate::auth::revoke_all_user_sessions_in_tx(&mut tx, user_id).await?;
        ver
    } else {
        let ver = sql_s!("UPDATE users SET platform_deactivated_at = NULL, deactivated_at = NULL WHERE id = $1 RETURNING token_version", user_id).fetch_optional(&mut *tx).await?.ok_or(ApiError::NotFound)?;
        // Security (X-03740e0111): Also invalidate any pre-existing unused email tokens on reactivation.
        sql_q!("UPDATE email_tokens SET used_at = now() WHERE user_id = $1 AND used_at IS NULL", user_id).execute(&mut *tx).await?;
        ver
    };
    op_audit!(
        &mut *tx, &auth, &body.ticket_id, if body.deactivated { "user.deactivated" } else { "user.reactivated" },
        "user", &user_id.to_string(), non_empty(&body.reason, "变更全局账号停用状态"), json!({ "deactivated": body.deactivated, "platform_deactivated": body.deactivated })
    );
    tx.commit().await?;
    if body.deactivated {
        publish_realtime_event(&st, json!({ "type": "session.revoked", "target_user_id": user_id, "min_token_version": next_ver, "reason": "account_deactivated" })).await;
    }
    Ok(Json(json!({ "ok": true, "deactivated": body.deactivated })))
} }

ops_ep! { get_security_ops(st, _auth, GET, Some("security_read")) -> Json<Value> {
    let abuse_hits = st.memory.abuse_tracker.top_hits(50);
    let webhooks: Vec<Value> = sql_q!("SELECT wh.id, wh.name, wh.token_prefix, wh.last_used_at, wh.created_at, w.name AS workspace_name, c.name AS channel_name FROM incoming_webhooks wh JOIN workspaces w ON w.id = wh.workspace_id JOIN channels c ON c.id = wh.channel_id WHERE wh.revoked_at IS NULL ORDER BY wh.last_used_at DESC NULLS LAST, wh.created_at DESC LIMIT 50")
        .fetch_all(&st.db).await?.into_iter().map(|r| jmap! {
            "id": r.get::<Uuid, _>("id"), "name": r.get::<String, _>("name"), "token_prefix": r.get::<String, _>("token_prefix"),
            "workspace_name": r.get::<String, _>("workspace_name"), "channel_name": r.get::<String, _>("channel_name"),
            "last_used_at": r.get::<Option<DateTime<Utc>>, _>("last_used_at"), "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        }).collect();

    let files_meta: Vec<Value> = sql_q!(
        "SELECT id, mime, size, checksum, uploaded_at, upload_started_at, upload_lease, presign_expires_at, db_now, pending_gc_retry, workspace_name FROM (SELECT f.id, f.mime, f.size, f.checksum, f.uploaded_at, f.upload_started_at, f.upload_lease, f.presign_expires_at, now() AS db_now, EXISTS (SELECT 1 FROM storage_gc_job_items gi WHERE gi.file_id = f.id AND gi.deleted_at IS NULL) AS pending_gc_retry, w.name AS workspace_name FROM files f JOIN workspaces w ON w.id = f.workspace_id UNION ALL SELECT b.id, 'application/octet-stream' AS mime, b.size_bytes AS size, b.sha256_hex AS checksum, b.uploaded_at, b.upload_started_at, b.upload_lease, b.presign_expires_at, now() AS db_now, EXISTS (SELECT 1 FROM storage_gc_job_items gi WHERE gi.file_id = b.id AND gi.deleted_at IS NULL) AS pending_gc_retry, w.name AS workspace_name FROM notebook_blobs b JOIN workspaces w ON w.id = b.workspace_id) s ORDER BY (s.uploaded_at IS NULL AND ((s.upload_started_at IS NOT NULL AND s.upload_started_at <= s.db_now - interval '5 minutes') OR (s.upload_started_at IS NULL AND s.upload_lease IS NOT NULL AND s.presign_expires_at <= s.db_now) OR s.pending_gc_retry)) DESC, (s.uploaded_at IS NULL AND s.upload_started_at IS NOT NULL) DESC, (s.uploaded_at IS NULL) DESC, COALESCE(s.upload_started_at, s.presign_expires_at) DESC LIMIT 50"
    ).fetch_all(&st.db).await?.into_iter().map(|r| {
        let (uploaded_at, upload_started_at, upload_lease): (Option<DateTime<Utc>>, Option<DateTime<Utc>>, Option<Uuid>) = (r.get("uploaded_at"), r.get("upload_started_at"), r.get("upload_lease"));
        let (exp, db_now, pending_gc_retry): (DateTime<Utc>, DateTime<Utc>, bool) = (r.get("presign_expires_at"), r.get("db_now"), r.get("pending_gc_retry"));
        let state_str = if uploaded_at.is_some() {
            "committed"
        } else if pending_gc_retry || upload_started_at.is_some_and(|s| s <= db_now - Duration::minutes(5)) || (upload_started_at.is_none() && upload_lease.is_some() && exp <= db_now) {
            "stale_lease"
        } else if upload_started_at.is_some() {
            "uploading"
        } else if exp <= db_now {
            "expired_ticket"
        } else {
            "presigned"
        };
        jmap! {
            "id": r.get::<Uuid, _>("id"), "workspace_name": r.get::<String, _>("workspace_name"), "mime": r.get::<String, _>("mime"),
            "size": r.get::<i64, _>("size"), "checksum": r.get::<String, _>("checksum"), "uploaded_at": uploaded_at,
            "upload_started_at": upload_started_at, "presign_expires_at": exp, "state": state_str,
        }
    }).collect();
    Ok(Json(jmap! { "abuse_hits": abuse_hits, "active_webhooks": webhooks, "storage_leases": files_meta }))
} }

#[derive(Deserialize)]
struct BlockIpRequest {
    ip: String,
    #[serde(default)]
    reason: String,
}

ops_ep! { block_ip_address(st, auth, POST, Some("security"); Json(body): Json<BlockIpRequest>) -> Json<Value> {
    let raw_ip = body.ip.trim().to_string();
    if raw_ip.is_empty() {
        return Err(bad_req("invalid_ip", "IP 地址或 CIDR 网段不能为空"));
    }
    let ip = crate::dynamic_config::validate_cidr_entries(vec![raw_ip], "ip")
        .map_err(|_| bad_req("invalid_ip", "封禁目标必须是合法的 IPv4/IPv6 地址或 CIDR 网段"))?
        .into_iter().next().ok_or_else(|| bad_req("invalid_ip", "IP 地址或 CIDR 网段不能为空"))?;
    let is_broad_cidr = match ip.split_once('/') {
        Some((addr_str, pfx_str)) => match (addr_str.parse::<std::net::IpAddr>(), pfx_str.parse::<u8>()) {
            (Ok(std::net::IpAddr::V4(_)), Ok(p)) => p < 24,
            (Ok(std::net::IpAddr::V6(_)), Ok(p)) => p < 64,
            _ => true,
        },
        None => false,
    };
    if is_broad_cidr && !role_permissions(&auth.operator.role).contains(&"cfg_trust") {
        return Err(ApiError::forbidden(
            "cfg_trust_required",
            "封禁宽范围网段（IPv4 小于 /24 或 IPv6 小于 /64）仅限 owner 超级管理员执行",
        ));
    }

    let mut tx = st.db.begin().await?;
    let row = sql_q!("SELECT config_public, version FROM platform_settings WHERE domain = 'ratelimit' FOR UPDATE").fetch_optional(&mut *tx).await?;
    let (mut cfg, next_ver) = match row {
        Some(r) => (serde_json::from_value::<crate::dynamic_config::RateLimitDomainConfig>(r.get("config_public")).unwrap_or_default(), r.get::<i64, _>("version") + 1),
        None => (crate::dynamic_config::RateLimitDomainConfig::default(), 1),
    };
    if !cfg.ip_blacklist.iter().any(|x| x == &ip) {
        cfg.ip_blacklist.push(ip.clone());
    }
    let pub_val = serde_json::to_value(&cfg).map_err(internal_err)?;
    sql_q!(
        "INSERT INTO platform_settings (domain, config_public, version, updated_by, updated_at) VALUES ('ratelimit', $1, $2, $3, now()) ON CONFLICT (domain) DO UPDATE SET config_public = EXCLUDED.config_public, version = EXCLUDED.version, updated_by = EXCLUDED.updated_by, updated_at = now()",
        &pub_val, next_ver, auth.operator.id,
    ).execute(&mut *tx).await?;
    sql_q!("INSERT INTO platform_setting_revisions (domain, version, config_public, operator_id, change_note) VALUES ('ratelimit', $1, $2, $3, $4)", next_ver, &pub_val, auth.operator.id, format!("Blocked abusive IP {ip}")).execute(&mut *tx).await?;
    op_audit!(&mut *tx, &auth, "SEC-429-BLOCK", "ratelimit.ip.blocked", "ip", &ip, non_empty(&body.reason, "封禁高频触发 429 限流的异常来源 IP"), json!({ "ip": ip, "ratelimit_version": next_ver }));
    st.memory.abuse_tracker.clear_subject(&ip);
    notify_and_reload_domain(tx, &st, "ratelimit").await?;
    Ok(Json(json!({ "ok": true, "ip_blacklist": cfg.ip_blacklist })))
} }

ops_ep! { emergency_revoke_webhook(st, auth, POST, Some("security"); Path(webhook_id): Path<Uuid>) -> Json<Value> {
    let mut tx = st.db.begin().await?;
    if sql_q!("UPDATE incoming_webhooks SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL", webhook_id).execute(&mut *tx).await?.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    op_audit!(&mut *tx, &auth, "SEC-WHK", "webhook.emergency_revoked", "incoming_webhook", &webhook_id.to_string(), "官方风控紧急吊销高频 Incoming Webhook", json!({}));
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
} }

struct GcAbortOnDrop(tokio::task::JoinHandle<()>);
impl Drop for GcAbortOnDrop { fn drop(&mut self) { self.0.abort(); } }

const SQL_FIND_STRANDED_GC_JOBS: &str = "SELECT j.id FROM storage_gc_jobs j WHERE j.status = 'running' AND NOT EXISTS (SELECT 1 FROM storage_gc_job_items i WHERE i.job_id = j.id AND i.deleted_at IS NULL AND i.claim_token IS NOT NULL AND i.claim_expires_at > now()) ORDER BY j.created_at ASC LIMIT 200 FOR UPDATE SKIP LOCKED";

async fn settle_gc_jobs_in_tx(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, job_ids: &[Uuid]) -> Result<HashMap<Uuid, String>, sqlx::Error> {
    let mut statuses = HashMap::with_capacity(job_ids.len());
    for &settled_id in job_ids {
        let status: Option<String> = sql_s!(
            "UPDATE storage_gc_jobs j SET candidate_count = stats.total_cnt, reclaimed_count = stats.deleted_cnt, failed_count = stats.failed_cnt, status = CASE WHEN stats.in_flight_cnt > 0 THEN 'running' WHEN stats.pending_cnt = 0 THEN 'completed' ELSE 'partial_failure' END, finished_at = CASE WHEN stats.in_flight_cnt > 0 THEN NULL ELSE COALESCE(j.finished_at, now()) END FROM (SELECT count(*)::integer AS total_cnt, count(*) FILTER (WHERE deleted_at IS NOT NULL)::integer AS deleted_cnt, count(*) FILTER (WHERE deleted_at IS NULL AND (claim_token IS NULL OR claim_expires_at <= now()))::integer AS failed_cnt, count(*) FILTER (WHERE deleted_at IS NULL)::integer AS pending_cnt, count(*) FILTER (WHERE deleted_at IS NULL AND claim_token IS NOT NULL AND claim_expires_at > now())::integer AS in_flight_cnt FROM storage_gc_job_items WHERE job_id = $1) stats WHERE j.id = $1 RETURNING j.status",
            settled_id,
        ).fetch_optional(&mut **tx).await?;
        if let Some(s) = status { statuses.insert(settled_id, s); }
    }
    Ok(statuses)
}

ops_ep! { run_storage_gc(st, auth, POST, Some("security")) -> Json<Value> {
    struct GcWorkItem {
        item_job_id: Uuid,
        file_id: Uuid,
        object_key: String,
        location: files::FileStorageLocation,
    }

    let active_storage = st.active_storage();
    let (job_id, worker_claim) = (Uuid::new_v4(), Uuid::new_v4());
    let mut work_items: Vec<GcWorkItem> = Vec::new();
    let mut affected_job_ids = BTreeSet::from([job_id]);

    {
        let mut tx = st.db.begin().await?;
        let resumed_rows = sql_q!(
            "WITH retryable AS (SELECT job_id, file_id FROM storage_gc_job_items WHERE deleted_at IS NULL AND (claim_token IS NULL OR claim_expires_at <= now()) ORDER BY job_id ASC, file_id ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE storage_gc_job_items i SET claim_token = $1, claim_expires_at = now() + interval '5 minutes' FROM retryable r WHERE i.job_id = r.job_id AND i.file_id = r.file_id RETURNING i.job_id, i.file_id, i.object_key, i.storage_backend, i.storage_endpoint, i.storage_bucket",
            worker_claim,
        ).fetch_all(&mut *tx).await?;
        let resumed_count = resumed_rows.len();
        let mut resumed_job_ids = Vec::new();
        for row in resumed_rows {
            let item_job_id: Uuid = row.get("job_id");
            if affected_job_ids.insert(item_job_id) {
                resumed_job_ids.push(item_job_id);
            }
            work_items.push(GcWorkItem {
                item_job_id, file_id: row.get("file_id"), object_key: row.get("object_key"),
                location: files::FileStorageLocation { backend: row.get("storage_backend"), endpoint: row.get("storage_endpoint"), bucket: row.get("storage_bucket") },
            });
        }
        if !resumed_job_ids.is_empty() {
            sql_q!("UPDATE storage_gc_jobs SET status = 'running', finished_at = NULL WHERE id = ANY($1)", &resumed_job_ids).execute(&mut *tx).await?;
        }

        let stranded_ids: Vec<Uuid> = sql_s!(SQL_FIND_STRANDED_GC_JOBS).fetch_all(&mut *tx).await?;
        if !stranded_ids.is_empty() {
            affected_job_ids.extend(stranded_ids.iter().copied());
            settle_gc_jobs_in_tx(&mut tx, &stranded_ids).await?;
        }

        let mut claimed_rows = sql_q!(
            "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM files WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE files f SET upload_started_at = NULL, upload_lease = NULL, needs_upload_reconcile = false FROM expired e WHERE f.id = e.id RETURNING f.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket"
        ).fetch_all(&mut *tx).await?;
        let nb_claimed_rows = sql_q!(
            "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM notebook_blobs WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE notebook_blobs b SET upload_started_at = NULL, upload_lease = NULL FROM expired e WHERE b.id = e.id RETURNING b.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket"
        ).fetch_all(&mut *tx).await?;
        claimed_rows.extend(nb_claimed_rows);
        let newly_claimed_count = claimed_rows.len();
        let initial_status = if newly_claimed_count == 0 { "completed" } else { "running" };
        sql_q!(
            "INSERT INTO storage_gc_jobs (id, operator_id, operator_email, status, candidate_count, finished_at) VALUES ($1, $2, $3, $4, $5, CASE WHEN $4 = 'completed' THEN now() ELSE NULL END)",
            job_id, auth.operator.id, &auth.operator.email, initial_status, newly_claimed_count as i32,
        ).execute(&mut *tx).await?;

        for row in claimed_rows {
            let (file_id, object_key): (Uuid, String) = (row.get("id"), row.get("object_key"));
            let (backend, endpoint, bucket): (Option<String>, Option<String>, Option<String>) = (row.get("storage_backend"), row.get("storage_endpoint"), row.get("storage_bucket"));
            sql_q!(
                "INSERT INTO storage_gc_job_items (job_id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket, claim_token, claim_expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, now() + interval '5 minutes') ON CONFLICT (job_id, file_id) DO NOTHING",
                job_id, file_id, &object_key, &backend, &endpoint, &bucket, worker_claim,
            ).execute(&mut *tx).await?;
            work_items.push(GcWorkItem { item_job_id: job_id, file_id, object_key, location: files::FileStorageLocation { backend, endpoint, bucket } });
        }

        op_audit!(
            &mut *tx, &auth, "OPS-STORAGE-GC", "storage.stale_leases.gc", "storage_gc_job", &job_id.to_string(),
            "创建并持久化过期预签名上传租约分批清理任务",
            jmap! {
                "job_id": job_id, "newly_claimed_leases": newly_claimed_count, "resumed_pending_items": resumed_count,
                "candidate_leases": work_items.len(), "active_backend": active_storage.backend_kind(), "active_target": active_storage.target_label(),
            }
        );
        tx.commit().await?;
    }

    let _ = files::cleanup_stale_spool_files_for_state(&st, std::time::Duration::from_secs(15 * 60)).await;
    let (mut reclaimed, mut failed) = (0usize, 0usize);
    let hb_interval = st.gc_claim_heartbeat_interval.max(std::time::Duration::from_millis(20));
    const RENEW_WORKER_SQL: &str = "UPDATE storage_gc_job_items SET claim_expires_at = now() + interval '5 minutes' WHERE claim_token = $1 AND deleted_at IS NULL AND claim_expires_at > now()";

    for item in &work_items {
        let still_owned = sql_q!(
            "UPDATE storage_gc_job_items SET claim_expires_at = now() + interval '5 minutes' WHERE job_id = $1 AND file_id = $2 AND claim_token = $3 AND deleted_at IS NULL AND claim_expires_at > now()",
            item.item_job_id, item.file_id, worker_claim,
        ).execute(&st.db).await?;
        if still_owned.rows_affected() == 0 {
            continue;
        }
        sql_q!(RENEW_WORKER_SQL, worker_claim).execute(&st.db).await?;

        let hb_db = st.db.clone();
        let _claim_hb = GcAbortOnDrop(tokio::spawn(async move {
            let mut ticker = tokio::time::interval(hb_interval);
            ticker.tick().await;
            loop {
                ticker.tick().await;
                match sql_q!(RENEW_WORKER_SQL, worker_claim).execute(&hb_db).await {
                    Ok(done) if done.rows_affected() == 0 => break,
                    Ok(_) => {}
                    Err(error) => tracing::warn!(?error, "failed to renew active storage GC claim lease"),
                }
            }
        }));

        let del_res = match files::is_object_key_referenced_excluding_reclaimed_file(
            &st.db,
            &item.object_key,
            &item.location,
            item.file_id,
        )
        .await
        {
            Ok(true) => Ok(()),
            Ok(false) => match st.resolve_storage_for_location(&item.location).await {
                Ok(storage) => match storage.delete(&item.object_key).await {
                    Ok(()) => {
                        let _ = storage.delete(&files::thumbnail_object_key(&item.object_key)).await;
                        Ok(())
                    }
                    Err(err) => Err(err.to_string()),
                },
                Err(err) => Err(err.message()),
            },
            Err(err) => Err(err.to_string()),
        };
        drop(_claim_hb);

        let mut item_tx = st.db.begin().await?;
        match del_res {
            Ok(()) => {
                if sql_q!("UPDATE storage_gc_job_items SET deleted_at = now(), last_error = NULL, claim_token = NULL, claim_expires_at = NULL WHERE job_id = $1 AND file_id = $2 AND claim_token = $3", item.item_job_id, item.file_id, worker_claim).execute(&mut *item_tx).await?.rows_affected() == 1 {
                    reclaimed += 1;
                }
            }
            Err(err_msg) => {
                if sql_q!("UPDATE storage_gc_job_items SET last_error = $4, claim_token = NULL, claim_expires_at = NULL WHERE job_id = $1 AND file_id = $2 AND claim_token = $3", item.item_job_id, item.file_id, worker_claim, err_msg).execute(&mut *item_tx).await?.rows_affected() == 1 {
                    failed += 1;
                }
            }
        }
        settle_gc_jobs_in_tx(&mut item_tx, &[item.item_job_id]).await?;
        item_tx.commit().await?;
    }

    let settled_job_vec: Vec<Uuid> = affected_job_ids.into_iter().collect();
    let mut tx_done = st.db.begin().await?;
    let statuses = settle_gc_jobs_in_tx(&mut tx_done, &settled_job_vec).await?;
    let current_job_status = statuses.get(&job_id).cloned().unwrap_or_else(|| "completed".to_string());
    op_audit!(
        &mut *tx_done, &auth, "OPS-STORAGE-GC", "storage.stale_leases.gc.completed", "storage_gc_job", &job_id.to_string(),
        "完成过期预签名上传租约分批回收并按所属任务结算结果",
        jmap! { "job_id": job_id, "settled_job_ids": settled_job_vec, "status": current_job_status, "candidates": work_items.len(), "reclaimed_leases": reclaimed, "failed_deletes": failed }
    );
    tx_done.commit().await?;
    Ok(Json(jmap! { "ok": true, "job_id": job_id, "settled_jobs": settled_job_vec, "reclaimed": reclaimed, "failed": failed }))
} }

ops_ep! { list_operators(st, _auth, GET, Some("staff_read")) -> Json<Value> {
    let items: Vec<OperatorDto> = sql_q!("SELECT id, email, display_name, role, passkey_label, (totp_enabled_at IS NOT NULL) AS mfa_enabled, deactivated_at, last_login_at, last_login_ip, created_at FROM admin_operators ORDER BY created_at ASC")
        .fetch_all(&st.db).await?.iter().map(row_to_operator).collect();
    Ok(Json(json!({ "items": items })))
} }

#[derive(Deserialize)]
struct CreateOperatorRequest { email: String, display_name: String, password: String, role: String }

ops_ep! { create_operator(st, auth, POST, Some("staff"); Json(body): Json<CreateOperatorRequest>) -> (StatusCode, Json<Value>) {
    let email = normalize_email(&body.email).ok_or_else(|| bad_req("invalid_email", "请输入有效的管理员邮箱"))?;
    let role = body.role.trim().to_ascii_lowercase();
    if !valid_operator_role(&role) { return Err(bad_req("invalid_role", "角色无效")); }
    let display_name = require_name_len(&body.display_name, "姓名需在 1–50 字之间")?;
    validate_password_with_policy(&body.password, 8, true)?;
    let password_hash = hash_password_for_state(&st, &body.password).await?;
    let mut tx = st.db.begin().await?;
    let row = sql_q!(
        "INSERT INTO admin_operators (id, email, display_name, password_hash, role, passkey_label) VALUES ($1, $2, $3, $4, $5, 'Password Only (MFA Pending)') ON CONFLICT ((lower(email))) DO NOTHING RETURNING id, email, display_name, role, passkey_label, (totp_enabled_at IS NOT NULL) AS mfa_enabled, deactivated_at, last_login_at, last_login_ip, created_at",
        Uuid::new_v4(), &email, display_name, &password_hash, &role,
    ).fetch_optional(&mut *tx).await?.ok_or_else(|| conflict_err("operator_exists", "该官方管理员邮箱已存在"))?;
    op_audit!(&mut *tx, &auth, "SEC-STAFF-ADD", "admin_operator.created", "admin_operator", &email, "新增官方内部网页后台管理员账号", json!({ "role": role, "display_name": display_name }));
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(json!({ "operator": row_to_operator(&row) }))))
} }

#[derive(Deserialize)]
struct PatchOperatorRequest { role: Option<String>, deactivated: Option<bool> }

ops_ep! { patch_operator(st, auth, PATCH, Some("staff"); Path(target_id): Path<Uuid>, Json(body): Json<PatchOperatorRequest>) -> Json<Value> {
    let normalized_role = match body.role {
        Some(ref role) => {
            let r = role.trim().to_ascii_lowercase();
            if !valid_operator_role(&r) { return Err(bad_req("invalid_role", "角色无效")); }
            Some(r)
        }
        None => None,
    };
    if target_id == auth.operator.id && body.deactivated == Some(true) {
        return Err(bad_req("cannot_deactivate_self", "不能停用当前自己正在登录的超级管理员账号"));
    }
    if target_id == auth.operator.id && normalized_role.as_deref().is_some_and(|r| r != "owner") {
        return Err(bad_req("cannot_demote_self", "不能将当前自己正在登录的超级管理员账号降权"));
    }
    let mut tx = st.db.begin().await?;
    let locked_rows = sql_q!("SELECT id, role, deactivated_at FROM admin_operators WHERE id = $1 OR (role = 'owner' AND deactivated_at IS NULL) ORDER BY id ASC FOR UPDATE", target_id).fetch_all(&mut *tx).await?;
    let target_row = locked_rows.iter().find(|r| r.get::<Uuid, _>("id") == target_id).ok_or(ApiError::NotFound)?;
    let (current_role, current_deactivated): (String, Option<DateTime<Utc>>) = (target_row.get("role"), target_row.get("deactivated_at"));
    let next_role = normalized_role.clone().unwrap_or_else(|| current_role.clone());
    let next_active = body.deactivated.map(|d| !d).unwrap_or(current_deactivated.is_none());
    let has_active_owner = locked_rows.iter().any(|r| {
        if r.get::<Uuid, _>("id") == target_id { next_active && next_role == "owner" }
        else { r.get::<Option<DateTime<Utc>>, _>("deactivated_at").is_none() && r.get::<String, _>("role") == "owner" }
    });
    if !has_active_owner {
        return Err(bad_req("last_owner_protected", "系统必须至少保留一名处于启用状态的超级管理员（owner）"));
    }
    if let Some(ref r) = normalized_role {
        sql_q!("UPDATE admin_operators SET role = $2, token_version = token_version + 1 WHERE id = $1", target_id, r).execute(&mut *tx).await?;
        if r != &current_role {
            sql_q!("DELETE FROM admin_web_sessions WHERE operator_id = $1", target_id).execute(&mut *tx).await?;
        }
    }
    if let Some(deact) = body.deactivated {
        if deact {
            sql_q!("UPDATE admin_operators SET deactivated_at = COALESCE(deactivated_at, now()), token_version = token_version + 1 WHERE id = $1", target_id).execute(&mut *tx).await?;
            sql_q!("DELETE FROM admin_web_sessions WHERE operator_id = $1", target_id).execute(&mut *tx).await?;
        } else {
            sql_q!("UPDATE admin_operators SET deactivated_at = NULL WHERE id = $1", target_id).execute(&mut *tx).await?;
        }
    }
    // Security (X-bdaf05e308 & X-8c6b63b4a1): Immediately reject pending four-eyes approvals
    // requested by an operator who is deactivated, demoted from owner, or stripped of permission.
    let lost_owner = current_role == "owner" && next_role != "owner";
    let next_perms = role_permissions(&next_role);
    if !next_active || lost_owner || !next_perms.contains(&"ws") {
        sql_q!(
            "UPDATE operator_suspend_approvals
             SET status = 'rejected', approved_by = $2, approved_by_email = $3, decided_at = now()
             WHERE requested_by = $1 AND status = 'pending'",
            target_id, auth.operator.id, &auth.operator.email,
        ).execute(&mut *tx).await?;
    }
    if !next_active || lost_owner || !next_perms.contains(&"user") {
        sql_q!(
            "UPDATE operator_recovery_approvals
             SET status = 'rejected', approved_by = $2, approved_by_email = $3, decided_at = now()
             WHERE requested_by = $1 AND status = 'pending'",
            target_id, auth.operator.id, &auth.operator.email,
        ).execute(&mut *tx).await?;
    }
    op_audit!(
        &mut *tx, &auth, "SEC-STAFF-EDIT", "admin_operator.updated", "admin_operator", &target_id.to_string(), "变更官方内部管理员角色或启用状态",
        json!({ "before": { "role": current_role, "deactivated": current_deactivated.is_some() }, "after": { "role": next_role, "deactivated": !next_active } })
    );
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
} }

ops_ep! { get_license_panel(st, auth, GET, Some("cfg_read")) -> Json<oarchat_protocol::ops::OpsLicensePanelResponse> {
    let snap = st.runtime.load();
    // Security (P1): Only `owner` operators may view raw issued customer `.oar-license` blobs.
    let redact_issued_blobs = auth.operator.role != "owner";
    let panel = crate::ee::build_ops_license_panel(
        &st.db,
        &snap.push,
        None,
        Utc::now(),
        redact_issued_blobs,
    )
    .await?;
    Ok(Json(panel))
} }

ops_ep! { install_license(st, auth, POST, Some("cfg_trust"); Json(body): Json<oarchat_protocol::ops::OpsInstallLicenseRequest>) -> Json<oarchat_protocol::ops::OpsLicenseStatusDto> {
    let snap = st.runtime.load();
    let expected_inst = (!snap.push.relay_instance_id.trim().is_empty())
        .then_some(snap.push.relay_instance_id.trim());
    let status = crate::ee::install_license_in_db(
        &st.db,
        &body.license_blob,
        expected_inst,
        None,
        Some(&auth.operator.email),
        Utc::now(),
    ).await?;
    let mut tx = st.db.begin().await?;
    op_audit!(
        &mut *tx, &auth, &body.ticket_id, "license.installed", "instance_license",
        status.jti.as_deref().unwrap_or("unknown"),
        if body.reason.trim().is_empty() { "通过管理后台导入 .oar-license 离线商业授权" } else { body.reason.trim() },
        jmap! { "effective_tier": status.effective_tier, "status": status.status, "expires_at": status.expires_at, "air_gapped": status.air_gapped }
    );
    tx.commit().await?;
    Ok(Json(status))
} }

ops_ep! { remove_license(st, auth, DELETE, Some("cfg_trust")) -> Json<oarchat_protocol::ops::OpsLicenseStatusDto> {
    let removed = crate::ee::remove_license_in_db(&st.db).await?;
    let mut tx = st.db.begin().await?;
    op_audit!(
        &mut *tx, &auth, "OPS-LICENSE-REMOVE", "license.removed", "instance_license", "instance",
        "移除后台安装的商业授权并平滑回退至 AGPLv3 Community",
        jmap! { "removed": removed }
    );
    tx.commit().await?;
    let snap = st.runtime.load();
    let expected_inst = (!snap.push.relay_instance_id.trim().is_empty())
        .then_some(snap.push.relay_instance_id.trim());
    let status = crate::ee::load_effective_license_at(&st.db, expected_inst, None, Utc::now()).await?;
    Ok(Json(status))
} }

ops_ep! { issue_license(st, auth, POST, Some("cfg_trust"); Json(body): Json<oarchat_protocol::ops::OpsIssueLicenseRequest>) -> Json<oarchat_protocol::ops::OpsIssuedLicenseItem> {
    let Some(signing_key) = crate::ee::load_signing_key_from_env() else {
        return Err(bad_req("license_signing_key_unconfigured", "当前实例未配置官方签发私钥 OARCHAT_LICENSE_SIGNING_KEY，无法签发商业授权"));
    };
    let Some(tier) = oarchat_license::LicenseTier::parse(&body.tier).filter(|t| t.is_commercial()) else {
        return Err(bad_req("invalid_license_tier", "商业授权级别仅支持 push_relay_addon、self_hosted_pro 或 self_hosted_business"));
    };
    let customer_name = body.customer_name.trim();
    let customer_email = body.customer_email.trim();
    if customer_name.is_empty() || customer_email.is_empty() {
        return Err(bad_req("customer_info_required", "请填写客户名称与客户邮箱"));
    }
    let mut tx = st.db.begin().await?;
    let issued = crate::ee::issue_license_in_tx(
        &mut tx,
        &signing_key,
        crate::ee::IssueLicenseParams {
            tier,
            instance_id: body.instance_id.clone(),
            customer_name: customer_name.to_string(),
            customer_email: customer_email.to_string(),
            duration_days: body.duration_days.unwrap_or(365),
            grace_days: body.grace_days.unwrap_or(oarchat_license::DEFAULT_GRACE_DAYS),
            air_gapped: body.air_gapped,
            order_id: body.order_id.clone(),
            workspace_id: None,
            issued_by_operator_id: Some(auth.operator.id),
            force_rotate_order: false,
        },
        Utc::now(),
    ).await?;
    op_audit!(
        &mut *tx, &auth, &body.ticket_id, "license.issued", "issued_license", &issued.jti,
        if body.reason.trim().is_empty() { "官方管理员签发 .oar-license 离线商业授权" } else { body.reason.trim() },
        jmap! { "tier": issued.tier, "instance_id": issued.instance_id, "customer_email": issued.customer_email, "expires_at": issued.expires_at, "air_gapped": issued.air_gapped }
    );
    tx.commit().await?;
    Ok(Json(issued))
} }

ops_ep! { revoke_license(st, auth, POST, Some("cfg_trust"); Path(jti): Path<Uuid>, Json(body): Json<oarchat_protocol::ops::OpsRevokeLicenseRequest>) -> Json<Value> {
    let reason = body.reason.trim();
    if reason.chars().count() < 2 || reason.chars().count() > 500 {
        return Err(bad_req("reason_required", "请填写 2–500 字的吊销原因"));
    }
    let mut tx = st.db.begin().await?;
    let order_id: Option<String> = sql_s!("SELECT order_id FROM issued_licenses WHERE jti = $1", jti)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
    crate::ee::revoke_license_jti_in_tx(&mut tx, jti, order_id.as_deref(), reason, Some(auth.operator.id)).await?;
    op_audit!(
        &mut *tx, &auth, &body.ticket_id, "license.revoked", "issued_license", &jti.to_string(), reason,
        jmap! { "jti": jti, "order_id": order_id, "reason": reason }
    );
    tx.commit().await?;
    let relay_url = st.runtime.load().push.relay_url.clone();
    crate::ee::notify_relay_revocations_best_effort(&st.http, &st.db, &relay_url, &[jti], reason).await;
    Ok(Json(json!({ "ok": true, "jti": jti })))
} }

ops_ep! { list_operator_audit_logs(st, _auth, GET, Some("audit_read")) -> Json<Value> {
    let items: Vec<Value> = sql_q!("SELECT id, operator_email, operator_role, ticket_id, action, target_type, target_id, reason, diff, peer_ip, created_at FROM operator_audit_logs ORDER BY id DESC LIMIT 100")
        .fetch_all(&st.db).await?.into_iter().map(|r| jmap! {
            "id": r.get::<i64, _>("id"), "operator_email": r.get::<String, _>("operator_email"),
            "operator_role": r.get::<String, _>("operator_role"), "ticket_id": r.get::<String, _>("ticket_id"),
            "action": r.get::<String, _>("action"), "target_type": r.get::<String, _>("target_type"),
            "target_id": r.get::<String, _>("target_id"), "reason": r.get::<String, _>("reason"),
            "diff": r.get::<Value, _>("diff"), "peer_ip": r.get::<Option<String>, _>("peer_ip"),
            "created_at": r.get::<DateTime<Utc>, _>("created_at"),
        }).collect();
    Ok(Json(json!({ "items": items })))
} }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn ops_web_serves_embedded_nsh_ops_console_with_strict_csp() {
        #[cfg(feature = "require-ops-dist")]
        const {
            assert!(
                super::ops_console_embedded::OPS_CONSOLE_EMBEDDED,
                "Pure Rust NSH ops_console bundle must be embedded in backend/assets/ops_console_dist/"
            );
        }
        let resp = super::serve_admin_spa().await;
        if !super::ops_console_embedded::OPS_CONSOLE_EMBEDDED {
            assert_eq!(resp.status(), super::StatusCode::SERVICE_UNAVAILABLE);
            return;
        }
        assert_eq!(resp.status(), super::StatusCode::OK);
        let csp = resp
            .headers()
            .get(super::CONTENT_SECURITY_POLICY)
            .and_then(|v| v.to_str().ok())
            .expect("CSP header");
        assert!(
            csp.contains("script-src 'self' 'wasm-unsafe-eval'"),
            "CSP must allow wasm-unsafe-eval without unsafe-inline: {csp}"
        );
        assert!(
            csp.contains("style-src 'self'") && !csp.contains("unsafe-inline"),
            "CSP must enforce strict style-src 'self' with zero unsafe-inline: {csp}"
        );
        assert_eq!(
            resp.headers()
                .get("x-frame-options")
                .and_then(|v| v.to_str().ok()),
            Some("DENY")
        );
        let body = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024)
            .await
            .expect("html body");
        let html = std::str::from_utf8(&body).expect("utf-8 html");
        assert!(
            html.contains(r#""rust":true"#) && html.contains("/ops/assets/app/"),
            "ops_console index.html must boot the Pure Rust NSH WASM bundle from /ops/assets/app/"
        );
        assert!(!html.contains("fonts.googleapis.com"));
        assert!(!html.contains("cdn.jsdelivr.net"));
    }

    #[tokio::test]
    async fn ops_web_serves_unhashed_webmanifest_without_immutable_header() {
        if !super::ops_console_embedded::OPS_CONSOLE_EMBEDDED {
            return;
        }
        let resp = super::serve_ops_console_asset(
            super::Path("manifest.webmanifest".to_string()),
            super::HeaderMap::new(),
        )
        .await;
        if resp.status() == super::StatusCode::OK {
            let cc = resp
                .headers()
                .get(super::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            assert!(
                !cc.contains("immutable"),
                "unhashed manifest.webmanifest must not use immutable caching, got: {cc}"
            );
        }
    }

    #[tokio::test]
    async fn ops_web_serves_nested_ops_console_assets_with_brotli_and_rejects_traversal() {
        if !super::ops_console_embedded::OPS_CONSOLE_EMBEDDED {
            return;
        }
        let html = super::ops_console_embedded::OPS_CONSOLE_INDEX_HTML;
        let marker = r#"href="/ops/assets/app/"#;
        let css_rel = html
            .split(marker)
            .filter_map(|part| part.split('"').next())
            .find(|rel| rel.ends_with(".css"))
            .expect("packaged ops_console CSS asset path");

        let mut req_headers = super::HeaderMap::new();
        req_headers.insert(
            axum::http::header::ACCEPT_ENCODING,
            super::HeaderValue::from_static("gzip, br"),
        );
        let resp =
            super::serve_ops_console_asset(super::Path(css_rel.to_string()), req_headers).await;
        assert_eq!(resp.status(), super::StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get(super::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("text/css; charset=utf-8")
        );
        assert_eq!(
            resp.headers()
                .get(super::CONTENT_ENCODING)
                .and_then(|v| v.to_str().ok()),
            Some("br")
        );

        let mut reject_br_headers = super::HeaderMap::new();
        reject_br_headers.insert(
            axum::http::header::ACCEPT_ENCODING,
            super::HeaderValue::from_static("gzip, br;q=0"),
        );
        let raw_resp =
            super::serve_ops_console_asset(super::Path(css_rel.to_string()), reject_br_headers)
                .await;
        assert_eq!(raw_resp.status(), super::StatusCode::OK);
        assert!(
            raw_resp.headers().get(super::CONTENT_ENCODING).is_none(),
            "ops_console asset must honor Accept-Encoding: br;q=0"
        );

        let traversal = super::serve_ops_console_asset(
            super::Path("../Cargo.toml".to_string()),
            super::HeaderMap::new(),
        )
        .await;
        assert_eq!(traversal.status(), super::StatusCode::NOT_FOUND);
    }

    fn extract_rust_string_literals(src: &str) -> Vec<String> {
        let bytes = src.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            // Skip line comments
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
                continue;
            }
            // Skip block comments (nested)
            if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                i += 2;
                let mut depth = 1usize;
                while i + 1 < bytes.len() && depth > 0 {
                    if bytes[i] == b'/' && bytes[i + 1] == b'*' {
                        depth += 1;
                        i += 2;
                    } else if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                        depth -= 1;
                        i += 2;
                    } else {
                        i += 1;
                    }
                }
                continue;
            }
            // Skip Rust character / byte-character literals ('"', b'"', '\'', etc.)
            // while avoiding lifetimes ('a, 'static).
            if bytes[i] == b'\'' {
                if i + 2 < bytes.len() && bytes[i + 1] == b'\\' {
                    // Escaped char like '\'', '\"', '\n', '\x7f', '\u{...}'
                    let mut j = i + 2;
                    while j < bytes.len() && bytes[j] != b'\'' && bytes[j] != b'\n' {
                        j += 1;
                    }
                    if j < bytes.len() && bytes[j] == b'\'' {
                        i = j + 1;
                        continue;
                    }
                } else if i + 2 < bytes.len() && bytes[i + 2] == b'\'' {
                    i += 3;
                    continue;
                }
            }
            // Raw string literal: r"...", r#"..."#, br#"..."#
            let is_raw_start = (bytes[i] == b'r'
                && (i == 0
                    || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_')
                    || (bytes[i - 1] == b'b'
                        && (i < 2
                            || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_')))))
                && {
                    let mut j = i + 1;
                    while j < bytes.len() && bytes[j] == b'#' {
                        j += 1;
                    }
                    j < bytes.len() && bytes[j] == b'"'
                };
            if is_raw_start {
                let mut j = i + 1;
                let mut hashes = 0usize;
                while j < bytes.len() && bytes[j] == b'#' {
                    hashes += 1;
                    j += 1;
                }
                let start = j + 1;
                j = start;
                while j < bytes.len() {
                    if bytes[j] == b'"'
                        && j + hashes < bytes.len()
                        && bytes[j + 1..j + 1 + hashes].iter().all(|&b| b == b'#')
                    {
                        out.push(src[start..j].to_string());
                        j += 1 + hashes;
                        break;
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
            // Normal string literal: "..."
            if bytes[i] == b'"' {
                let start = i + 1;
                i += 1;
                let mut buf = String::new();
                while i < bytes.len() {
                    if bytes[i] == b'\\' && i + 1 < bytes.len() {
                        buf.push(bytes[i + 1] as char);
                        i += 2;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        out.push(if buf.is_empty() {
                            src[start..i].to_string()
                        } else {
                            buf
                        });
                        i += 1;
                        break;
                    }
                    let ch = src[i..].chars().next().unwrap();
                    buf.push(ch);
                    i += ch.len_utf8();
                }
                continue;
            }
            i += 1;
        }
        out
    }

    fn tokenize_sql_words(s: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut cur = String::new();
        for ch in s.chars() {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                cur.push(ch.to_ascii_lowercase());
            } else {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
                if matches!(ch, '*' | '.' | '(' | ')' | ',' | '-' | '>') {
                    tokens.push(ch.to_string());
                }
            }
        }
        if !cur.is_empty() {
            tokens.push(cur);
        }
        tokens
    }

    fn validate_ops_sql_zero_content_snooping(literal: &str) -> Result<(), String> {
        let tokens = tokenize_sql_words(literal);
        if tokens.is_empty() {
            return Ok(());
        }
        let has_word = |w: &str| tokens.iter().any(|t| t == w);
        let has_pair = |a: &str, b: &str| tokens.windows(2).any(|w| w[0] == a && w[1] == b);
        let is_sql = has_word("select") || has_word("from") || has_word("join");
        if !is_sql {
            return Ok(());
        }

        // 1. Drafts table & body_text column are strictly off-limits in ops_web.rs.
        if has_word("body_text")
            || has_pair("from", "drafts")
            || has_pair("join", "drafts")
            || has_pair("drafts", ".")
        {
            return Err(format!(
                "forbidden drafts/body_text reference in SQL: {literal}"
            ));
        }

        // 2. Direct messages.<content> references anywhere in SQL.
        if has_pair("messages", ".")
            && (has_word("body") || has_word("blocks") || has_pair(".", "*"))
        {
            return Err(format!(
                "forbidden messages content column access: {literal}"
            ));
        }

        // 3. Every SELECT clause whose FROM/JOIN touches `messages` must ONLY be a
        //    pure aggregate count(*) query — never selecting body, blocks, JSON ops, or `*`.
        let touches_messages = has_pair("from", "messages") || has_pair("join", "messages");
        if touches_messages {
            // Find each `from messages` or `join messages` and inspect its enclosing SELECT list.
            for idx in 0..tokens.len().saturating_sub(1) {
                if (tokens[idx] == "from" || tokens[idx] == "join") && tokens[idx + 1] == "messages"
                {
                    // Walk backwards to the nearest unmatched `select` for this query/subquery.
                    let mut depth = 0i32;
                    let mut select_idx = None;
                    for j in (0..idx).rev() {
                        match tokens[j].as_str() {
                            ")" => depth += 1,
                            "(" => depth -= 1,
                            "select" if depth == 0 => {
                                select_idx = Some(j);
                                break;
                            }
                            _ => {}
                        }
                    }
                    let Some(sel) = select_idx else {
                        return Err(format!(
                            "messages referenced without inspectable SELECT clause: {literal}"
                        ));
                    };
                    // Extract the SELECT projection list between `select` and `from`.
                    let from_idx = tokens[(sel + 1)..=idx]
                        .iter()
                        .position(|t| t == "from")
                        .map(|rel| sel + 1 + rel)
                        .unwrap_or(idx);
                    let proj = &tokens[(sel + 1)..from_idx];
                    // Strip allowed `count ( * )` and type casts (`bigint`); reject anything else
                    // referencing body, blocks, JSON operators, or wildcard `*`.
                    let is_pure_count_star = proj.len() >= 4
                        && proj[0] == "count"
                        && proj[1] == "("
                        && (proj[2] == "*" || proj[2] == "1")
                        && proj[3] == ")"
                        && !proj.iter().any(|t| t == ",")
                        && !proj
                            .iter()
                            .any(|t| t == "body" || t == "blocks" || t == "->");
                    if !is_pure_count_star {
                        return Err(format!(
                            "ops_web.rs may only run pure aggregate count(*) on `messages`, got projection {:?} in: {literal}",
                            proj
                        ));
                    }
                    // Also forbid filtering/inspecting `body` / `blocks` in WHERE/ORDER BY of a messages query.
                    let rest = &tokens[(idx + 2)..];
                    let mut stop = rest.len();
                    let mut d = 0i32;
                    for (k, tok) in rest.iter().enumerate() {
                        match tok.as_str() {
                            "(" => d += 1,
                            ")" => {
                                if d == 0 {
                                    stop = k;
                                    break;
                                }
                                d -= 1;
                            }
                            _ => {}
                        }
                    }
                    let tail = &rest[..stop];
                    if tail.iter().any(|t| t == "body" || t == "blocks") {
                        return Err(format!(
                            "forbidden `body`/`blocks` inspection in messages query clause: {literal}"
                        ));
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn ops_web_enforces_zero_content_snooping() {
        // Verify the guard catches real snooping queries (unqualified, aliased, wildcard, drafts.body_text).
        for forbidden in [
            "SELECT body FROM messages WHERE id = $1",
            "SELECT msg.body FROM messages msg LIMIT 10",
            "SELECT * FROM messages LIMIT 1",
            "SELECT messages.* FROM messages",
            "SELECT body ->> 'text' FROM messages",
            "SELECT count(*), body FROM messages",
            "SELECT count(*) FROM messages WHERE body ->> 'text' LIKE '%secret%'",
            "SELECT blocks FROM messages",
            "SELECT body_text FROM drafts WHERE user_id = $1",
            "SELECT d.body_text FROM drafts d",
            "SELECT * FROM drafts",
        ] {
            assert!(
                validate_ops_sql_zero_content_snooping(forbidden).is_err(),
                "expected zero-content-snooping guard to reject: {forbidden}"
            );
        }
        // Pure metadata counts remain allowed.
        assert!(
            validate_ops_sql_zero_content_snooping(
                "SELECT count(*)::bigint FROM messages WHERE created_at > now() - interval '24 hours'"
            )
            .is_ok()
        );

        let src = include_str!("ops_web.rs");
        let code_before_tests = src.split("#[cfg(test)]").next().unwrap_or(src);
        for lit in extract_rust_string_literals(code_before_tests) {
            if let Err(err) = validate_ops_sql_zero_content_snooping(&lit) {
                panic!("{err}");
            }
        }
    }

    #[tokio::test]
    async fn ops_web_serves_self_hosted_woff2_fonts_and_rejects_unknown_files() {
        for name in [
            "inter-latin-var.woff2",
            "inter-ext-var.woff2",
            "ibm-plex-mono-400.woff2",
            "ibm-plex-mono-500.woff2",
            "ibm-plex-mono-600.woff2",
        ] {
            let resp = super::serve_ops_font(super::Path(name.to_string())).await;
            assert_eq!(
                resp.status(),
                super::StatusCode::OK,
                "expected 200 for {name}"
            );
            assert_eq!(
                resp.headers()
                    .get(super::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok()),
                Some("font/woff2")
            );
            assert_eq!(
                resp.headers()
                    .get("x-content-type-options")
                    .and_then(|v| v.to_str().ok()),
                Some("nosniff")
            );
            let body = axum::body::to_bytes(resp.into_body(), 1024 * 1024)
                .await
                .expect("font body");
            assert!(
                body.starts_with(b"wOF2"),
                "{name} must be a valid WOFF2 binary"
            );
        }

        let missing = super::serve_ops_font(super::Path("../Cargo.toml".to_string())).await;
        assert_eq!(missing.status(), super::StatusCode::NOT_FOUND);

        let dockerfile = include_str!("../Dockerfile");
        let ops_verify_pos = dockerfile
            .find("ops-verify")
            .expect("Dockerfile must run xtask ops-verify");
        for required_copy in [
            "COPY apps/Cargo.lock ./apps/Cargo.lock",
            "COPY apps/crates/oarchat-theme ./apps/crates/oarchat-theme",
            "COPY apps/crates/oarchat-ui ./apps/crates/oarchat-ui",
            "COPY apps/ops_console ./apps/ops_console",
        ] {
            let pos = dockerfile.find(required_copy).unwrap_or_else(|| {
                panic!(
                    "Dockerfile must include `{required_copy}` for ops-verify source fingerprint"
                )
            });
            assert!(
                pos < ops_verify_pos,
                "Dockerfile must run `{required_copy}` before `ops-verify`"
            );
        }
        let copy_backend_pos = dockerfile.find("COPY backend ./backend").expect(
            "Dockerfile must copy backend/ (including assets/ops_console_dist) before cargo build",
        );
        let cargo_build_pos = dockerfile
            .find("cargo build")
            .expect("Dockerfile must invoke cargo build");
        assert!(
            copy_backend_pos < cargo_build_pos,
            "Dockerfile must copy backend assets before compiling ops_web.rs"
        );
        assert!(
            dockerfile.contains("--features require-ops-dist"),
            "Dockerfile must enforce --features require-ops-dist so release images never ship without Pure Rust ops_console"
        );

        let dockerignore = include_str!("../../.dockerignore");
        assert!(
            dockerignore.lines().any(|line| line.trim() == "!backend/"),
            "root .dockerignore must allowlist !backend/"
        );
        assert!(
            dockerignore
                .lines()
                .any(|line| line.trim() == "!backend/**"),
            "root .dockerignore must allowlist !backend/**"
        );
    }

    #[test]
    fn detect_trust_boundary_changes_allows_sre_release_drain_only_and_guards_other_fields() {
        use super::{detect_trust_boundary_changes, role_permissions};
        use serde_json::json;

        assert!(role_permissions("sre").contains(&"drain"));
        assert!(!role_permissions("sre").contains(&"cfg_trust"));

        let base = serde_json::to_value(crate::dynamic_config::ReleaseDomainConfig::default())
            .expect("default release config");

        // Changing ONLY drain_mode -> does NOT require cfg_trust
        let mut drain_only = base.clone();
        drain_only["drain_mode"] = json!(true);
        let (req_trust, _) = detect_trust_boundary_changes("release", &base, &drain_only, None);
        assert!(
            !req_trust,
            "toggling only drain_mode must not require cfg_trust"
        );

        // Changing ONLY maintenance_banner -> does NOT require cfg_trust
        let mut banner_only = base.clone();
        banner_only["maintenance_banner"] = json!("Scheduled maintenance at 02:00 UTC");
        let (req_trust, _) = detect_trust_boundary_changes("release", &base, &banner_only, None);
        assert!(
            !req_trust,
            "updating only maintenance_banner must not require cfg_trust"
        );

        // Changing BOTH drain_mode and maintenance_banner -> does NOT require cfg_trust
        let mut both_drain = base.clone();
        both_drain["drain_mode"] = json!(true);
        both_drain["maintenance_banner"] = json!("Draining cluster");
        let (req_trust, _) = detect_trust_boundary_changes("release", &base, &both_drain, None);
        assert!(
            !req_trust,
            "updating drain_mode + maintenance_banner together must not require cfg_trust"
        );

        // Changing ANY other release field (even alongside drain_mode) MUST require cfg_trust
        for (field, val) in [
            ("download_cdn_base", json!("https://evil.example/releases")),
            ("macos_latest", json!("9.9.9")),
            ("app_base_url", json!("https://evil.example")),
            ("public_api_base_url", json!("https://evil-api.example")),
            ("tos_url", json!("https://evil.example/tos")),
            ("flag_link_unfurl_preview", json!(false)),
        ] {
            let mut mutated = both_drain.clone();
            mutated[field] = val;
            let (req_trust, _) = detect_trust_boundary_changes("release", &base, &mutated, None);
            assert!(
                req_trust,
                "changing release.{field} must strictly require cfg_trust"
            );
        }
    }

    #[test]
    fn apns_probe_enforces_cfg_trust_and_blocks_persisted_p8_reuse_on_target_change() {
        use super::{check_apns_probe_trust_permission, resolve_apns_probe_secrets};
        use serde_json::{Map, Value, json};

        // 1. RBAC: SRE can probe active config (no candidate overrides), but NOT candidate config or secrets.
        assert!(check_apns_probe_trust_permission("sre", None, None).is_ok());
        assert!(check_apns_probe_trust_permission("sre", None, Some(&Map::new())).is_ok());
        assert_eq!(
            check_apns_probe_trust_permission("sre", Some(&json!({})), None)
                .unwrap_err()
                .code(),
            "cfg_trust_required"
        );
        let mut non_empty_sec = Map::new();
        non_empty_sec.insert("apns_p8_key".into(), json!("-----BEGIN PRIVATE KEY-----"));
        assert_eq!(
            check_apns_probe_trust_permission("sre", None, Some(&non_empty_sec))
                .unwrap_err()
                .code(),
            "cfg_trust_required"
        );
        assert!(
            check_apns_probe_trust_permission("owner", Some(&json!({})), Some(&non_empty_sec))
                .is_ok()
        );

        // 2. Persisted .p8 key isolation when apns_team_id / apns_bundle_id / apns_key_id differ.
        let active = crate::dynamic_config::PushDomainConfig {
            apns_team_id: "TEAM000001".into(),
            apns_bundle_id: "com.oarchat.app".into(),
            apns_key_id: "KEYPROD001".into(),
            apns_sandbox_key_id: "KEYSBOX001".into(),
            ..Default::default()
        };
        let mut persisted = Map::new();
        persisted.insert("apns_p8_key".into(), Value::String("PROD_SECRET_P8".into()));
        persisted.insert(
            "apns_sandbox_p8_key".into(),
            Value::String("SBOX_SECRET_P8".into()),
        );

        // Unchanged identity merges persisted keys.
        let same = resolve_apns_probe_secrets(&active, &active, &persisted, None);
        assert_eq!(
            same.get("apns_p8_key").and_then(Value::as_str),
            Some("PROD_SECRET_P8")
        );
        assert_eq!(
            same.get("apns_sandbox_p8_key").and_then(Value::as_str),
            Some("SBOX_SECRET_P8")
        );

        // Changed team_id drops BOTH persisted keys.
        let mut diff_team = active.clone();
        diff_team.apns_team_id = "TEAM999999".into();
        let res_team = resolve_apns_probe_secrets(&active, &diff_team, &persisted, None);
        assert!(res_team.get("apns_p8_key").is_none());
        assert!(res_team.get("apns_sandbox_p8_key").is_none());

        // Changed bundle_id drops BOTH persisted keys.
        let mut diff_bundle = active.clone();
        diff_bundle.apns_bundle_id = "com.attacker.app".into();
        let res_bundle = resolve_apns_probe_secrets(&active, &diff_bundle, &persisted, None);
        assert!(res_bundle.get("apns_p8_key").is_none());
        assert!(res_bundle.get("apns_sandbox_p8_key").is_none());

        // Changed primary key_id drops persisted apns_p8_key, while incoming candidate secret still works.
        let mut diff_key = active.clone();
        diff_key.apns_key_id = "KEYOTHER99".into();
        let res_key_no_inc = resolve_apns_probe_secrets(&active, &diff_key, &persisted, None);
        assert!(res_key_no_inc.get("apns_p8_key").is_none());
        assert_eq!(
            res_key_no_inc
                .get("apns_sandbox_p8_key")
                .and_then(Value::as_str),
            Some("SBOX_SECRET_P8")
        );

        let mut candidate_sec = Map::new();
        candidate_sec.insert("apns_p8_key".into(), Value::String("CANDIDATE_P8".into()));
        let res_key_with_inc =
            resolve_apns_probe_secrets(&active, &diff_key, &persisted, Some(&candidate_sec));
        assert_eq!(
            res_key_with_inc.get("apns_p8_key").and_then(Value::as_str),
            Some("CANDIDATE_P8")
        );
    }

    #[test]
    fn fcm_probe_secret_resolution_drops_persisted_secret_on_project_change() {
        use super::resolve_fcm_probe_secrets;
        use crate::dynamic_config::PushDomainConfig;
        use serde_json::{Map, Value};

        let active = PushDomainConfig {
            fcm_project_id: "oarchat-prod".into(),
            ..Default::default()
        };
        let mut persisted = Map::new();
        persisted.insert(
            "fcm_service_account_json".into(),
            Value::String("{\"project_id\":\"oarchat-prod\"}".into()),
        );

        let same = resolve_fcm_probe_secrets(&active, &active, &persisted, None);
        assert_eq!(
            same.get("fcm_service_account_json").and_then(Value::as_str),
            Some("{\"project_id\":\"oarchat-prod\"}")
        );

        let diff_proj = PushDomainConfig {
            fcm_project_id: "attacker-proj".into(),
            ..Default::default()
        };
        let dropped = resolve_fcm_probe_secrets(&active, &diff_proj, &persisted, None);
        assert!(dropped.get("fcm_service_account_json").is_none());

        let mut incoming = Map::new();
        incoming.insert(
            "fcm_service_account_json".into(),
            Value::String("{\"project_id\":\"attacker-proj\"}".into()),
        );
        let with_inc = resolve_fcm_probe_secrets(&active, &diff_proj, &persisted, Some(&incoming));
        assert_eq!(
            with_inc
                .get("fcm_service_account_json")
                .and_then(Value::as_str),
            Some("{\"project_id\":\"attacker-proj\"}")
        );
    }

    #[test]
    fn list_users_filter_normalization_and_sql_supports_active() {
        use super::{LIST_USERS_SQL, normalize_user_list_filter};

        assert_eq!(normalize_user_list_filter(None), "all");
        assert_eq!(normalize_user_list_filter(Some("")), "all");
        assert_eq!(normalize_user_list_filter(Some("all")), "all");
        assert_eq!(normalize_user_list_filter(Some("active")), "active");
        assert_eq!(normalize_user_list_filter(Some(" ACTIVE ")), "active");
        assert_eq!(normalize_user_list_filter(Some("locked")), "locked");
        assert_eq!(normalize_user_list_filter(Some("github")), "github");
        assert_eq!(
            normalize_user_list_filter(Some("deactivated")),
            "deactivated"
        );
        assert_eq!(normalize_user_list_filter(Some("unknown_filter")), "all");

        assert!(
            LIST_USERS_SQL.contains(
                "OR ($2 = 'active' AND NOT u.email_reset_blocked AND u.deactivated_at IS NULL)"
            ),
            "list_users SQL must support filter=active branch"
        );
        assert!(LIST_USERS_SQL.contains("$2 = 'all'"));
        assert!(LIST_USERS_SQL.contains("$2 = 'locked'"));
        assert!(LIST_USERS_SQL.contains("$2 = 'github'"));
        assert!(LIST_USERS_SQL.contains("$2 = 'deactivated'"));
        assert!(validate_ops_sql_zero_content_snooping(LIST_USERS_SQL).is_ok());
    }
}
