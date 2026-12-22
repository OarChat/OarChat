use redis::aio::ConnectionManager;
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use uuid::Uuid;

const PRUNE_THRESHOLD_PER_SCOPE: usize = 4_096;
const MAX_BUCKETS_PER_SCOPE: usize = 16_384;
const OVERFLOW_SHARDS: usize = 256;
const EVICTION_PROBE_STEPS: usize = 16;
const MAX_SCOPES: usize = 128;
const MIN_PRUNE_INTERVAL: Duration = Duration::from_secs(1);
const LUA: &str = "local k,cap,ref,cost,ttl=KEYS[1],tonumber(ARGV[1]),tonumber(ARGV[2]),tonumber(ARGV[3]),tonumber(ARGV[4])\nlocal t=redis.call('TIME')\nlocal now=tonumber(t[1])+(tonumber(t[2])/1000000.0)\nlocal d=redis.call('HMGET',k,'tokens','ts')\nlocal tok,ts=tonumber(d[1]),tonumber(d[2])\nif tok==nil or ts==nil then tok,ts=cap,now elseif now>ts then tok,ts=math.min(cap,tok+(now-ts)*ref),now end\nlocal ok=0\nif tok>=cost then tok,ok=tok-cost,1 end\nredis.call('HMSET',k,'tokens',tostring(tok),'ts',tostring(ts))\nredis.call('EXPIRE',k,ttl)\nreturn {ok,tostring(tok)}";
const LUA_PEEK: &str = "local k,cap,ref=KEYS[1],tonumber(ARGV[1]),tonumber(ARGV[2])\nlocal t=redis.call('TIME')\nlocal now=tonumber(t[1])+(tonumber(t[2])/1000000.0)\nlocal d=redis.call('HMGET',k,'tokens','ts')\nlocal tok,ts=tonumber(d[1]),tonumber(d[2])\nif tok==nil or ts==nil then return {1,tostring(cap)} end\nif now>ts then tok=math.min(cap,tok+(now-ts)*ref) end\nif tok>=1.0 then return {1,tostring(tok)} else return {0,tostring(tok)} end";

macro_rules! fwd {
    ($($v:vis fn $n:ident($($p:tt)*) -> $r:ty => $b:expr;)+) => {
        $($v fn $n($($p)*) -> $r { $b })+
    };
}

