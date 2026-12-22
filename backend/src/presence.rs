use crate::{error::ApiResult, state::AppState};
use chrono::{DateTime, Utc};
use redis::aio::ConnectionManager;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use uuid::Uuid;

type DT = DateTime<Utc>;
type Conn = ConnectionManager;
type Res<T> = ApiResult<T>;
const TTL_SECS: i64 = 60;
const LAST_SEEN_TTL: i64 = 60 * 60 * 24 * 30;

macro_rules! rcmd { ($r:expr, $c:literal $(, $a:expr)*) => { redis::cmd($c)$(.arg($a))*.query_async($r).await }; }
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

#[derive(Default)]
pub struct InMemoryPresence {
    inner: Mutex<PresenceTables>,
}
#[derive(Default)]
struct PresenceTables {
    connections: HashMap<Uuid, HashMap<Uuid, Instant>>,
    last_seen: HashMap<Uuid, DT>,
}
impl PresenceTables {
    fn prune(&mut self, uid: Uuid, now: Instant, rm: Option<Uuid>) -> usize {
        let Some(c) = self.connections.get_mut(&uid) else {
            return 0;
        };
        if let Some(cid) = rm {
            c.remove(&cid);
        }
        c.retain(|_, exp| *exp > now);
        let len = c.len();
        if len == 0 {
            self.connections.remove(&uid);
        }
        len
    }
}
impl InMemoryPresence {
    fn lock(&self) -> MutexGuard<'_, PresenceTables> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }
    pub fn mark_online(&self, uid: Uuid, cid: Uuid) -> DT {
        self.mark_online_with_ttl(uid, cid, TTL_SECS)
    }
    pub fn mark_online_with_ttl(&self, uid: Uuid, cid: Uuid, ttl_s: i64) -> DT {
        let (now_u, now_i, ttl) = (
            Utc::now(),
            Instant::now(),
            u64::try_from(ttl_s.clamp(5, 3600)).unwrap_or(60),
        );
        let mut g = self.lock();
        let c = g.connections.entry(uid).or_default();
        c.retain(|_, exp| *exp > now_i);
        c.insert(cid, now_i + Duration::from_secs(ttl));
        g.last_seen.insert(uid, now_u);
        now_u
    }
    pub fn mark_offline(&self, uid: Uuid, cid: Uuid) -> bool {
        let mut g = self.lock();
        let rem = g.prune(uid, Instant::now(), Some(cid));
        if rem == 0 {
            g.last_seen.insert(uid, Utc::now());
        }
        rem > 0
    }
    pub fn is_online(&self, uid: Uuid) -> bool {
        self.lock().prune(uid, Instant::now(), None) > 0
    }
    pub fn last_seen(&self, uid: Uuid) -> Option<DT> {
        self.lock().last_seen.get(&uid).copied()
    }
    pub fn are_online_batch(&self, ids: &[Uuid]) -> HashMap<Uuid, bool> {
        let (now, mut g) = (Instant::now(), self.lock());
        dedup(ids)
            .into_iter()
            .map(|id| (id, g.prune(id, now, None) > 0))
            .collect()
    }
    pub fn last_seen_batch(&self, ids: &[Uuid]) -> HashMap<Uuid, Option<DT>> {
        let g = self.lock();
        dedup(ids)
            .into_iter()
            .map(|id| (id, g.last_seen.get(&id).copied()))
            .collect()
    }
}

macro_rules! state_fn {
    ($($fn_s:ident => $fn_r:ident($($p:ident : $t:ty),*) -> $ret:ty;)+) => {
        $(pub async fn $fn_s(s: &AppState, $($p: $t),*) -> Res<$ret> {
            match s.redis.clone() { Some(mut r) => $fn_r(&mut r, $($p),*).await, None => Ok(s.memory.presence.$fn_r($($p),*)) }
        })+
    };
}
state_fn! {
    mark_offline_state => mark_offline(uid: Uuid, cid: Uuid) -> bool;
    is_online_state => is_online(uid: Uuid) -> bool;
    last_seen_state => last_seen(uid: Uuid) -> Option<DT>;
    are_online_batch_state => are_online_batch(ids: &[Uuid]) -> HashMap<Uuid, bool>;
    last_seen_batch_state => last_seen_batch(ids: &[Uuid]) -> HashMap<Uuid, Option<DT>>;
}

