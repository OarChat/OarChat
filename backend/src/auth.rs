use crate::dynamic_config::RuntimeSnapshot;
use crate::error::{ApiError, ApiResult};
use crate::{models::UserSessionDto, state::AppState};
use argon2::Argon2;
use argon2::password_hash::{
    PasswordHash, PasswordHasher, PasswordVerifier, SaltString, rand_core::OsRng,
};
use async_trait::async_trait;
use axum::http::{HeaderMap, header};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Duration, Utc};
use jsonwebtoken::{DecodingKey, EncodingKey, Header, TokenData, Validation, decode, encode};
use rand::RngCore;
use redis::AsyncCommands;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Transaction};
use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;
use uuid::Uuid;

type DT = DateTime<Utc>;
type OptDT = Option<DT>;
type OptStr = Option<String>;
type Pool = PgPool;
type Tx<'a> = Transaction<'a, Postgres>;
type Res<T = ()> = ApiResult<T>;
type JwtRes<T> = Result<T, jsonwebtoken::errors::Error>;
type SessRow = (Uuid, String, String, OptStr, DT, DT, DT);

macro_rules! qexec { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query($s)$(.bind($a))*.execute($e).await }; }
macro_rules! qsc { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_one($e).await }; }
macro_rules! qsc_all { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_scalar($s)$(.bind($a))*.fetch_all($e).await }; }
macro_rules! qas_opt { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_optional($e).await }; }
macro_rules! qas_all { ($e:expr, $s:expr $(, $a:expr)*) => { sqlx::query_as($s)$(.bind($a))*.fetch_all($e).await }; }
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:ident : $t:ty),*) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p: $t),*) -> $r { $b })+
    };
}
macro_rules! afwd {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($p:ident : $t:ty),*) -> $r:ty => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($p: $t),*) -> $r { $b })+
    };
}

const ACCESS_TOKEN_TTL_SECONDS: i64 = 60 * 60;
pub const JWT_LEEWAY_SECONDS: u64 = 60;
pub const MAX_JWT_LEEWAY_SECONDS: u64 = 300;
pub const MAX_PASSWORD_BYTES: usize = 256;
pub const MAX_ACTIVE_SESSIONS_PER_USER: i64 = 32;
pub const REFRESH_ROTATION_GRACE_SECONDS: i64 = 15;
pub const REFRESH_IDEMPOTENCY_TTL_SECONDS: i64 = 24 * 60 * 60;
pub const PUSH_SESSION_LOCK_NAMESPACE: i32 = 1_937_077_096;
const MAX_REFRESH_ATTEMPT_ID_BYTES: usize = 128;
const WEAK_PWS: &str = "12345678|123456789|1234567890|password|password123|qwerty123|qwertyui|admin123|letmein1|oarchat123";
const DEL_PUSH_SID: &str = "DELETE FROM push_devices WHERE session_id = $1";
const DEL_PUSH_SIDS: &str = "DELETE FROM push_devices WHERE session_id = ANY($1::uuid[])";
const LOOKUP_RT_SQL: &str = "SELECT user_id, session_id FROM (SELECT user_id, id AS session_id, 0 AS prio FROM user_sessions WHERE refresh_token_hash = $1 UNION ALL SELECT s.user_id, r.session_id, 1 AS prio FROM user_session_rotated_tokens r JOIN user_sessions s ON s.id = r.session_id WHERE r.token_hash = $1) matched ORDER BY prio ASC LIMIT 1";
const REV_ONE_SQL: &str = "UPDATE user_sessions SET revoked_at = COALESCE(revoked_at, now()), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL WHERE id = $1";
const REV_USER_SQL: &str = "UPDATE user_sessions SET revoked_at = COALESCE(revoked_at, now()), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL";
const REV_ALL_SQL: &str = "WITH target AS (SELECT id FROM user_sessions WHERE user_id = $1 AND (revoked_at IS NULL OR previous_rotation_result_enc IS NOT NULL) ORDER BY id FOR UPDATE) UPDATE user_sessions s SET revoked_at = COALESCE(s.revoked_at, now()), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL FROM target WHERE s.id = target.id";
const REV_OTH_SQL: &str = "WITH target AS (SELECT id FROM user_sessions WHERE user_id = $1 AND id <> $2 AND revoked_at IS NULL ORDER BY id FOR UPDATE) UPDATE user_sessions s SET revoked_at = COALESCE(s.revoked_at, now()), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL FROM target WHERE s.id = target.id RETURNING s.id";
const LIST_SESS_SQL: &str = "SELECT s.id, s.device_name, s.platform, s.last_ip, s.created_at, s.last_used_at, s.expires_at FROM user_sessions s JOIN users u ON u.id = s.user_id WHERE s.user_id = $1 AND u.deactivated_at IS NULL AND s.token_version = u.token_version AND s.revoked_at IS NULL AND s.expires_at > now() AND (s.absolute_expires_at IS NULL OR s.absolute_expires_at > now()) ORDER BY (s.id = $2) DESC, s.last_used_at DESC, s.created_at DESC";
const SYNC_PUSH_SQL: &str = "UPDATE push_devices SET session_token_hash = $2, session_token_version = $3, session_expires_at = $4, session_jwt_kid = $5, session_issued_at = $6, updated_at = $7, last_seen_at = $7 WHERE session_id = $1 AND refresh_bound = TRUE";

static HASH_SEMAPHORE: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(8)));
static DUMMY_PASSWORD_HASH: LazyLock<String> = LazyLock::new(|| {
    Argon2::default()
        .hash_password(
            b"oarchat-constant-time-dummy-password-never-matches",
            &SaltString::generate(&mut OsRng),
        )
        .expect("dummy argon2 hash")
        .to_string()
});

pub fn dummy_password_hash() -> &'static str {
    DUMMY_PASSWORD_HASH.as_str()
}