#[derive(Debug, Clone, Copy)]
pub struct RateLimitDecision {
    pub allowed: bool,
    pub retry_after: u64,
}
impl RateLimitDecision {
    const fn new(allowed: bool, retry_after: u64) -> Self {
        Self {
            allowed,
            retry_after,
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    cap: f64,
    refill: f64,
    last_refill: Instant,
    expires_at: Instant,
}
impl Bucket {
    fn new(cap: f64, refill: f64, now: Instant, ttl: Duration) -> Self {
        Self {
            tokens: cap,
            cap,
            refill,
            last_refill: now,
            expires_at: now + ttl,
        }
    }
    fn effective_tokens(&self, now: Instant) -> f64 {
        let dt = now
            .saturating_duration_since(self.last_refill)
            .as_secs_f64();
        if dt > 0.0 {
            (self.tokens + dt * self.refill).min(self.cap)
        } else {
            self.tokens
        }
    }
    /// A bucket is *losslessly* evictable only when dropping it loses no rate-limit state: it has
    /// expired, or it has fully refilled (so a recreated bucket would be identical). Partially
    /// drained or throttled buckets must never be evicted/overwritten, otherwise the identity gets a
    /// fresh full `cap` (fail-open brute-force budget refill).
    fn is_lossless_evictable(&self, now: Instant) -> bool {
        self.expires_at <= now || self.effective_tokens(now) >= self.cap - 1e-9
    }
    /// Seconds until this bucket becomes losslessly evictable (expired or fully refilled).
    fn secs_until_lossless(&self, now: Instant) -> u64 {
        if self.is_lossless_evictable(now) {
            return 0;
        }
        let to_expiry = self.expires_at.saturating_duration_since(now).as_secs_f64();
        let to_full = if self.refill > 0.0 {
            (self.cap - self.effective_tokens(now)).max(0.0) / self.refill
        } else {
            f64::INFINITY
        };
        to_expiry.min(to_full).ceil() as u64
    }
    fn take(
        &mut self,
        cap: f64,
        refill: f64,
        win: u64,
        now: Instant,
        ttl: Duration,
    ) -> RateLimitDecision {
        let dt = now
            .saturating_duration_since(self.last_refill)
            .as_secs_f64();
        self.cap = cap;
        self.refill = refill;
        if dt > 0.0 {
            self.tokens = (self.tokens + dt * refill).min(cap);
            self.last_refill = now;
        }
        self.expires_at = now + ttl;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            RateLimitDecision::new(true, 0)
        } else {
            RateLimitDecision::new(false, retry_secs(self.tokens, refill, win))
        }
    }
}
const OVERFLOW_WAYS: usize = 4;

#[derive(Clone)]
struct OverflowEntry {
    id: String,
    bucket: Bucket,
}

fn overflow_shard_idx(sc: &str, id: &str) -> usize {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::sync::OnceLock;
    static HASH_STATE: OnceLock<RandomState> = OnceLock::new();
    let mut hasher = HASH_STATE.get_or_init(RandomState::new).build_hasher();
    hasher.write(sc.as_bytes());
    hasher.write_u8(0xff);
    hasher.write(id.as_bytes());
    (hasher.finish() as usize) % OVERFLOW_SHARDS
}
#[derive(Default)]
struct ScopeBuckets {
    buckets: HashMap<String, Bucket>,
    eviction_order: VecDeque<String>,
    overflow: Vec<[Option<OverflowEntry>; OVERFLOW_WAYS]>,
    last_prune: Option<Instant>,
}
#[derive(Default)]
struct LimiterState {
    scopes: HashMap<String, ScopeBuckets>,
    last_prune: Option<Instant>,
}
#[derive(Default)]
pub struct InMemoryRateLimiter {
    state: Mutex<LimiterState>,
}

fwd! { fn retry_secs(tok: f64, refill: f64, win: u64) -> u64 => (((1.0 - tok).max(0.0) / refill).ceil() as u64).clamp(1, win.max(1)); }

impl InMemoryRateLimiter {
    fwd! {
        pub fn check(&self, sc: &str, id: &str, lim: u32, win: u64) -> RateLimitDecision => self.check_at_with_caps(sc, id, lim, win, Instant::now(), PRUNE_THRESHOLD_PER_SCOPE, MAX_BUCKETS_PER_SCOPE);
        pub fn peek(&self, sc: &str, id: &str, lim: u32, win: u64) -> RateLimitDecision => self.peek_at(sc, id, lim, win, Instant::now());
        pub fn check_message(&self, uid: Uuid, cid: Uuid) -> RateLimitDecision => { let u = self.check("message_user", &uid.to_string(), 30, 60); if !u.allowed { u } else { self.check("message_channel", &cid.to_string(), 100, 60) } };
    }
    fn peek_at(&self, sc: &str, id: &str, lim: u32, win: u64, now: Instant) -> RateLimitDecision {
        let cap = lim as f64;
        let refill = cap / win.max(1) as f64;
        let g = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let Some(sb) = g.scopes.get(sc) else {
            return RateLimitDecision::new(true, 0);
        };
        let eval = |b: &Bucket| {
            if b.expires_at <= now {
                return RateLimitDecision::new(true, 0);
            }
            let dt = now.saturating_duration_since(b.last_refill).as_secs_f64();
            let tok = if dt > 0.0 {
                (b.tokens + dt * refill).min(cap)
            } else {
                b.tokens.min(cap)
            };
            if tok >= 1.0 {
                RateLimitDecision::new(true, 0)
            } else {
                RateLimitDecision::new(false, retry_secs(tok, refill, win))
            }
        };
        if let Some(existing) = sb.buckets.get(id) {
            return eval(existing);
        }
        let idx = overflow_shard_idx(sc, id);
        if let Some(entry) = sb.overflow.get(idx).and_then(|set| {
            set.iter()
                .flatten()
                .find(|e| e.id == id && e.bucket.expires_at > now)
        }) {
            return eval(&entry.bucket);
        }
        RateLimitDecision::new(true, 0)
    }
    #[allow(clippy::too_many_arguments)]
    fn check_at_with_caps(
        &self,
        sc: &str,
        id: &str,
        lim: u32,
        win: u64,
        now: Instant,
        pc: usize,
        mc: usize,
    ) -> RateLimitDecision {
        let cap = lim as f64;
        let (refill, ttl) = (
            cap / win.max(1) as f64,
            Duration::from_secs(win.saturating_mul(2).max(60)),
        );
        let mut g = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !g.scopes.contains_key(sc) && g.scopes.len() >= MAX_SCOPES {
            return RateLimitDecision::new(false, win.clamp(1, 60));
        }
        let mut pruned_now = false;
        let sb = g.scopes.entry(sc.to_string()).or_default();
        if (sb.buckets.len() > pc || sb.buckets.len() >= mc)
            && sb
                .last_prune
                .is_none_or(|t| now.saturating_duration_since(t) >= MIN_PRUNE_INTERVAL)
        {
            sb.buckets.retain(|_, b| b.expires_at > now);
            sb.eviction_order.retain(|k| sb.buckets.contains_key(k));
            for set in &mut sb.overflow {
                for slot in set.iter_mut() {
                    if slot.as_ref().is_some_and(|e| e.bucket.expires_at <= now) {
                        *slot = None;
                    }
                }
            }
            sb.last_prune = Some(now);
            pruned_now = true;
        }
        let decision = if let Some(existing) = sb.buckets.get_mut(id) {
            existing.take(cap, refill, win, now, ttl)
        } else {
            // An identity that previously spilled into the overflow shards MUST keep its existing
            // (possibly throttled) bucket: look it up BEFORE creating a fresh primary bucket,
            // otherwise any freed primary slot would hand a throttled id a full `cap` again.
            let idx = overflow_shard_idx(sc, id);
            let overflow_way = sb.overflow.get(idx).and_then(|set| {
                set.iter().position(|s| {
                    s.as_ref()
                        .is_some_and(|e| e.id == id && e.bucket.expires_at > now)
                })
            });
            if sb.buckets.len() >= mc {
                // O(1) bounded eviction: reclaim ONLY losslessly evictable buckets (expired or
                // fully refilled) so low-rate spoofed/botnet IPs cannot pin capacity forever, while
                // partially drained or throttled buckets (`tokens < cap`) are never reset by churn.
                for _ in 0..EVICTION_PROBE_STEPS {
                    let Some(cand) = sb.eviction_order.pop_front() else {
                        break;
                    };
                    let Some(b) = sb.buckets.get(&cand) else {
                        continue;
                    };
                    if b.is_lossless_evictable(now) {
                        sb.buckets.remove(&cand);
                        break;
                    }
                    sb.eviction_order.push_back(cand);
                }
            }
            if sb.buckets.len() < mc {
                // Migrate carried overflow state into primary (or start fresh if none).
                let carried = overflow_way
                    .and_then(|w| sb.overflow[idx][w].take())
                    .map(|e| e.bucket);
                let mut b = carried.unwrap_or_else(|| Bucket::new(cap, refill, now, ttl));
                let dec = b.take(cap, refill, win, now, ttl);
                sb.buckets.insert(id.to_string(), b);
                sb.eviction_order.push_back(id.to_string());
                dec
            } else if let Some(entry) = overflow_way.and_then(|w| sb.overflow[idx][w].as_mut()) {
                entry.bucket.take(cap, refill, win, now, ttl)
            } else {
                // Seeded, identity-tagged 4-way set-associative overflow shards:
                // reuse an overflow way ONLY when it is empty or losslessly evictable, preventing
                // another client's drained bucket from throttling unrelated users AND never
                // resetting a throttled/partially drained identity. If no way is free, deny.
                if sb.overflow.is_empty() {
                    sb.overflow
                        .resize_with(OVERFLOW_SHARDS, || [None, None, None, None]);
                }
                let set = &mut sb.overflow[idx];
                let target_way = set.iter().position(|s| {
                    s.as_ref()
                        .is_none_or(|e| e.bucket.is_lossless_evictable(now))
                });
                if let Some(way) = target_way {
                    let mut b = Bucket::new(cap, refill, now, ttl);
                    let dec = b.take(cap, refill, win, now, ttl);
                    set[way] = Some(OverflowEntry {
                        id: id.to_string(),
                        bucket: b,
                    });
                    dec
                } else {
                    let retry = set
                        .iter()
                        .flatten()
                        .map(|e| e.bucket.secs_until_lossless(now))
                        .min()
                        .unwrap_or(win);
                    RateLimitDecision::new(false, retry.clamp(1, win.max(1)))
                }
            }
        };
        if pruned_now {
            g.last_prune = Some(now);
        }
        decision
    }
}

pub async fn check(
    r: &mut ConnectionManager,
    sc: &str,
    id: &str,
    lim: u32,
    win: u64,
) -> Result<RateLimitDecision, redis::RedisError> {
    let (cap, ttl) = (lim as f64, win.saturating_mul(2).max(60));
    let refill = cap / win.max(1) as f64;
    let scr = redis::Script::new(LUA);
    let mut inv = scr.key(format!("rate:{sc}:{id}"));
    inv.arg(cap).arg(refill).arg(1.0).arg(ttl);
    let (ok, tok_s): (i64, String) = inv.invoke_async(r).await?;
    Ok(RateLimitDecision::new(
        ok == 1,
        if ok == 1 {
            0
        } else {
            retry_secs(tok_s.parse().unwrap_or(0.0), refill, win)
        },
    ))
}
pub async fn peek(
    r: &mut ConnectionManager,
    sc: &str,
    id: &str,
    lim: u32,
    win: u64,
) -> Result<RateLimitDecision, redis::RedisError> {
    let cap = lim as f64;
    let refill = cap / win.max(1) as f64;
    let scr = redis::Script::new(LUA_PEEK);
    let mut inv = scr.key(format!("rate:{sc}:{id}"));
    inv.arg(cap).arg(refill);
    let (ok, tok_s): (i64, String) = inv.invoke_async(r).await?;
    Ok(RateLimitDecision::new(
        ok == 1,
        if ok == 1 {
            0
        } else {
            retry_secs(tok_s.parse().unwrap_or(0.0), refill, win)
        },
    ))
}
pub async fn check_message(
    r: &mut ConnectionManager,
    uid: Uuid,
    cid: Uuid,
) -> Result<RateLimitDecision, redis::RedisError> {
    let u = check(r, "message_user", &uid.to_string(), 30, 60).await?;
    if !u.allowed {
        Ok(u)
    } else {
        check(r, "message_channel", &cid.to_string(), 100, 60).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_rate_limiter_enforces_bucket_capacity_and_retry_after() {
        let limiter = InMemoryRateLimiter::default();
        assert!(limiter.check("login", "127.0.0.1", 2, 60).allowed);
        assert!(limiter.check("login", "127.0.0.1", 2, 60).allowed);
        let third = limiter.check("login", "127.0.0.1", 2, 60);
        assert!(!third.allowed);
        assert!(third.retry_after >= 1);
    }

    #[test]
    fn short_window_churn_does_not_evict_active_long_window_buckets() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Exhaust a 1-hour bucket (limit = 1, window = 3600s, ttl = 7200s).
        assert!(
            limiter
                .check_at_with_caps("password_change", "user-1", 1, 3600, t0, 4, 32)
                .allowed
        );
        assert!(
            !limiter
                .check_at_with_caps("password_change", "user-1", 1, 3600, t0, 4, 32)
                .allowed
        );

        // Advance 300s (> 2 * 60s short window, but well inside 3600s long window)
        // and trigger pruning via short-window churn.
        let t1 = t0 + Duration::from_secs(300);
        for i in 0..8 {
            assert!(
                limiter
                    .check_at_with_caps("login", &format!("ip-{i}"), 5, 60, t1, 4, 32)
                    .allowed
            );
        }

        // The 1-hour bucket must still be retained and still rate-limited.
        let still_limited =
            limiter.check_at_with_caps("password_change", "user-1", 1, 3600, t1, 4, 32);
        assert!(!still_limited.allowed);
    }

    #[test]
    fn hard_capacity_cap_bounds_memory_protects_throttled_ips_and_admits_new_clients() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Exhaust `attacker-ip` (limit = 2) so it is actively throttled (`tokens < 1.0`).
        assert!(
            limiter
                .check_at_with_caps("login", "attacker-ip", 2, 60, t0, 2, 4)
                .allowed
        );
        assert!(
            limiter
                .check_at_with_caps("login", "attacker-ip", 2, 60, t0, 2, 4)
                .allowed
        );
        assert!(
            !limiter
                .check_at_with_caps("login", "attacker-ip", 2, 60, t0, 2, 4)
                .allowed
        );

        // Flood 20 distinct low-rate botnet IPs (each sending 1 request) against a cap of 4 buckets:
        // 1. Unseen IPs are still admitted via the overflow shards (no login DoS while overflow
        //    ways are free; partially drained buckets are never overwritten, so the flood is kept
        //    small enough that a 4-way shard collision is negligible),
        // 2. Primary table size MUST stay strictly <= 4,
        // 3. Actively-throttled `attacker-ip` MUST NEVER be evicted!
        for i in 0..20 {
            assert!(
                limiter
                    .check_at_with_caps("login", &format!("bot-ip-{i}"), 5, 60, t0, 2, 4)
                    .allowed,
                "low-rate IP flood must never block unseen legitimate clients"
            );
        }
        assert!(
            limiter.state.lock().unwrap().scopes["login"].buckets.len() <= 4,
            "primary bucket table must stay strictly capped at mc=4"
        );
        assert!(
            !limiter
                .check_at_with_caps("login", "attacker-ip", 2, 60, t0, 2, 4)
                .allowed,
            "actively-throttled attacker-ip must NOT be evicted by IP flood churn"
        );

        // Even if ALL 4 primary slots are actively throttled, a legitimate unseen client
        // falls into the fixed-memory overflow shards instead of suffering blanket 429 DoS!
        for i in 0..4 {
            assert!(
                limiter
                    .check_at_with_caps("login", &format!("heavy-attacker-{i}"), 1, 60, t0, 2, 4)
                    .allowed
            );
            assert!(
                !limiter
                    .check_at_with_caps("login", &format!("heavy-attacker-{i}"), 1, 60, t0, 2, 4)
                    .allowed
            );
        }
        assert!(
            limiter
                .check_at_with_caps("login", "legit-new-client", 5, 60, t0, 2, 4)
                .allowed,
            "unseen legitimate client must still be admitted via overflow shard when primary slots are all throttled"
        );
        assert!(limiter.state.lock().unwrap().scopes["login"].buckets.len() <= 4);

        // Once buckets expire (> 120s TTL for 60s window), pruning frees capacity.
        let t_expired = t0 + Duration::from_secs(121);
        let recovered =
            limiter.check_at_with_caps("login", "ip-post-expiry", 5, 60, t_expired, 2, 4);
        assert!(recovered.allowed);
    }

