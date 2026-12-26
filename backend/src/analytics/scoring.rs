//! 3-Layer IVT Anti-Fraud Scorer (24 signals + bitmask), Proxy/CDN Signal Hygiene,
//! Composite Short-TTL Blocklist Keys, Anti-Replay `_pv_v` Verification Tokens,
//! URL Path+Query PII Scrubber, and AI Prompt-Injection Defense.

use crate::analytics::crawler_ip::{CrawlerMatch, ParsedUserAgent};
use crate::analytics::ct_eq;
use crate::analytics::geoip::GeoLookupResult;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

type HmacSha256 = Hmac<Sha256>;

/// Maximum lifetime for `_pv_v` signed verification tokens (30 minutes).
pub const PV_V_MAX_TTL_SECS: i64 = 30 * 60;

// Bitmask constants stored in `analytics_events.bot_flags`
pub const FLAG_VERIFIED_CRAWLER: i32 = 1 << 0;
pub const FLAG_SPOOFED_CRAWLER: i32 = 1 << 1;
pub const FLAG_COMPOSITE_BLOCKLIST: i32 = 1 << 2;
pub const FLAG_AUTOMATION_UA: i32 = 1 << 3;
pub const FLAG_MISSING_ACCEPT_LANG: i32 = 1 << 4;
pub const FLAG_MISSING_ACCEPT: i32 = 1 << 5;
pub const FLAG_MISSING_SEC_FETCH: i32 = 1 << 6;
pub const FLAG_HTTP1_MODERN_BROWSER: i32 = 1 << 7;
pub const FLAG_DATACENTER_ASN: i32 = 1 << 8;
pub const FLAG_WEBDRIVER: i32 = 1 << 9;
pub const FLAG_HEADLESS_GLOBALS: i32 = 1 << 10;
pub const FLAG_ENV_ANOMALY: i32 = 1 << 11;
pub const FLAG_SCREEN_DIM_ANOMALY: i32 = 1 << 12;
pub const FLAG_SWIFTSHADER: i32 = 1 << 13;
pub const FLAG_HONEYPOT: i32 = 1 << 14;
pub const FLAG_ANDROID_SENSOR_STATIC: i32 = 1 << 15;
pub const FLAG_OUTER_DIM_ZERO: i32 = 1 << 16;
pub const FLAG_CANVAS_UNIFORM: i32 = 1 << 17;
pub const FLAG_SUBNET_BURST: i32 = 1 << 18;
pub const FLAG_ZERO_INTERACTION: i32 = 1 << 19;

pub const SIGNAL_CATALOG: &[(i32, &str, &str, &str, bool)] = &[
    (
        FLAG_DATACENTER_ASN,
        "DATACENTER_ASN",
        "Datacenter / Hosting ASN",
        "layer1",
        false,
    ),
    (
        FLAG_WEBDRIVER,
        "WEBDRIVER_TRUE",
        "navigator.webdriver=true",
        "layer1",
        false,
    ),
    (
        FLAG_HEADLESS_GLOBALS,
        "HEADLESS_GLOBALS",
        "Puppeteer / Playwright / CDC Globals",
        "layer1",
        false,
    ),
    (
        FLAG_AUTOMATION_UA,
        "AUTOMATION_UA",
        "Headless / Script User-Agent",
        "layer1",
        false,
    ),
    (
        FLAG_HONEYPOT,
        "HONEYPOT_TRIGGERED",
        "Hidden Honeypot Anchor Hit",
        "layer1",
        false,
    ),
    (
        FLAG_COMPOSITE_BLOCKLIST,
        "COMPOSITE_BLOCKLIST",
        "Composite (Subnet+FP) Blocklist",
        "layer1",
        false,
    ),
    (
        FLAG_SPOOFED_CRAWLER,
        "SPOOFED_CRAWLER",
        "Spoofed Search/AI Crawler UA",
        "layer1",
        false,
    ),
    (
        FLAG_SWIFTSHADER,
        "WEBGL_SWIFTSHADER",
        "SwiftShader / Software WebGL",
        "layer1",
        false,
    ),
    (
        FLAG_ANDROID_SENSOR_STATIC,
        "ANDROID_SENSOR_STATIC",
        "Static Android Click-Farm Sensor",
        "layer1",
        false,
    ),
    (
        FLAG_ENV_ANOMALY,
        "ENV_ANOMALY",
        "Missing chrome / languages / plugins",
        "layer1",
        false,
    ),
    (
        FLAG_SCREEN_DIM_ANOMALY,
        "SCREEN_DIM_ANOMALY",
        "Headless Screen Dimension Tell",
        "layer1",
        false,
    ),
    (
        FLAG_OUTER_DIM_ZERO,
        "OUTER_DIM_ZERO",
        "Zero outerWidth / outerHeight",
        "layer1",
        false,
    ),
    (
        FLAG_CANVAS_UNIFORM,
        "CANVAS_UNIFORM",
        "Uniform / Fake Canvas Render",
        "layer1",
        false,
    ),
    (
        FLAG_HTTP1_MODERN_BROWSER,
        "HTTP1_MODERN_BROWSER",
        "Modern Browser over HTTP/1.x",
        "layer1",
        true,
    ),
    (
        FLAG_MISSING_ACCEPT_LANG,
        "MISSING_ACCEPT_LANG",
        "Missing Accept-Language Header",
        "layer1",
        false,
    ),
    (
        FLAG_MISSING_ACCEPT,
        "MISSING_ACCEPT",
        "Missing Accept Header",
        "layer1",
        false,
    ),
    (
        FLAG_MISSING_SEC_FETCH,
        "MISSING_SEC_FETCH",
        "Missing Sec-Fetch Headers",
        "layer1",
        false,
    ),
    (
        FLAG_SUBNET_BURST,
        "SUBNET_BURST",
        "Subnet High-Rate Burst",
        "layer2",
        false,
    ),
    (
        FLAG_ZERO_INTERACTION,
        "ZERO_INTERACTION",
        "Zero Human Interaction Leave",
        "layer2",
        false,
    ),
];

