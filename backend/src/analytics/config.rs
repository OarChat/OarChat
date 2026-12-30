//! Configuration for OarChat Pulse native web analytics.

use anyhow::{Result, bail};
use std::env;
use std::path::PathBuf;

/// GeoIP resolution mode for self-hosted and air-gapped deployments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoIpMode {
    /// Automatically load `ANALYTICS_GEOIP_PATH` if present, otherwise degrade cleanly.
    Auto,
    /// Explicitly using MaxMind GeoLite2 `.mmdb` (user-supplied license key/file).
    MaxMind,
    /// Explicitly using DB-IP Lite `.mmdb` (CC-BY-4.0 — requires `db-ip.com` attribution).
    DbIpLite,
    /// Disabled / offline air-gapped without local MMDB.
    Disabled,
}

impl GeoIpMode {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("maxmind" | "geolite2") => Self::MaxMind,
            Some("dbip" | "db-ip" | "dbip_lite" | "db-ip-lite") => Self::DbIpLite,
            Some("disabled" | "off" | "none") => Self::Disabled,
            _ => Self::Auto,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::MaxMind => "maxmind",
            Self::DbIpLite => "db-ip-lite",
            Self::Disabled => "disabled",
        }
    }
}

/// Auto-downloaded DB-IP Lite edition when `ANALYTICS_GEOIP_PATH` is not explicitly mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GeoIpEdition {
    /// DB-IP City Lite (~57 MB `.gz`, ~120 MB in RAM): offline country + region + city resolution
    /// for all deployments (including non-Cloudflare Nginx/Caddy/VPS). Automatically falls back to
    /// `Country` if the larger archive fails to download.
    City,
    /// DB-IP Country Lite (~4 MB `.gz`, ~8 MB in RAM): lightweight country-only edition for
    /// memory-constrained PaaS containers.
    Country,
}

impl GeoIpEdition {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(str::trim).map(str::to_ascii_lowercase).as_deref() {
            Some("country" | "country-lite" | "country_lite" | "lite") => Self::Country,
            _ => Self::City,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::City => "city",
            Self::Country => "country",
        }
    }
}

/// Runtime configuration for OarChat Pulse.
#[derive(Debug, Clone)]
pub struct AnalyticsConfig {
    /// Optional dedicated ingest listener bind address (e.g. `0.0.0.0:8092`).
    /// When `None`, Pulse serves on the main API port under `/_pulse/*` (single-port PaaS friendly).
    pub ingest_bind: Option<String>,
    /// Optional explicit public ingest base URL when `ingest_bind` is exposed via an external domain/port
    /// (`ANALYTICS_PUBLIC_INGEST_URL`, e.g. `https://pulse.example.com`).
    pub public_ingest_url: Option<String>,
    /// Dedicated public share host (e.g. `share.oarchat.com`) required before public read-only
    /// share links can be enabled. Must NOT equal the primary `APP_BASE_URL` host.
    pub public_share_host: Option<String>,
    /// Dedicated write-only PgPool max connections (default 2).
    pub ingest_pool_max: u32,
    /// Dedicated read/query PgPool max connections (default 4).
    pub query_pool_max: u32,
    /// Bounded in-memory event queue capacity (default 16_384).
    pub queue_capacity: usize,
    /// Per-site ingest rate limit (events/sec token bucket, default 200, burst 600).
    pub site_rps_limit: u32,
    /// Optional path to a mounted MaxMind / DB-IP `.mmdb` file (City/Country).
    pub geoip_path: Option<PathBuf>,
    /// Optional path to a mounted ASN `.mmdb` file.
    pub geoip_asn_path: Option<PathBuf>,
    /// GeoIP mode (`auto`, `maxmind`, `db-ip-lite`, `disabled`).
    pub geoip_mode: GeoIpMode,
    /// Auto-downloaded DB-IP Lite edition (`city` default for offline country+city, or `country` for low RAM).
    pub geoip_edition: GeoIpEdition,
    /// Writable directory for caching the auto-downloaded DB-IP Lite `.mmdb`
    /// when `ANALYTICS_GEOIP_PATH` is not explicitly mounted.
    pub geoip_cache_dir: Option<PathBuf>,
    /// When true (default in `from_env`), automatically fetches & caches the free monthly
    /// DB-IP Lite `.mmdb` (CC-BY-4.0) if `geoip_path` is unset, `geoip_mode` is
    /// `auto` or `db-ip-lite`, and `air_gapped_offline` is false.
    pub geoip_auto_download: bool,
    /// When true (`ANALYTICS_TRUST_PROXY_GEO_HEADERS=true`), trusts generic reverse-proxy
    /// and non-Cloudflare CDN geo headers (`X-Geo-*`, `X-Client-*`, `X-Country-Code`,
    /// `CloudFront-Viewer-*`, `X-Vercel-IP-*`, `EO-Client-IPCountry`) from trusted proxy peers.
    /// Defaults to `false` so plain Nginx/Caddy/Traefik proxies that do not strip client-supplied
    /// geo headers cannot have `country`/`region`/`city` spoofed by visitors.
    pub trust_proxy_geo_headers: bool,
    /// When true, skips background fetches of official crawler IP lists and GeoIP DBs (offline/air-gapped).
    pub air_gapped_offline: bool,
    /// Default analytics event partition retention in days (default 90).
    pub retention_days: u32,
}