fwd! {
    fn p_key(uid: Uuid) -> String => format!("presence:conns:{uid}");
    fn ls_key(uid: Uuid) -> String => format!("presence:last_seen:{uid}");
    fn now_score() -> f64 => Utc::now().timestamp() as f64;
    fn parse_ts(raw: Option<String>) -> Option<DT> => DateTime::parse_from_rfc3339(&raw?).ok().map(|d| d.with_timezone(&Utc));
    fn dedup(ids: &[Uuid]) -> Vec<Uuid> => { let mut s = HashSet::with_capacity(ids.len()); ids.iter().copied().filter(|&id| s.insert(id)).collect() };
}
afwd! {
    pub async fn mark_online_state(s: &AppState, uid: Uuid, cid: Uuid) -> Res<DT> => { let ttl = s.runtime.load().messaging.presence_ttl_secs.clamp(15, 600); match s.redis.clone() { Some(mut r) => mark_online_with_ttl(&mut r, uid, cid, ttl).await, None => Ok(s.memory.presence.mark_online_with_ttl(uid, cid, ttl)) } };
    pub async fn mark_online(r: &mut Conn, uid: Uuid, cid: Uuid) -> Res<DT> => mark_online_with_ttl(r, uid, cid, TTL_SECS).await;
    async fn online_conns(r: &mut Conn, uid: Uuid) -> Res<i64> => { let k = p_key(uid); let (): () = rcmd!(r, "ZREMRANGEBYSCORE", &k, "-inf", now_score())?; Ok(rcmd!(r, "ZCARD", &k)?) };
    pub async fn is_online(r: &mut Conn, uid: Uuid) -> Res<bool> => Ok(online_conns(r, uid).await? > 0);
    pub async fn last_seen(r: &mut Conn, uid: Uuid) -> Res<Option<DT>> => Ok(parse_ts(rcmd!(r, "GET", ls_key(uid))?));
    pub async fn are_online_batch(r: &mut Conn, ids: &[Uuid]) -> Res<HashMap<Uuid, bool>> => { let u = dedup(ids); if u.is_empty() { return Ok(HashMap::new()); } let (now, mut pipe) = (now_score(), redis::pipe()); for &id in &u { let k = p_key(id); pipe.cmd("ZREMRANGEBYSCORE").arg(&k).arg("-inf").arg(now).ignore().cmd("ZCARD").arg(&k); } let cs: Vec<i64> = pipe.query_async(r).await?; Ok(u.into_iter().zip(cs).map(|(id, c)| (id, c > 0)).collect()) };
    pub async fn last_seen_batch(r: &mut Conn, ids: &[Uuid]) -> Res<HashMap<Uuid, Option<DT>>> => { let u = dedup(ids); if u.is_empty() { return Ok(HashMap::new()); } let mut pipe = redis::pipe(); for &id in &u { pipe.cmd("GET").arg(ls_key(id)); } let vs: Vec<Option<String>> = pipe.query_async(r).await?; Ok(u.into_iter().zip(vs).map(|(id, v)| (id, parse_ts(v))).collect()) };
}

pub async fn mark_online_with_ttl(r: &mut Conn, uid: Uuid, cid: Uuid, ttl_s: i64) -> Res<DT> {
    let (ttl, now, k) = (ttl_s.clamp(5, 3600), Utc::now(), p_key(uid));
    let (sc, cs, lsk, ts) = (
        now_score() + ttl as f64,
        cid.to_string(),
        ls_key(uid),
        now.to_rfc3339(),
    );
    let (): () = rcmd!(r, "ZADD", &k, sc, cs)?;
    let (): () = rcmd!(r, "EXPIRE", &k, ttl * 2)?;
    let (): () = rcmd!(r, "SETEX", lsk, LAST_SEEN_TTL, ts)?;
    Ok(now)
}
pub async fn mark_offline(r: &mut Conn, uid: Uuid, cid: Uuid) -> Res<bool> {
    let (pk, cs) = (p_key(uid), cid.to_string());
    let (): () = rcmd!(r, "ZREM", pk, cs)?;
    let rem = online_conns(r, uid).await?;
    if rem == 0 {
        let (lsk, ts) = (ls_key(uid), Utc::now().to_rfc3339());
        let (): () = rcmd!(r, "SETEX", lsk, LAST_SEEN_TTL, ts)?;
    }
    Ok(rem > 0)
}
