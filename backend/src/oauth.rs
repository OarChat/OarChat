use crate::auth::{
    SessionMetadata, access_token_ttl_seconds, create_session_in_tx,
    normalize_email as normalize_email_str, token_sha256,
};
use crate::error::{ApiError, ApiResult};
use crate::models::{
    AuthResponse, OAuthAuthorizeQuery, OAuthAuthorizeResponse, OAuthExchangeRequest, UserDto,
    WorkspaceDto,
};
use crate::{db, invites, state::AppState};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{Postgres, Row, Transaction, postgres::PgRow, types::Json};
use std::{env, fmt};
use uuid::Uuid;

type Res<T = ()> = ApiResult<T>;
macro_rules! qexec { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.execute($e).await }; }
macro_rules! qas_opt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! qsc { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_one($e).await }; }
macro_rules! req {
    ($ok:expr, $e:expr) => {
        if !($ok) {
            return Err($e);
        }
    };
}
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:tt)*) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p)*) -> $r { $b })+
    };
}
macro_rules! afwd {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($p:ident : $t:ty),*) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($p: $t),*) -> $r { $b })+
    };
}

fn jstr<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k)?.as_str().map(str::trim).filter(|s| !s.is_empty())
}

#[derive(Clone)]
pub struct OAuthProviderConfig {
    pub client_id: String,
    pub client_secret: String,
    pub authorize_url: String,
    pub token_url: String,
    pub userinfo_url: String,
}
impl fmt::Debug for OAuthProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut s = f.debug_struct("OAuthProviderConfig");
        s.field("client_id", &self.client_id)
            .field("client_secret", &"[REDACTED]");
        s.field("authorize_url", &self.authorize_url)
            .field("token_url", &self.token_url);
        s.field("userinfo_url", &self.userinfo_url).finish()
    }
}

#[derive(Clone, Debug, Default)]
pub struct OAuthConfig {
    pub google: Option<OAuthProviderConfig>,
}
impl OAuthConfig {
    pub fn from_env() -> Self {
        let opt = |k| {
            env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let or = |k, d: &str| opt(k).unwrap_or_else(|| d.into());
        let (au, tu) = (
            or(
                "GOOGLE_AUTHORIZE_URL",
                "https://accounts.google.com/o/oauth2/v2/auth",
            ),
            or("GOOGLE_TOKEN_URL", "https://oauth2.googleapis.com/token"),
        );
        let uu = or(
            "GOOGLE_USERINFO_URL",
            "https://openidconnect.googleapis.com/v1/userinfo",
        );
        let google = opt("GOOGLE_CLIENT_ID")
            .zip(opt("GOOGLE_CLIENT_SECRET"))
            .map(|(id, sec)| OAuthProviderConfig {
                client_id: id,
                client_secret: sec,
                authorize_url: au,
                token_url: tu,
                userinfo_url: uu,
            });
        Self { google }
    }
    fwd! {
        pub fn enabled_providers(&self) -> Vec<&'static str> => self.google.as_ref().map(|_| "google").into_iter().collect();
        pub fn provider(&self, n: &str) -> Option<&OAuthProviderConfig> => n.trim().eq_ignore_ascii_case("google").then_some(self.google.as_ref()).flatten();
    }
}

#[derive(Deserialize, Serialize)]
pub(crate) struct ExternalIdentity {
    provider: String,
    provider_user_id: String,
    email: Option<ProviderEmail>,
    display_name: String,
}
#[derive(Deserialize, Serialize)]
struct ProviderEmail {
    address: String,
    authoritative: bool,
}

const CANCEL_SQL: &str = "DELETE FROM oauth_login_attempts WHERE id = $1 AND provider = $2 AND expires_at > now() AND NOT callback_started RETURNING client_kind, return_origin";

fwd! {
    fn valid_s256(v: &str) -> bool => v.len() == 43 && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'));
    fn valid_pkce(v: &str) -> bool => (43..=128).contains(&v.len()) && v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'));
    fn ct_eq(a: &[u8], b: &[u8]) -> bool => a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (&x, &y)| d | (x ^ y)) == 0;
    fn s256_b64(v: &str) -> String => URL_SAFE_NO_PAD.encode(Sha256::digest(v.as_bytes()));
    fn inv_state() -> ApiError => ApiError::bad_request("oauth_state_invalid", "登录状态校验失败或已过期");
    fn unavail(m: &str) -> ApiError => ApiError::bad_request("oauth_provider_unavailable", m);
    fn exch_err(m: &str) -> ApiError => ApiError::bad_request("oauth_exchange_failed", m);
    pub(crate) fn extract_google_identity(p: &Value) -> Res<ExternalIdentity> => { let uid = jstr(p, "sub").ok_or_else(|| exch_err("缺少 Google 账号标识"))?.to_string(); let ver = p.get("email_verified").and_then(Value::as_bool) == Some(true); let email = ver.then(|| jstr(p, "email")).flatten().and_then(normalize_email_str).map(|address| { let authoritative = address.ends_with("@gmail.com") || address.ends_with("@googlemail.com") || jstr(p, "hd").is_some(); ProviderEmail { address, authoritative } }); let fb = email.as_ref().and_then(|e| e.address.split_once('@')).map_or("Member", |(l, _)| l); let cleaned: String = jstr(p, "name").unwrap_or(fb).chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect(); let display_name = if cleaned.is_empty() { let fb_clean: String = fb.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(40).collect(); if fb_clean.is_empty() { "Member".to_string() } else { fb_clean } } else { cleaned }; Ok(ExternalIdentity { provider: "google".into(), provider_user_id: uid, email, display_name }) };
}
afwd! {
    pub(crate) async fn cancel_attempt(s: &AppState, prov: &str, id: Uuid) -> Res<Option<(String, Option<String>)>> => Ok(qas_opt!(&s.db, CANCEL_SQL, id, prov.trim().to_ascii_lowercase())?);
    async fn json_ok(rb: reqwest::RequestBuilder, fm: &'static str, pm: &'static str) -> Res<Value> => {
        let r = rb.header("Accept", "application/json").send().await.map_err(|_| exch_err(fm))?;
        req!(r.status().is_success(), exch_err(fm));
        let bytes = crate::net_guard::read_bounded_response_bytes(r, 256 * 1024)
            .await
            .map_err(|_| exch_err(fm))?;
        serde_json::from_slice(&bytes).map_err(|_| exch_err(pm))
    };
}