pub fn decode_bot_flags(mask: i32) -> Vec<String> {
    let mut out = Vec::new();
    if (mask & FLAG_VERIFIED_CRAWLER) != 0 {
        out.push("VERIFIED_CRAWLER".to_string());
    }
    for &(bit, key, _, _, _) in SIGNAL_CATALOG {
        if (mask & bit) != 0 {
            out.push(key.to_string());
        }
    }
    out
}

/// AdGuard operating mode matching `analytics_sites.adguard_mode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdGuardMode {
    Off,
    Loose,
    Balanced,
    Strict,
}

impl AdGuardMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Self::Off,
            "loose" | "relaxed" => Self::Loose,
            "strict" => Self::Strict,
            _ => Self::Balanced,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Loose => "loose",
            Self::Balanced => "balanced",
            Self::Strict => "strict",
        }
    }
}

/// Client signals matching `f.js` compact `x` object (`x1..x13`).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ClientSignalWire {
    #[serde(default)]
    pub x1: i32, // navigator.webdriver
    #[serde(default)]
    pub x2: i32, // phantom / selenium / $cdc_
    #[serde(default)]
    pub x3: i32, // chrome/languages/plugins env anomaly
    #[serde(default)]
    pub x4: i32, // screen dimension tells count
    #[serde(default)]
    pub x5: Option<String>, // timezone
    #[serde(default)]
    pub x7: i32, // SwiftShader / software WebGL
    #[serde(default)]
    pub x8: i32, // honeypot __pvhp=1
    #[serde(default)]
    pub x9: Option<i32>, // Android devicemotion received (0/1)
    #[serde(default)]
    pub x10: Option<i32>, // Android static sensor (1 = identical readings)
    #[serde(default)]
    pub x11: i32, // outerWidth/outerHeight == 0
    #[serde(default)]
    pub x13: i32, // uniform Canvas emoji render tells
}

/// Site-configurable scoring policy.
#[derive(Debug, Clone, Copy)]
pub struct ScoringPolicy {
    pub adguard_mode: AdGuardMode,
    pub shadow_active: bool,
    pub consent_free: bool,
    pub honeypot_enabled: bool,
    pub android_sensors_enabled: bool,
    pub env_corroboration_enabled: bool,
    pub clean_max_score: i16,
    pub suspect_max_score: i16,
}

impl Default for ScoringPolicy {
    fn default() -> Self {
        Self {
            adguard_mode: AdGuardMode::Balanced,
            shadow_active: false,
            consent_free: false,
            honeypot_enabled: true,
            android_sensors_enabled: true,
            env_corroboration_enabled: true,
            clean_max_score: 29,
            suspect_max_score: 69,
        }
    }
}

/// Request-level metadata gathered at the Axum HTTP layer.
#[derive(Debug, Clone)]
pub struct RequestContext {
    pub ua: String,
    pub parsed_ua: ParsedUserAgent,
    pub accept_language_present: bool,
    pub accept_header_present: bool,
    pub sec_fetch_present: bool,
    pub http_version: String,
    /// True when the request arrived through a reverse proxy or CDN (`TRUSTED_PROXY_CIDRS`
    /// or verified `X-Oar-Proxy-Token` Caddy first-party proxy).
    /// When true, `HTTP1_MODERN_BROWSER` and `tls_fp` signals are strictly skipped (P1-7)!
    pub is_proxied: bool,
    /// True when `Purpose: prefetch` or `Sec-Purpose: prefetch` is present (excludes honeypot, P0-3).
    pub is_prefetch: bool,
    pub geo: GeoLookupResult,
    pub crawler: Option<CrawlerMatch>,
    pub matched_composite_blocklist: bool,
    pub recent_subnet_burst_count: u32,
    pub has_interaction: bool,
    pub engaged_ms: i32,
    pub scroll_pct: i16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrafficVerdict {
    Clean,
    Suspect,
    Bot,
    Crawler,
}

impl TrafficVerdict {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Suspect => "suspect",
            Self::Bot => "bot",
            Self::Crawler => "crawler",
        }
    }
}

