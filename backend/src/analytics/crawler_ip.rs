//! Verified official search & AI crawler IP matching (with built-in offline CIDR
//! baseline for air-gapped & China-mainland environments) plus User-Agent and
//! Referrer taxonomy parsers.

use crate::dynamic_config::{IpNet, parse_cidr_or_ip};
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, RwLock};

#[derive(Debug, Clone)]
pub struct CrawlerMatch {
    pub name: &'static str,
    pub verified_ip: bool,
    /// True only for crawler families that have authoritative CIDR prefixes in our baseline/dynamic list.
    pub has_cidr_baseline: bool,
    pub category: &'static str, // "search" | "ai" | "social" | "monitor"
}

/// Built-in offline baseline of official crawler CIDRs so air-gapped and China-mainland
/// deployments accurately verify official search & AI bots with zero outbound internet calls.
static BUILTIN_CRAWLER_CIDRS: LazyLock<Vec<(IpNet, &'static str, &'static str)>> =
    LazyLock::new(|| {
        let raw: &[(&str, &str, &str)] = &[
            // Googlebot official public ranges (developers.google.com/search/apis/ipranges/googlebot.json)
            ("66.249.64.0/19", "Googlebot", "search"),
            ("64.233.173.0/24", "Googlebot", "search"),
            ("34.100.182.96/28", "Googlebot", "search"),
            ("34.101.50.144/28", "Googlebot", "search"),
            ("2001:4860:4801::/48", "Googlebot", "search"),
            // Bingbot official public ranges
            ("157.55.39.0/24", "Bingbot", "search"),
            ("207.46.13.0/24", "Bingbot", "search"),
            ("40.77.167.0/24", "Bingbot", "search"),
            ("13.66.139.0/24", "Bingbot", "search"),
            ("52.167.144.0/24", "Bingbot", "search"),
            // OpenAI GPTBot & OAI-SearchBot official published blocks
            ("20.171.206.0/24", "GPTBot", "ai"),
            ("20.171.207.0/24", "GPTBot", "ai"),
            ("4.227.36.0/25", "GPTBot", "ai"),
            ("52.230.152.0/24", "GPTBot", "ai"),
            ("20.15.240.64/28", "GPTBot", "ai"),
            ("20.15.240.80/28", "GPTBot", "ai"),
            ("20.15.240.96/28", "GPTBot", "ai"),
            ("20.15.240.176/28", "GPTBot", "ai"),
            ("20.15.241.0/28", "GPTBot", "ai"),
            ("20.15.242.128/28", "GPTBot", "ai"),
            ("20.15.242.144/28", "GPTBot", "ai"),
            ("20.15.242.192/28", "GPTBot", "ai"),
            ("74.7.227.0/25", "OAI-SearchBot", "ai"),
            ("135.234.64.0/24", "OAI-SearchBot", "ai"),
            ("20.42.10.176/28", "OAI-SearchBot", "ai"),
            // Anthropic ClaudeBot
            ("160.79.104.0/23", "ClaudeBot", "ai"),
            ("2607:6bc0::/48", "ClaudeBot", "ai"),
            // PerplexityBot
            ("18.97.1.224/27", "PerplexityBot", "ai"),
            ("107.20.236.150/32", "PerplexityBot", "ai"),
            ("3.224.62.45/32", "PerplexityBot", "ai"),
            // Applebot official published prefixes (search.developer.apple.com/applebot.json)
            // NEVER use the entire Apple 17.0.0.0/8 allocation!
            ("17.241.75.0/24", "Applebot", "search"),
            ("17.241.192.0/20", "Applebot", "search"),
            ("17.241.208.0/20", "Applebot", "search"),
            ("17.222.81.0/24", "Applebot", "search"),
            ("17.246.15.0/24", "Applebot", "search"),
            ("17.246.19.0/24", "Applebot", "search"),
            ("17.246.23.0/24", "Applebot", "search"),
            ("2620:149:a44::/48", "Applebot", "search"),
            ("2a01:b740:a42::/48", "Applebot", "search"),
            // Baiduspider
            ("116.179.32.0/20", "Baiduspider", "search"),
            ("180.76.15.0/24", "Baiduspider", "search"),
            ("220.181.108.0/24", "Baiduspider", "search"),
        ];
        raw.iter()
            .filter_map(|&(cidr, name, cat)| parse_cidr_or_ip(cidr).ok().map(|n| (n, name, cat)))
            .collect()
    });