const DEFAULT_MAX_PENDING_OAUTH_ATTEMPTS_PER_IP: i64 = 128;
const MAX_PENDING_OAUTH_ATTEMPTS_UNKNOWN_IP: i64 = 4;
const MAX_PENDING_OAUTH_ATTEMPTS_PER_CHALLENGE: i64 = 4;
const OAUTH_SOURCE_LOCK_NAMESPACE: i32 = 0x4F41_5554;

fn max_pending_oauth_attempts_per_ip() -> i64 {
    std::env::var("OAUTH_MAX_PENDING_PER_IP")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .map_or(DEFAULT_MAX_PENDING_OAUTH_ATTEMPTS_PER_IP, |n| {
            n.clamp(4, 512)
        })
}

#[allow(dead_code)]
pub(crate) async fn begin_login(
    s: &AppState,
    prov: &str,
    q: OAuthAuthorizeQuery,
) -> Res<OAuthAuthorizeResponse> {
    begin_login_for_ip(s, prov, q, None).await
}

#[allow(dead_code)]
pub(crate) async fn begin_login_for_ip(
    s: &AppState,
    prov: &str,
    q: OAuthAuthorizeQuery,
    client_ip: Option<&str>,
) -> Res<OAuthAuthorizeResponse> {
    begin_login_for_request(s, prov, q, client_ip, None).await
}