#[derive(Debug, Clone)]
pub struct ScoringOutcome {
    pub score: i16,
    pub verdict: TrafficVerdict,
    pub flags_mask: i32,
    pub crawler_category: Option<String>,
    pub crawler_verified: bool,
    pub ad_allow: bool,
    pub ad_shadow: bool,
    pub ad_reason: String,
}

/// Evaluates all Layer-1 real-time signals and returns score (0..=100), mutually exclusive
/// verdict (`clean | suspect | bot | crawler`), bitmask flags, and AdGuard decision.
pub fn score_request(
    ctx: &RequestContext,
    sig: &ClientSignalWire,
    policy: &ScoringPolicy,
) -> ScoringOutcome {
    let mut mask: i32 = 0;
    let mut score: i32 = 0;

    // 1. Official search/AI crawler verification (mutually exclusive `crawler` bucket)
    if let Some(ref c) = ctx.crawler {
        if c.verified_ip {
            return ScoringOutcome {
                score: 0,
                verdict: TrafficVerdict::Crawler,
                flags_mask: FLAG_VERIFIED_CRAWLER,
                crawler_category: Some(c.name.to_string()),
                crawler_verified: true,
                ad_allow: policy.adguard_mode == AdGuardMode::Off || policy.shadow_active,
                ad_shadow: policy.shadow_active,
                ad_reason: format!("verified_crawler:{}", c.name),
            };
        } else if !c.has_cidr_baseline {
            // Self-declared crawlers/social preview bots without authoritative CIDR lists
            // should NOT be falsely penalized as spoofed crawlers (Item #33).
            return ScoringOutcome {
                score: 0,
                verdict: TrafficVerdict::Crawler,
                flags_mask: 0,
                crawler_category: Some(c.name.to_string()),
                crawler_verified: false,
                ad_allow: policy.adguard_mode == AdGuardMode::Off || policy.shadow_active,
                ad_shadow: policy.shadow_active,
                ad_reason: format!("declared_crawler:{}", c.name),
            };
        } else {
            score += 45;
            mask |= FLAG_SPOOFED_CRAWLER;
        }
    }

    // 2. Site-scoped composite (ip_subnet_hash, fp_hash) blocklist hit
    if ctx.matched_composite_blocklist {
        score += 85;
        mask |= FLAG_COMPOSITE_BLOCKLIST;
    }

    // 3. Automation UA & HTTP header signals
    if ctx.parsed_ua.is_automation_ua {
        score += 45;
        mask |= FLAG_AUTOMATION_UA;
    }
    if !ctx.accept_language_present && ctx.parsed_ua.is_modern_browser {
        score += 18;
        mask |= FLAG_MISSING_ACCEPT_LANG;
    }
    if !ctx.accept_header_present {
        score += 12;
        mask |= FLAG_MISSING_ACCEPT;
    }
    if !ctx.sec_fetch_present && ctx.parsed_ua.browser == "Chrome" {
        score += 10;
        mask |= FLAG_MISSING_SEC_FETCH;
    }

    // 4. Proxy/CDN signal hygiene (P1-7):
    // NEVER penalize HTTP/1.x behind reverse proxies or CDNs!
    if !ctx.is_proxied
        && ctx.parsed_ua.is_modern_browser
        && (ctx.http_version.starts_with("HTTP/1.")
            || ctx.http_version == "1.1"
            || ctx.http_version == "1.0")
    {
        score += 22;
        mask |= FLAG_HTTP1_MODERN_BROWSER;
    }

    // 5. Datacenter ASN / hosting cloud IP
    if ctx.geo.is_datacenter {
        score += 32;
        mask |= FLAG_DATACENTER_ASN;
    }

    // 6. Server-observed subnet burst rate signal (counted as server risk BEFORE corroboration snapshot — Medium #10)
    if ctx.recent_subnet_burst_count >= 30 {
        score += 25;
        mask |= FLAG_SUBNET_BURST;
    } else if ctx.recent_subnet_burst_count >= 15 {
        score += 12;
        mask |= FLAG_SUBNET_BURST;
    }

    // Record server-side risk score before client-reported signals so single-tell
    // corroboration protection can NEVER reduce blocklist or server-observed risk (Critical #3 & Medium #10).
    let server_score = score;

    // 7. Client browser environment tells (with corroboration guard against single-tell false positives)
    let mut client_tells = 0u32;
    if sig.x1 > 0 {
        score = score.saturating_add(40);
        mask |= FLAG_WEBDRIVER;
        client_tells += 1;
    }
    if sig.x2 > 0 {
        score = score.saturating_add(45);
        mask |= FLAG_HEADLESS_GLOBALS;
        client_tells += 1;
    }
    if sig.x3 > 0 {
        score = score.saturating_add(16);
        mask |= FLAG_ENV_ANOMALY;
        client_tells += 1;
    }
    if sig.x4 > 0 {
        // Use saturating_mul so attacker-controlled huge `x4` can NEVER overflow negative (Critical #2).
        score = score.saturating_add(sig.x4.saturating_mul(12).min(30));
        mask |= FLAG_SCREEN_DIM_ANOMALY;
        client_tells += 1;
    }
    if sig.x7 > 0 && !policy.consent_free {
        score = score.saturating_add(24);
        mask |= FLAG_SWIFTSHADER;
        client_tells += 1;
    }
    if sig.x11 > 0 {
        score = score.saturating_add(22);
        mask |= FLAG_OUTER_DIM_ZERO;
        client_tells += 1;
    }
    if sig.x13 > 0 && !policy.consent_free {
        score = score.saturating_add(18);
        mask |= FLAG_CANVAS_UNIFORM;
        client_tells += 1;
    }

    // 8. Harmless honeypot hit — strictly exclude prefetch requests (P0-3)
    let mut has_extra_corroboration = false;
    if policy.honeypot_enabled && sig.x8 > 0 && !ctx.is_prefetch {
        score = score.saturating_add(55);
        mask |= FLAG_HONEYPOT;
        has_extra_corroboration = true;
    }

    // 9. Passive Android click-farm static accelerometer corroboration
    if policy.android_sensors_enabled
        && !policy.consent_free
        && ctx.parsed_ua.os == "Android"
        && sig.x10 == Some(1)
    {
        score = score.saturating_add(22);
        mask |= FLAG_ANDROID_SENSOR_STATIC;
        has_extra_corroboration = true;
    }

    // 10. Zero-interaction leave signal
    if ctx.engaged_ms > 3000 && !ctx.has_interaction && ctx.scroll_pct == 0 {
        score = score.saturating_add(14);
        mask |= FLAG_ZERO_INTERACTION;
        has_extra_corroboration = true;
    }

    // Multi-source corroboration: only cap a single weak client env tell when ZERO server-side
    // risk signals (including subnet burst) AND ZERO extra corroborating signals (honeypot,
    // static Android sensors, zero-interaction) fired (Critical #3 & Medium #10).
    if policy.env_corroboration_enabled
        && server_score == 0
        && !has_extra_corroboration
        && client_tells == 1
        && sig.x1 == 0
        && sig.x2 == 0
        && !ctx.geo.is_datacenter
        && !ctx.parsed_ua.is_automation_ua
    {
        score = score
            .min(i32::from(policy.clean_max_score))
            .max(server_score);
    }

    let clamped = score.clamp(0, 100) as i16;
    let verdict = if clamped > policy.suspect_max_score {
        TrafficVerdict::Bot
    } else if clamped > policy.clean_max_score {
        TrafficVerdict::Suspect
    } else {
        TrafficVerdict::Clean
    };

    let (ad_allow, ad_reason) = match policy.adguard_mode {
        AdGuardMode::Off => (true, "adguard_off".to_string()),
        mode => {
            let threshold: i16 = match mode {
                AdGuardMode::Loose => 75,
                AdGuardMode::Balanced => 55,
                AdGuardMode::Strict => 35,
                AdGuardMode::Off => 101,
            };
            let would_block = clamped >= threshold
                || (mode == AdGuardMode::Strict && ctx.geo.is_datacenter && !ctx.has_interaction);
            if would_block {
                let flags = decode_bot_flags(mask);
                let reason = if flags.is_empty() {
                    "score_threshold".to_string()
                } else {
                    flags.join(",")
                };
                // Shadow mode observes without refusing ads!
                (policy.shadow_active, reason)
            } else {
                (true, "clean".to_string())
            }
        }
    };

    ScoringOutcome {
        score: clamped,
        verdict,
        flags_mask: mask,
        crawler_category: ctx.crawler.as_ref().map(|c| c.name.to_string()),
        crawler_verified: false,
        ad_allow,
        ad_shadow: policy.shadow_active,
        ad_reason,
    }
}