type CrawlerCidrList = Vec<(IpNet, &'static str, &'static str)>;

/// Runtime crawler IP directory (starts with built-in offline baseline; optionally appends
/// refreshed CIDRs when online & non-air-gapped).
#[derive(Debug, Clone)]
pub struct CrawlerIpDirectory {
    dynamic_cidrs: Arc<RwLock<CrawlerCidrList>>,
}

impl Default for CrawlerIpDirectory {
    fn default() -> Self {
        Self::new()
    }
}

impl CrawlerIpDirectory {
    pub fn new() -> Self {
        Self {
            dynamic_cidrs: Arc::new(RwLock::new(Vec::new())),
        }
    }

    pub fn baseline_count(&self) -> usize {
        BUILTIN_CRAWLER_CIDRS.len() + self.dynamic_cidrs.read().map(|g| g.len()).unwrap_or(0)
    }

    /// Classifies an incoming request as an official verified crawler or spoofed/unverified crawler.
    pub fn match_crawler(&self, ip: IpAddr, ua: &str) -> Option<CrawlerMatch> {
        let canon = crate::net_guard::canonicalize_ip(ip);
        let ua_l = ua.to_ascii_lowercase();

        // 1. Check UA signature first to detect known crawler identities.
        // Tuple: (name, category, has_cidr_baseline)
        // NOTE: `has_cidr_baseline` MUST only be true when we hold an authoritative prefix set
        // (either embedded complete blocks like Googlebot/OpenAI or dynamically refreshed official feeds)
        // so real Bingbot/Applebot/ClaudeBot/PerplexityBot/Baiduspider on unembedded subnets are not
        // falsely penalized as `FLAG_SPOOFED_CRAWLER (+45)` when offline!
        let ua_identity: Option<(&'static str, &'static str, bool)> = if ua_l.contains("googlebot")
            || ua_l.contains("google-inspectiontool")
            || ua_l.contains("google-extended")
        {
            Some(("Googlebot", "search", true))
        } else if ua_l.contains("bingbot") || ua_l.contains("adidxbot") {
            Some(("Bingbot", "search", self.has_dynamic_cidrs_for("Bingbot")))
        } else if ua_l.contains("oai-searchbot") {
            Some(("OAI-SearchBot", "ai", true))
        } else if ua_l.contains("chatgpt-user") {
            Some((
                "ChatGPT-User",
                "ai",
                self.has_dynamic_cidrs_for("ChatGPT-User"),
            ))
        } else if ua_l.contains("gptbot") {
            Some(("GPTBot", "ai", true))
        } else if ua_l.contains("claudebot")
            || ua_l.contains("claude-web")
            || ua_l.contains("anthropic-ai")
        {
            Some(("ClaudeBot", "ai", self.has_dynamic_cidrs_for("ClaudeBot")))
        } else if ua_l.contains("perplexity-user") {
            Some((
                "Perplexity-User",
                "ai",
                self.has_dynamic_cidrs_for("Perplexity-User"),
            ))
        } else if ua_l.contains("perplexitybot") {
            Some((
                "PerplexityBot",
                "ai",
                self.has_dynamic_cidrs_for("PerplexityBot"),
            ))
        } else if ua_l.contains("applebot") {
            Some(("Applebot", "search", self.has_dynamic_cidrs_for("Applebot")))
        } else if ua_l.contains("baiduspider") {
            Some((
                "Baiduspider",
                "search",
                self.has_dynamic_cidrs_for("Baiduspider"),
            ))
        } else if ua_l.contains("bytespider") {
            Some(("Bytespider", "ai", false))
        } else if ua_l.contains("duckduckbot") {
            Some(("DuckDuckBot", "search", false))
        } else if ua_l.contains("yandexbot") {
            Some(("YandexBot", "search", false))
        } else if ua_l.contains("twitterbot")
            || ua_l.contains("facebookexternalhit")
            || ua_l.contains("linkedinbot")
            || ua_l.contains("slackbot")
            || ua_l.contains("telegrambot")
            || ua_l.contains("discordbot")
        {
            Some(("SocialPreviewBot", "social", false))
        } else {
            None
        };

        let Some((name, cat, has_cidr_baseline)) = ua_identity else {
            // NEVER classify a normal human browser UA as a verified crawler purely by IP range (High #16).
            return None;
        };

        let verified = self.ip_matches_family(canon, name);
        Some(CrawlerMatch {
            name,
            verified_ip: verified,
            has_cidr_baseline,
            category: cat,
        })
    }