pub(crate) async fn begin_login_for_request(
    s: &AppState,
    prov: &str,
    q: OAuthAuthorizeQuery,
    client_ip: Option<&str>,
    return_origin: Option<&str>,
) -> Res<OAuthAuthorizeResponse> {
    let (key, snap) = (prov.trim().to_ascii_lowercase(), s.runtime.load());
    let cfg = snap
        .resolved_oauth
        .provider(&key)
        .ok_or_else(|| unavail("该第三方登录方式尚未配置"))?;
    let ov = snap.release.public_api_base_url.trim();
    let api = if ov.is_empty() {
        s.public_api_base_url.as_str()
    } else {
        ov
    };
    let redir = format!("{}/v1/auth/oauth/{key}/callback", api.trim_end_matches('/'));
    let kind = match q
        .client_kind
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        None | Some("manual") => "manual",
        Some("native") => "native",
        Some("mobile") => "mobile",
        Some("web") => "web",
        Some(_) => return Err(inv_state()),
    };
    let stored_return_origin = (kind == "web")
        .then_some(return_origin)
        .flatten()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    req!(
        q.redirect_uri.as_deref().is_none_or(|v| v == redir) && valid_s256(&q.handoff_challenge),
        inv_state()
    );
    let inv = q
        .invite_code
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if let Some(c) = inv {
        invites::validate_usable(&s.db, c).await?;
    }
    let id = Uuid::new_v4();
    let ver = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let (chal, id_s) = (s256_b64(&ver), id.to_string());
    let mut url = reqwest::Url::parse(&cfg.authorize_url)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("invalid oauth authorize_url: {e}")))?;
    {
        let mut p = url.query_pairs_mut();
        for (k, v) in [
            ("client_id", cfg.client_id.as_str()),
            ("redirect_uri", &redir),
            ("response_type", "code"),
            ("state", &id_s),
            ("code_challenge", &chal),
            ("code_challenge_method", "S256"),
        ] {
            p.append_pair(k, v);
        }
        if key == "google" {
            p.append_pair("scope", "openid email profile")
                .append_pair("prompt", "select_account");
        }
    }
    let source_ip = client_ip
        .map(str::trim)
        .filter(|ip| !ip.is_empty())
        .unwrap_or("unknown");
    let soft_cap = snap.oauth.max_pending_attempts.max(64);
    let ip_cap = if source_ip == "unknown" {
        MAX_PENDING_OAUTH_ATTEMPTS_UNKNOWN_IP
    } else {
        (soft_cap / 16).clamp(4, max_pending_oauth_attempts_per_ip())
    };
    let ch = &q.handoff_challenge;

    let mut tx = s.db.begin().await?;
    // Serialize per-source admission in deterministic lock order so concurrent bursts from
    // the same IP or PKCE challenge cannot race past their independent quotas (X-de4a97c258).
    let ip_lock_key = format!("ip:{source_ip}");
    let ch_lock_key = format!("ch:{ch}");
    qexec!(
        &mut *tx,
        "SELECT pg_advisory_xact_lock(hashtext($1), $2)",
        &ip_lock_key,
        OAUTH_SOURCE_LOCK_NAMESPACE
    )?;
    qexec!(
        &mut *tx,
        "SELECT pg_advisory_xact_lock(hashtext($1), $2)",
        &ch_lock_key,
        OAUTH_SOURCE_LOCK_NAMESPACE
    )?;

    // Purge expired rows in bounded batches so stale attempts never pin quotas or bloat the table.
    let del_expired = "DELETE FROM oauth_login_attempts WHERE id IN (SELECT id FROM oauth_login_attempts WHERE expires_at <= now() LIMIT 256)";
    qexec!(&mut *tx, del_expired)?;

    // Independent per-source-IP quota: reject ONLY the over-quota IP, never unrelated users.
    let ip_cnt: i64 = qsc!(
        &mut *tx,
        "SELECT count(*) FROM oauth_login_attempts WHERE client_ip = $1 AND expires_at > now()",
        source_ip
    )?;
    req!(ip_cnt < ip_cap, ApiError::rate_limited(60));

    // Independent per-challenge quota: prevent a single client challenge from fanning out across IPs.
    let ch_cnt: i64 = qsc!(
        &mut *tx,
        "SELECT count(*) FROM oauth_login_attempts WHERE client_challenge = $1 AND expires_at > now()",
        ch
    )?;
    req!(
        ch_cnt < MAX_PENDING_OAUTH_ATTEMPTS_PER_CHALLENGE,
        ApiError::rate_limited(60)
    );

    // Fair-share capacity control (X-de4a97c258 & F-089fd6e448): NEVER deny a fresh within-quota
    // source IP when other IPs fill the table. Exempt ONLY attempts whose provider exchange
    // already succeeded (`handoff_hash IS NOT NULL`), never failed or stalled callbacks.
    let global_cnt: i64 = qsc!(
        &mut *tx,
        "SELECT count(*) FROM oauth_login_attempts WHERE expires_at > now()"
    )?;
    if global_cnt >= soft_cap {
        let excess = (global_cnt - soft_cap + 1).min(32);
        let evict_sql = "WITH ip_load AS (
                SELECT COALESCE(client_ip, 'unknown') AS ip, count(*)::bigint AS cnt
                FROM oauth_login_attempts
                WHERE expires_at > now() AND handoff_hash IS NULL
                GROUP BY COALESCE(client_ip, 'unknown')
            ), victims AS (
                SELECT a.id
                FROM oauth_login_attempts a
                JOIN ip_load l ON l.ip = COALESCE(a.client_ip, 'unknown')
                WHERE a.expires_at > now()
                  AND a.handoff_hash IS NULL
                  AND COALESCE(a.client_ip, 'unknown') <> $1
                ORDER BY l.cnt DESC, a.expires_at ASC
                LIMIT $2
                FOR UPDATE OF a SKIP LOCKED
            )
            DELETE FROM oauth_login_attempts
            WHERE id IN (SELECT id FROM victims)";
        qexec!(&mut *tx, evict_sql, source_ip, excess)?;
    }

    let ins = "INSERT INTO oauth_login_attempts (id, provider, invite_code, redirect_uri, client_challenge, client_kind, provider_verifier, client_ip, return_origin) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)";
    qexec!(
        &mut *tx,
        ins,
        id,
        &key,
        inv,
        &redir,
        ch,
        kind,
        ver,
        source_ip,
        stored_return_origin
    )?;
    tx.commit().await?;
    Ok(OAuthAuthorizeResponse {
        authorize_url: url.into(),
        state: id,
    })
}

pub(crate) async fn authorize_handoff(
    s: &AppState,
    prov: &str,
    id: Uuid,
    code: &str,
) -> Res<(String, String, Option<String>)> {
    let key = prov.trim().to_ascii_lowercase();
    let (redir, ver, kind, ret_origin): (String, String, String, Option<String>) = qas_opt!(
        &s.db,
        "UPDATE oauth_login_attempts SET callback_started = true WHERE id = $1 AND provider = $2 AND expires_at > now() AND NOT callback_started RETURNING redirect_uri, provider_verifier, client_kind, return_origin",
        id,
        &key
    )?
    .ok_or_else(inv_state)?;
    let snap = s.runtime.load();
    let ident = match exchange_oauth_code(
        &s.http,
        &snap.resolved_oauth,
        &key,
        code,
        &redir,
        &ver,
        snap.allow_loopback_endpoints,
    )
    .await
    {
        Ok(ident) => ident,
        Err(err) => {
            // Security (F-089fd6e448): Immediately remove failed callback attempts so an attacker
            // cannot pin rows in `oauth_login_attempts` using invalid authorization codes.
            let _ = qexec!(
                &s.db,
                "DELETE FROM oauth_login_attempts WHERE id = $1 AND handoff_hash IS NULL",
                id
            );
            return Err(err);
        }
    };
    let ho = Uuid::new_v4().simple().to_string();
    req!(
        qexec!(
            &s.db,
            "UPDATE oauth_login_attempts SET handoff_hash = $2, identity = $3, provider_verifier = NULL WHERE id = $1 AND expires_at > now()",
            id,
            token_sha256(&ho),
            Json(&ident)
        )?
        .rows_affected()
            > 0,
        inv_state()
    );
    Ok((ho, kind, ret_origin))
}