/// Evaluates AdGuard allow/block decision for a numeric bot score under the current site policy.
/// Shared by Layer-1 `score_request` AND `/v` `_pv_v` fast-path re-evaluation (Item #37).
pub fn adguard_allow_for_score(
    mode: AdGuardMode,
    score: i16,
    shadow_active: bool,
    is_datacenter: bool,
    has_interaction: bool,
) -> bool {
    match mode {
        AdGuardMode::Off => true,
        _ => {
            let threshold: i16 = match mode {
                AdGuardMode::Loose => 75,
                AdGuardMode::Balanced => 55,
                AdGuardMode::Strict => 35,
                AdGuardMode::Off => 101,
            };
            let would_block = score >= threshold
                || (mode == AdGuardMode::Strict && is_datacenter && !has_interaction);
            if would_block { shadow_active } else { true }
        }
    }
}

/// Validates and builds the mandatory composite blocklist fingerprint `(ip_subnet_hash, fp_hash)`.
/// NEVER allows bare client-reported `fp_hash` without a server-observed subnet hash (P0-3).
pub fn validate_composite_blocklist_key(
    ip_subnet_hash: &str,
    fp_hash: Option<&str>,
) -> Result<(String, String), &'static str> {
    let sub = ip_subnet_hash.trim();
    if sub.is_empty() || sub == "—" || sub == "-" || sub.len() > 64 {
        return Err("invalid_ip_subnet_hash");
    }
    let fp = match fp_hash.map(str::trim) {
        Some("—" | "-") => return Err("invalid_fp_hash"),
        Some("") | None => "*",
        Some(v) if v.len() > 64 => return Err("invalid_fp_hash"),
        Some(v) => v,
    };
    Ok((sub.to_string(), fp.to_string()))
}