impl Default for AnalyticsConfig {
    fn default() -> Self {
        Self {
            ingest_bind: None,
            public_ingest_url: None,
            public_share_host: None,
            ingest_pool_max: 2,
            query_pool_max: 4,
            queue_capacity: 16_384,
            site_rps_limit: 200,
            geoip_path: None,
            geoip_asn_path: None,
            geoip_mode: GeoIpMode::Auto,
            geoip_edition: GeoIpEdition::City,
            geoip_cache_dir: None,
            geoip_auto_download: false,
            trust_proxy_geo_headers: false,
            air_gapped_offline: false,
            retention_days: 90,
        }
    }
}

fn non_empty_env(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn parse_u32_env(key: &str, default: u32, min: u32, max: u32) -> Result<u32> {
    match non_empty_env(key) {
        None => Ok(default),
        Some(raw) => {
            let v = raw
                .parse::<u32>()
                .map_err(|_| anyhow::anyhow!("{key} must be a positive integer"))?;
            Ok(v.clamp(min, max))
        }
    }
}

fn is_truthy_env(key: &str) -> bool {
    non_empty_env(key)
        .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"))
}

fn parse_bool_env(key: &str, default: bool) -> bool {
    match non_empty_env(key)
        .map(|v| v.to_ascii_lowercase())
        .as_deref()
    {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => default,
    }
}

/// Extracts and normalizes the hostname from an HTTP `Host` header or URI authority
/// (handling `[ipv6]:port`, `host:port`, trailing dots, and ASCII case folding).
pub fn normalize_authority_host(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(auth) = trimmed.parse::<axum::http::uri::Authority>() {
        let h = crate::net_guard::normalize_host(auth.host());
        return (!h.is_empty()).then_some(h);
    }
    if trimmed.starts_with('[') {
        let end = trimmed.find(']')?;
        let h = crate::net_guard::normalize_host(&trimmed[..=end]);
        return (!h.is_empty()).then_some(h);
    }
    let host_part = trimmed.split(':').next().unwrap_or(trimmed);
    let h = crate::net_guard::normalize_host(host_part);
    (!h.is_empty()).then_some(h)
}

pub fn check_public_host_collision(
    pub_host: &str,
    app_base_url: &str,
    public_api_base_url: Option<&str>,
) -> Result<()> {
    for (label, candidate) in [
        ("APP_BASE_URL", Some(app_base_url)),
        ("PUBLIC_API_BASE_URL", public_api_base_url),
    ] {
        if let Some(raw_url) = candidate
            && let Ok(parsed) = reqwest::Url::parse(raw_url.trim())
            && let Some(host) = parsed.host_str()
            && crate::net_guard::normalize_host(host) == pub_host
        {
            bail!(
                "ANALYTICS_PUBLIC_HOST (`{pub_host}`) must NOT share origin/hostname with {label} (prevents same-origin cookie/XSS exposure)"
            );
        }
    }
    Ok(())
}

impl AnalyticsConfig {
    pub fn from_env(app_base_url: &str, public_api_base_url: Option<&str>) -> Result<Self> {
        let ingest_bind = non_empty_env("ANALYTICS_INGEST_BIND");
        let public_ingest_url = non_empty_env("ANALYTICS_PUBLIC_INGEST_URL")
            .map(|u| u.trim_end_matches('/').to_string())
            .filter(|u| !u.is_empty());
        if let Some(ref raw_url) = public_ingest_url {
            let parsed = reqwest::Url::parse(raw_url).map_err(|_| {
                anyhow::anyhow!("ANALYTICS_PUBLIC_INGEST_URL must be a valid http(s) URL")
            })?;
            if !matches!(parsed.scheme(), "http" | "https") {
                bail!("ANALYTICS_PUBLIC_INGEST_URL must use http:// or https://");
            }
        }
        let public_share_host = non_empty_env("ANALYTICS_PUBLIC_HOST").map(|raw| {
            // Accept either bare hostname (`share.example.com`) or full URL (`https://share.example.com`).
            if let Ok(u) = reqwest::Url::parse(&raw)
                && let Some(h) = u.host_str()
            {
                crate::net_guard::normalize_host(h)
            } else {
                normalize_authority_host(raw.split('/').next().unwrap_or(&raw)).unwrap_or_default()
            }
        });
        if let Some(ref pub_host) = public_share_host {
            if pub_host.is_empty() {
                bail!("ANALYTICS_PUBLIC_HOST must be a valid hostname");
            }
            check_public_host_collision(pub_host, app_base_url, public_api_base_url)?;
        }
        let ingest_pool_max = parse_u32_env("ANALYTICS_INGEST_POOL_MAX", 2, 1, 32)?;
        let query_pool_max = parse_u32_env("ANALYTICS_QUERY_POOL_MAX", 4, 1, 64)?;
        let queue_capacity =
            parse_u32_env("ANALYTICS_QUEUE_CAPACITY", 16_384, 256, 262_144)? as usize;
        let site_rps_limit = parse_u32_env("ANALYTICS_SITE_RPS_LIMIT", 200, 10, 50_000)?;
        let geoip_path = non_empty_env("ANALYTICS_GEOIP_PATH").map(PathBuf::from);
        let geoip_asn_path = non_empty_env("ANALYTICS_GEOIP_ASN_PATH").map(PathBuf::from);
        let geoip_mode = GeoIpMode::parse(non_empty_env("ANALYTICS_GEOIP_MODE").as_deref());
        let geoip_edition =
            GeoIpEdition::parse(non_empty_env("ANALYTICS_GEOIP_EDITION").as_deref());
        let geoip_cache_dir = non_empty_env("ANALYTICS_GEOIP_CACHE_DIR").map(PathBuf::from);
        let geoip_auto_download = parse_bool_env("ANALYTICS_GEOIP_AUTO_DOWNLOAD", true);
        let trust_proxy_geo_headers = parse_bool_env("ANALYTICS_TRUST_PROXY_GEO_HEADERS", false);
        let air_gapped_offline =
            is_truthy_env("OARCHAT_AIR_GAPPED") || is_truthy_env("ANALYTICS_AIR_GAPPED");
        let retention_days = parse_u32_env("ANALYTICS_RETENTION_DAYS", 90, 7, 730)?;

        Ok(Self {
            ingest_bind,
            public_ingest_url,
            public_share_host,
            ingest_pool_max,
            query_pool_max,
            queue_capacity,
            site_rps_limit,
            geoip_path,
            geoip_asn_path,
            geoip_mode,
            geoip_edition,
            geoip_cache_dir,
            geoip_auto_download,
            trust_proxy_geo_headers,
            air_gapped_offline,
            retention_days,
        })
    }

    pub fn effective_ingest_topology(&self) -> &'static str {
        if self.ingest_bind.is_some() {
            "dedicated_port"
        } else {
            "single_port_subrouter"
        }
    }

    /// Resolves the public base URL used in generated `<script src=".../f.js">` snippets.
    pub fn resolve_ingest_endpoint_base(&self, public_api_base_url: &str) -> String {
        if let Some(ref explicit) = self.public_ingest_url {
            return explicit.trim_end_matches('/').to_string();
        }
        let trimmed_api = public_api_base_url.trim_end_matches('/');
        if let Some(ref bind) = self.ingest_bind {
            if let Some(port_str) = bind.rsplit(':').next()
                && let Ok(port) = port_str.trim().parse::<u16>()
                && let Ok(mut parsed) = reqwest::Url::parse(trimmed_api)
            {
                let _ = parsed.set_port(Some(port));
                parsed.set_path("");
                parsed.set_query(None);
                parsed.set_fragment(None);
                return parsed.as_str().trim_end_matches('/').to_string();
            }
            return trimmed_api.to_string();
        }
        format!("{trimmed_api}/_pulse")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geoip_mode_parses_aliases() {
        assert_eq!(GeoIpMode::parse(Some("db-ip-lite")), GeoIpMode::DbIpLite);
        assert_eq!(GeoIpMode::parse(Some("GeoLite2")), GeoIpMode::MaxMind);
        assert_eq!(GeoIpMode::parse(Some("off")), GeoIpMode::Disabled);
        assert_eq!(GeoIpMode::parse(None), GeoIpMode::Auto);
        assert_eq!(GeoIpEdition::parse(None), GeoIpEdition::City);
        assert_eq!(GeoIpEdition::parse(Some("city")), GeoIpEdition::City);
        assert_eq!(GeoIpEdition::parse(Some("country")), GeoIpEdition::Country);
    }
}