pub(crate) async fn redeem_handoff(
    s: &AppState,
    prov: &str,
    b: OAuthExchangeRequest,
    meta: &SessionMetadata,
) -> Res<(AuthResponse, Option<(WorkspaceDto, bool)>)> {
    let (key, snap, code) = (
        prov.trim().to_ascii_lowercase(),
        s.runtime.load(),
        b.code.trim(),
    );
    req!(
        snap.resolved_oauth.provider(&key).is_some(),
        unavail("该第三方登录方式暂未配置启用")
    );
    req!(
        code.len() == 32 && code.bytes().all(|x| x.is_ascii_hexdigit()) && valid_pkce(&b.verifier),
        inv_state()
    );
    let (exp_h, exp_c) = (
        token_sha256(&code.to_ascii_lowercase()),
        s256_b64(&b.verifier),
    );
    let mut tx = s.db.begin().await?;
    type R = (
        Option<String>,
        Option<String>,
        String,
        Option<Json<ExternalIdentity>>,
        i32,
        chrono::DateTime<chrono::Utc>,
    );
    let sel = "SELECT invite_code, handoff_hash, client_challenge, identity, failed_attempts, created_at FROM oauth_login_attempts WHERE id = $1 AND provider = $2 AND expires_at > now() FOR UPDATE";
    let Some((inv, Some(hh), cc, Some(Json(id)), fails, attempt_created_at)): Option<R> =
        qas_opt!(&mut *tx, sel, b.state, &key)?
    else {
        return Err(inv_state());
    };
    req!(
        id.provider.eq_ignore_ascii_case(&key),
        unavail("该第三方登录方式暂未配置启用")
    );
    if !ct_eq(hh.as_bytes(), exp_h.as_bytes()) || !ct_eq(cc.as_bytes(), exp_c.as_bytes()) {
        let sql = if fails + 1 >= snap.oauth.max_redeem_failures.clamp(1, 50) {
            "DELETE FROM oauth_login_attempts WHERE id = $1"
        } else {
            "UPDATE oauth_login_attempts SET failed_attempts = failed_attempts + 1 WHERE id = $1"
        };
        qexec!(&mut *tx, sql, b.state)?;
        tx.commit().await?;
        return Err(inv_state());
    }
    // Durably consume the single-use handoff BEFORE authenticating in a separate transaction so
    // any downstream auth rejection (e.g. `oauth_identity_revoked` after password reset,
    // `sso_enforced`, or `recovery_email_required`) can never roll back the DELETE and allow
    // replaying the same handoff later.
    let del = "DELETE FROM oauth_login_attempts WHERE id = $1";
    qexec!(&mut *tx, del, b.state)?;
    tx.commit().await?;

    let jwt = if snap.active_jwt_secret.is_empty() {
        s.jwt_secret.as_ref()
    } else {
        snap.active_jwt_secret.as_str()
    };
    let adm = OAuthAdmissionPolicy {
        public_registration: snap.auth.public_registration,
        require_verify_for_create_ws: snap.auth.require_verify_for_create_ws,
        blocked_domains: &snap.auth.blocked_domains,
        allowed_domains_only: &snap.auth.allowed_domains_only,
        access_ttl_seconds: access_token_ttl_seconds(&snap),
        refresh_ttl_days: snap.auth.refresh_token_ttl_days,
        refresh_sliding: snap.auth.refresh_token_sliding,
        default_channel_name: &snap.auth.default_channel_name,
        plans: &snap.plans,
    };
    let mut auth_tx = s.db.begin().await?;
    let (resp, acc, ev) = authenticate_external_identity_in_tx(
        &mut auth_tx,
        jwt,
        &id,
        inv.as_deref(),
        &adm,
        meta,
        Some(attempt_created_at),
    )
    .await?;
    auth_tx.commit().await?;
    crate::auth::publish_evicted_sessions(s, resp.user.id, &ev).await;
    Ok((resp, acc))
}

async fn exchange_oauth_code(
    http: &reqwest::Client,
    oa: &OAuthConfig,
    prov: &str,
    code: &str,
    redir: &str,
    ver: &str,
    allow_loopback: bool,
) -> Res<ExternalIdentity> {
    let key = prov.trim().to_ascii_lowercase();
    let cfg = oa
        .provider(&key)
        .ok_or_else(|| unavail("该第三方登录方式尚未配置"))?;
    req!(!code.trim().is_empty(), exch_err("授权码无效或已过期"));
    let token_url =
        reqwest::Url::parse(&cfg.token_url).map_err(|_| exch_err("第三方登录令牌端点地址无效"))?;
    crate::net_guard::ensure_ssrf_safe_url(&token_url, allow_loopback)
        .map_err(|_| exch_err("第三方登录令牌端点被安全策略拦截"))?;
    let userinfo_url = reqwest::Url::parse(&cfg.userinfo_url)
        .map_err(|_| exch_err("第三方登录资料端点地址无效"))?;
    crate::net_guard::ensure_ssrf_safe_url(&userinfo_url, allow_loopback)
        .map_err(|_| exch_err("第三方登录资料端点被安全策略拦截"))?;
    let f = [
        ("client_id", cfg.client_id.as_str()),
        ("client_secret", &cfg.client_secret),
        ("code", code.trim()),
        ("redirect_uri", redir),
        ("grant_type", "authorization_code"),
        ("code_verifier", ver),
    ];
    let tok = json_ok(
        http.post(token_url).form(&f),
        "授权码交换失败",
        "授权响应解析失败",
    )
    .await?;
    let at = jstr(&tok, "access_token").ok_or_else(|| exch_err("未获取到有效访问令牌"))?;
    let req = http
        .get(userinfo_url)
        .bearer_auth(at)
        .header("User-Agent", "OarChat-Server/1.0");
    let prof = json_ok(req, "读取第三方资料失败", "读取第三方资料失败").await?;
    if key == "google" {
        extract_google_identity(&prof)
    } else {
        Err(unavail("不支持的登录提供商"))
    }
}