// ---------------------------------------------------------------------------
// Anti-Replay `_pv_v` Signed State Token (P0-4)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PvVerifyPayload {
    pub sid: String,
    pub net: String,
    pub ua: String,
    pub iat: i64,
    pub exp: i64,
    pub sc: i16,
    pub ok: bool,
    /// True if issued for a crawler verdict so `_pv_v` fast-path NEVER bypasses AdGuard (Round-2 High #1).
    #[serde(default)]
    pub cr: bool,
}

pub fn ua_digest(ua: &str) -> String {
    let h = Sha256::digest(ua.trim().as_bytes());
    hex::encode(&h[..8])
}

/// Issues an HMAC-SHA256 signed `_pv_v` token bound to `(site_id, ip_subnet_or_asn, ua_hash, iat, exp<=30m)`.
#[allow(clippy::too_many_arguments)]
pub fn issue_pv_v_token(
    site_pepper: &[u8],
    site_id: &str,
    net_binding: &str,
    ua: &str,
    score: i16,
    allow: bool,
    is_crawler: bool,
    ttl_secs: i64,
) -> String {
    let now = Utc::now().timestamp();
    let clamped_ttl = ttl_secs.clamp(60, PV_V_MAX_TTL_SECS);
    let payload = PvVerifyPayload {
        sid: site_id.to_string(),
        net: net_binding.to_string(),
        ua: ua_digest(ua),
        iat: now,
        exp: now + clamped_ttl,
        sc: score,
        ok: allow,
        cr: is_crawler,
    };
    let json = serde_json::to_vec(&payload).unwrap_or_default();
    let b64 = URL_SAFE_NO_PAD.encode(&json);
    let sig = sign_pv_v_bytes(site_pepper, b64.as_bytes());
    format!("{b64}.{}", URL_SAFE_NO_PAD.encode(sig))
}

/// Verifies a `_pv_v` token against `(site_id, net_binding, ua)` and clock.
pub fn verify_pv_v_token(
    site_pepper: &[u8],
    token: &str,
    expected_site_id: &str,
    expected_net_binding: &str,
    expected_ua: &str,
) -> Option<PvVerifyPayload> {
    let (b64_payload, b64_sig) = token.trim().split_once('.')?;
    if b64_payload.len() > 1024 || b64_sig.len() > 128 {
        return None;
    }
    let got_sig = URL_SAFE_NO_PAD.decode(b64_sig.as_bytes()).ok()?;
    let expected_sig = sign_pv_v_bytes(site_pepper, b64_payload.as_bytes());
    if !ct_eq(&got_sig, &expected_sig) {
        return None;
    }

    let raw = URL_SAFE_NO_PAD.decode(b64_payload.as_bytes()).ok()?;
    let payload: PvVerifyPayload = serde_json::from_slice(&raw).ok()?;
    let now = Utc::now().timestamp();
    if payload.exp < now
        || payload.iat > now + 60
        || (payload.exp - payload.iat) > PV_V_MAX_TTL_SECS + 5
    {
        return None;
    }
    if payload.sid != expected_site_id
        || payload.net != expected_net_binding
        || payload.ua != ua_digest(expected_ua)
    {
        return None;
    }
    Some(payload)
}

fn sign_pv_v_bytes(site_pepper: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(site_pepper)
        .expect("HMAC-SHA256 accepts any key length");
    mac.update(b"oarchat-pv-v-v1:");
    mac.update(data);
    let out = mac.finalize().into_bytes();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&out);
    arr
}

// ---------------------------------------------------------------------------
// URL Path + Query PII Scrubber & AI Indirect Prompt-Injection Defense (P1-9)
// ---------------------------------------------------------------------------

