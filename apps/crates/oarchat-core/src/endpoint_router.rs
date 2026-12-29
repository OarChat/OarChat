use serde::{Deserialize, Serialize};

pub const PREF_PREFERRED_ENDPOINT: &str = "oarchat.network.preferredEndpoint";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointRouterConfig {
    pub global_base_url: String,
    pub cn_base_url: Option<String>,
    pub grace_window_ms: u64,
    pub hysteresis_ms: u64,
    pub failover_threshold: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndpointCandidate {
    pub base_url: String,
    pub healthy: bool,
    pub latency_ms: u64,
}

#[derive(Debug, Clone)]
pub struct EndpointRouter {
    config: EndpointRouterConfig,
    active_url: String,
    consecutive_failures: u32,
}

macro_rules! er_fns {
    ($($vis:vis fn $n:ident($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => { $($vis fn $n($($a)*) $(-> $r)? { $b })* };
}

impl Default for EndpointRouterConfig {
    er_fns! { fn default() -> Self => Self { global_base_url: "http://127.0.0.1:8091".into(), cn_base_url: None, grace_window_ms: 150, hysteresis_ms: 150, failover_threshold: 2 }; }
}
er_fns! {
    fn norm(s: &str) -> String => s.trim().trim_end_matches('/').to_string();
    fn is_https(url: &str) -> bool => url.trim().to_ascii_lowercase().starts_with("https://");
}

impl EndpointRouter {
    er_fns! {
        pub fn new(cfg: EndpointRouterConfig, rem: Option<&str>) -> Self => {
            let g = norm(&cfg.global_base_url);
            let mut cn = cfg.cn_base_url.as_deref().map(norm).filter(|s| !s.is_empty());
            let any_https = is_https(&g) || cn.as_deref().is_some_and(is_https);
            // Security (S4-8): Never retain an insecure `http://` fallback alongside an `https://` endpoint.
            if any_https && cn.as_deref().is_some_and(|u| !is_https(u)) {
                cn = None;
            }
            let active_url = rem
                .map(norm)
                .filter(|u| (*u == g || cn.as_deref() == Some(u.as_str())) && (!any_https || is_https(u)))
                .unwrap_or_else(|| {
                    if !any_https || is_https(&g) {
                        g.clone()
                    } else {
                        cn.clone().unwrap_or_else(|| g.clone())
                    }
                });
            Self { config: EndpointRouterConfig { global_base_url: g, cn_base_url: cn, ..cfg }, active_url, consecutive_failures: 0 }
        };
        pub fn active_url(&self) -> &str => &self.active_url;
        pub fn record_success(&mut self) => self.consecutive_failures = 0;
        pub fn candidates(&self) -> Vec<String> => {
            let require_https = is_https(&self.active_url)
                || is_https(&self.config.global_base_url)
                || self.config.cn_base_url.as_deref().is_some_and(is_https);
            let mut out = Vec::new();
            if !self.config.global_base_url.is_empty() && (!require_https || is_https(&self.config.global_base_url)) {
                out.push(self.config.global_base_url.clone());
            }
            if let Some(cn) = self.config.cn_base_url.as_ref().filter(|c| !c.is_empty() && !out.iter().any(|u| u == *c) && (!require_https || is_https(c))) {
                out.push(cn.clone());
            }
            out
        };
        pub fn is_valid_readyz_response(status: u16, body: &[u8]) -> bool => status == 200 && serde_json::from_slice::<serde_json::Value>(body).ok().and_then(|v| v.get("db")?.as_bool()) == Some(true);
        pub fn select_from_probe_results(&mut self, res: &[EndpointCandidate]) -> Option<String> => {
            let allowed = self.candidates();
            let require_https = is_https(&self.active_url) || allowed.iter().any(|u| is_https(u));
            let best = res
                .iter()
                .filter(|r| {
                    if !r.healthy {
                        return false;
                    }
                    let bu = norm(&r.base_url);
                    !bu.is_empty()
                        && allowed.iter().any(|a| a == &bu)
                        && (!require_https || is_https(&bu))
                })
                .min_by_key(|r| r.latency_ms)?;
            let bu = norm(&best.base_url);
            if bu.is_empty() { return None; }
            let cur = res.iter().find(|r| r.healthy && norm(&r.base_url) == self.active_url);
            if cur.is_none_or(|c| bu != self.active_url && c.latency_ms.saturating_sub(best.latency_ms) >= self.config.hysteresis_ms) {
                (self.active_url, self.consecutive_failures) = (bu, 0);
            }
            Some(self.active_url.clone())
        };
        pub fn record_failure(&mut self) -> bool => {
            self.consecutive_failures = self.consecutive_failures.saturating_add(1);
            if self.consecutive_failures < self.config.failover_threshold { return false; }
            let require_https = is_https(&self.active_url) || self.candidates().iter().any(|u| is_https(u));
            if let Some(alt) = self
                .candidates()
                .into_iter()
                .find(|u| u != &self.active_url && (!require_https || is_https(u)))
            {
                (self.active_url, self.consecutive_failures) = (alt, 0);
                true
            } else {
                false
            }
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respects_hysteresis_and_fails_over_after_two_failures() {
        let mut router = EndpointRouter::new(
            EndpointRouterConfig {
                global_base_url: "https://api.oarchat.com".into(),
                cn_base_url: Some("https://cn-api.oarchat.test".into()),
                ..Default::default()
            },
            Some("https://cn-api.oarchat.test"),
        );

        // Within 150ms hysteresis -> stay on CN stack
        let picked = router.select_from_probe_results(&[
            EndpointCandidate {
                base_url: "https://cn-api.oarchat.test".into(),
                healthy: true,
                latency_ms: 120,
            },
            EndpointCandidate {
                base_url: "https://api.oarchat.com".into(),
                healthy: true,
                latency_ms: 80,
            },
        ]);
        assert_eq!(picked.as_deref(), Some("https://cn-api.oarchat.test"));

        // Two consecutive failures -> immediate failover to global stack
        assert!(!router.record_failure());
        assert!(router.record_failure());
        assert_eq!(router.active_url(), "https://api.oarchat.com");
    }

    #[test]
    fn s4_8_enforces_candidate_allowlist_no_https_downgrade_and_single_candidate_failure() {
        // Insecure http:// fallback is dropped when global_base_url is https://
        let mut router = EndpointRouter::new(
            EndpointRouterConfig {
                global_base_url: "https://api.oarchat.com".into(),
                cn_base_url: Some("http://insecure.oarchat.test".into()),
                ..Default::default()
            },
            Some("http://insecure.oarchat.test"),
        );
        assert_eq!(router.active_url(), "https://api.oarchat.com");
        assert_eq!(router.candidates(), vec!["https://api.oarchat.com"]);

        // Probe results containing unconfigured or http:// endpoints MUST be ignored!
        let picked = router.select_from_probe_results(&[
            EndpointCandidate {
                base_url: "https://evil-attacker.example".into(),
                healthy: true,
                latency_ms: 1,
            },
            EndpointCandidate {
                base_url: "http://insecure.oarchat.test".into(),
                healthy: true,
                latency_ms: 2,
            },
            EndpointCandidate {
                base_url: "https://api.oarchat.com".into(),
                healthy: true,
                latency_ms: 300,
            },
        ]);
        assert_eq!(picked.as_deref(), Some("https://api.oarchat.com"));
        assert_eq!(router.active_url(), "https://api.oarchat.com");

        // Single-candidate router MUST return false from record_failure even after threshold.
        assert!(!router.record_failure());
        assert!(!router.record_failure());
        assert!(!router.record_failure());
        assert_eq!(router.active_url(), "https://api.oarchat.com");
    }
}