    #[test]
    fn full_capacity_still_respects_min_prune_interval() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        for i in 0..4 {
            assert!(
                limiter
                    .check_at_with_caps("login", &format!("ip-{i}"), 1, 60, t0, 2, 4)
                    .allowed
            );
        }
        let first_prune = limiter.state.lock().unwrap().last_prune;
        assert_eq!(first_prune, Some(t0));

        // Within MIN_PRUNE_INTERVAL at full capacity, do not re-scan every request.
        let t_within = t0 + Duration::from_millis(200);
        let overflow_admit =
            limiter.check_at_with_caps("login", "ip-overflow", 5, 60, t_within, 2, 4);
        assert!(overflow_admit.allowed);
        assert_eq!(limiter.state.lock().unwrap().last_prune, Some(t0));

        // After MIN_PRUNE_INTERVAL elapses, pruning runs again.
        let t_after = t0 + MIN_PRUNE_INTERVAL;
        let _ = limiter.check_at_with_caps("login", "ip-0", 1, 60, t_after, 2, 4);
        assert_eq!(limiter.state.lock().unwrap().last_prune, Some(t_after));
    }

    #[test]
    fn saturating_one_scope_cannot_starve_auth_scopes() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Completely fill `workspace_update` with actively-throttled buckets up to its cap.
        for i in 0..4 {
            assert!(
                limiter
                    .check_at_with_caps("workspace_update", &format!("ws-{i}"), 1, 60, t0, 2, 4)
                    .allowed
            );
            assert!(
                !limiter
                    .check_at_with_caps("workspace_update", &format!("ws-{i}"), 1, 60, t0, 2, 4)
                    .allowed
            );
        }
        // Critical auth scopes MUST remain completely unaffected!
        for scope in ["login", "register", "password_reset_send", "ops_login"] {
            assert!(
                limiter
                    .check_at_with_caps(scope, "203.0.113.10", 5, 60, t0, 2, 4)
                    .allowed,
                "saturating workspace_update must NOT starve `{scope}`"
            );
        }
    }

    #[test]
    fn overflow_identity_keeps_throttled_state_when_primary_slot_frees() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Fill primary (mc = 2) with partially drained (non-evictable at t0) buckets.
        for id in ["p1", "p2"] {
            assert!(
                limiter
                    .check_at_with_caps("login_account", id, 5, 60, t0, 2, 2)
                    .allowed
            );
        }
        // `victim` spills into overflow and gets throttled there (lim 2 / 60s).
        for _ in 0..2 {
            assert!(
                limiter
                    .check_at_with_caps("login_account", "victim", 2, 60, t0, 2, 2)
                    .allowed
            );
        }
        assert!(
            !limiter
                .check_at_with_caps("login_account", "victim", 2, 60, t0, 2, 2)
                .allowed
        );

        // After 13s p1/p2 fully refilled (1 token per 12s) so a primary slot is reclaimable, but
        // `victim` has only ~0.43 tokens: it must stay throttled (no fresh full bucket).
        let t1 = t0 + Duration::from_secs(13);
        assert!(
            !limiter
                .check_at_with_caps("login_account", "victim", 2, 60, t1, 2, 2)
                .allowed,
            "throttled overflow identity must not get a fresh bucket when a primary slot frees"
        );
        let g = limiter.state.lock().unwrap();
        let sb = &g.scopes["login_account"];
        assert!(
            sb.buckets.contains_key("victim"),
            "overflow state must be migrated to primary"
        );
        assert!(
            sb.overflow
                .iter()
                .flatten()
                .flatten()
                .all(|e| e.id != "victim"),
            "migrated identity must not linger in overflow"
        );
    }

    #[test]
    fn partially_drained_primary_bucket_is_not_evicted_by_churn() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Victim drained to 1 of 10 tokens.
        for _ in 0..9 {
            assert!(
                limiter
                    .check_at_with_caps("login_account", "victim", 10, 60, t0, 2, 2)
                    .allowed
            );
        }
        assert!(
            limiter
                .check_at_with_caps("login_account", "filler", 10, 60, t0, 2, 2)
                .allowed
        );
        // Churn with new junk keys 1s later (victim ~1.17 tokens: >= 1 but < cap).
        let t1 = t0 + Duration::from_secs(1);
        for i in 0..8 {
            let _ =
                limiter.check_at_with_caps("login_account", &format!("junk-{i}"), 10, 60, t1, 2, 2);
        }
        assert!(
            limiter.state.lock().unwrap().scopes["login_account"]
                .buckets
                .contains_key("victim"),
            "partially drained bucket must not be evicted"
        );
        assert!(
            limiter
                .check_at_with_caps("login_account", "victim", 10, 60, t1, 2, 2)
                .allowed
        );
        assert!(
            !limiter
                .check_at_with_caps("login_account", "victim", 10, 60, t1, 2, 2)
                .allowed,
            "victim must not have been reset to a full bucket"
        );
        // Once fully refilled it becomes losslessly evictable again.
        let t_full = t0 + Duration::from_secs(61);
        assert!(
            limiter
                .check_at_with_caps("login_account", "late-new", 10, 60, t_full, 2, 2)
                .allowed
        );
    }

    #[test]
    fn throttled_overflow_ways_are_never_overwritten() {
        let limiter = InMemoryRateLimiter::default();
        let t0 = Instant::now();
        // Primary (mc = 1) holds a throttled bucket.
        assert!(
            limiter
                .check_at_with_caps("login", "p", 1, 60, t0, 1, 1)
                .allowed
        );
        assert!(
            !limiter
                .check_at_with_caps("login", "p", 1, 60, t0, 1, 1)
                .allowed
        );
        // Find 5 ids that collide into the same overflow shard.
        let target = overflow_shard_idx("login", "c-0");
        let ids: Vec<String> = (0..)
            .map(|i| format!("c-{i}"))
            .filter(|id| overflow_shard_idx("login", id) == target)
            .take(OVERFLOW_WAYS + 1)
            .collect();
        for id in &ids[..OVERFLOW_WAYS] {
            assert!(
                limiter
                    .check_at_with_caps("login", id, 1, 60, t0, 1, 1)
                    .allowed
            );
            assert!(
                !limiter
                    .check_at_with_caps("login", id, 1, 60, t0, 1, 1)
                    .allowed
            );
        }
        let fifth = limiter.check_at_with_caps("login", &ids[OVERFLOW_WAYS], 1, 60, t0, 1, 1);
        assert!(
            !fifth.allowed,
            "new id must be denied when all overflow ways are throttled"
        );
        assert!(fifth.retry_after >= 1);
        for id in &ids[..OVERFLOW_WAYS] {
            assert!(
                !limiter
                    .check_at_with_caps("login", id, 1, 60, t0, 1, 1)
                    .allowed,
                "throttled overflow identity `{id}` must keep its state"
            );
        }
    }
}
