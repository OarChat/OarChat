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
        let ua_identity: Option<(&'static str, &'static str, bool)> = if ua_l.contains("googlebot")
            || ua_l.contains("google-inspectiontool")
            || ua_l.contains("google-extended")
        {
            Some(("Googlebot", "search", true))
        } else if ua_l.contains("bingbot") || ua_l.contains("adidxbot") {
            Some(("Bingbot", "search", true))
        } else if ua_l.contains("oai-searchbot") || ua_l.contains("chatgpt-user") {
            Some(("OAI-SearchBot", "ai", true))
        } else if ua_l.contains("gptbot") {
            Some(("GPTBot", "ai", true))
        } else if ua_l.contains("claudebot")
            || ua_l.contains("claude-web")
            || ua_l.contains("anthropic-ai")
        {
            Some(("ClaudeBot", "ai", true))
        } else if ua_l.contains("perplexitybot") || ua_l.contains("perplexity-user") {
            Some(("PerplexityBot", "ai", true))
        } else if ua_l.contains("applebot") {
            Some(("Applebot", "search", true))
        } else if ua_l.contains("baiduspider") {
            Some(("Baiduspider", "search", true))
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

        let ip_hit = self.lookup_ip(canon);
        let verified = match ip_hit {
            Some((ip_name, _)) => {
                ip_name == name
                    || (name == "OAI-SearchBot" && ip_name == "GPTBot")
                    || (name == "GPTBot" && ip_name == "OAI-SearchBot")
            }
            None => false,
        };
        Some(CrawlerMatch {
            name,
            verified_ip: verified,
            has_cidr_baseline,
            category: cat,
        })
    }

    fn lookup_ip(&self, ip: IpAddr) -> Option<(&'static str, &'static str)> {
        for (net, name, cat) in BUILTIN_CRAWLER_CIDRS.iter() {
            if net.contains(ip) {
                return Some((*name, *cat));
            }
        }
        if let Ok(guard) = self.dynamic_cidrs.read() {
            for (net, name, cat) in guard.iter() {
                if net.contains(ip) {
                    return Some((*name, *cat));
                }
            }
        }
        None
    }

    /// Best-effort refresh of official Googlebot / OpenAI IP ranges (called only when
    /// `!air_gapped_offline`). Network failures simply keep the offline baseline intact.
    pub async fn refresh_official_ranges(&self, http: &reqwest::Client) -> usize {
        const SOURCES: &[(&str, &str, &str)] = &[
            (
                "https://developers.google.com/static/search/apis/ipranges/googlebot.json",
                "Googlebot",
                "search",
            ),
            ("https://openai.com/gptbot.json", "GPTBot", "ai"),
            ("https://openai.com/searchbot.json", "OAI-SearchBot", "ai"),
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
            let Ok(json) = resp.json::<serde_json::Value>().await else {
                continue;
            };
            if let Some(prefixes) = json.get("prefixes").and_then(serde_json::Value::as_array) {
                for item in prefixes.iter().take(2048) {
                    let raw = item
                        .get("ipv4Prefix")
                        .or_else(|| item.get("ipv6Prefix"))
                        .and_then(serde_json::Value::as_str);
                    if let Some(cidr) = raw
                        && let Ok(net) = parse_cidr_or_ip(cidr)
                    {
                        loaded.push((net, name, cat));
                    }
                }
            }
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
    } else if l.contains("micromessenger") {
        "WeChat"
    } else if is_automation_ua {
        "Script/Bot"
    } else {
        "Other"
    }
    .to_string();

    let os = if l.contains("iphone") || l.contains("ipad") || l.contains("ios") {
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

/// Normalizes a raw HTTP Referer URL into a clean source host or AI referrer label.
pub fn normalize_referrer_host(raw: Option<&str>, own_domain: &str) -> (String, bool) {
    let Some(r) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return ("Direct".to_string(), false);
    };
    let host = if let Ok(u) = reqwest::Url::parse(r) {
        u.host_str().unwrap_or_default().to_ascii_lowercase()
    } else {
        r.split('/').next().unwrap_or_default().to_ascii_lowercase()
    };
    let host = host.trim_start_matches("www.").to_string();
    let own = own_domain
        .trim()
        .to_ascii_lowercase()
        .trim_start_matches("www.")
        .to_string();
    if host.is_empty() || host == own {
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
    fn recognizes_ai_referrers() {
        assert_eq!(
            normalize_referrer_host(Some("https://chatgpt.com/c/abc"), "oarchat.com"),
            ("chatgpt.com".to_string(), true)
        );
        assert_eq!(
            normalize_referrer_host(Some("https://www.oarchat.com/docs"), "oarchat.com"),
            ("Direct".to_string(), false)
        );
    }
}