#[allow(dead_code)]
#[async_trait]
pub trait AuthProvider: Send + Sync {
    fn id(&self) -> &'static str;
    async fn verify_bearer(&self, state: &AppState, token: &str) -> Res<Uuid>;
}
#[allow(dead_code)]
pub struct JwtSessionAuthProvider;
#[async_trait]
impl AuthProvider for JwtSessionAuthProvider {
    fn id(&self) -> &'static str {
        "jwt"
    }
    async fn verify_bearer(&self, s: &AppState, tok: &str) -> Res<Uuid> {
        require_ws_user(tok, s).await.map(|(uid, _)| uid)
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct Claims {
    sub: String,
    iat: i64,
    exp: i64,
    tv: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    jti: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sid: Option<Uuid>,
}
#[derive(Debug, Clone)]
pub struct IssuedSession {
    pub token: String,
    pub refresh_token: String,
    pub session_id: Uuid,
    pub expires_at: DT,
    pub refresh_expires_at: DT,
    pub evicted_session_ids: Vec<Uuid>,
}
#[derive(Debug, Clone, Default)]
pub struct SessionMetadata {
    pub device_name: String,
    pub platform: String,
    pub user_agent: String,
    pub ip: OptStr,
}
#[derive(Debug, Serialize, Deserialize)]
struct CachedRotationResult {
    token: String,
    refresh_token: String,
    expires_at: DT,
    refresh_expires_at: DT,
}

pub enum RotateSessionOutcome {
    Rotated {
        user_id: Uuid,
        session: IssuedSession,
    },
    GraceWindowConflict {
        #[allow(dead_code)]
        user_id: Uuid,
        #[allow(dead_code)]
        session_id: Uuid,
    },
    IdempotencyWindowExpired {
        #[allow(dead_code)]
        user_id: Uuid,
        #[allow(dead_code)]
        session_id: Uuid,
    },
    ReuseDetected {
        user_id: Uuid,
        session_id: Uuid,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsTokenCheck {
    Valid,
    Expired,
    LoggedOut,
    SessionRevoked,
}
impl WsTokenCheck {
    pub const fn revocation_reason(self) -> Option<&'static str> {
        match self {
            Self::Valid => None,
            Self::Expired => Some("session_expired"),
            Self::LoggedOut => Some("logged_out"),
            Self::SessionRevoked => Some("session_revoked"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthSession {
    pub user_id: Uuid,
    pub token_version: i32,
    pub token_hash: String,
    pub jwt_kid: String,
    pub issued_at: DT,
    pub expires_at: DT,
    pub session_id: Option<Uuid>,
}

async fn run_limited<T: Send + 'static>(
    sem: &Arc<Semaphore>,
    m: &'static str,
    f: impl FnOnce() -> T + Send + 'static,
) -> Res<T> {
    let p = sem.clone().acquire_owned().await.map_err(|_| internal(m))?;
    tokio::task::spawn_blocking(move || {
        let _p = p;
        f()
    })
    .await
    .map_err(|e| ApiError::Internal(e.into()))
}

fwd! {
    fn internal(m: &str) -> ApiError => ApiError::Internal(anyhow::anyhow!("{m}"));
    fn ts_utc(ts: i64, m: &'static str) -> Res<DT> => DateTime::from_timestamp(ts, 0).ok_or_else(|| internal(m));
    fn sub_uid(sub: &str) -> Res<Uuid> => Uuid::parse_str(sub).map_err(|_| ApiError::Unauthorized);
    fn jwt_val(lw: u64) -> Validation => { let mut v = Validation::default(); v.leeway = lw; v };
    fn jwt_dec(t: &str, s: &str, lw: u64) -> JwtRes<TokenData<Claims>> => decode::<Claims>(t, &DecodingKey::from_secret(s.as_bytes()), &jwt_val(lw));
    pub fn token_sha256(tok: &str) -> String => format!("{:x}", Sha256::digest(tok.as_bytes()));
    fn rev_key(h: &str) -> String => format!("revoked:jwt:{h}");
    fn replay_aad(sid: Uuid, ph: &str, ah: &str) -> String => format!("user_session_rotation:{sid}:{ph}:{ah}");
    fn attempt_hash(id: Option<&str>) -> OptStr => id.map(str::trim).filter(|t| !t.is_empty() && t.len() <= MAX_REFRESH_ATTEMPT_ID_BYTES).map(token_sha256);
    fn mk_sess(tok: String, rt: String, sid: Uuid, exp: DT, rexp: DT, ev: Vec<Uuid>) -> IssuedSession => IssuedSession { token: tok, refresh_token: rt, session_id: sid, expires_at: exp, refresh_expires_at: rexp, evicted_session_ids: ev };
    fn rot_ok(uid: Uuid, tok: String, rt: String, sid: Uuid, exp: DT, rexp: DT) -> RotateSessionOutcome => RotateSessionOutcome::Rotated { user_id: uid, session: mk_sess(tok, rt, sid, exp, rexp, Vec::new()) };
    fn rot_exp(uid: Uuid, sid: Uuid) -> RotateSessionOutcome => RotateSessionOutcome::IdempotencyWindowExpired { user_id: uid, session_id: sid };
    fn rot_grace(uid: Uuid, sid: Uuid) -> RotateSessionOutcome => RotateSessionOutcome::GraceWindowConflict { user_id: uid, session_id: sid };
    fn rot_reuse(uid: Uuid, sid: Uuid) -> RotateSessionOutcome => RotateSessionOutcome::ReuseDetected { user_id: uid, session_id: sid };
    pub(crate) fn revocation_ttl_seconds(exp: i64, now: i64) -> u64 => u64::try_from(exp.saturating_add(MAX_JWT_LEEWAY_SECONDS as i64).saturating_sub(now)).unwrap_or(0).max(1);
    pub(crate) fn is_within_rotation_window(ih: &str, ph: Option<&str>, pat: OptDT, now: DT, ws: i64) -> bool => ph == Some(ih) && pat.is_some_and(|r| { let d = now.signed_duration_since(r); d >= Duration::zero() && d <= Duration::seconds(ws) });
    pub(crate) fn is_within_rotation_grace_window(ih: &str, ph: Option<&str>, pat: OptDT, now: DT) -> bool => is_within_rotation_window(ih, ph, pat, now, REFRESH_ROTATION_GRACE_SECONDS);
    fn clean_lbl(raw: &str, max: usize) -> String => raw.trim().chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string();
    fn infer_plat(ua: &str) -> String => { let l = ua.to_ascii_lowercase(); "iphone,ipad,ios:ios|android:android|macintosh,mac os,macos:macos|windows:windows|linux:linux|mozilla/:web".split('|').find_map(|r| { let (ks, p) = r.split_once(':')?; ks.split(',').any(|k| l.contains(k)).then(|| p.to_string()) }).unwrap_or_default() };
    pub fn generate_refresh_token() -> String => { let mut b = [0u8; 32]; rand::rngs::OsRng.fill_bytes(&mut b); format!("oart_{}", URL_SAFE_NO_PAD.encode(b)) };
    pub fn access_token_ttl_seconds(snap: &RuntimeSnapshot) -> i64 => snap.auth.access_token_ttl_minutes.clamp(5, 1440) * 60;
    pub fn normalize_lookup_email(raw: &str) -> OptStr => { let a = raw.trim().to_ascii_lowercase(); if a.is_empty() || a.len() > 254 || a.chars().any(|c| c.is_whitespace() || c.is_control()) { return None; } let (l, d) = a.split_once('@')?; (!l.is_empty() && l.len() <= 64 && !d.is_empty() && !d.contains('@')).then_some(a) };
    pub fn normalize_email(raw: &str) -> OptStr => { let a = normalize_lookup_email(raw)?; let (_, d) = a.split_once('@')?; (d.contains('.') && !d.split('.').any(str::is_empty)).then_some(a) };
    pub fn validate_new_password(pw: &str) -> Res => validate_password_with_policy(pw, 8, false);
    pub fn validate_password_with_policy(pw: &str, min_c: usize, bw: bool) -> Res => { let mc = min_c.clamp(6, 128); if pw.chars().count() < mc { Err(ApiError::bad_request("password_too_short", format!("密码至少 {mc} 位"))) } else if pw.len() > MAX_PASSWORD_BYTES { Err(ApiError::bad_request("password_too_long", "密码长度不能超过 256 字节")) } else if bw && WEAK_PWS.split('|').any(|w| w == pw.trim().to_ascii_lowercase()) { Err(ApiError::bad_request("password_too_weak", "该密码过于简单常见，请更换更安全的密码")) } else { Ok(()) } };
    pub fn hash_password(pw: &str) -> anyhow::Result<String> => Argon2::default().hash_password(pw.as_bytes(), &SaltString::generate(&mut OsRng)).map(|h| h.to_string()).map_err(|e| anyhow::anyhow!("failed to hash password: {e}"));
    pub fn password_needs_rehash(enc: &str) -> bool => {
        let Ok(parsed) = PasswordHash::new(enc) else {
            return true;
        };
        let target = Argon2::default();
        if parsed.algorithm != argon2::Algorithm::Argon2id.ident() {
            return true;
        }
        if parsed.version != Some(argon2::Version::V0x13.into()) {
            return true;
        }
        let Ok(params) = argon2::Params::try_from(&parsed) else {
            return true;
        };
        params.m_cost() < target.params().m_cost()
            || params.t_cost() < target.params().t_cost()
            || params.p_cost() < target.params().p_cost()
    };
    pub fn verify_password(pw: &str, enc: &str) -> bool => {
        if pw.len() > MAX_PASSWORD_BYTES {
            return false;
        }
        match PasswordHash::new(enc) {
            Ok(p) => Argon2::default().verify_password(pw.as_bytes(), &p).is_ok(),
            Err(_) => {
                // Equalize timing for sentinel hashes such as `!oauth`.
                if let Ok(dummy) = PasswordHash::new(dummy_password_hash()) {
                    let _ = Argon2::default().verify_password(pw.as_bytes(), &dummy);
                }
                false
            }
        }
    };
    pub fn issue_token(sec: &str, uid: Uuid, tv: i32) -> Res<String> => issue_token_with_ttl(sec, uid, tv, ACCESS_TOKEN_TTL_SECONDS);
    pub fn issue_token_with_ttl(sec: &str, uid: Uuid, tv: i32, ttl: i64) -> Res<String> => issue_token_with_session_and_ttl(sec, uid, tv, None, ttl).map(|(t, _, _)| t);
    pub fn issue_token_with_session_and_ttl(sec: &str, uid: Uuid, tv: i32, sid: Option<Uuid>, ttl: i64) -> Res<(String, DT, DT)> => { let now = Utc::now().timestamp(); let exp = now + ttl.max(60); let c = Claims { sub: uid.to_string(), iat: now, exp, tv, jti: Some(Uuid::new_v4()), sid }; let tok = encode(&Header::default(), &c, &EncodingKey::from_secret(sec.as_bytes())).map_err(|_| internal("failed to issue token"))?; Ok((tok, ts_utc(now, "invalid token issued timestamp")?, ts_utc(exp, "invalid token expiry timestamp")?)) };
    #[allow(dead_code)]
    pub fn issue_token_for_state(s: &AppState, uid: Uuid, tv: i32) -> Res<String> => { let sn = s.runtime.load(); issue_token_with_ttl(&sn.active_jwt_secret, uid, tv, access_token_ttl_seconds(&sn)) };
    fn issue_for_snap(sn: &RuntimeSnapshot, uid: Uuid, tv: i32, sid: Uuid) -> Res<(String, DT, DT)> => issue_token_with_session_and_ttl(&sn.active_jwt_secret, uid, tv, Some(sid), access_token_ttl_seconds(sn));
    fn prev_kid(sn: &RuntimeSnapshot) -> String => sn.auth.prev_jwt_kid.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| "kid_previous".into());
    pub fn valid_jwt_kids(snap: &RuntimeSnapshot) -> Vec<String> => { let mut kids = vec![snap.auth.active_jwt_kid.clone()]; if snap.previous_jwt_secret.is_some() && snap.auth.prev_jwt_expires_at.is_some_and(|e| Utc::now() < e) { let p = prev_kid(snap); if !kids.contains(&p) { kids.push(p); } } kids };
    fn decode_claims_for_state(s: &AppState, tok: &str) -> JwtRes<TokenData<Claims>> => decode_claims_with_kid(s, tok).map(|(d, _)| d);
    pub fn decode_token_for_state(s: &AppState, tok: &str) -> Res<(Uuid, i32)> => decode_claims_for_state(s, tok).map_err(|_| ApiError::Unauthorized).and_then(|d| Ok((sub_uid(&d.claims.sub)?, d.claims.tv)));
    pub fn decode_token(sec: &str, tok: &str) -> Res<(Uuid, i32)> => jwt_dec(tok, sec, JWT_LEEWAY_SECONDS).map_err(|_| ApiError::Unauthorized).and_then(|d| Ok((sub_uid(&d.claims.sub)?, d.claims.tv)));
    pub(crate) fn bearer_token(h: &HeaderMap) -> OptStr => h.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Bearer ").map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
}

afwd! {
    pub async fn hash_password_limited(pw: &str) -> Res<String> => hash_password_with_semaphore(pw, &HASH_SEMAPHORE).await;
    pub async fn hash_password_for_state(s: &AppState, pw: &str) -> Res<String> => { let sem = s.runtime.load().argon2_semaphore.clone(); hash_password_with_semaphore(pw, &sem).await };
    pub async fn hash_password_with_semaphore(pw: &str, sem: &Arc<Semaphore>) -> Res<String> => { let pw = pw.to_string(); run_limited(sem, "password hash limiter closed", move || hash_password(&pw)).await?.map_err(ApiError::Internal) };
    pub async fn verify_password_limited(pw: &str, enc: &str) -> Res<bool> => verify_password_with_semaphore(pw, enc, &HASH_SEMAPHORE).await;
    pub async fn verify_password_for_state(s: &AppState, pw: &str, enc: &str) -> Res<bool> => { let sem = s.runtime.load().argon2_semaphore.clone(); verify_password_with_semaphore(pw, enc, &sem).await };
    pub async fn verify_password_with_semaphore(pw: &str, enc: &str, sem: &Arc<Semaphore>) -> Res<bool> => { if pw.len() > MAX_PASSWORD_BYTES { return Ok(false); } let (pw, enc) = (pw.to_string(), enc.to_string()); run_limited(sem, "password verify limiter closed", move || verify_password(&pw, &enc)).await };
    async fn lookup_by_refresh_hash(p: &Pool, h: &str) -> Res<Option<(Uuid, Uuid)>> => Ok(qas_opt!(p, LOOKUP_RT_SQL, h)?);
    async fn revoke_one_in_tx(tx: &mut Tx<'_>, sid: Uuid) -> Res => { qexec!(&mut **tx, REV_ONE_SQL, sid)?; qexec!(&mut **tx, DEL_PUSH_SID, sid)?; Ok(()) };
    async fn sync_push(tx: &mut Tx<'_>, sid: Uuid, t: (i32, DT, DT, DT), tok: &str, kid: &str) -> Res => { qexec!(&mut **tx, SYNC_PUSH_SQL, sid, token_sha256(tok), t.0, t.1, kid, t.2, t.3)?; Ok(()) };
    pub async fn revoke_token(s: &AppState, tok: &str) -> Res<OptStr> => Ok(revoke_token_with_session(s, tok).await?.map(|(h, _)| h));
    pub async fn revoke_all_user_sessions_in_tx(tx: &mut Tx<'_>, uid: Uuid) -> Res => { qexec!(&mut **tx, REV_ALL_SQL, uid)?; qexec!(&mut **tx, "DELETE FROM push_devices WHERE user_id = $1", uid)?; Ok(()) };
    pub async fn revoke_user_session(s: &AppState, uid: Uuid, sid: Uuid) -> Res<bool> => { let mut tx = s.db.begin().await?; if qexec!(&mut *tx, REV_USER_SQL, sid, uid)?.rows_affected() == 0 { return Ok(false); } qexec!(&mut *tx, DEL_PUSH_SID, sid)?; tx.commit().await?; Ok(true) };
    pub async fn revoke_other_user_sessions(s: &AppState, uid: Uuid, cur: Uuid) -> Res<Vec<Uuid>> => { let mut tx = s.db.begin().await?; let ids: Vec<Uuid> = qsc_all!(&mut *tx, REV_OTH_SQL, uid, cur)?; if !ids.is_empty() { qexec!(&mut *tx, DEL_PUSH_SIDS, &ids)?; } tx.commit().await?; Ok(ids) };
    pub async fn list_active_sessions(p: &Pool, uid: Uuid, cur: Option<Uuid>) -> Res<Vec<UserSessionDto>> => Ok((qas_all!(p, LIST_SESS_SQL, uid, cur)? as Vec<SessRow>).into_iter().map(|r| UserSessionDto { id: r.0, device_name: r.1, platform: r.2, last_ip: r.3, created_at: r.4, last_used_at: r.5, expires_at: r.6, current: cur == Some(r.0) }).collect());
    pub async fn revalidate_ws_token(s: &AppState, tok: &str) -> Res<WsTokenCheck> => { if is_token_revoked(s, tok).await? { return Ok(WsTokenCheck::LoggedOut); } let Ok(d) = decode_claims_for_state(s, tok) else { return Ok(WsTokenCheck::Expired) }; let Ok(uid) = Uuid::parse_str(&d.claims.sub) else { return Ok(WsTokenCheck::Expired) }; match check_user_session(&s.db, uid, d.claims.tv, d.claims.sid).await { Ok(()) => Ok(WsTokenCheck::Valid), Err(ApiError::Unauthorized) => Ok(WsTokenCheck::SessionRevoked), Err(e) => Err(e) } };
    pub async fn authenticated_user_id_for_state(s: &AppState, tok: &str) -> Res<Uuid> => { let d = decode_claims_for_state(s, tok).map_err(|_| ApiError::Unauthorized)?; let u = sub_uid(&d.claims.sub)?; check_user_session(&s.db, u, d.claims.tv, d.claims.sid).await?; Ok(u) };
    pub async fn authenticated_user_id(p: &Pool, sec: &str, tok: &str) -> Res<Uuid> => { let (u, tv) = decode_token(sec, tok)?; check_user_session(p, u, tv, None).await?; Ok(u) };
    async fn verify_full(s: &AppState, tok: &str) -> Res<(Uuid, Claims, String)> => { let (d, kid) = decode_claims_with_kid(s, tok).map_err(|_| ApiError::Unauthorized)?; let u = sub_uid(&d.claims.sub)?; if is_token_revoked(s, tok).await? { return Err(ApiError::Unauthorized); } check_user_session(&s.db, u, d.claims.tv, d.claims.sid).await?; Ok((u, d.claims, kid)) };
    pub async fn require_user(h: &HeaderMap, s: &AppState) -> Res<Uuid> => require_ws_session(&bearer_token(h).ok_or(ApiError::Unauthorized)?, s).await.map(|(u, _, _)| u);
    pub async fn require_session(h: &HeaderMap, s: &AppState) -> Res<AuthSession> => { let tok = bearer_token(h).ok_or(ApiError::Unauthorized)?; let (uid, c, kid) = verify_full(s, &tok).await?; let iat = DateTime::from_timestamp(c.iat, 0).ok_or(ApiError::Unauthorized)?; let exp = DateTime::from_timestamp(c.exp, 0).ok_or(ApiError::Unauthorized)?; Ok(AuthSession { user_id: uid, token_version: c.tv, token_hash: token_sha256(&tok), jwt_kid: kid, issued_at: iat, expires_at: exp, session_id: c.sid }) };
    pub async fn require_ws_session(tok: &str, s: &AppState) -> Res<(Uuid, i32, Option<Uuid>)> => verify_full(s, tok).await.map(|(u, c, _)| (u, c.tv, c.sid));
    pub async fn require_ws_user(tok: &str, s: &AppState) -> Res<(Uuid, i32)> => require_ws_session(tok, s).await.map(|(u, tv, _)| (u, tv));
}

fn infer_dev(ua: &str, plat: &str) -> String {
    let l = ua.to_ascii_lowercase();
    let br = [
        ("edg/", "Edge"),
        ("crios/", "Chrome"),
        ("chrome/", "Chrome"),
        ("firefox/", "Firefox"),
    ]
    .into_iter()
    .find_map(|(k, b)| l.contains(k).then_some(b))
    .or_else(|| (l.contains("safari/") && !l.contains("chrome/")).then_some("Safari"));
    let os = match plat {
        "ios" => "iOS",
        "android" => "Android",
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        "web" => "Web",
        _ => "",
    };
    match (br, os) {
        (Some(b), o) if !o.is_empty() => format!("{b} · {o}"),
        (Some(b), _) => b.into(),
        (None, o) if !o.is_empty() => format!("OarChat · {o}"),
        _ => String::new(),
    }
}

pub fn session_metadata_from_request(
    h: &HeaderMap,
    dev_in: Option<&str>,
    plat_in: Option<&str>,
    ip: OptStr,
) -> SessionMetadata {
    let ua = h
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .map(|v| clean_lbl(v, 256))
        .unwrap_or_default();
    let mut plat = plat_in
        .map(|v| clean_lbl(v, 32).to_ascii_lowercase())
        .unwrap_or_default();
    if plat.is_empty() && !ua.is_empty() {
        plat = infer_plat(&ua);
    }
    let mut dev = dev_in.map(|v| clean_lbl(v, 128)).unwrap_or_default();
    if dev.is_empty() && !ua.is_empty() {
        dev = infer_dev(&ua, &plat);
    }
    SessionMetadata {
        device_name: dev,
        platform: plat,
        user_agent: ua,
        ip: ip.map(|v| clean_lbl(&v, 64)),
    }
}

pub async fn revoke_token_with_session(
    s: &AppState,
    tok: &str,
) -> Res<Option<(String, Option<Uuid>)>> {
    let Ok(d) = decode_claims_for_state(s, tok) else {
        return Ok(None);
    };
    let (h, sid) = (token_sha256(tok), d.claims.sid);
    let exp = ts_utc(
        d.claims
            .exp
            .saturating_add(MAX_JWT_LEEWAY_SECONDS as i64 + 1),
        "invalid session expiration",
    )?;
    let mut tx = s.db.begin().await?;
    let lk = "SELECT pg_advisory_xact_lock(hashtext($1), $2)";
    qexec!(&mut *tx, lk, &h, PUSH_SESSION_LOCK_NAMESPACE)?;
    let clr = "DELETE FROM session_revocations WHERE expires_at <= now()";
    qexec!(&mut *tx, clr)?;
    let ins = "INSERT INTO session_revocations (token_hash, expires_at) VALUES ($1, $2) ON CONFLICT (token_hash) DO NOTHING";
    qexec!(&mut *tx, ins, &h, exp)?;
    if let Some(id) = sid {
        revoke_one_in_tx(&mut tx, id).await?;
    }
    let dp = "DELETE FROM push_devices WHERE session_token_hash = $1";
    qexec!(&mut *tx, dp, &h)?;
    tx.commit().await?;
    if let Some(mut r) = s.redis.clone() {
        let ttl = revocation_ttl_seconds(d.claims.exp, Utc::now().timestamp());
        if let Err(error) = r.set_ex::<_, _, ()>(rev_key(&h), 1u8, ttl).await {
            tracing::warn!(?error, "failed to cache token revocation in redis");
        }
    }
    Ok(Some((h, sid)))
}

pub async fn revoke_session_by_refresh_token(
    s: &AppState,
    raw: &str,
    exp_uid: Option<Uuid>,
) -> Res<Option<(Uuid, Uuid)>> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 256 {
        return Ok(None);
    }
    let Some((uid, sid)) = lookup_by_refresh_hash(&s.db, &token_sha256(t)).await? else {
        return Ok(None);
    };
    if exp_uid.is_some_and(|e| e != uid) {
        return Ok(None);
    }
    let mut tx = s.db.begin().await?;
    let ul = "SELECT id FROM users WHERE id = $1 FOR UPDATE";
    let _: Option<(Uuid,)> = qas_opt!(&mut *tx, ul, uid)?;
    let upd = "UPDATE user_sessions SET revoked_at = now(), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL WHERE id = $1 AND user_id = $2 AND revoked_at IS NULL RETURNING id, user_id";
    let Some((sid, uid)): Option<(Uuid, Uuid)> = qas_opt!(&mut *tx, upd, sid, uid)? else {
        tx.rollback().await?;
        return Ok(None);
    };
    qexec!(&mut *tx, DEL_PUSH_SID, sid)?;
    tx.commit().await?;
    Ok(Some((uid, sid)))
}

pub async fn purge_expired_sessions(p: &Pool) -> Res<u64> {
    let mut tx = p.begin().await?;
    for s in [
        "DELETE FROM session_revocations WHERE expires_at <= now()",
        "DELETE FROM user_session_rotated_tokens WHERE expires_at <= now()",
        "UPDATE user_sessions SET previous_rotation_result_enc = NULL WHERE previous_rotation_result_enc IS NOT NULL AND (previous_rotated_at IS NULL OR previous_rotated_at <= now() - interval '24 hours')",
    ] {
        qexec!(&mut *tx, s)?;
    }
    let del = "DELETE FROM user_sessions WHERE expires_at <= now() - interval '7 days' OR (revoked_at IS NOT NULL AND revoked_at <= now() - interval '7 days')";
    let n = qexec!(&mut *tx, del)?.rows_affected();
    tx.commit().await?;
    Ok(n)
}

pub async fn is_token_revoked(s: &AppState, tok: &str) -> Res<bool> {
    let h = token_sha256(tok);
    if let Some(mut r) = s.redis.clone() {
        match r.exists::<_, bool>(rev_key(&h)).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(error) => tracing::warn!(
                ?error,
                "redis revocation check failed; falling back to postgres"
            ),
        }
    }
    let sql = "SELECT EXISTS (SELECT 1 FROM session_revocations WHERE token_hash = $1 AND expires_at > now())";
    Ok(qsc!(&s.db, sql, h)?)
}

#[allow(clippy::too_many_arguments)]
pub async fn create_session_in_tx(
    tx: &mut Tx<'_>,
    sec: &str,
    uid: Uuid,
    tv: i32,
    attl: i64,
    rdays: i64,
    sliding: bool,
    m: &SessionMetadata,
) -> Res<IssuedSession> {
    let (sid, rt, now) = (Uuid::new_v4(), generate_refresh_token(), Utc::now());
    let rexp = now + Duration::days(rdays.clamp(1, 365));
    let (aexp, rth, ip) = (
        (!sliding).then_some(rexp),
        token_sha256(&rt),
        m.ip.as_deref(),
    );
    let (dn, pl, ua) = (&m.device_name, &m.platform, &m.user_agent);
    let ins = "INSERT INTO user_sessions (id, user_id, token_version, refresh_token_hash, device_name, platform, user_agent, last_ip, created_at, last_used_at, expires_at, absolute_expires_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $9, $10, $11)";
    qexec!(
        &mut **tx, ins, sid, uid, tv, rth, dn, pl, ua, ip, now, rexp, aexp
    )?;
    let ev_s = "WITH overflow AS (SELECT id FROM user_sessions WHERE user_id = $1 AND revoked_at IS NULL ORDER BY (token_version = $3 AND expires_at > $4 AND (absolute_expires_at IS NULL OR absolute_expires_at > $4)) DESC, last_used_at DESC, created_at DESC, id DESC OFFSET $2), locked AS (SELECT s.id FROM user_sessions s JOIN overflow o ON o.id = s.id ORDER BY s.id FOR UPDATE) UPDATE user_sessions s SET revoked_at = COALESCE(s.revoked_at, now()), previous_rotation_attempt_hash = NULL, previous_rotation_result_enc = NULL FROM locked WHERE s.id = locked.id RETURNING s.id";
    let cap = MAX_ACTIVE_SESSIONS_PER_USER;
    let ev: Vec<Uuid> = qsc_all!(&mut **tx, ev_s, uid, cap, tv, now)?;
    if !ev.is_empty() {
        qexec!(&mut **tx, DEL_PUSH_SIDS, &ev)?;
    }
    let (tok, _, exp) = issue_token_with_session_and_ttl(sec, uid, tv, Some(sid), attl)?;
    Ok(mk_sess(tok, rt, sid, exp, rexp, ev))
}

pub async fn publish_evicted_sessions(s: &AppState, uid: Uuid, ids: &[Uuid]) {
    for &sid in ids {
        let ev = serde_json::json!({ "type": "session.revoked", "target_user_id": uid, "session_id": sid.to_string(), "reason": "session_limit_exceeded" });
        if let Some(mut r) = s.redis.clone()
            && let Err(error) = crate::realtime::publish(&mut r, &ev).await
        {
            tracing::warn!(?error, "redis publish failed; delivering to local hub");
            let _ = s.hub.send(ev);
        } else if s.redis.is_none() {
            let _ = s.hub.send(ev);
        }
    }
}

pub async fn create_session_for_state(
    s: &AppState,
    uid: Uuid,
    tv: i32,
    m: &SessionMetadata,
) -> Res<IssuedSession> {
    let snap = s.runtime.load();
    let mut tx = s.db.begin().await?;
    let ul = "SELECT token_version, deactivated_at FROM users WHERE id = $1 FOR UPDATE";
    let row: Option<(i32, OptDT)> = qas_opt!(&mut *tx, ul, uid)?;
    if !matches!(row, Some((utv, None)) if utv == tv) {
        return Err(ApiError::Unauthorized);
    }
    let (sec, attl) = (&snap.active_jwt_secret, access_token_ttl_seconds(&snap));
    let (days, sl) = (
        snap.auth.refresh_token_ttl_days,
        snap.auth.refresh_token_sliding,
    );
    let issued = create_session_in_tx(&mut tx, sec, uid, tv, attl, days, sl, m).await?;
    tx.commit().await?;
    publish_evicted_sessions(s, uid, &issued.evicted_session_ids).await;
    Ok(issued)
}

async fn handle_reused_refresh(
    mut tx: Tx<'_>,
    s: &AppState,
    uid: Uuid,
    ur: Option<(i32, OptDT)>,
    in_h: &str,
    in_att: Option<&str>,
    now: DT,
) -> Res<RotateSessionOutcome> {
    type R = (
        Uuid,
        i32,
        DT,
        OptDT,
        OptDT,
        OptStr,
        OptDT,
        OptStr,
        Option<Vec<u8>>,
    );
    let sql = "SELECT r.session_id, s.token_version, s.expires_at, s.absolute_expires_at, s.revoked_at, s.previous_refresh_token_hash, s.previous_rotated_at, s.previous_rotation_attempt_hash, s.previous_rotation_result_enc FROM user_session_rotated_tokens r JOIN user_sessions s ON s.id = r.session_id WHERE r.token_hash = $1 AND s.user_id = $2 FOR UPDATE OF s";
    let Some((sid, stv, sexp, aexp, rev, ph, pat, patt, penc)): Option<R> =
        qas_opt!(&mut *tx, sql, in_h, uid)?
    else {
        return Err(ApiError::Unauthorized);
    };
    let alive = rev.is_none()
        && sexp > now
        && aexp.is_none_or(|a| a > now)
        && matches!(ur, Some((tv, None)) if tv == stv);
    if alive {
        if in_att.is_some()
            && in_att == patt.as_deref()
            && ph.as_deref() == Some(in_h)
            && pat.is_some_and(|r| now >= r)
        {
            let ttl_s = REFRESH_IDEMPOTENCY_TTL_SECONDS;
            if let (Some(ah), Some(blob)) = (in_att, penc.as_deref())
                && is_within_rotation_window(in_h, ph.as_deref(), pat, now, ttl_s)
                && let Ok(plain) = s
                    .config_crypto
                    .decrypt_text(&replay_aad(sid, in_h, ah), blob)
                && let Ok(c) = serde_json::from_str::<CachedRotationResult>(&plain)
            {
                if c.expires_at > now + Duration::seconds(30)
                    && decode_claims_for_state(s, &c.token).is_ok()
                {
                    tx.rollback().await?;
                    let (tok, rt, ce, cre) =
                        (c.token, c.refresh_token, c.expires_at, c.refresh_expires_at);
                    return Ok(rot_ok(uid, tok, rt, sid, ce, cre));
                }
                let snap = s.runtime.load();
                let (tok, iat, exp) = issue_for_snap(&snap, uid, stv, sid)?;
                let (kid, cre) = (&snap.auth.active_jwt_kid, c.refresh_expires_at);
                sync_push(&mut tx, sid, (stv, cre, iat, now), &tok, kid).await?;
                tx.commit().await?;
                return Ok(rot_ok(uid, tok, c.refresh_token, sid, exp, cre));
            }
            if penc.is_some() {
                let clr =
                    "UPDATE user_sessions SET previous_rotation_result_enc = NULL WHERE id = $1";
                qexec!(&mut *tx, clr, sid)?;
                tx.commit().await?;
            } else {
                tx.rollback().await?;
            }
            return Ok(rot_exp(uid, sid));
        }
        if is_within_rotation_grace_window(in_h, ph.as_deref(), pat, now) {
            tx.rollback().await?;
            return Ok(rot_grace(uid, sid));
        }
    }
    revoke_one_in_tx(&mut tx, sid).await?;
    tx.commit().await?;
    Ok(rot_reuse(uid, sid))
}

pub async fn rotate_refresh_session(
    s: &AppState,
    raw: &str,
    att_id: Option<&str>,
    m: &SessionMetadata,
) -> Res<RotateSessionOutcome> {
    let t = raw.trim();
    if t.is_empty() || t.len() > 256 {
        return Err(ApiError::Unauthorized);
    }
    let (in_h, in_att, now) = (token_sha256(t), attempt_hash(att_id), Utc::now());
    let Some((uid, _)) = lookup_by_refresh_hash(&s.db, &in_h).await? else {
        return Err(ApiError::Unauthorized);
    };
    let mut tx = s.db.begin().await?;
    let us = "SELECT token_version, COALESCE(deactivated_at, platform_deactivated_at) FROM users WHERE id = $1 FOR SHARE";
    let ur: Option<(i32, OptDT)> = qas_opt!(&mut *tx, us, uid)?;
    type Cur = (Uuid, i32, DT, OptDT, OptDT);
    let sel = "SELECT id, token_version, expires_at, absolute_expires_at, revoked_at FROM user_sessions WHERE refresh_token_hash = $1 AND user_id = $2 FOR UPDATE";
    let Some((sid, stv, sexp, aexp, rev)): Option<Cur> = qas_opt!(&mut *tx, sel, &in_h, uid)?
    else {
        return handle_reused_refresh(tx, s, uid, ur, &in_h, in_att.as_deref(), now).await;
    };
    if rev.is_some() || sexp <= now || aexp.is_some_and(|a| a <= now) {
        return Err(ApiError::Unauthorized);
    }
    let Some((utv, None)) = ur.filter(|(tv, d)| d.is_none() && *tv == stv) else {
        revoke_one_in_tx(&mut tx, sid).await?;
        tx.commit().await?;
        return Err(ApiError::Unauthorized);
    };
    let (snap, nrt) = (s.runtime.load(), generate_refresh_token());
    let nrh = token_sha256(&nrt);
    let rexp = if snap.auth.refresh_token_sliding {
        let cand = now + Duration::days(snap.auth.refresh_token_ttl_days.clamp(1, 365));
        aexp.filter(|&a| a < cand).unwrap_or(cand)
    } else {
        sexp
    };
    let (ntok, iat, exp) = issue_for_snap(&snap, uid, utv, sid)?;
    let enc = if let Some(ref ah) = in_att {
        let c = CachedRotationResult {
            token: ntok.clone(),
            refresh_token: nrt.clone(),
            expires_at: exp,
            refresh_expires_at: rexp,
        };
        let plain = serde_json::to_string(&c).map_err(|e| ApiError::Internal(e.into()))?;
        Some(
            s.config_crypto
                .encrypt_text(&replay_aad(sid, &in_h, ah), &plain)
                .map_err(ApiError::Internal)?,
        )
    } else {
        None
    };
    let ins = "INSERT INTO user_session_rotated_tokens (token_hash, session_id, rotated_at, expires_at) VALUES ($1, $2, $3, $4) ON CONFLICT (token_hash) DO NOTHING";
    qexec!(&mut *tx, ins, &in_h, sid, now, rexp)?;
    let upd = "UPDATE user_sessions SET refresh_token_hash = $2, previous_refresh_token_hash = $3, previous_rotated_at = $4, previous_rotation_attempt_hash = $10, previous_rotation_result_enc = $11, last_used_at = $4, last_ip = COALESCE($5, last_ip), user_agent = CASE WHEN $6 <> '' THEN $6 ELSE user_agent END, device_name = CASE WHEN $7 <> '' THEN $7 ELSE device_name END, platform = CASE WHEN $8 <> '' THEN $8 ELSE platform END, expires_at = $9 WHERE id = $1";
    let (ip, ua, dn, pl) = (m.ip.as_deref(), &m.user_agent, &m.device_name, &m.platform);
    let (att, blob, kid) = (in_att.as_deref(), enc.as_deref(), &snap.auth.active_jwt_kid);
    qexec!(
        &mut *tx, upd, sid, &nrh, &in_h, now, ip, ua, dn, pl, rexp, att, blob
    )?;
    sync_push(&mut tx, sid, (utv, rexp, iat, now), &ntok, kid).await?;
    tx.commit().await?;
    Ok(rot_ok(uid, ntok, nrt, sid, exp, rexp))
}

fn decode_claims_with_kid(s: &AppState, tok: &str) -> JwtRes<(TokenData<Claims>, String)> {
    let snap = s.runtime.load();
    let lw = snap.auth.jwt_leeway_secs.min(MAX_JWT_LEEWAY_SECONDS);
    let pri = jwt_dec(tok, &snap.active_jwt_secret, lw);
    if let Ok(d) = pri {
        return Ok((d, snap.auth.active_jwt_kid.clone()));
    }
    if let Some(ref prev) = snap.previous_jwt_secret
        && snap
            .auth
            .prev_jwt_expires_at
            .is_some_and(|e| Utc::now() < e)
        && let Ok(d) = jwt_dec(tok, prev, lw)
    {
        return Ok((d, prev_kid(&snap)));
    }
    Err(pri.unwrap_err())
}

async fn check_user_session(p: &Pool, uid: Uuid, tv: i32, sid: Option<Uuid>) -> Res {
    if let Some(id) = sid {
        type R = (i32, OptDT, Option<Uuid>, Option<i32>, OptDT, OptDT, OptDT);
        let sql = "SELECT u.token_version, COALESCE(u.deactivated_at, u.platform_deactivated_at), s.id, s.token_version, s.expires_at, s.absolute_expires_at, s.revoked_at FROM users u LEFT JOIN user_sessions s ON s.id = $2 AND s.user_id = u.id WHERE u.id = $1";
        let now = Utc::now();
        if let Some((utv, None, Some(_), Some(stv), Some(exp), aexp, None)) =
            qas_opt!(p, sql, uid, id)? as Option<R>
            && utv == tv
            && stv == tv
            && exp > now
            && aexp.is_none_or(|a| a > now)
        {
            return Ok(());
        }
        Err(ApiError::Unauthorized)
    } else {
        let s = "SELECT token_version, COALESCE(deactivated_at, platform_deactivated_at) FROM users WHERE id = $1";
        let r: Option<(i32, OptDT)> = qas_opt!(p, s, uid)?;
        matches!(r, Some((v, None)) if v == tv)
            .then_some(())
            .ok_or(ApiError::Unauthorized)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocation_ttl_covers_jwt_validation_leeway() {
        assert_eq!(revocation_ttl_seconds(1_000, 1_000), MAX_JWT_LEEWAY_SECONDS);
        assert_eq!(revocation_ttl_seconds(1_000, 1_299), 1);
        assert_eq!(revocation_ttl_seconds(1_000, 2_000), 1);
        assert_eq!(
            revocation_ttl_seconds(1_100, 1_000),
            100 + MAX_JWT_LEEWAY_SECONDS
        );
    }

    #[tokio::test]
    async fn hash_and_verify_limited_release_owned_permits_cleanly() {
        let semaphore = Arc::new(Semaphore::new(2));
        assert_eq!(semaphore.available_permits(), 2);
        let encoded = hash_password_with_semaphore("correct-horse-battery", &semaphore)
            .await
            .unwrap();
        assert_eq!(semaphore.available_permits(), 2);
        assert!(
            verify_password_with_semaphore("correct-horse-battery", &encoded, &semaphore)
                .await
                .unwrap()
        );
        assert!(
            !verify_password_with_semaphore("wrong-password", &encoded, &semaphore)
                .await
                .unwrap()
        );
        assert_eq!(semaphore.available_permits(), 2);
    }

    #[test]
    fn rotation_grace_window_matches_only_immediately_previous_token_within_window() {
        let now = Utc::now();
        let prev = "hash-rt-1";
        let older = "hash-rt-0";
        assert!(is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now),
            now,
        ));
        assert!(is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now - Duration::seconds(REFRESH_ROTATION_GRACE_SECONDS - 1)),
            now,
        ));
        assert!(is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now - Duration::seconds(REFRESH_ROTATION_GRACE_SECONDS)),
            now,
        ));
        assert!(!is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now - Duration::seconds(REFRESH_ROTATION_GRACE_SECONDS + 1)),
            now,
        ));
        // Future timestamps (clock skew / NTP step-back) MUST be rejected.
        assert!(!is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now + Duration::seconds(1)),
            now,
        ));
        assert!(!is_within_rotation_grace_window(
            prev,
            Some(prev),
            Some(now + Duration::seconds(60)),
            now,
        ));
        assert!(!is_within_rotation_window(
            prev,
            Some(prev),
            Some(now + Duration::seconds(1)),
            now,
            REFRESH_IDEMPOTENCY_TTL_SECONDS,
        ));
        assert!(is_within_rotation_window(
            prev,
            Some(prev),
            Some(now - Duration::seconds(REFRESH_IDEMPOTENCY_TTL_SECONDS)),
            now,
            REFRESH_IDEMPOTENCY_TTL_SECONDS,
        ));
        assert!(!is_within_rotation_window(
            prev,
            Some(prev),
            Some(now - Duration::seconds(REFRESH_IDEMPOTENCY_TTL_SECONDS + 1)),
            now,
            REFRESH_IDEMPOTENCY_TTL_SECONDS,
        ));
        assert!(!is_within_rotation_grace_window(
            older,
            Some(prev),
            Some(now - Duration::seconds(1)),
            now,
        ));
        assert!(!is_within_rotation_grace_window(prev, None, Some(now), now));
        assert!(!is_within_rotation_grace_window(
            prev,
            Some(prev),
            None,
            now
        ));
    }

    #[test]
    fn ws_token_check_distinguishes_jwt_expiry_from_session_revocation() {
        assert_eq!(WsTokenCheck::Valid.revocation_reason(), None);
        assert_eq!(
            WsTokenCheck::Expired.revocation_reason(),
            Some("session_expired")
        );
        assert_eq!(
            WsTokenCheck::LoggedOut.revocation_reason(),
            Some("logged_out")
        );
        assert_eq!(
            WsTokenCheck::SessionRevoked.revocation_reason(),
            Some("session_revoked")
        );
    }
}