/// Strips query strings and redacts high-entropy tokens, UUIDs, invite codes, and email
/// addresses from URL paths before storage or LLM submission.
pub fn scrub_url_path_pii(raw_path: &str) -> String {
    let without_query = raw_path.trim().split(['?', '#']).next().unwrap_or("/");
    let normalized = if without_query.is_empty() {
        "/"
    } else {
        without_query
    };

    let mut out_segments = Vec::new();
    let mut prev_sensitive_prefix = false;
    for seg in normalized.split('/') {
        if seg.is_empty() {
            continue;
        }
        let lower = seg.to_ascii_lowercase();
        let redacted = if (seg.contains('@') || lower.contains("%40")) && seg.contains('.') {
            ":email"
        } else if prev_sensitive_prefix {
            ":redacted"
        } else if is_uuid_like(seg) {
            ":uuid"
        } else if is_jwt_like(seg) || is_high_entropy_secret_segment(seg) {
            ":token"
        } else {
            seg
        };
        prev_sensitive_prefix = matches!(
            lower.as_str(),
            "reset" | "verify" | "invite" | "token" | "magic-link" | "auth" | "session" | "oauth"
        );
        out_segments.push(redacted);
        if out_segments.len() >= 12 {
            break;
        }
    }
    if out_segments.is_empty() {
        "/".to_string()
    } else {
        let joined = format!("/{}", out_segments.join("/"));
        truncate_clean_text(&joined, 200)
    }
}

fn is_uuid_like(seg: &str) -> bool {
    seg.len() == 36
        && seg.as_bytes().get(8) == Some(&b'-')
        && seg.as_bytes().get(13) == Some(&b'-')
        && seg.as_bytes().get(18) == Some(&b'-')
        && seg.as_bytes().get(23) == Some(&b'-')
}

fn is_jwt_like(seg: &str) -> bool {
    if seg.len() < 36 {
        return false;
    }
    let mut parts = seg.split('.');
    let (Some(h), Some(p), Some(s), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return false;
    };
    !h.is_empty()
        && !p.is_empty()
        && !s.is_empty()
        && [h, p, s].iter().all(|part| {
            part.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'='))
        })
}

fn is_high_entropy_secret_segment(seg: &str) -> bool {
    let lower = seg.to_ascii_lowercase();
    if lower.starts_with("tok_")
        || lower.starts_with("gml_")
        || lower.starts_with("oca_")
        || lower.starts_with("prx_")
        || lower.starts_with("sk_")
        || lower.starts_with("pk_")
    {
        return true;
    }
    if seg.len() >= 24
        && seg
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        let has_digit = seg.bytes().any(|b| b.is_ascii_digit());
        let has_alpha = seg.bytes().any(|b| b.is_ascii_alphabetic());
        if has_digit && has_alpha && !seg.contains("--") {
            return true;
        }
    }
    false
}

/// Classifies referrer + UTM into a canonical acquisition channel group.
pub fn classify_channel_group(
    ref_host: &str,
    is_ai_ref: bool,
    utm_medium: Option<&str>,
    click_id: Option<&str>,
) -> &'static str {
    let med = utm_medium.unwrap_or_default().to_ascii_lowercase();
    if med.contains("cpc")
        || med.contains("ppc")
        || med.contains("paid")
        || click_id.is_some_and(|c| !c.is_empty())
    {
        return "Paid";
    }
    if is_ai_ref {
        return "AI Search";
    }
    if matches!(
        ref_host,
        "google.com"
            | "bing.com"
            | "baidu.com"
            | "duckduckgo.com"
            | "yahoo.com"
            | "yandex.ru"
            | "sogou.com"
            | "so.com"
            | "ecosia.org"
    ) || ref_host.starts_with("google.")
    {
        return "Organic Search";
    }
    if matches!(
        ref_host,
        "x.com"
            | "twitter.com"
            | "t.co"
            | "reddit.com"
            | "linkedin.com"
            | "facebook.com"
            | "instagram.com"
            | "youtube.com"
            | "news.ycombinator.com"
            | "github.com"
            | "v2ex.com"
            | "zhihu.com"
            | "weibo.com"
    ) {
        return "Social";
    }
    if ref_host == "Direct" || ref_host.is_empty() {
        "Direct"
    } else {
        "Referral"
    }
}

/// Sanitizes attacker-controlled dimension strings before embedding into LLM diagnostic prompts.
pub fn sanitize_dimension_for_llm(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && !matches!(c, '[' | ']' | '<' | '>' | '`'))
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

pub fn truncate_clean_text(raw: &str, max_chars: usize) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