struct OAuthAdmissionPolicy<'a> {
    public_registration: bool,
    require_verify_for_create_ws: bool,
    blocked_domains: &'a [String],
    allowed_domains_only: &'a [String],
    access_ttl_seconds: i64,
    refresh_ttl_days: i64,
    refresh_sliding: bool,
    default_channel_name: &'a str,
    plans: &'a crate::dynamic_config::PlansDomainConfig,
}

#[cfg(test)]
pub(crate) async fn authenticate_external_identity_for_test(
    tx: &mut Transaction<'_, Postgres>,
    jwt_secret: &str,
    identity: &ExternalIdentity,
    invite_code: Option<&str>,
    plans: &crate::dynamic_config::PlansDomainConfig,
) -> ApiResult<(AuthResponse, Option<(WorkspaceDto, bool)>)> {
    let admission = OAuthAdmissionPolicy {
        public_registration: true,
        require_verify_for_create_ws: false,
        blocked_domains: &[],
        allowed_domains_only: &[],
        access_ttl_seconds: 3600,
        refresh_ttl_days: 30,
        refresh_sliding: true,
        default_channel_name: "general",
        plans,
    };
    let meta = SessionMetadata::default();
    let (auth_resp, accepted_invite, _evicted) = authenticate_external_identity_in_tx(
        tx,
        jwt_secret,
        identity,
        invite_code,
        &admission,
        &meta,
        None,
    )
    .await?;
    Ok((auth_resp, accepted_invite))
}

#[cfg(test)]
async fn authenticate_external_identity(
    pool: &sqlx::PgPool,
    jwt_secret: &str,
    identity: &ExternalIdentity,
    invite_code: Option<&str>,
    ip: Option<String>,
) -> ApiResult<(AuthResponse, Option<(WorkspaceDto, bool)>)> {
    let mut tx = pool.begin().await?;
    let default_plans = crate::dynamic_config::PlansDomainConfig::default();
    let admission = OAuthAdmissionPolicy {
        public_registration: true,
        require_verify_for_create_ws: false,
        blocked_domains: &[],
        allowed_domains_only: &[],
        access_ttl_seconds: 3600,
        refresh_ttl_days: 30,
        refresh_sliding: true,
        default_channel_name: "general",
        plans: &default_plans,
    };
    let meta = SessionMetadata {
        ip: ip.clone(),
        ..SessionMetadata::default()
    };
    let (auth_resp, accepted_invite, _evicted) = authenticate_external_identity_in_tx(
        &mut tx,
        jwt_secret,
        identity,
        invite_code,
        &admission,
        &meta,
        None,
    )
    .await?;
    tx.commit().await?;
    if let Some((workspace, true)) = &accepted_invite {
        invites::audit_acceptance(pool, workspace.id, auth_resp.user.id, ip).await;
    }
    Ok((auth_resp, accepted_invite))
}