    fn has_dynamic_cidrs_for(&self, target_name: &str) -> bool {
        self.dynamic_cidrs
            .read()
            .map(|g| g.iter().any(|(_, name, _)| *name == target_name))
            .unwrap_or(false)
    }

    fn ip_matches_family(&self, ip: IpAddr, target_name: &str) -> bool {
        let matches_name = |ip_name: &str| {
            ip_name == target_name
                || (target_name == "OAI-SearchBot" && ip_name == "GPTBot")
                || (target_name == "GPTBot" && ip_name == "OAI-SearchBot")
        };
        if BUILTIN_CRAWLER_CIDRS
            .iter()
            .any(|(net, name, _)| matches_name(name) && net.contains(ip))
        {
            return true;
        }
        if let Ok(guard) = self.dynamic_cidrs.read() {
            return guard
                .iter()
                .any(|(net, name, _)| matches_name(name) && net.contains(ip));
        }
        false
    }

    /// Best-effort refresh of official Googlebot / OpenAI IP ranges (called only when
    /// `!air_gapped_offline`). Network failures simply keep the offline baseline intact.
    /// Uses bounded response reads (512 KiB max) and rejects overly broad CIDRs (IPv4 < /8, IPv6 < /16).
    pub async fn refresh_official_ranges(&self, http: &reqwest::Client) -> usize {
        const MAX_CRAWLER_LIST_BYTES: usize = 512 * 1024;
        const SOURCES: &[(&str, &str, &str)] = &[
            (
                "https://developers.google.com/static/search/apis/ipranges/googlebot.json",
                "Googlebot",
                "search",
            ),
            (
                "https://www.bing.com/toolbox/bingbot.json",
                "Bingbot",
                "search",
            ),
            (
                "https://search.developer.apple.com/applebot.json",
                "Applebot",
                "search",
            ),
            ("https://openai.com/gptbot.json", "GPTBot", "ai"),
            ("https://openai.com/searchbot.json", "OAI-SearchBot", "ai"),
            ("https://openai.com/chatgpt-user.json", "ChatGPT-User", "ai"),
            (
                "https://www.perplexity.ai/perplexitybot.json",
                "PerplexityBot",
                "ai",
            ),
            (
                "https://www.perplexity.ai/perplexity-user.json",
                "Perplexity-User",
                "ai",
            ),
        ];

        let mut loaded = Vec::new();
        for &(url, name, cat) in SOURCES {
            let Ok(parsed) = reqwest::Url::parse(url) else {
                continue;
            };
            if crate::net_guard::ensure_ssrf_safe_url(&parsed, false).is_err() {
                continue;
            }
            let Ok(resp) = http.get(parsed).send().await else {
                continue;
            };
            if !resp.status().is_success() {
                continue;
            }
            let Ok(body) =
                crate::net_guard::read_bounded_response_bytes(resp, MAX_CRAWLER_LIST_BYTES).await
            else {
                continue;
            };
            loaded.extend(parse_official_prefixes_json(&body, name, cat));
        }
        let count = loaded.len();
        if count > 0
            && let Ok(mut guard) = self.dynamic_cidrs.write()
        {
            *guard = loaded;
        }
        count
    }
}

/// Parses a crawler CIDR entry while rejecting overly broad prefixes (IPv4 < `/8`, IPv6 < `/16`)
/// so a compromised or misconfigured remote prefix list can never whitelist the entire internet.
pub fn parse_safe_crawler_cidr(raw: &str) -> Option<IpNet> {
    let net = parse_cidr_or_ip(raw).ok()?;
    let acceptable = match net {
        IpNet::V4 { mask, .. } => mask.count_ones() >= 8,
        IpNet::V6 { mask, .. } => mask.count_ones() >= 16,
    };
    acceptable.then_some(net)
}