/// Strips all markdown/HTML/bare external URLs from LLM output so indirect prompt injection
/// cannot inject phishing links into internal OarChat workspace channels (P1-9).
pub fn strip_external_links_from_ai_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open_br) = rest.find('[') {
        out.push_str(&rest[..open_br]);
        let after_open = &rest[open_br + 1..];
        if let Some(close_br) = after_open.find("](") {
            let label = &after_open[..close_br];
            let after_mid = &after_open[close_br + 2..];
            if let Some(close_paren) = after_mid.find(')') {
                out.push_str(label);
                rest = &after_mid[close_paren + 1..];
                continue;
            }
        }
        out.push('[');
        rest = after_open;
    }
    out.push_str(rest);

    let mut sanitized_lines = Vec::new();
    for line in out.lines() {
        let mut line_words = Vec::new();
        for token in line.split_whitespace() {
            let low = token.to_ascii_lowercase();
            if low.starts_with("http://")
                || low.starts_with("https://")
                || low.starts_with("javascript:")
                || low.contains("http://")
                || low.contains("https://")
            {
                line_words.push("[link-removed]");
            } else {
                line_words.push(token);
            }
        }
        sanitized_lines.push(line_words.join(" "));
    }
    sanitized_lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analytics::crawler_ip::parse_user_agent;

    fn chrome_ctx(is_proxied: bool) -> RequestContext {
        let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36".to_string();
        let parsed_ua = parse_user_agent(&ua);
        RequestContext {
            ua,
            parsed_ua,
            accept_language_present: true,
            accept_header_present: true,
            sec_fetch_present: true,
            http_version: "HTTP/1.1".to_string(),
            is_proxied,
            is_prefetch: false,
            geo: GeoLookupResult::default(),
            crawler: None,
            matched_composite_blocklist: false,
            recent_subnet_burst_count: 1,
            has_interaction: false,
            engaged_ms: 0,
            scroll_pct: 0,
        }
    }

    #[test]
    fn proxied_requests_skip_http1_modern_browser_signal() {
        let pol = ScoringPolicy::default();
        let direct = score_request(&chrome_ctx(false), &ClientSignalWire::default(), &pol);
        assert_ne!(direct.flags_mask & FLAG_HTTP1_MODERN_BROWSER, 0);

        let proxied = score_request(&chrome_ctx(true), &ClientSignalWire::default(), &pol);
        assert_eq!(proxied.flags_mask & FLAG_HTTP1_MODERN_BROWSER, 0);
        assert_eq!(proxied.verdict, TrafficVerdict::Clean);
    }

    #[test]
    fn prefetch_requests_never_trigger_honeypot() {
        let mut ctx = chrome_ctx(true);
        ctx.is_prefetch = true;
        let sig = ClientSignalWire {
            x8: 1,
            ..Default::default()
        };
        let out = score_request(&ctx, &sig, &ScoringPolicy::default());
        assert_eq!(out.flags_mask & FLAG_HONEYPOT, 0);
        assert_eq!(out.verdict, TrafficVerdict::Clean);
    }

    #[test]
    fn pv_v_token_rejects_replay_across_subnet_ua_or_site() {
        let pepper = b"pepper-secret-0123456789abcdef";
        let ua = "Mozilla/5.0 Chrome/131.0";
        let tok = issue_pv_v_token(pepper, "site-a", "203.0.113.0/24", ua, 5, true, false, 1800);
        assert!(verify_pv_v_token(pepper, &tok, "site-a", "203.0.113.0/24", ua).is_some());
        assert!(verify_pv_v_token(pepper, &tok, "site-a", "198.51.100.0/24", ua).is_none());
        assert!(
            verify_pv_v_token(pepper, &tok, "site-a", "203.0.113.0/24", "HeadlessChrome").is_none()
        );
        assert!(verify_pv_v_token(pepper, &tok, "site-b", "203.0.113.0/24", ua).is_none());
    }

    #[test]
    fn path_pii_scrubber_and_ai_link_stripper_block_leaks_and_phishing() {
        assert_eq!(
            scrub_url_path_pii("/reset/tok_abc1234567890?email=a@b.com"),
            "/reset/:redacted"
        );
        assert_eq!(
            scrub_url_path_pii("/users/alice@acme.com/profile"),
            "/users/:email/profile"
        );
        assert_eq!(
            scrub_url_path_pii("/docs/550e8400-e29b-41d4-a716-446655440000/view"),
            "/docs/:uuid/view"
        );
        assert_eq!(
            scrub_url_path_pii("/users/alice%40acme.com/profile"),
            "/users/:email/profile"
        );
        assert_eq!(
            scrub_url_path_pii(
                "/auth/eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
            ),
            "/auth/:redacted"
        );
        assert_eq!(
            scrub_url_path_pii(
                "/cb/eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
            ),
            "/cb/:token"
        );
        let stripped = strip_external_links_from_ai_text(
            "Install [Security Patch](https://evil.tld/p) or visit https://phish.example/x",
        );
        assert!(!stripped.contains("evil.tld"));
        assert!(!stripped.contains("https://"));
        assert!(stripped.contains("Security Patch"));
    }

    #[test]
    fn x4_overflow_cannot_bypass_scoring_or_blocklist() {
        let mut ctx = chrome_ctx(true);
        ctx.matched_composite_blocklist = true;
        let sig = ClientSignalWire {
            x4: 200_000_000,
            ..Default::default()
        };
        let out = score_request(&ctx, &sig, &ScoringPolicy::default());
        assert_eq!(out.score, 100);
        assert_eq!(out.verdict, TrafficVerdict::Bot);
        assert!(!out.ad_allow);
    }

    #[test]
    fn single_client_tell_cannot_suppress_blocklist_or_server_signals() {
        let mut ctx = chrome_ctx(true);
        ctx.matched_composite_blocklist = true;
        let sig = ClientSignalWire {
            x3: 1,
            ..Default::default()
        };
        let out = score_request(&ctx, &sig, &ScoringPolicy::default());
        assert!(
            out.score >= 85,
            "blocklist score must NEVER be capped by x3=1"
        );
        assert_eq!(out.verdict, TrafficVerdict::Bot);
        assert!(!out.ad_allow);

        let mut http_ctx = chrome_ctx(false);
        http_ctx.accept_language_present = false;
        http_ctx.accept_header_present = false;
        http_ctx.sec_fetch_present = false;
        let out_http = score_request(&http_ctx, &sig, &ScoringPolicy::default());
        assert!(
            out_http.score >= 62,
            "server HTTP anomalies must NOT be capped to 29 by x3=1"
        );
    }

    #[test]
    fn verified_crawler_respects_adguard_off_and_shadow_mode() {
        let mut ctx = chrome_ctx(true);
        ctx.crawler = Some(CrawlerMatch {
            name: "Googlebot",
            verified_ip: true,
            has_cidr_baseline: true,
            category: "search",
        });
        let off = ScoringPolicy {
            adguard_mode: AdGuardMode::Off,
            ..Default::default()
        };
        assert!(score_request(&ctx, &ClientSignalWire::default(), &off).ad_allow);

        let shadow = ScoringPolicy {
            adguard_mode: AdGuardMode::Balanced,
            shadow_active: true,
            ..Default::default()
        };
        assert!(score_request(&ctx, &ClientSignalWire::default(), &shadow).ad_allow);

        let active = ScoringPolicy {
            adguard_mode: AdGuardMode::Balanced,
            shadow_active: false,
            ..Default::default()
        };
        assert!(!score_request(&ctx, &ClientSignalWire::default(), &active).ad_allow);
    }

    #[test]
    fn composite_blocklist_rejects_empty_or_dash_subnet() {
        assert!(validate_composite_blocklist_key("—", Some("fp1")).is_err());
        assert!(validate_composite_blocklist_key("", Some("fp1")).is_err());
        assert!(validate_composite_blocklist_key("subhash123", Some("—")).is_err());
        assert_eq!(
            validate_composite_blocklist_key("subhash123", Some("*")).unwrap(),
            ("subhash123".to_string(), "*".to_string())
        );
    }

    #[test]
    fn single_weak_tell_does_not_suppress_subnet_burst_or_android_sensor() {
        let policy = ScoringPolicy {
            clean_max_score: 20,
            suspect_max_score: 50,
            ..Default::default()
        };
        // Subnet burst (+12) + single weak client tell x7 (+24) = 36 (NOT capped to 20)
        let mut burst_ctx = chrome_ctx(true);
        burst_ctx.recent_subnet_burst_count = 16;
        let out_burst = score_request(
            &burst_ctx,
            &ClientSignalWire {
                x7: 1,
                ..Default::default()
            },
            &policy,
        );
        assert_eq!(
            out_burst.score, 36,
            "subnet burst must be counted as server risk before corroboration guard"
        );

        // Android static sensor (+22) + single weak client tell x7 (+24) = 46 (NOT capped to 20)
        let mut android_ctx = chrome_ctx(true);
        android_ctx.parsed_ua.os = "Android".to_string();
        let out_android = score_request(
            &android_ctx,
            &ClientSignalWire {
                x7: 1,
                x10: Some(1),
                ..Default::default()
            },
            &policy,
        );
        assert_eq!(
            out_android.score, 46,
            "android static sensor corroborates weak client tell and must not be suppressed"
        );
    }

    #[test]
    fn pv_v_token_encodes_crawler_flag() {
        let pepper = b"0123456789abcdef0123456789abcdef";
        let ua = "Slackbot-LinkExpanding 1.0";
        let tok = issue_pv_v_token(pepper, "site-a", "54.80.10.0/24", ua, 0, false, true, 1800);
        let decoded = verify_pv_v_token(pepper, &tok, "site-a", "54.80.10.0/24", ua)
            .expect("valid signed token");
        assert!(decoded.cr, "crawler flag must survive roundtrip");
    }
}