async fn authenticate_external_identity_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    jwt_secret: &str,
    identity: &ExternalIdentity,
    invite_code: Option<&str>,
    admission: &OAuthAdmissionPolicy<'_>,
    meta: &SessionMetadata,
    attempt_created_at: Option<chrono::DateTime<chrono::Utc>>,
) -> ApiResult<(AuthResponse, Option<(WorkspaceDto, bool)>, Vec<Uuid>)> {
    // Lock the provider subject even on first sign-in when no identity row exists.
    // The next transaction then resolves the committed binding before using email.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!(
            "oauth:{}:{}",
            identity.provider, identity.provider_user_id
        ))
        .execute(&mut **tx)
        .await?;

    let linked_row = sqlx::query(
        "SELECT u.id, u.email, u.display_name, u.email_verified, u.avatar_file_id, u.title, u.profile_version
         FROM oauth_identities oi
         JOIN users u ON u.id = oi.user_id
         WHERE oi.provider = $1 AND oi.provider_user_id = $2",
    )
    .bind(&identity.provider)
    .bind(&identity.provider_user_id)
    .fetch_optional(&mut **tx)
    .await?;

    let (user, pending_link_email, linking_existing_user) = if let Some(row) = linked_row {
        (oauth_user_from_row(&row), None, false)
    } else {
        let email = identity.email.as_ref().ok_or_else(|| {
            ApiError::bad_request("oauth_email_missing", "第三方账号缺少已验证的邮箱")
        })?;
        let existing = sqlx::query(
            "SELECT u.id, u.email, u.display_name, u.email_verified, u.avatar_file_id, u.title,
                    u.profile_version,
                    (u.email_reset_blocked OR (
                        u.email_version = 1
                        AND u.password_hash = '!oauth'
                        AND EXISTS (
                            SELECT 1 FROM oauth_identities oi
                            WHERE oi.user_id = u.id AND oi.provider = 'github'
                        )
                        AND NOT EXISTS (
                            SELECT 1 FROM oauth_identities oi
                            WHERE oi.user_id = u.id AND oi.provider = 'google'
                        )
                    )) AS effective_email_reset_blocked
             FROM users u WHERE lower(u.email) = lower($1)",
        )
        .bind(&email.address)
        .fetch_optional(&mut **tx)
        .await?;

        let (user, linked_existing) = if let Some(row) = existing {
            let user = oauth_user_from_row(&row);
            let email_reset_blocked: bool = row.get("effective_email_reset_blocked");
            // Security (F-36d9989c81): Never auto-link a second provider subject for the same
            // provider onto an existing user (prevents Workspace mailbox reassignment takeover).
            let has_same_provider: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM oauth_identities
                     WHERE user_id = $1 AND provider = $2
                 )",
            )
            .bind(user.id)
            .bind(&identity.provider)
            .fetch_one(&mut **tx)
            .await?;
            if has_same_provider {
                return Err(ApiError::conflict(
                    "oauth_provider_already_linked",
                    "该邮箱对应的账号已绑定其他第三方身份，拒绝自动替换绑定以防账号接管",
                ));
            }
            // Never take over an account whose email has not been verified in
            // OarChat or whose email reset is blocked (including all legacy
            // GitHub-only accounts, even if historically verified, since
            // workspace email addresses can be reassigned to a different person).
            if !user.email_verified || email_reset_blocked || !email.authoritative {
                let msg = if email_reset_blocked {
                    "该邮箱关联的原账号存在安全恢复限制，请先使用邮箱和密码登录并完成恢复验证，或联系管理员处理"
                } else if !user.email_verified {
                    "该邮箱已有尚未验证邮箱的密码账号，为防止账号被接管，请先使用原密码登录并验证邮箱，之后即可一键使用 Google 登录"
                } else {
                    "该邮箱已存在本地账号，请先使用邮箱和密码登录"
                };
                return Err(ApiError::conflict("email_taken", msg));
            }
            (user, true)
        } else {
            let email_domain = email.address.rsplit_once('@').map(|(_, d)| d).unwrap_or("");
            if admission
                .blocked_domains
                .iter()
                .any(|d| d.eq_ignore_ascii_case(email_domain))
            {
                return Err(ApiError::bad_request(
                    "email_domain_blocked",
                    "该邮箱域名已被官方安全策略限制注册，请使用常用或企业邮箱",
                ));
            }
            if !admission.allowed_domains_only.is_empty()
                && !admission
                    .allowed_domains_only
                    .iter()
                    .any(|d| d.eq_ignore_ascii_case(email_domain))
            {
                return Err(ApiError::bad_request(
                    "email_domain_not_allowed",
                    "当前服务仅限白名单企业邮箱域名注册",
                ));
            }
            let has_invite = invite_code
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .is_some();
            if !admission.public_registration && !has_invite {
                return Err(ApiError::bad_request(
                    "registration_disabled",
                    "当前官方服务已关闭开放注册，仅限持工作区邀请码受邀注册",
                ));
            }
            (
                db::insert_user_in_tx(
                    tx,
                    &email.address,
                    "!oauth",
                    &identity.display_name,
                    email.authoritative,
                )
                .await?,
                false,
            )
        };
        (user, Some(email.address.clone()), linked_existing)
    };

    // Acquire locks in canonical order: `workspaces` -> `workspace_invites` -> `memberships` -> `users`
    // before binding the external identity.
    let mut deferred_for_verification = false;
    let accepted_invite = if let Some(code) = invite_code.map(str::trim).filter(|s| !s.is_empty()) {
        match invites::accept_or_defer_in_tx_with_plans(tx, code, user.id, admission.plans).await? {
            invites::InviteAcceptOutcome::Accepted(ws, joined) => Some((ws, joined)),
            invites::InviteAcceptOutcome::DeferredForEmailVerification(_) => {
                deferred_for_verification = true;
                None
            }
            invites::InviteAcceptOutcome::DeferredForSeatQuota(_) => None,
        }
    } else {
        None
    };
    let locked_auth = db::lock_active_user_auth_state(tx, user.id).await?;
    // Security (X-9d6fa0b90b & X-2fef711017): Reject ANY OAuth attempt created before a
    // password reset, password change, recovery email rebind, or forced revocation — closing
    // both in-flight OAuth callback windows and the two-transaction handoff window (preventing
    // stale attempts from minting sessions OR auto-relinking the unlinked OAuth identity).
    if let (Some(att_at), Some(rev_at)) = (attempt_created_at, locked_auth.auth_revoked_at)
        && att_at <= rev_at
    {
        return Err(ApiError::unauthorized(
            "oauth_identity_revoked",
            "第三方登录绑定已失效或被重置，请重新登录",
        ));
    }
    // Security (X-9d6fa0b90b & X-2fef711017): When logging in via an already-linked identity,
    // re-verify the `oauth_identities` row under the user lock (`FOR SHARE`) so a concurrent
    // password reset, password change, or recovery rebind that deleted the link rejects login.
    if pending_link_email.is_none() {
        let still_linked: Option<Uuid> = sqlx::query_scalar(
            "SELECT user_id
             FROM oauth_identities
             WHERE provider = $1 AND provider_user_id = $2 AND user_id = $3
             FOR SHARE",
        )
        .bind(&identity.provider)
        .bind(&identity.provider_user_id)
        .bind(user.id)
        .fetch_optional(&mut **tx)
        .await?;
        if still_linked.is_none() {
            return Err(ApiError::unauthorized(
                "oauth_identity_revoked",
                "第三方登录绑定已失效或被重置，请重新登录",
            ));
        }
    }
    // Security (P0-3 & P1): Enforce workspace `enforce_sso` policy on third-party OAuth sign-in
    // ONLY when the workspace holds live `sso_scim` capability AND (in multi-tenant Cloud) the
    // domain is DNS-verified, preventing dual-lockout if DNS verification lapses.
    crate::sso::ensure_user_not_sso_enforced_in_tx(tx, user.id, &locked_auth.email_lower).await?;
    if !linking_existing_user && pending_link_email.is_none() && locked_auth.email_reset_blocked {
        return Err(ApiError::bad_request(
            "recovery_email_required",
            "该账号处于安全恢复锁定状态，请先完成恢复邮箱验证并重置密码",
        ));
    }
    if linking_existing_user && let Some(ref email) = pending_link_email {
        let pending_lower: String = sqlx::query_scalar("SELECT lower($1)")
            .bind(email.trim())
            .fetch_one(&mut **tx)
            .await?;
        if !locked_auth.email_verified
            || locked_auth.email_reset_blocked
            || locked_auth.email_lower != pending_lower
        {
            return Err(ApiError::conflict(
                "email_taken",
                "该邮箱关联的本地账号状态已变更或尚未验证，请先使用邮箱和密码登录",
            ));
        }
        // Recheck under the user lock so concurrent OAuth links for the same `(user_id, provider)`
        // cannot race past the pre-lock check (F-36d9989c81).
        let already_linked_provider: Option<String> = sqlx::query_scalar(
            "SELECT provider_user_id
             FROM oauth_identities
             WHERE user_id = $1 AND provider = $2
             FOR SHARE",
        )
        .bind(user.id)
        .bind(&identity.provider)
        .fetch_optional(&mut **tx)
        .await?;
        if already_linked_provider.is_some() {
            return Err(ApiError::conflict(
                "oauth_provider_already_linked",
                "该邮箱对应的账号已绑定其他第三方身份，拒绝自动替换绑定以防账号接管",
            ));
        }
    }
    let token_version = locked_auth.token_version;
    let user = crate::models::UserDto {
        id: user.id,
        email: locked_auth.email,
        display_name: locked_auth.display_name,
        email_verified: locked_auth.email_verified,
        avatar_file_id: locked_auth.avatar_file_id,
        title: locked_auth.title,
        profile_version: locked_auth.profile_version,
    };

    if let Some(email) = pending_link_email {
        let insert_res = sqlx::query(
            "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
             VALUES ($1, $2, $3, $4)",
        )
        .bind(&identity.provider)
        .bind(&identity.provider_user_id)
        .bind(user.id)
        .bind(&email)
        .execute(&mut **tx)
        .await;
        if let Err(err) = insert_res {
            if let sqlx::Error::Database(ref db_err) = err
                && (db_err.constraint() == Some("oauth_identities_user_provider_uniq")
                    || db_err.code().as_deref() == Some("23505"))
            {
                return Err(ApiError::conflict(
                    "oauth_provider_already_linked",
                    "该邮箱对应的账号已绑定其他第三方身份，拒绝自动替换绑定以防账号接管",
                ));
            }
            return Err(err.into());
        }
    }

    let mut workspaces = db::workspaces_for_user(&mut **tx, user.id).await?;
    let has_pending_invite = deferred_for_verification
        || (workspaces.is_empty()
            && !locked_auth.email_verified
            && invites::has_active_pending_invite_in_tx(tx, user.id).await?);
    if workspaces.is_empty() && !has_pending_invite {
        if !admission.require_verify_for_create_ws || locked_auth.email_verified {
            workspaces.push(
                db::create_default_workspace_with_channel_in_tx(
                    tx,
                    &user,
                    admission.default_channel_name,
                )
                .await?,
            );
        } else if !locked_auth.default_workspace_pending {
            sqlx::query("UPDATE users SET default_workspace_pending = TRUE WHERE id = $1")
                .bind(user.id)
                .execute(&mut **tx)
                .await?;
        }
    }
    if let Some((ref invited_ws, _)) = accepted_invite
        && let Some(pos) = workspaces.iter().position(|w| w.id == invited_ws.id)
        && pos > 0
    {
        let ws = workspaces.remove(pos);
        workspaces.insert(0, ws);
    }

    let issued = create_session_in_tx(
        tx,
        jwt_secret,
        user.id,
        token_version,
        admission.access_ttl_seconds,
        admission.refresh_ttl_days,
        admission.refresh_sliding,
        meta,
    )
    .await?;
    Ok((
        AuthResponse {
            token: issued.token,
            refresh_token: issued.refresh_token,
            session_id: issued.session_id,
            expires_at: issued.expires_at,
            refresh_expires_at: issued.refresh_expires_at,
            user,
            workspaces,
        },
        accepted_invite,
        issued.evicted_session_ids,
    ))
}