fn parse_official_prefixes_json(
    body: &[u8],
    name: &'static str,
    cat: &'static str,
) -> CrawlerCidrList {
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(prefixes) = json.get("prefixes").and_then(serde_json::Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in prefixes.iter().take(2048) {
        let raw = item
            .get("ipv4Prefix")
            .or_else(|| item.get("ipv6Prefix"))
            .and_then(serde_json::Value::as_str);
        if let Some(cidr) = raw
            && let Some(net) = parse_safe_crawler_cidr(cidr)
        {
            out.push((net, name, cat));
        }
    }
    out
}

/// Parsed User-Agent taxonomy for analytics breakdowns.
#[derive(Debug, Clone)]
pub struct ParsedUserAgent {
    pub browser: String,
    pub os: String,
    pub device: String, // "Desktop" | "Mobile" | "Tablet"
    pub is_modern_browser: bool,
    pub is_automation_ua: bool,
}

pub fn parse_user_agent(ua: &str) -> ParsedUserAgent {
    let l = ua.to_ascii_lowercase();
    let is_automation_ua = l.is_empty()
        || l.contains("headlesschrome")
        || l.contains("phantomjs")
        || l.contains("selenium")
        || l.contains("puppeteer")
        || l.contains("playwright")
        || l.contains("scrapy")
        || l.contains("curl/")
        || l.contains("wget/")
        || l.contains("python-requests")
        || l.contains("go-http-client")
        || l.contains("libwww")
        || l.contains("httpclient")
        || l.contains("node-fetch")
        || l.contains("undici");

    let browser = if l.contains("headlesschrome") {
        "HeadlessChrome"
    } else if l.contains("micromessenger") {
        // Must precede Chrome/Safari because WeChat WebView includes `Chrome/... Safari/... MicroMessenger/...`
        "WeChat"
    } else if l.contains("edg/") || l.contains("edga/") || l.contains("edgios/") {
        "Edge"
    } else if l.contains("opr/") || l.contains("opera") {
        "Opera"
    } else if l.contains("firefox/") || l.contains("fxios/") {
        "Firefox"
    } else if l.contains("chrome/") || l.contains("crios/") {
        "Chrome"
    } else if l.contains("safari/") && !l.contains("chrome") {
        "Safari"
    } else if is_automation_ua {
        "Script/Bot"
    } else {
        "Other"
    }
    .to_string();

    // Avoid bare `l.contains("ios")` which falsely matches `"axios/1.7"`, `"nagios"`, `"helios"`.
    let is_apple_ios = l.contains("iphone")
        || l.contains("ipad")
        || l.contains("ipod")
        || l.contains("cpu os ")
        || l.contains("like mac os x")
        || l.contains("crios/")
        || l.contains("fxios/")
        || l.contains("edgios/");

    let os = if is_apple_ios {
        "iOS"
    } else if l.contains("android") {
        "Android"
    } else if l.contains("mac os x") || l.contains("macintosh") {
        "macOS"
    } else if l.contains("windows") {
        "Windows"
    } else if l.contains("cros") {
        "ChromeOS"
    } else if l.contains("linux") {
        "Linux"
    } else {
        "Other"
    }
    .to_string();

    let device = if l.contains("ipad")
        || l.contains("tablet")
        || (l.contains("android") && !l.contains("mobile"))
    {
        "Tablet"
    } else if l.contains("mobile") || l.contains("iphone") || l.contains("android") {
        "Mobile"
    } else {
        "Desktop"
    }
    .to_string();

    let is_modern_browser = matches!(browser.as_str(), "Chrome" | "Safari" | "Firefox" | "Edge");

    ParsedUserAgent {
        browser,
        os,
        device,
        is_modern_browser,
        is_automation_ua,
    }
}

/// Validates RFC 3986 URI scheme syntax: `ALPHA *( ALPHA / DIGIT / "+" / "-" / "." )`.
fn is_valid_rfc3986_scheme(s: &str) -> bool {
    let bytes = s.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Returns true for non-web / non-hierarchical schemes that must never resolve to a referrer host.
fn is_non_web_referrer_scheme(s: &str) -> bool {
    matches!(
        s.to_ascii_lowercase().as_str(),
        "about" | "data" | "javascript" | "mailto" | "vbscript" | "file" | "blob" | "tel" | "urn"
    )
}

pub fn host_matches_own_domain(host: &str, own_domain: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let h = h.trim_start_matches("www.");
    let own_norm = own_domain.trim().trim_end_matches('.').to_ascii_lowercase();
    if let Some(suffix) = own_norm.strip_prefix("*.") {
        let suffix = suffix.trim_start_matches("www.");
        !suffix.is_empty() && (h == suffix || h.ends_with(&format!(".{suffix}")))
    } else {
        let own = own_norm.trim_start_matches("www.");
        !own.is_empty() && h == own
    }
}

/// Normalizes a raw HTTP Referer URL against ALL configured `allowed_domains` for a site
/// so cross-subdomain / multi-domain internal transitions classify as `"Direct"` rather than
/// external self-referrals.
pub fn normalize_referrer_host_for_domains(
    raw: Option<&str>,
    allowed_domains: &[String],
    fallback_domain: &str,
) -> (String, bool) {
    let primary = allowed_domains
        .first()
        .map(String::as_str)
        .unwrap_or(fallback_domain);
    let (host, is_ai) = normalize_referrer_host(raw, primary);
    if host != "Direct"
        && allowed_domains
            .iter()
            .skip(1)
            .any(|d| host_matches_own_domain(&host, d))
    {
        return ("Direct".to_string(), false);
    }
    (host, is_ai)
}

/// Normalizes an explicit `utm_source` tag (e.g. `"newsletter"`, `"github"`, `"https://partner.com/x"`).
/// Preserves bare campaign source labels without mangling them as URLs, while extracting clean hostnames
/// when the caller passed a full URL or domain.
pub fn normalize_source_label(
    raw_utm_source: &str,
    allowed_domains: &[String],
    fallback_domain: &str,
) -> Option<(String, bool)> {
    let trimmed: String = raw_utm_source
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.contains("://") || trimmed.contains('/') || trimmed.contains('.') {
        let (h, is_ai) =
            normalize_referrer_host_for_domains(Some(&trimmed), allowed_domains, fallback_domain);
        if h == "Direct" {
            return None;
        }
        return Some((h, is_ai));
    }
    let clean = trimmed.to_ascii_lowercase();
    let mapped_ai = matches!(
        clean.as_str(),
        "chatgpt" | "openai" | "perplexity" | "claude" | "gemini" | "copilot" | "deepseek"
    );
    Some((clean, mapped_ai))
}

/// Normalizes a raw HTTP Referer URL into a clean, bounded, control-char-free source host
/// or AI referrer label, handling scheme-less `host:port/path`, `?query`/`#fragment`, IPv6,
/// NUL/control bytes, oversized strings, and wildcard `*.example.com` own-domain matching.
pub fn normalize_referrer_host(raw: Option<&str>, own_domain: &str) -> (String, bool) {
    let Some(r) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return ("Direct".to_string(), false);
    };

    // Only treat `://` as a scheme delimiter when the prefix satisfies RFC 3986 scheme syntax,
    // so embedded URLs in queries/fragments/opaque schemes (e.g. `partner.com/p?next=https://...`,
    // `about:blank#https://...`, `javascript:alert('https://...')`) never hijack host extraction.
    let valid_scheme_split = r
        .split_once("://")
        .filter(|(scheme, _)| is_valid_rfc3986_scheme(scheme));
    if let Some((scheme, _)) = valid_scheme_split
        && is_non_web_referrer_scheme(scheme)
    {
        return ("Direct".to_string(), false);
    }

    let raw_host_owned: String = if valid_scheme_split.is_some()
        && let Ok(u) = reqwest::Url::parse(r)
        && let Some(h) = u.host_str()
    {
        h.to_string()
    } else {
        let (candidate, has_authority_prefix) = if let Some((_, after_scheme)) = valid_scheme_split
        {
            (after_scheme, true)
        } else if let Some(after_proto_rel) = r.strip_prefix("//") {
            if after_proto_rel.starts_with('/') {
                ("", false)
            } else {
                (after_proto_rel, true)
            }
        } else {
            (r, false)
        };
        let authority = candidate
            .split(['/', '?', '#'])
            .next()
            .unwrap_or_default()
            .trim();
        let host_port = if has_authority_prefix {
            authority.rsplit('@').next().unwrap_or(authority).trim()
        } else if authority.contains('@') {
            // Without an explicit `scheme://` or `//` authority prefix, `@` indicates an opaque
            // identifier such as `mailto:user@chatgpt.com` rather than `userinfo@host`.
            ""
        } else {
            authority
        };
        if let Some(after_lb) = host_port.strip_prefix('[') {
            if let Some((ipv6, _)) = after_lb.split_once(']') {
                format!("[{ipv6}]")
            } else {
                after_lb.to_string()
            }
        } else if let Some((h, port_part)) = host_port.split_once(':') {
            if !port_part.contains(':') {
                // Single colon: treat as `host:port` ONLY if not a known non-web scheme and the
                // port is numeric (or empty); `about:blank`, `data:text`, `javascript:alert(1)`
                // have no host.
                let port_clean =
                    port_part.trim_matches(|c: char| c.is_control() || c.is_whitespace());
                if (!has_authority_prefix && is_non_web_referrer_scheme(h))
                    || !(port_clean.is_empty() || port_clean.bytes().all(|b| b.is_ascii_digit()))
                {
                    String::new()
                } else {
                    h.to_string()
                }
            } else if host_port.parse::<std::net::Ipv6Addr>().is_ok() {
                // Bare IPv6 address (multiple colons)
                host_port.to_string()
            } else {
                // Multi-colon opaque URI such as `javascript:alert('https:` or `urn:isbn:...`
                String::new()
            }
        } else {
            host_port.to_string()
        }
    };

    // Strip all control characters (including NUL `\0`, CR, LF, C0/DEL) and whitespace in BOTH
    // branches, lowercase, strip trailing dot and leading `www.`, and strictly bound to 128 chars.
    let cleaned: String = raw_host_owned
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace())
        .map(|c| c.to_ascii_lowercase())
        .take(136)
        .collect();
    let host_trimmed = cleaned.trim_end_matches('.').trim_start_matches("www.");
    let host: String = host_trimmed.chars().take(128).collect();

    if host.is_empty() || host_matches_own_domain(&host, own_domain) {
        return ("Direct".to_string(), false);
    }
    let is_ai = matches!(
        host.as_str(),
        "chatgpt.com"
            | "chat.openai.com"
            | "perplexity.ai"
            | "claude.ai"
            | "gemini.google.com"
            | "copilot.microsoft.com"
            | "kimi.moonshot.cn"
            | "chat.deepseek.com"
            | "poe.com"
            | "you.com"
    ) || host.ends_with(".perplexity.ai")
        || host.ends_with(".chatgpt.com");
    (host, is_ai)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_official_googlebot_and_catches_spoofed_googlebot() {
        let dir = CrawlerIpDirectory::new();
        let real = dir
            .match_crawler(
                "66.249.66.1".parse().unwrap(),
                "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
            )
            .unwrap();
        assert_eq!(real.name, "Googlebot");
        assert!(real.verified_ip);

        let fake = dir
            .match_crawler(
                "54.72.10.20".parse().unwrap(),
                "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)",
            )
            .unwrap();
        assert_eq!(fake.name, "Googlebot");
        assert!(!fake.verified_ip);
        assert!(fake.has_cidr_baseline);

        // Normal human browser on Apple/Google IP must NEVER be misclassified as crawler (High #16)
        assert!(
            dir.match_crawler(
                "17.10.20.30".parse().unwrap(),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 Safari/605.1.15"
            )
            .is_none()
        );
        assert!(
            dir.match_crawler(
                "66.249.66.1".parse().unwrap(),
                "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/131.0.0.0 Safari/537.36"
            )
            .is_none()
        );

        // Crawlers without authoritative CIDR lists are NOT marked has_cidr_baseline (Item #33)
        let social = dir
            .match_crawler(
                "198.51.100.5".parse().unwrap(),
                "Slackbot-LinkExpanding 1.0",
            )
            .unwrap();
        assert_eq!(social.name, "SocialPreviewBot");
        assert!(!social.has_cidr_baseline);
    }

    #[test]
    fn chatgpt_user_is_not_falsely_penalized_without_loaded_cidrs_and_verifies_when_loaded() {
        let dir = CrawlerIpDirectory::new();
        let ua = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko); compatible; ChatGPT-User/1.0; +https://openai.com/bot";

        // Cold-start / air-gapped: no dynamic ChatGPT-User CIDRs loaded yet -> has_cidr_baseline=false
        let cold = dir
            .match_crawler("23.98.142.180".parse().unwrap(), ua)
            .unwrap();
        assert_eq!(cold.name, "ChatGPT-User");
        assert!(!cold.has_cidr_baseline);
        assert!(!cold.verified_ip);

        // Once official ChatGPT-User prefixes are loaded, has_cidr_baseline becomes true.
        let body =
            br#"{"prefixes":[{"ipv4Prefix":"23.98.142.176/28"},{"ipv4Prefix":"0.0.0.0/0"}]}"#;
        let parsed = parse_official_prefixes_json(body, "ChatGPT-User", "ai");
        assert_eq!(parsed.len(), 1, "overly broad 0.0.0.0/0 must be dropped");
        *dir.dynamic_cidrs.write().unwrap() = parsed;

        let verified = dir
            .match_crawler("23.98.142.180".parse().unwrap(), ua)
            .unwrap();
        assert_eq!(verified.name, "ChatGPT-User");
        assert!(verified.has_cidr_baseline);
        assert!(verified.verified_ip);

        let spoofed = dir
            .match_crawler("198.51.100.42".parse().unwrap(), ua)
            .unwrap();
        assert_eq!(spoofed.name, "ChatGPT-User");
        assert!(spoofed.has_cidr_baseline);
        assert!(!spoofed.verified_ip);
    }

    #[test]
    fn perplexity_user_is_isolated_from_perplexitybot_partial_refresh() {
        let dir = CrawlerIpDirectory::new();
        let bot_ua = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; PerplexityBot/1.0; +https://perplexity.ai/perplexitybot)";
        let user_ua = "Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; Perplexity-User/1.0; +https://perplexity.ai/perplexity-user)";

        // Simulate partial refresh where `perplexitybot.json` succeeded and `perplexity-user.json` failed.
        let bot_body = br#"{"prefixes":[{"ipv4Prefix":"18.97.1.224/27"}]}"#;
        *dir.dynamic_cidrs.write().unwrap() =
            parse_official_prefixes_json(bot_body, "PerplexityBot", "ai");

        let bot_ok = dir
            .match_crawler("18.97.1.230".parse().unwrap(), bot_ua)
            .unwrap();
        assert_eq!(bot_ok.name, "PerplexityBot");
        assert!(bot_ok.has_cidr_baseline);
        assert!(bot_ok.verified_ip);

        // `Perplexity-User` must NOT inherit `PerplexityBot`'s baseline flag and suffer false spoof penalties.
        let user_unloaded = dir
            .match_crawler("203.0.113.10".parse().unwrap(), user_ua)
            .unwrap();
        assert_eq!(user_unloaded.name, "Perplexity-User");
        assert!(!user_unloaded.has_cidr_baseline);
        assert!(!user_unloaded.verified_ip);

        // Once `Perplexity-User` prefixes are loaded, it verifies its own CIDRs independently.
        let user_body = br#"{"prefixes":[{"ipv4Prefix":"203.0.113.0/28"}]}"#;
        dir.dynamic_cidrs
            .write()
            .unwrap()
            .extend(parse_official_prefixes_json(
                user_body,
                "Perplexity-User",
                "ai",
            ));

        let user_ok = dir
            .match_crawler("203.0.113.10".parse().unwrap(), user_ua)
            .unwrap();
        assert_eq!(user_ok.name, "Perplexity-User");
        assert!(user_ok.has_cidr_baseline);
        assert!(user_ok.verified_ip);

        let user_spoofed = dir
            .match_crawler("198.51.100.77".parse().unwrap(), user_ua)
            .unwrap();
        assert_eq!(user_spoofed.name, "Perplexity-User");
        assert!(user_spoofed.has_cidr_baseline);
        assert!(!user_spoofed.verified_ip);
    }

    #[test]
    fn safe_crawler_cidr_rejects_overly_broad_prefixes_and_accepts_valid_ones() {
        for rejected in ["0.0.0.0/0", "10.0.0.0/7", "::/0", "2000::/15"] {
            assert!(
                parse_safe_crawler_cidr(rejected).is_none(),
                "expected overly broad prefix `{rejected}` to be rejected"
            );
        }
        for accepted in [
            "10.0.0.0/8",
            "66.249.64.0/19",
            "107.20.236.150/32",
            "2001::/16",
            "2001:4860:4801::/48",
        ] {
            assert!(
                parse_safe_crawler_cidr(accepted).is_some(),
                "expected valid prefix `{accepted}` to be accepted"
            );
        }
    }

    #[test]
    fn recognizes_ai_referrers_and_sanitizes_malformed_control_oversized_and_wildcard_domains() {
        assert_eq!(
            normalize_referrer_host(Some("https://chatgpt.com/c/abc"), "oarchat.com"),
            ("chatgpt.com".to_string(), true)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://www.oarchat.com/docs"), "oarchat.com"),
            ("Direct".to_string(), false)
        );

        // Scheme-less host:port/page must extract host instead of misclassifying as Direct
        assert_eq!(
            normalize_referrer_host(Some("partner.com:8443/page?a=1#frag"), "oarchat.com"),
            ("partner.com".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("host.example?q=1#f"), "oarchat.com"),
            ("host.example".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("[::1]:8080/page"), "oarchat.com"),
            ("[::1]".to_string(), false)
        );
        // Non-hierarchical schemes without `://` still normalize to Direct
        assert_eq!(
            normalize_referrer_host(Some("about:blank"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("javascript:alert(1)"), "oarchat.com"),
            ("Direct".to_string(), false)
        );

        // NUL byte & control chars must NEVER survive in either Url::parse or fallback branch
        let (nul_fallback, _) =
            normalize_referrer_host(Some("evil\0host\r\n.com:8080/p?x=1\x7f"), "oarchat.com");
        assert_eq!(nul_fallback, "evilhost.com");
        assert!(!nul_fallback.chars().any(char::is_control));

        let (nul_url, _) =
            normalize_referrer_host(Some("https://bad\0host.example/p"), "oarchat.com");
        assert!(!nul_url.contains('\0'));
        assert!(!nul_url.chars().any(char::is_control));

        // 60KiB oversized string must be strictly bounded (<= 128 chars)
        let huge = format!("{}.example.com/path", "a".repeat(61_440));
        let (bounded, _) = normalize_referrer_host(Some(&huge), "oarchat.com");
        assert!(bounded.len() <= 128);
        assert!(!bounded.is_empty());

        // Wildcard `*.example.com` own_domain matches apex and subdomains as Direct
        assert_eq!(
            normalize_referrer_host(Some("https://example.com/home"), "*.example.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://blog.example.com/post"), "*.example.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://www.sub.example.com/a"), "*.example.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://notexample.com/a"), "*.example.com"),
            ("notexample.com".to_string(), false)
        );

        // Embedded `://` inside path/query/fragment/opaque schemes must NOT hijack host extraction
        assert_eq!(
            normalize_referrer_host(
                Some("partner.com/page?next=https://chatgpt.com"),
                "oarchat.com"
            ),
            ("partner.com".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("about:blank#https://chatgpt.com"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("data:text/html,https://chatgpt.com"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("data:text,https://chatgpt.com"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(
                Some("javascript:alert('https://chatgpt.com')"),
                "oarchat.com"
            ),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("javascript://chatgpt.com/%0aalert(1)"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        // `mailto:` and bare emails must NOT strip `user@` into a domain
        assert_eq!(
            normalize_referrer_host(Some("mailto:user@chatgpt.com"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("user@chatgpt.com"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
        // Valid authority prefixes (`scheme://` and `//`) still strip `userinfo@` properly
        assert_eq!(
            normalize_referrer_host(Some("https://user:pass@example.com/a"), "oarchat.com"),
            ("example.com".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("//user@example.com/a"), "oarchat.com"),
            ("example.com".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://user:pass@bad\0host.example/a"), "oarchat.com"),
            ("badhost.example".to_string(), false)
        );
        // Bare IPv6 still works while multi-colon opaque URIs classify as Direct
        assert_eq!(
            normalize_referrer_host(Some("2001:db8::1/page"), "oarchat.com"),
            ("2001:db8::1".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host(Some("urn:isbn:0451450523"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
    }

    #[test]
    fn ua_parser_detects_wechat_on_android_and_does_not_misclassify_axios_as_ios() {
        let wechat_android = parse_user_agent(
            "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Mobile Safari/537.36 MicroMessenger/8.0.50",
        );
        assert_eq!(wechat_android.browser, "WeChat");
        assert_eq!(wechat_android.os, "Android");
        assert_eq!(wechat_android.device, "Mobile");

        let axios = parse_user_agent("axios/1.7.7");
        assert_ne!(axios.os, "iOS");
        assert_eq!(axios.os, "Other");

        let nagios = parse_user_agent("check_http/v2.4.0 (nagios-plugins 2.4.0)");
        assert_ne!(nagios.os, "iOS");

        let iphone = parse_user_agent(
            "Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1",
        );
        assert_eq!(iphone.os, "iOS");
        assert_eq!(iphone.browser, "Safari");
    }

    #[test]
    fn multi_domain_referrer_and_utm_source_label_normalization() {
        let allowed = vec![
            "oarchat.com".to_string(),
            "docs.oarchat.io".to_string(),
            "*.oarchat.app".to_string(),
        ];
        assert_eq!(
            normalize_referrer_host_for_domains(
                Some("https://docs.oarchat.io/guide"),
                &allowed,
                "oarchat.com"
            ),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_referrer_host_for_domains(
                Some("https://eu.oarchat.app/chat"),
                &allowed,
                "oarchat.com"
            ),
            ("Direct".to_string(), false)
        );
        assert_eq!(
            normalize_source_label("Newsletter", &allowed, "oarchat.com"),
            Some(("newsletter".to_string(), false))
        );
        assert_eq!(
            normalize_source_label("ChatGPT", &allowed, "oarchat.com"),
            Some(("chatgpt".to_string(), true))
        );
    }
}