fn oauth_user_from_row(row: &PgRow) -> UserDto {
    UserDto {
        id: row.get("id"),
        email: row.get("email"),
        display_name: row.get("display_name"),
        email_verified: row.get("email_verified"),
        avatar_file_id: row.get("avatar_file_id"),
        title: row.get("title"),
        profile_version: row.get("profile_version"),
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use serde_json::json;

    const TEST_SECRET: &str = "oauth-integration-test-secret-32chars";

    #[tokio::test]
    async fn only_authoritative_verified_email_links_a_verified_local_account() {
        let test_db = crate::test_db::TestDb::new().await;
        let pool = &test_db.pool;
        let mut tx = pool.begin().await.unwrap();
        let gmail = db::insert_user_in_tx(
            &mut tx,
            "member@gmail.com",
            "test-password",
            "Local Gmail",
            false,
        )
        .await
        .unwrap();
        db::insert_user_in_tx(
            &mut tx,
            "member@custom.example",
            "test-password",
            "Local Custom",
            true,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        let unverified = extract_google_identity(&json!({
            "sub": "gmail",
            "email": gmail.email,
        }))
        .unwrap();
        assert!(unverified.email.is_none());

        let gmail_identity = extract_google_identity(&json!({
            "sub": "gmail",
            "email": gmail.email,
            "email_verified": true,
        }))
        .unwrap();
        let error = authenticate_external_identity(pool, TEST_SECRET, &gmail_identity, None, None)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "email_taken");

        let custom = extract_google_identity(&json!({
            "sub": "custom",
            "email": "member@custom.example",
            "email_verified": true,
        }))
        .unwrap();
        let error = authenticate_external_identity(pool, TEST_SECRET, &custom, None, None)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "email_taken");

        sqlx::query("UPDATE users SET email_verified = true WHERE id = $1")
            .bind(gmail.id)
            .execute(pool)
            .await
            .unwrap();
        let (auth, _) =
            authenticate_external_identity(pool, TEST_SECRET, &gmail_identity, None, None)
                .await
                .unwrap();
        assert_eq!(auth.user.id, gmail.id);
        let (auth, _) = authenticate_external_identity(pool, TEST_SECRET, &unverified, None, None)
            .await
            .unwrap();
        assert_eq!(auth.user.id, gmail.id);
    }

    #[tokio::test]
    async fn concurrent_logins_bind_one_subject_to_one_user_and_workspace() {
        let test_db = crate::test_db::TestDb::new().await;
        let pool = &test_db.pool;
        let first = extract_google_identity(&json!({
            "sub": "stable-subject",
            "email": "first@gmail.com",
            "email_verified": true,
        }))
        .unwrap();
        let second = extract_google_identity(&json!({
            "sub": "stable-subject",
            "email": "changed@gmail.com",
            "email_verified": true,
        }))
        .unwrap();
        let signin =
            |identity| authenticate_external_identity(pool, TEST_SECRET, identity, None, None);
        let (first, second) = tokio::join!(signin(&first), signin(&second));
        let (first, second) = (first.unwrap().0, second.unwrap().0);
        assert_eq!(first.user.id, second.user.id);
        assert_eq!(first.workspaces.len(), 1);
        assert_eq!(first.workspaces, second.workspaces);
        let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(users, 1);
    }

    #[tokio::test]
    async fn unverified_legacy_github_account_cannot_be_taken_over_via_google() {
        let test_db = crate::test_db::TestDb::new().await;
        let pool = &test_db.pool;
        let mut tx = pool.begin().await.unwrap();
        let gh_workspace_user =
            db::insert_user_in_tx(&mut tx, "alice@acme.example", "!oauth", "Legacy GH", false)
                .await
                .unwrap();
        sqlx::query(
            "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
             VALUES ('github', 'gh-101', $1, $2)",
        )
        .bind(gh_workspace_user.id)
        .bind(&gh_workspace_user.email)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // Operator recovery listing finds the unverified legacy GitHub-only user.
        let legacy = db::list_legacy_github_only_accounts(pool).await.unwrap();
        assert_eq!(legacy.len(), 1);
        assert_eq!(legacy[0].0, gh_workspace_user.id);

        // Even an authoritative Google Workspace identity with the same email must NOT
        // silently take over an unverified legacy GitHub-only account.
        let reassigned_google = extract_google_identity(&json!({
            "sub": "google-reassigned-employee",
            "email": "alice@acme.example",
            "email_verified": true,
            "hd": "acme.example",
        }))
        .unwrap();
        let err = authenticate_external_identity(pool, TEST_SECRET, &reassigned_google, None, None)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "email_taken");

        let providers: Vec<(String,)> = sqlx::query_as(
            "SELECT provider FROM oauth_identities WHERE user_id = $1 ORDER BY provider",
        )
        .bind(gh_workspace_user.id)
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(providers, vec![("github".to_string(),)]);

        // A historically email-verified legacy GitHub-only account MUST ALSO be
        // protected against Google Workspace auto-linking after email reassignment.
        let mut tx2 = pool.begin().await.unwrap();
        let verified_gh_user = db::insert_user_in_tx(
            &mut tx2,
            "verified-former@acme.example",
            "!oauth",
            "Verified Legacy GH",
            true,
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO oauth_identities (provider, provider_user_id, user_id, email)
             VALUES ('github', 'gh-102', $1, $2)",
        )
        .bind(verified_gh_user.id)
        .bind(&verified_gh_user.email)
        .execute(&mut *tx2)
        .await
        .unwrap();
        tx2.commit().await.unwrap();

        let reassigned_verified_google = extract_google_identity(&json!({
            "sub": "google-reassigned-verified",
            "email": "verified-former@acme.example",
            "email_verified": true,
            "hd": "acme.example",
        }))
        .unwrap();
        let verified_err = authenticate_external_identity(
            pool,
            TEST_SECRET,
            &reassigned_verified_google,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(verified_err.code(), "email_taken");
    }

    #[tokio::test]
    async fn non_authoritative_google_signup_can_verify_email_while_authenticated() {
        let test_db = crate::test_db::TestDb::new().await;
        let pool = &test_db.pool;

        // A Google account backed by a non-Gmail, non-Workspace domain creates an
        // unverified passwordless account that MUST NOT be locked into operator
        // recovery mode; the signed-in owner must be able to verify their inbox.
        let non_auth_google = extract_google_identity(&json!({
            "sub": "google-non-auth-1",
            "email": "bob@fastmail.example",
            "email_verified": true,
            "name": "Bob Fastmail",
        }))
        .unwrap();
        let (auth, _) =
            authenticate_external_identity(pool, TEST_SECRET, &non_auth_google, None, None)
                .await
                .unwrap();
        assert!(!auth.user.email_verified);
        let status = db::find_user_email_status(pool, auth.user.id)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !status.is_verification_blocked(),
            "normal Google user must not require operator email rebind to verify their inbox"
        );
    }
}
