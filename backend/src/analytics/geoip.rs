//! Pure-Rust offline MaxMind `.mmdb` reader (GeoLite2 & DB-IP Lite), built-in
//! datacenter ASN/CIDR intelligence, IPv4 `/24` & IPv6 `/64` subnet extraction,
//! and peppered HMAC pseudonymization (with GDPR `consent_free` daily salt mode).

use crate::analytics::config::{GeoIpEdition, GeoIpMode};
use crate::dynamic_config::{IpNet, parse_cidr_or_ip};
use arc_swap::ArcSwapOption;
use chrono::{Datelike, Utc};
use flate2::read::GzDecoder;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};
use tokio::io::AsyncWriteExt;

type HmacSha256 = Hmac<Sha256>;

const MMDB_METADATA_MARKER: &[u8] = b"\xab\xcd\xefMaxMind.com";
const DATA_SECTION_SEPARATOR_SIZE: usize = 16;
pub const AUTO_DBIP_CITY_FILENAME: &str = "dbip-city-lite.mmdb";
pub const AUTO_DBIP_COUNTRY_FILENAME: &str = "dbip-country-lite.mmdb";
pub const AUTO_DBIP_FILENAME: &str = AUTO_DBIP_COUNTRY_FILENAME;
const MAX_GEOIP_COUNTRY_GZ_BYTES: usize = 16 * 1024 * 1024;
const MAX_GEOIP_COUNTRY_RAW_BYTES: usize = 64 * 1024 * 1024;
const MAX_GEOIP_CITY_GZ_BYTES: usize = 96 * 1024 * 1024;
const MAX_GEOIP_CITY_RAW_BYTES: usize = 256 * 1024 * 1024;
const AUTO_DBIP_REFRESH_AGE: Duration = Duration::from_secs(25 * 86_400);

/// Normalizes a 2-letter ISO 3166-1 alpha-2 country code, rejecting placeholder / anonymous codes
/// such as `XX`, `ZZ`, and `T1`.
pub fn normalize_country_code(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() != 2 || !trimmed.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if matches!(upper.as_str(), "XX" | "T1" | "ZZ") {
        return None;
    }
    Some(upper)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes a trusted proxy / CDN geo header value (supporting UTF-8 percent-encoding used by
/// Cloudflare Workers, Vercel, and CloudFront such as `S%C3%A3o%20Paulo`), strips control chars,
/// rejects placeholder values (`Unknown`, `XX`, `-`), and bounds output length.
pub fn decode_geo_header_text(raw: &str, max_len: usize) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len().min(max_len * 4));
    let mut i = 0;
    while i < bytes.len() && decoded.len() < max_len * 4 {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            decoded.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        decoded.push(bytes[i]);
        i += 1;
    }
    let lossy = String::from_utf8_lossy(&decoded);
    let cleaned: String = lossy
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = collapsed.chars().take(max_len).collect();
    let trimmed = truncated.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("unknown")
        || trimmed.eq_ignore_ascii_case("xx")
        || trimmed == "-"
        || trimmed == "—"
    {
        return None;
    }
    Some(trimmed.to_string())
}

/// Resolved geographic & network intelligence for a single visitor IP.
#[derive(Debug, Clone, Default)]
pub struct GeoLookupResult {
    pub country: Option<String>,
    pub region: Option<String>,
    pub city: Option<String>,
    pub asn: Option<i32>,
    pub asn_org: Option<String>,
    pub is_datacenter: bool,
}

/// Active GeoIP database status for self-check & CC-BY-4.0 attribution.
#[derive(Debug, Clone)]
pub struct GeoIpStatus {
    pub loaded: bool,
    pub has_geo_db: bool,
    pub has_asn_db: bool,
    pub auto_cached: bool,
    pub mode: &'static str,
    pub database_type: Option<String>,
    pub requires_dbip_attribution: bool,
}

/// High-confidence datacenter & hosting cloud ASNs (aligned with pvuv.ai + major cloud providers).
static DATACENTER_ASNS: LazyLock<HashMap<i32, &'static str>> = LazyLock::new(|| {
    HashMap::from([
        (16509, "Amazon AWS"),
        (14618, "Amazon AWS"),
        (15169, "Google Cloud"),
        (396982, "Google Cloud"),
        (8075, "Microsoft Azure"),
        (14061, "DigitalOcean"),
        (24940, "Hetzner Online"),
        (16276, "OVHcloud"),
        (63949, "Akamai / Linode"),
        (20473, "Vultr / Choopa"),
        (45102, "Alibaba Cloud"),
        (37963, "Alibaba Cloud"),
        (45090, "Tencent Cloud"),
        (132203, "Tencent Cloud"),
        (31898, "Oracle Cloud"),
        (12876, "Scaleway"),
        (60781, "Leaseweb"),
        (51167, "Contabo"),
        (9009, "M247"),
        (212238, "Datacamp"),
        (36352, "ColoCrossing"),
        (46606, "Unified Layer"),
        (26496, "GoDaddy"),
        (136907, "Huawei Cloud"),
    ])
});

/// Fallback static datacenter IPv4/IPv6 prefix sample (works even with ZERO `.mmdb` mounted).
static DATACENTER_CIDRS: LazyLock<Vec<(IpNet, i32, &'static str)>> = LazyLock::new(|| {
    let entries: &[(&str, i32, &str)] = &[
        ("3.0.0.0/8", 16509, "Amazon AWS"),
        ("13.32.0.0/12", 16509, "Amazon AWS"),
        ("18.128.0.0/9", 16509, "Amazon AWS"),
        ("34.64.0.0/10", 396982, "Google Cloud"),
        ("35.184.0.0/13", 15169, "Google Cloud"),
        ("35.192.0.0/11", 15169, "Google Cloud"),
        ("52.0.0.0/10", 16509, "Amazon AWS"),
        ("54.64.0.0/10", 16509, "Amazon AWS"),
        ("20.0.0.0/8", 8075, "Microsoft Azure"),
        ("40.64.0.0/10", 8075, "Microsoft Azure"),
        ("104.131.0.0/16", 14061, "DigitalOcean"),
        ("138.68.0.0/16", 14061, "DigitalOcean"),
        ("142.93.0.0/16", 14061, "DigitalOcean"),
        ("159.65.0.0/16", 14061, "DigitalOcean"),
        ("165.22.0.0/16", 14061, "DigitalOcean"),
        ("45.32.0.0/16", 20473, "Vultr"),
        ("45.76.0.0/16", 20473, "Vultr"),
        ("45.79.0.0/16", 63949, "Linode"),
        ("139.162.0.0/16", 63949, "Linode"),
        ("172.104.0.0/15", 63949, "Linode"),
        ("5.9.0.0/16", 24940, "Hetzner Online"),
        ("49.12.0.0/15", 24940, "Hetzner Online"),
        ("65.21.0.0/16", 24940, "Hetzner Online"),
        ("78.46.0.0/15", 24940, "Hetzner Online"),
        ("88.99.0.0/16", 24940, "Hetzner Online"),
        ("95.216.0.0/15", 24940, "Hetzner Online"),
        ("116.202.0.0/15", 24940, "Hetzner Online"),
        ("135.181.0.0/16", 24940, "Hetzner Online"),
        ("51.38.0.0/16", 16276, "OVHcloud"),
        ("51.68.0.0/16", 16276, "OVHcloud"),
        ("51.77.0.0/16", 16276, "OVHcloud"),
        ("51.79.0.0/16", 16276, "OVHcloud"),
        ("54.36.0.0/14", 16276, "OVHcloud"),
        ("47.74.0.0/15", 45102, "Alibaba Cloud"),
        ("47.88.0.0/13", 45102, "Alibaba Cloud"),
        ("43.128.0.0/13", 132203, "Tencent Cloud"),
        ("2a01:4f8::/32", 24940, "Hetzner Online"),
        ("2a01:4f9::/32", 24940, "Hetzner Online"),
        ("2600:1f00::/24", 16509, "Amazon AWS"),
    ];
    entries
        .iter()
        .filter_map(|&(cidr, asn, org)| parse_cidr_or_ip(cidr).ok().map(|n| (n, asn, org)))
        .collect()
});

/// Official Cloudflare edge IPv4/IPv6 proxy CIDRs (`cloudflare.com/ips-v4` & `ips-v6`).
/// Used ONLY to detect when `client_ip` behind a trusted outer reverse proxy resolved to a
/// Cloudflare Anycast edge IP (because Cloudflare CIDRs were omitted from `TRUSTED_PROXY_CIDRS`),
/// so `CF-IPCountry` / `CF-IPCity` can take precedence over looking up Cloudflare's Anycast POP IP.
static CLOUDFLARE_EDGE_CIDRS: LazyLock<Vec<IpNet>> = LazyLock::new(|| {
    const RAW: &[&str] = &[
        "173.245.48.0/20",
        "103.21.244.0/22",
        "103.22.200.0/22",
        "103.31.4.0/22",
        "141.101.64.0/18",
        "108.162.192.0/18",
        "190.93.240.0/20",
        "188.114.96.0/20",
        "197.234.240.0/22",
        "198.41.128.0/17",
        "162.158.0.0/15",
        "104.16.0.0/13",
        "104.24.0.0/14",
        "172.64.0.0/13",
        "131.0.72.0/22",
        "2400:cb00::/32",
        "2606:4700::/32",
        "2803:f800::/32",
        "2405:b500::/32",
        "2405:8100::/32",
        "2a06:98c0::/29",
        "2c0f:f248::/32",
    ];
    RAW.iter()
        .filter_map(|cidr| parse_cidr_or_ip(cidr).ok())
        .collect()
});

/// Returns true when `ip` belongs to Cloudflare's published edge proxy address ranges.
pub fn is_cloudflare_edge_ip(ip: IpAddr) -> bool {
    let canon = canonicalize_ip(ip);
    CLOUDFLARE_EDGE_CIDRS.iter().any(|net| net.contains(canon))
}

/// Checks whether an ASN or ASN organization name belongs to a known cloud/hosting datacenter.
pub fn is_datacenter_asn(asn: Option<i32>, org: Option<&str>) -> bool {
    if let Some(num) = asn
        && DATACENTER_ASNS.contains_key(&num)
    {
        return true;
    }
    let Some(o) = org.map(str::to_ascii_lowercase) else {
        return false;
    };
    const DC_KEYWORDS: &[&str] = &[
        "amazon",
        "aws",
        "google cloud",
        "microsoft",
        "azure",
        "digitalocean",
        "hetzner",
        "ovh",
        "linode",
        "vultr",
        "choopa",
        "alibaba",
        "aliyun",
        "tencent cloud",
        "oracle cloud",
        "scaleway",
        "leaseweb",
        "contabo",
        "m247",
        "datacamp",
        "colocrossing",
        "huawei cloud",
        "hosting",
        "datacenter",
        "data center",
        "vps",
    ];
    // Consumer privacy relays (Apple iCloud Private Relay / Cloudflare WARP / Fastly / Akamai Edge)
    // carry real end-user Safari & mobile traffic and MUST NOT be blanket-classified as VPS hosting.
    if o.contains("icloud")
        || o.contains("private relay")
        || o.contains("cloudflare")
        || o.contains("fastly")
    {
        return false;
    }
    DC_KEYWORDS.iter().any(|kw| o.contains(kw))
}

/// Canonicalizes an IP address (unmapping IPv4-mapped IPv6 `::ffff:a.b.c.d`).
pub fn canonicalize_ip(ip: IpAddr) -> IpAddr {
    crate::net_guard::canonicalize_ip(ip)
}

/// Returns the canonical subnet string for clustering and composite blocklist keys:
/// - IPv4 -> `/24` (`a.b.c.0/24`)
/// - IPv6 -> `/64` (`s0:s1:s2:s3::/64`)
pub fn ip_subnet_key(ip: IpAddr) -> String {
    match canonicalize_ip(ip) {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            format!("{a}.{b}.{c}.0/24")
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
    }
}

/// Computes a 16-hex-char (64-bit) HMAC-SHA256 keyed pseudonym.
///
/// - When `consent_free == false`: keyed by per-site secret pepper (pseudonymization;
///   cannot be rainbow-tabled without server pepper, and crypto-shreddable by wiping pepper).
/// - When `consent_free == true`: keyed by `site_pepper || ":" || YYYY-MM-DD` (daily rotating
///   ephemeral salt so cross-day visitor/subnet linkage is mathematically impossible).
pub fn pseudonymize_value(
    site_pepper: &[u8],
    domain: &str,
    value: &str,
    consent_free: bool,
) -> String {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(site_pepper)
        .expect("HMAC-SHA256 accepts any key length");
    mac.update(domain.as_bytes());
    mac.update(b":");
    if consent_free {
        let day = Utc::now().format("%Y-%m-%d").to_string();
        mac.update(day.as_bytes());
        mac.update(b":");
    }
    mac.update(value.as_bytes());
    let digest = mac.finalize().into_bytes();
    hex::encode(&digest[..8])
}

/// Keyed HMAC-SHA256 pseudonymization for client Canvas fingerprint hashes (`fp_...`),
/// ensuring stored `fp_hash` values are site-isolated and cryptographically shreddable.
pub fn pseudonymize_fp_hash(site_pepper: &[u8], raw_fp: &str) -> String {
    format!(
        "fp_{}",
        pseudonymize_value(site_pepper, "fp", raw_fp.trim(), false)
    )
}

/// Computes `(ip_hash, ip_subnet_hash)` for a visitor IP.
/// Under `consent_free == true`, `ip_subnet_hash` is returned as `None` so no static `/24`
/// or `/64` identifier is persisted across days.
pub fn hash_visitor_ip(
    site_pepper: &[u8],
    ip: IpAddr,
    consent_free: bool,
) -> (String, Option<String>) {
    let canon = canonicalize_ip(ip);
    let ip_str = canon.to_string();
    let ip_hash = pseudonymize_value(site_pepper, "ip", &ip_str, consent_free);
    if consent_free {
        (ip_hash, None)
    } else {
        let subnet = ip_subnet_key(canon);
        let subnet_hash = pseudonymize_value(site_pepper, "subnet", &subnet, false);
        (ip_hash, Some(subnet_hash))
    }
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust MaxMind DB (`.mmdb`) v2 Reader
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
enum MmdbValue {
    Utf8(String),
    Uint(u64),
    Int(i64),
    Bool,
    Map(HashMap<String, MmdbValue>),
    Array(Vec<MmdbValue>),
    Other,
}

impl MmdbValue {
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Utf8(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Uint(n) => Some(*n),
            Self::Int(n) if *n >= 0 => Some(*n as u64),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<&MmdbValue> {
        match self {
            Self::Map(m) => m.get(key),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct MmdbReader {
    buf: Vec<u8>,
    node_count: usize,
    record_size: usize,
    ip_version: u16,
    data_section_start: usize,
    database_type: String,
    ipv4_start_node: usize,
}

impl MmdbReader {
    fn from_bytes(buf: Vec<u8>) -> Option<Self> {
        let marker_pos = buf
            .windows(MMDB_METADATA_MARKER.len())
            .rposition(|w| w == MMDB_METADATA_MARKER)?;
        let meta_start = marker_pos + MMDB_METADATA_MARKER.len();
        let (meta_val, _) = decode_value(&buf, meta_start, meta_start, 0)?;

        let node_count = meta_val.get("node_count")?.as_u64()? as usize;
        let record_size = meta_val.get("record_size")?.as_u64()? as usize;
        if !matches!(record_size, 24 | 28 | 32) {
            return None;
        }
        let ip_version = meta_val
            .get("ip_version")
            .and_then(MmdbValue::as_u64)
            .unwrap_or(6) as u16;
        let database_type = meta_val
            .get("database_type")
            .and_then(MmdbValue::as_str)
            .unwrap_or("Unknown")
            .to_string();

        let node_byte_size = (record_size * 2) / 8;
        let tree_size = node_count.checked_mul(node_byte_size)?;
        let data_section_start = tree_size.checked_add(DATA_SECTION_SEPARATOR_SIZE)?;
        if data_section_start > marker_pos {
            return None;
        }

        let mut reader = Self {
            buf,
            node_count,
            record_size,
            ip_version,
            data_section_start,
            database_type,
            ipv4_start_node: 0,
        };
        if reader.ip_version == 6 {
            reader.ipv4_start_node = reader.find_ipv4_start_node();
        }
        Some(reader)
    }

    fn from_file(path: &Path) -> Option<Self> {
        let bytes = std::fs::read(path).ok()?;
        Self::from_bytes(bytes)
    }

    fn read_node(&self, node: usize, bit: usize) -> Option<usize> {
        let base = node.checked_mul((self.record_size * 2) / 8)?;
        match self.record_size {
            24 => {
                let off = base + bit * 3;
                let b = self.buf.get(off..off + 3)?;
                Some(((b[0] as usize) << 16) | ((b[1] as usize) << 8) | (b[2] as usize))
            }
            28 => {
                let b = self.buf.get(base..base + 7)?;
                if bit == 0 {
                    let hi = ((b[3] & 0xf0) as usize) << 20;
                    Some(hi | ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | (b[2] as usize))
                } else {
                    let hi = ((b[3] & 0x0f) as usize) << 24;
                    Some(hi | ((b[4] as usize) << 16) | ((b[5] as usize) << 8) | (b[6] as usize))
                }
            }
            32 => {
                let off = base + bit * 4;
                let b = self.buf.get(off..off + 4)?;
                Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
            }
            _ => None,
        }
    }

    fn find_ipv4_start_node(&self) -> usize {
        let mut node = 0usize;
        for _ in 0..96 {
            if node >= self.node_count {
                break;
            }
            let Some(next) = self.read_node(node, 0) else {
                return 0;
            };
            node = next;
        }
        node
    }

    fn lookup(&self, ip: IpAddr) -> Option<MmdbValue> {
        let canon = canonicalize_ip(ip);
        let (bytes, start_node): (Vec<u8>, usize) = match canon {
            IpAddr::V4(v4) => (v4.octets().to_vec(), self.ipv4_start_node),
            IpAddr::V6(v6) => {
                if self.ip_version != 6 {
                    return None;
                }
                (v6.octets().to_vec(), 0)
            }
        };

        let mut node = start_node;
        for byte in bytes {
            for bit_idx in (0..8).rev() {
                if node >= self.node_count {
                    break;
                }
                let bit = ((byte >> bit_idx) & 1) as usize;
                node = self.read_node(node, bit)?;
            }
        }
        if node == self.node_count {
            return None;
        }
        if node > self.node_count {
            let offset = (node - self.node_count).checked_sub(DATA_SECTION_SEPARATOR_SIZE)?;
            let abs = self.data_section_start.checked_add(offset)?;
            let (val, _) = decode_value(&self.buf, abs, self.data_section_start, 0)?;
            return Some(val);
        }
        None
    }
}

fn decode_uint(buf: &[u8], offset: usize, size: usize) -> Option<(u64, usize)> {
    if size > 8 {
        return None;
    }
    let end = offset.checked_add(size)?;
    let slice = buf.get(offset..end)?;
    let mut acc = 0u64;
    for &b in slice {
        acc = (acc << 8) | u64::from(b);
    }
    Some((acc, end))
}

fn decode_size(buf: &[u8], mut offset: usize, raw_size: usize) -> Option<(usize, usize)> {
    match raw_size {
        0..=28 => Some((raw_size, offset)),
        29 => {
            let b = *buf.get(offset)?;
            offset += 1;
            Some((29 + b as usize, offset))
        }
        30 => {
            let b = buf.get(offset..offset + 2)?;
            offset += 2;
            Some((285 + u16::from_be_bytes([b[0], b[1]]) as usize, offset))
        }
        31 => {
            let b = buf.get(offset..offset + 3)?;
            offset += 3;
            let n = ((b[0] as usize) << 16) | ((b[1] as usize) << 8) | (b[2] as usize);
            Some((65_821 + n, offset))
        }
        _ => None,
    }
}

fn decode_value(
    buf: &[u8],
    offset: usize,
    data_start: usize,
    depth: u8,
) -> Option<(MmdbValue, usize)> {
    if depth > 16 {
        return None;
    }
    let ctrl = *buf.get(offset)?;
    let mut pos = offset + 1;
    let mut kind = ctrl >> 5;
    let raw_size = (ctrl & 0x1f) as usize;

    // Pointer (kind == 1)
    if kind == 1 {
        let ptr_size = (ctrl >> 3) & 0x03;
        let base_val = (ctrl & 0x07) as usize;
        let ptr = match ptr_size {
            0 => {
                let b = *buf.get(pos)?;
                pos += 1;
                (base_val << 8) | (b as usize)
            }
            1 => {
                let b = buf.get(pos..pos + 2)?;
                pos += 2;
                ((base_val << 16) | ((b[0] as usize) << 8) | (b[1] as usize)) + 2048
            }
            2 => {
                let b = buf.get(pos..pos + 3)?;
                pos += 3;
                ((base_val << 24)
                    | ((b[0] as usize) << 16)
                    | ((b[1] as usize) << 8)
                    | (b[2] as usize))
                    + 526_336
            }
            3 => {
                let b = buf.get(pos..pos + 4)?;
                pos += 4;
                u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize
            }
            _ => return None,
        };
        let target = data_start.checked_add(ptr)?;
        let (val, _) = decode_value(buf, target, data_start, depth + 1)?;
        return Some((val, pos));
    }

    if kind == 0 {
        let ext = *buf.get(pos)?;
        pos += 1;
        kind = ext.checked_add(7)?;
    }

    // Boolean encodes its value in raw_size directly with zero payload bytes.
    if kind == 14 {
        return Some((MmdbValue::Bool, pos));
    }

    let (size, next_pos) = decode_size(buf, pos, raw_size)?;
    pos = next_pos;

    match kind {
        // UTF-8 string
        2 => {
            let end = pos.checked_add(size)?;
            let slice = buf.get(pos..end)?;
            let s = String::from_utf8_lossy(slice).into_owned();
            Some((MmdbValue::Utf8(s), end))
        }
        // Double (8 bytes) / Float (4 bytes) / Bytes / CacheContainer / EndMarker
        3 | 4 | 15 | 12 | 13 => {
            let end = pos.checked_add(size).filter(|&e| e <= buf.len())?;
            Some((MmdbValue::Other, end))
        }
        // Uint16 / Uint32 / Uint64
        5 | 6 | 9 => {
            let (n, end) = decode_uint(buf, pos, size)?;
            Some((MmdbValue::Uint(n), end))
        }
        // Int32
        8 => {
            let (n, end) = decode_uint(buf, pos, size)?;
            Some((MmdbValue::Int(n as i32 as i64), end))
        }
        // Uint128 (skip)
        10 => {
            let end = pos.checked_add(size).filter(|&e| e <= buf.len())?;
            Some((MmdbValue::Other, end))
        }
        // Map
        7 => {
            let mut map = HashMap::with_capacity(size.min(64));
            let mut cur = pos;
            for _ in 0..size {
                let (k, after_k) = decode_value(buf, cur, data_start, depth + 1)?;
                let (v, after_v) = decode_value(buf, after_k, data_start, depth + 1)?;
                if let Some(ks) = k.as_str() {
                    map.insert(ks.to_string(), v);
                }
                cur = after_v;
            }
            Some((MmdbValue::Map(map), cur))
        }
        // Array
        11 => {
            let mut arr = Vec::with_capacity(size.min(64));
            let mut cur = pos;
            for _ in 0..size {
                let (v, after_v) = decode_value(buf, cur, data_start, depth + 1)?;
                arr.push(v);
                cur = after_v;
            }
            Some((MmdbValue::Array(arr), cur))
        }
        _ => None,
    }
}

#[derive(Debug)]
struct LoadedMmdb {
    reader: MmdbReader,
    auto_cached: bool,
    is_city_db: bool,
}

fn is_city_database_type(db_type: &str) -> bool {
    let low = db_type.to_ascii_lowercase();
    low.contains("city") || (!low.contains("country") && !low.contains("asn"))
}

fn edition_params(edition: GeoIpEdition) -> (&'static str, &'static str, usize, usize, Duration) {
    match edition {
        GeoIpEdition::City => (
            "dbip-city-lite",
            AUTO_DBIP_CITY_FILENAME,
            MAX_GEOIP_CITY_GZ_BYTES,
            MAX_GEOIP_CITY_RAW_BYTES,
            Duration::from_secs(120),
        ),
        GeoIpEdition::Country => (
            "dbip-country-lite",
            AUTO_DBIP_COUNTRY_FILENAME,
            MAX_GEOIP_COUNTRY_GZ_BYTES,
            MAX_GEOIP_COUNTRY_RAW_BYTES,
            Duration::from_secs(30),
        ),
    }
}

fn decompress_and_parse_mmdb_with_limit(bytes: &[u8], max_raw_bytes: usize) -> Option<MmdbReader> {
    let raw = if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut decoder = GzDecoder::new(bytes).take((max_raw_bytes + 1) as u64);
        let mut out = Vec::new();
        decoder.read_to_end(&mut out).ok()?;
        if out.len() > max_raw_bytes {
            return None;
        }
        out
    } else {
        if bytes.len() > max_raw_bytes {
            return None;
        }
        bytes.to_vec()
    };
    MmdbReader::from_bytes(raw)
}

#[cfg(test)]
fn decompress_and_parse_mmdb(bytes: &[u8]) -> Option<MmdbReader> {
    decompress_and_parse_mmdb_with_limit(bytes, MAX_GEOIP_COUNTRY_RAW_BYTES)
}

fn dbip_candidate_months(year: i32, month: u32) -> [(i32, u32); 2] {
    let prev = if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    };
    [(year, month), prev]
}

#[cfg(test)]
fn persist_mmdb_cache_atomic(cache_dir: &Path, filename: &str, raw: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(cache_dir)?;
    let final_path = cache_dir.join(filename);
    let tmp_path = cache_dir.join(format!("{filename}.{}.tmp", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp_path, raw)?;
    if let Err(err) = std::fs::rename(&tmp_path, &final_path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

/// Streams a bounded HTTP response directly into a temp file on disk to avoid double-buffering
/// large `.mmdb.gz` archives (~57 MB) in heap RAM during download.
async fn stream_bounded_resp_to_file(
    mut resp: reqwest::Response,
    dest: &Path,
    max_bytes: usize,
) -> std::result::Result<(), String> {
    if let Some(cl) = resp.content_length()
        && cl > max_bytes as u64
    {
        return Err(format!(
            "remote response Content-Length {cl} exceeds limit of {max_bytes} bytes"
        ));
    }
    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("failed creating temp geoip file: {e}"))?;
    let mut written: usize = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("failed reading remote geoip response: {e}"))?
    {
        written = written.saturating_add(chunk.len());
        if written > max_bytes {
            drop(file);
            let _ = tokio::fs::remove_file(dest).await;
            return Err(format!(
                "remote geoip response exceeded maximum size of {max_bytes} bytes"
            ));
        }
        if let Err(err) = file.write_all(&chunk).await {
            drop(file);
            let _ = tokio::fs::remove_file(dest).await;
            return Err(format!("failed writing temp geoip file: {err}"));
        }
    }
    file.flush()
        .await
        .map_err(|e| format!("failed flushing temp geoip file: {e}"))?;
    Ok(())
}

const GEOIP_STALE_TMP_MAX_AGE: Duration = Duration::from_secs(15 * 60);

fn cleanup_stale_geoip_tmp_files(cache_dir: &Path) {
    cleanup_stale_geoip_tmp_files_older_than(cache_dir, GEOIP_STALE_TMP_MAX_AGE);
}

fn cleanup_stale_geoip_tmp_files_older_than(cache_dir: &Path, max_age: Duration) {
    let Ok(entries) = std::fs::read_dir(cache_dir) else {
        return;
    };
    let now = SystemTime::now();
    for ent in entries.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) != Some("tmp") {
            continue;
        }
        let is_stale = std::fs::metadata(&p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age >= max_age);
        if is_stale {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Stream-decompresses a downloaded `.mmdb.gz` (or raw `.mmdb`) temp file to a temp `.mmdb` file,
/// validates the `.mmdb` structure, and atomically moves it to `final_path`.
fn decompress_file_and_persist_mmdb(
    gz_tmp: &Path,
    final_path: &Path,
    max_raw_bytes: usize,
) -> Option<MmdbReader> {
    let mmdb_tmp = final_path.with_extension(format!("mmdb.{}.tmp", uuid::Uuid::new_v4().simple()));
    let res = (|| -> Option<MmdbReader> {
        let mut src = std::fs::File::open(gz_tmp).ok()?;
        let mut magic = [0u8; 2];
        let n = src.read(&mut magic).ok()?;
        src.seek(SeekFrom::Start(0)).ok()?;

        let mut dst = std::fs::File::create(&mmdb_tmp).ok()?;
        let copied = if n == 2 && magic == [0x1f, 0x8b] {
            let mut dec = GzDecoder::new(src).take((max_raw_bytes + 1) as u64);
            std::io::copy(&mut dec, &mut dst).ok()?
        } else {
            let mut limited = src.take((max_raw_bytes + 1) as u64);
            std::io::copy(&mut limited, &mut dst).ok()?
        };
        drop(dst);
        if copied as usize > max_raw_bytes {
            return None;
        }
        let reader = MmdbReader::from_file(&mmdb_tmp)?;
        std::fs::rename(&mmdb_tmp, final_path).ok()?;
        Some(reader)
    })();
    let _ = std::fs::remove_file(gz_tmp);
    if res.is_none() {
        let _ = std::fs::remove_file(&mmdb_tmp);
    }
    res
}

/// Thread-safe offline GeoIP + ASN resolver with lock-free hot swap for auto-cached DB-IP Lite.
#[derive(Debug)]
pub struct GeoIpResolver {
    city_db: ArcSwapOption<LoadedMmdb>,
    asn_db: Option<MmdbReader>,
    mode: GeoIpMode,
    explicit_city_path: bool,
}

impl GeoIpResolver {
    pub fn load(mode: GeoIpMode, city_path: Option<&Path>, asn_path: Option<&Path>) -> Self {
        Self::load_with_cache(mode, GeoIpEdition::City, city_path, asn_path, None)
    }

    pub fn load_with_cache(
        mode: GeoIpMode,
        edition: GeoIpEdition,
        city_path: Option<&Path>,
        asn_path: Option<&Path>,
        cache_dir: Option<&Path>,
    ) -> Self {
        if mode == GeoIpMode::Disabled {
            return Self::disabled();
        }
        let explicit_city_path = city_path.is_some();
        let city_db = if let Some(p) = city_path {
            match MmdbReader::from_file(p) {
                Some(reader) => {
                    let is_city_db = is_city_database_type(&reader.database_type);
                    tracing::info!(path = %p.display(), db_type = %reader.database_type, "loaded offline GeoIP .mmdb database");
                    Some(Arc::new(LoadedMmdb {
                        reader,
                        auto_cached: false,
                        is_city_db,
                    }))
                }
                None => {
                    tracing::warn!(path = %p.display(), "ANALYTICS_GEOIP_PATH unreadable or invalid .mmdb; falling back to trusted proxy headers / ASN baseline");
                    None
                }
            }
        } else if matches!(mode, GeoIpMode::Auto | GeoIpMode::DbIpLite)
            && let Some(dir) = cache_dir
        {
            // When City edition is selected, prefer cached City DB first, falling back to cached
            // Country DB so startup has immediate country lookups while City refreshes in background.
            let candidates: &[&str] = match edition {
                GeoIpEdition::City => &[AUTO_DBIP_CITY_FILENAME, AUTO_DBIP_COUNTRY_FILENAME],
                GeoIpEdition::Country => &[AUTO_DBIP_COUNTRY_FILENAME],
            };
            candidates.iter().find_map(|filename| {
                let cached_path = dir.join(filename);
                if !cached_path.exists() {
                    return None;
                }
                match MmdbReader::from_file(&cached_path) {
                    Some(reader) => {
                        let is_city_db = is_city_database_type(&reader.database_type);
                        tracing::info!(path = %cached_path.display(), db_type = %reader.database_type, "loaded cached DB-IP Lite GeoIP database (CC-BY-4.0)");
                        Some(Arc::new(LoadedMmdb {
                            reader,
                            auto_cached: true,
                            is_city_db,
                        }))
                    }
                    None => {
                        tracing::warn!(path = %cached_path.display(), "cached GeoIP .mmdb unreadable; will attempt refresh");
                        None
                    }
                }
            })
        } else {
            None
        };
        let asn_db = asn_path.and_then(|p| match MmdbReader::from_file(p) {
            Some(r) => {
                tracing::info!(path = %p.display(), db_type = %r.database_type, "loaded offline ASN .mmdb database");
                Some(r)
            }
            None => {
                tracing::warn!(path = %p.display(), "ANALYTICS_GEOIP_ASN_PATH unreadable or invalid .mmdb; using built-in datacenter ASN/CIDR intelligence");
                None
            }
        });
        Self {
            city_db: ArcSwapOption::new(city_db),
            asn_db,
            mode,
            explicit_city_path,
        }
    }

    pub fn disabled() -> Self {
        Self {
            city_db: ArcSwapOption::empty(),
            asn_db: None,
            mode: GeoIpMode::Disabled,
            explicit_city_path: false,
        }
    }

    /// Returns true when auto-download should run urgently (no DB loaded yet, or City edition is
    /// requested while only a Country-only fallback DB is loaded).
    pub fn needs_auto_refresh(&self, edition: GeoIpEdition) -> bool {
        if self.explicit_city_path || !matches!(self.mode, GeoIpMode::Auto | GeoIpMode::DbIpLite) {
            return false;
        }
        let guard = self.city_db.load();
        match guard.as_ref() {
            None => true,
            Some(loaded) => edition == GeoIpEdition::City && !loaded.is_city_db,
        }
    }

    async fn fetch_and_install_urls(
        &self,
        http: &reqwest::Client,
        urls: &[String],
        edition: GeoIpEdition,
        cache_dir: Option<&Path>,
        allow_loopback_for_test: bool,
    ) -> bool {
        let (_, filename, max_gz, max_raw, timeout) = edition_params(edition);
        for url in urls {
            let Ok(parsed) = reqwest::Url::parse(url) else {
                continue;
            };
            if crate::net_guard::ensure_ssrf_safe_url(&parsed, allow_loopback_for_test).is_err() {
                continue;
            }
            let resp = match http
                .get(parsed)
                .header(reqwest::header::USER_AGENT, "OarChat-Pulse-GeoIP/1.0")
                .timeout(timeout)
                .send()
                .await
            {
                Ok(r) => r,
                Err(err) => {
                    tracing::warn!(url = %url, %err, "DB-IP Lite download request failed");
                    continue;
                }
            };
            if !resp.status().is_success() {
                if resp.status() == reqwest::StatusCode::NOT_FOUND {
                    tracing::debug!(url = %url, "DB-IP Lite monthly archive not published yet; trying previous month");
                } else {
                    tracing::warn!(url = %url, status = %resp.status(), "DB-IP Lite download returned non-success status");
                }
                continue;
            }

            let parsed_reader = if let Some(dir) = cache_dir
                && tokio::fs::create_dir_all(dir).await.is_ok()
            {
                let cleanup_dir = dir.to_path_buf();
                let _ = tokio::task::spawn_blocking(move || {
                    cleanup_stale_geoip_tmp_files(&cleanup_dir)
                })
                .await;
                let gz_tmp = dir.join(format!(
                    "{filename}.{}.gz.tmp",
                    uuid::Uuid::new_v4().simple()
                ));
                if let Err(err) = stream_bounded_resp_to_file(resp, &gz_tmp, max_gz).await {
                    tracing::warn!(url = %url, %err, "DB-IP Lite streamed download failed");
                    continue;
                }
                let final_path = dir.join(filename);
                tokio::task::spawn_blocking(move || {
                    decompress_file_and_persist_mmdb(&gz_tmp, &final_path, max_raw)
                })
                .await
                .ok()
                .flatten()
            } else {
                let Ok(gz_bytes) =
                    crate::net_guard::read_bounded_response_bytes(resp, max_gz).await
                else {
                    tracing::warn!(url = %url, "DB-IP Lite download exceeded size bound or failed");
                    continue;
                };
                tokio::task::spawn_blocking(move || {
                    decompress_and_parse_mmdb_with_limit(&gz_bytes, max_raw)
                })
                .await
                .ok()
                .flatten()
            };

            let Some(reader) = parsed_reader else {
                tracing::warn!(url = %url, "DB-IP Lite payload failed gzip/MMDB validation");
                continue;
            };
            let db_type = reader.database_type.clone();
            let is_city_db = is_city_database_type(&db_type);
            self.city_db.store(Some(Arc::new(LoadedMmdb {
                reader,
                auto_cached: true,
                is_city_db,
            })));
            tracing::info!(
                db_type = %db_type,
                edition = edition.as_str(),
                "loaded auto-downloaded DB-IP Lite GeoIP database (CC-BY-4.0)"
            );
            return true;
        }
        false
    }

    async fn fetch_and_install_edition(
        &self,
        http: &reqwest::Client,
        edition: GeoIpEdition,
        cache_dir: Option<&Path>,
    ) -> bool {
        let (slug, _, _, _, _) = edition_params(edition);
        let now = Utc::now();
        let urls: Vec<String> = dbip_candidate_months(now.year(), now.month())
            .into_iter()
            .map(|(year, month)| {
                format!("https://download.db-ip.com/free/{slug}-{year:04}-{month:02}.mmdb.gz")
            })
            .collect();
        self.fetch_and_install_urls(http, &urls, edition, cache_dir, false)
            .await
    }

    /// Best-effort download/refresh of the free monthly DB-IP Lite `.mmdb.gz` (CC-BY-4.0)
    /// when no explicit `ANALYTICS_GEOIP_PATH` is mounted and `geoip_mode` is `auto` or `db-ip-lite`.
    /// Defaults to `GeoIpEdition::City` (offline country + region + city for non-Cloudflare setups),
    /// automatically falling back to `GeoIpEdition::Country` (~4 MB) if the City archive fails and
    /// no database is loaded yet.
    pub async fn refresh_dbip_lite(
        &self,
        http: &reqwest::Client,
        edition: GeoIpEdition,
        cache_dir: Option<&Path>,
    ) -> bool {
        if self.explicit_city_path || !matches!(self.mode, GeoIpMode::Auto | GeoIpMode::DbIpLite) {
            return false;
        }
        let (_, target_filename, _, _, _) = edition_params(edition);
        let already_has_desired = !self.needs_auto_refresh(edition);
        if already_has_desired
            && let Some(dir) = cache_dir
            && let Ok(meta) = std::fs::metadata(dir.join(target_filename))
            && let Ok(modified) = meta.modified()
            && SystemTime::now()
                .duration_since(modified)
                .unwrap_or_default()
                < AUTO_DBIP_REFRESH_AGE
        {
            return false;
        }

        if self
            .fetch_and_install_edition(http, edition, cache_dir)
            .await
        {
            return true;
        }
        // If City edition failed and we have no GeoIP DB at all yet, fall back to the lightweight
        // 4 MB Country edition so Country works immediately while City retries on the next hourly tick.
        if edition == GeoIpEdition::City && self.city_db.load().is_none() {
            return self
                .fetch_and_install_edition(http, GeoIpEdition::Country, cache_dir)
                .await;
        }
        false
    }

    /// Returns true when an operator-mounted `.mmdb` file (`ANALYTICS_GEOIP_PATH`) is loaded,
    /// as opposed to the auto-cached DB-IP Lite fallback.
    pub fn has_explicit_geo_db(&self) -> bool {
        self.city_db.load().as_ref().is_some_and(|c| !c.auto_cached)
    }

    pub fn status(&self) -> GeoIpStatus {
        let city_guard = self.city_db.load();
        let has_geo_db = city_guard.is_some();
        let has_asn_db = self.asn_db.is_some();
        let auto_cached = city_guard.as_ref().is_some_and(|c| c.auto_cached);
        let db_type = city_guard
            .as_ref()
            .map(|c| c.reader.database_type.clone())
            .or_else(|| self.asn_db.as_ref().map(|r| r.database_type.clone()));
        let is_dbip_name = |name: Option<&str>| {
            name.is_some_and(|n| {
                let low = n.to_ascii_lowercase();
                low.contains("dbip") || low.contains("db-ip")
            })
        };
        let is_dbip = self.mode == GeoIpMode::DbIpLite
            || is_dbip_name(city_guard.as_ref().map(|c| c.reader.database_type.as_str()))
            || is_dbip_name(self.asn_db.as_ref().map(|r| r.database_type.as_str()));
        GeoIpStatus {
            loaded: has_geo_db || has_asn_db,
            has_geo_db,
            has_asn_db,
            auto_cached,
            mode: self.mode.as_str(),
            database_type: db_type,
            requires_dbip_attribution: is_dbip,
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> GeoLookupResult {
        let canon = canonicalize_ip(ip);
        let mut res = GeoLookupResult::default();

        let city_guard = self.city_db.load();
        if let Some(loaded) = city_guard.as_ref()
            && let Some(val) = loaded.reader.lookup(canon)
        {
            res.country = val
                .get("country")
                .and_then(|c| c.get("iso_code"))
                .and_then(MmdbValue::as_str)
                .or_else(|| {
                    val.get("registered_country")
                        .and_then(|c| c.get("iso_code"))
                        .and_then(MmdbValue::as_str)
                })
                .and_then(normalize_country_code);
            res.region = val
                .get("subdivisions")
                .and_then(|s| match s {
                    MmdbValue::Array(arr) => arr.first(),
                    _ => None,
                })
                .and_then(|s| {
                    s.get("names")
                        .and_then(|n| n.get("en"))
                        .or_else(|| s.get("iso_code"))
                })
                .and_then(MmdbValue::as_str)
                .map(ToString::to_string);
            res.city = val
                .get("city")
                .and_then(|c| c.get("names"))
                .and_then(|n| n.get("en"))
                .and_then(MmdbValue::as_str)
                .map(ToString::to_string);
            // Some combined MMDB files also carry ASN fields directly.
            if let Some(asn) = val
                .get("autonomous_system_number")
                .and_then(MmdbValue::as_u64)
            {
                res.asn = Some(asn as i32);
            }
            if let Some(org) = val
                .get("autonomous_system_organization")
                .and_then(MmdbValue::as_str)
            {
                res.asn_org = Some(org.to_string());
            }
        }

        if res.asn.is_none()
            && let Some(ref asn_db) = self.asn_db
            && let Some(val) = asn_db.lookup(canon)
        {
            if let Some(asn) = val
                .get("autonomous_system_number")
                .and_then(MmdbValue::as_u64)
            {
                res.asn = Some(asn as i32);
            }
            if let Some(org) = val
                .get("autonomous_system_organization")
                .and_then(MmdbValue::as_str)
            {
                res.asn_org = Some(org.to_string());
            }
        }

        // Built-in offline datacenter CIDR fallback so anti-fraud works even without mounted MMDB.
        if res.asn.is_none() {
            for (net, asn, org) in DATACENTER_CIDRS.iter() {
                if net.contains(canon) {
                    res.asn = Some(*asn);
                    res.asn_org = Some((*org).to_string());
                    res.is_datacenter = true;
                    break;
                }
            }
        }

        if !res.is_datacenter {
            res.is_datacenter = is_datacenter_asn(res.asn, res.asn_org.as_deref());
        }
        res
    }
}

/// Checks whether a parsed IPv4/IPv6 is private/loopback (useful for self-check & local dev).
pub fn is_non_public_ip(ip: IpAddr) -> bool {
    !crate::net_guard::is_public_ip(ip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    #[test]
    fn subnet_key_handles_ipv4_24_and_ipv6_64_and_mapped() {
        assert_eq!(
            ip_subnet_key(IpAddr::V4(Ipv4Addr::new(203, 0, 113, 42))),
            "203.0.113.0/24"
        );
        assert_eq!(
            ip_subnet_key("::ffff:203.0.113.99".parse().unwrap()),
            "203.0.113.0/24"
        );
        assert_eq!(
            ip_subnet_key("2001:db8:abcd:0012:ffff:1:2:3".parse().unwrap()),
            "2001:db8:abcd:12::/64"
        );
    }

    #[test]
    fn consent_free_omits_static_subnet_hash() {
        let pepper = b"site-pepper-secret-bytes-01234567";
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let (h_std, sub_std) = hash_visitor_ip(pepper, ip, false);
        assert_eq!(h_std.len(), 16);
        assert!(sub_std.is_some());

        let (h_cf, sub_cf) = hash_visitor_ip(pepper, ip, true);
        assert_eq!(h_cf.len(), 16);
        assert!(sub_cf.is_none());
        assert_ne!(h_std, h_cf);
    }

    #[test]
    fn datacenter_fallback_detects_aws_without_mmdb() {
        let resolver = GeoIpResolver::disabled();
        let r = resolver.lookup("54.72.10.20".parse().unwrap());
        assert!(r.is_datacenter);
        assert_eq!(r.asn, Some(16509));
    }

    #[test]
    fn consumer_privacy_relays_are_not_penalized_as_hosting_datacenters() {
        assert!(!is_datacenter_asn(Some(13335), Some("Cloudflare, Inc.")));
        assert!(!is_datacenter_asn(Some(54113), Some("Fastly, Inc.")));
        assert!(!is_datacenter_asn(
            Some(20940),
            Some("Akamai International B.V.")
        ));
        assert!(is_datacenter_asn(
            Some(63949),
            Some("Akamai Connected Cloud / Linode")
        ));
        assert!(is_datacenter_asn(Some(16509), Some("Amazon.com, Inc.")));
    }

    #[test]
    fn pure_rust_mmdb_decoder_parses_synthetic_v4_file() {
        // Build a minimal valid 24-bit MMDB v2 file with 1 node:
        // bit 0 -> empty (node_count = 1), bit 1 (IPs with MSB=1, e.g. 128.0.0.1) -> data offset 0
        // Data at offset 0: {"country": {"iso_code": "JP"}}
        let mut data = Vec::new();
        // Map of 1 entry: 0b111_00001 = 0xe1
        data.push(0xe1);
        // Key "country" (UTF-8, len 7): 0b010_00111 = 0x47
        data.push(0x47);
        data.extend_from_slice(b"country");
        // Nested map of 1 entry: 0xe1
        data.push(0xe1);
        // Key "iso_code" (UTF-8, len 8): 0b010_01000 = 0x48
        data.push(0x48);
        data.extend_from_slice(b"iso_code");
        // Value "JP" (UTF-8, len 2): 0b010_00010 = 0x42
        data.push(0x42);
        data.extend_from_slice(b"JP");

        // Build metadata map: {"node_count": 1, "record_size": 24, "ip_version": 4, "database_type": "DBIP-City-Lite"}
        let mut meta = Vec::new();
        meta.push(0xe4); // map len 4
        let push_str = |v: &mut Vec<u8>, s: &str| {
            v.push(0x40 | (s.len() as u8));
            v.extend_from_slice(s.as_bytes());
        };
        push_str(&mut meta, "node_count");
        meta.push(0xc1); // uint32 len 1
        meta.push(1);
        push_str(&mut meta, "record_size");
        meta.push(0xa1); // uint16 len 1
        meta.push(24);
        push_str(&mut meta, "ip_version");
        meta.push(0xa1); // uint16 len 1
        meta.push(4);
        push_str(&mut meta, "database_type");
        push_str(&mut meta, "DBIP-City-Lite");

        // Tree: 1 node (6 bytes for 24-bit record size)
        // Left record (bit 0) = 1 (empty), Right record (bit 1) = 1 + 16 + 0 = 17 (offset 0 in data)
        let mut buf = Vec::new();
        buf.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 0x00, 17]);
        buf.extend_from_slice(&[0u8; DATA_SECTION_SEPARATOR_SIZE]);
        buf.extend_from_slice(&data);
        buf.extend_from_slice(MMDB_METADATA_MARKER);
        buf.extend_from_slice(&meta);

        let reader = MmdbReader::from_bytes(buf).expect("valid synthetic mmdb");
        assert_eq!(reader.database_type, "DBIP-City-Lite");
        let hit = reader
            .lookup("133.1.2.3".parse().unwrap())
            .expect("should hit");
        assert_eq!(
            hit.get("country")
                .and_then(|c| c.get("iso_code"))
                .and_then(MmdbValue::as_str),
            Some("JP")
        );
        assert!(reader.lookup("1.2.3.4".parse().unwrap()).is_none());
    }

    #[test]
    fn normalize_country_and_decode_geo_header_handle_edge_cases() {
        assert_eq!(normalize_country_code(" jp ").as_deref(), Some("JP"));
        assert_eq!(normalize_country_code("US").as_deref(), Some("US"));
        assert_eq!(normalize_country_code("XX"), None);
        assert_eq!(normalize_country_code("T1"), None);
        assert_eq!(normalize_country_code("ZZ"), None);
        assert_eq!(normalize_country_code("USA"), None);
        assert_eq!(normalize_country_code("1A"), None);

        assert_eq!(
            decode_geo_header_text("S%C3%A3o%20Paulo", 96).as_deref(),
            Some("São Paulo")
        );
        assert_eq!(
            decode_geo_header_text("San Francisco", 96).as_deref(),
            Some("San Francisco")
        );
        assert_eq!(
            decode_geo_header_text("Z%C3%BCrich\r\nInjected", 96).as_deref(),
            Some("Zürich Injected")
        );
        assert_eq!(decode_geo_header_text("Unknown", 96), None);
        assert_eq!(decode_geo_header_text("XX", 96), None);
        assert_eq!(decode_geo_header_text("   ", 96), None);
        assert_eq!(dbip_candidate_months(2026, 1), [(2026, 1), (2025, 12)]);
        assert_eq!(dbip_candidate_months(2026, 12), [(2026, 12), (2026, 11)]);
    }

    #[test]
    fn load_with_cache_and_gzip_mmdb_work_end_to_end() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        // Build synthetic MMDB identical to `pure_rust_mmdb_decoder_parses_synthetic_v4_file`
        let mut data = Vec::new();
        data.push(0xe1);
        data.push(0x47);
        data.extend_from_slice(b"country");
        data.push(0xe1);
        data.push(0x48);
        data.extend_from_slice(b"iso_code");
        data.push(0x42);
        data.extend_from_slice(b"DE");

        let mut meta = Vec::new();
        meta.push(0xe4);
        let push_str = |v: &mut Vec<u8>, s: &str| {
            v.push(0x40 | (s.len() as u8));
            v.extend_from_slice(s.as_bytes());
        };
        push_str(&mut meta, "node_count");
        meta.push(0xc1);
        meta.push(1);
        push_str(&mut meta, "record_size");
        meta.push(0xa1);
        meta.push(24);
        push_str(&mut meta, "ip_version");
        meta.push(0xa1);
        meta.push(4);
        push_str(&mut meta, "database_type");
        push_str(&mut meta, "DBIP-Country-Lite");

        let mut raw = Vec::new();
        raw.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 0x00, 17]);
        raw.extend_from_slice(&[0u8; DATA_SECTION_SEPARATOR_SIZE]);
        raw.extend_from_slice(&data);
        raw.extend_from_slice(MMDB_METADATA_MARKER);
        raw.extend_from_slice(&meta);

        // Verify gzip decompression + MMDB parsing
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).unwrap();
        let gz = enc.finish().unwrap();
        let reader = decompress_and_parse_mmdb(&gz).expect("valid gz mmdb");
        assert_eq!(reader.database_type, "DBIP-Country-Lite");

        // Verify atomic disk persistence + startup cache auto-loading + CC-BY-4.0 attribution
        let tmp = tempfile::tempdir().unwrap();
        persist_mmdb_cache_atomic(tmp.path(), AUTO_DBIP_COUNTRY_FILENAME, &reader.buf).unwrap();
        let resolver = GeoIpResolver::load_with_cache(
            GeoIpMode::Auto,
            GeoIpEdition::City,
            None,
            None,
            Some(tmp.path()),
        );
        let st = resolver.status();
        assert!(st.has_geo_db);
        assert!(st.auto_cached);
        assert!(st.requires_dbip_attribution);
        // Country-only cached DB while City edition requested -> needs_auto_refresh stays true to upgrade to City!
        assert!(resolver.needs_auto_refresh(GeoIpEdition::City));
        assert!(!resolver.needs_auto_refresh(GeoIpEdition::Country));
        let hit = resolver.lookup("133.1.2.3".parse().unwrap());
        assert_eq!(hit.country.as_deref(), Some("DE"));

        // Verify Cloudflare edge IP detection (IPv4, IPv4-mapped IPv6, IPv6, and non-CF IPs)
        assert!(is_cloudflare_edge_ip("172.70.110.5".parse().unwrap()));
        assert!(is_cloudflare_edge_ip("162.158.10.20".parse().unwrap()));
        assert!(is_cloudflare_edge_ip("::ffff:104.16.1.1".parse().unwrap()));
        assert!(is_cloudflare_edge_ip("2606:4700::1".parse().unwrap()));
        assert!(!is_cloudflare_edge_ip("203.0.113.42".parse().unwrap()));
        assert!(!is_cloudflare_edge_ip("114.114.114.114".parse().unwrap()));

        // Optional real DB-IP Country Lite MMDB verification when path is supplied via env
        if let Ok(real_gz_path) = std::env::var("OARCHAT_TEST_REAL_MMDB_GZ") {
            let gz_bytes = std::fs::read(&real_gz_path).expect("read real dbip gz");
            let real_reader =
                decompress_and_parse_mmdb(&gz_bytes).expect("parse real DB-IP Country Lite MMDB");
            let real_tmp = tempfile::tempdir().unwrap();
            persist_mmdb_cache_atomic(
                real_tmp.path(),
                AUTO_DBIP_COUNTRY_FILENAME,
                &real_reader.buf,
            )
            .unwrap();
            let real_res = GeoIpResolver::load_with_cache(
                GeoIpMode::Auto,
                GeoIpEdition::Country,
                None,
                None,
                Some(real_tmp.path()),
            );
            assert!(real_res.status().has_geo_db);
            assert!(real_res.status().auto_cached);
            assert!(real_res.status().requires_dbip_attribution);
            assert!(!real_res.has_explicit_geo_db());
            assert_eq!(
                real_res
                    .lookup("8.8.8.8".parse().unwrap())
                    .country
                    .as_deref(),
                Some("US")
            );
            assert_eq!(
                real_res
                    .lookup("114.114.114.114".parse().unwrap())
                    .country
                    .as_deref(),
                Some("CN")
            );
            assert_eq!(
                real_res
                    .lookup("210.130.1.1".parse().unwrap())
                    .country
                    .as_deref(),
                Some("JP")
            );
            assert_eq!(
                real_res
                    .lookup("2400:3200::1".parse().unwrap())
                    .country
                    .as_deref(),
                Some("CN")
            );
            assert_eq!(
                real_res
                    .lookup("::ffff:114.114.114.114".parse().unwrap())
                    .country
                    .as_deref(),
                Some("CN")
            );
            assert_eq!(real_res.lookup("127.0.0.1".parse().unwrap()).country, None);
            assert_eq!(real_res.lookup("172.18.0.1".parse().unwrap()).country, None);
        }

        // Optional real DB-IP City Lite 28-bit MMDB verification (streaming disk decompress + country/region/city)
        if let Ok(real_city_gz_path) = std::env::var("OARCHAT_TEST_REAL_CITY_MMDB_GZ") {
            let real_tmp = tempfile::tempdir().unwrap();
            let gz_copy = real_tmp.path().join("city.gz.tmp");
            std::fs::copy(&real_city_gz_path, &gz_copy).expect("copy real city gz");
            let final_city = real_tmp.path().join(AUTO_DBIP_CITY_FILENAME);
            let city_reader =
                decompress_file_and_persist_mmdb(&gz_copy, &final_city, MAX_GEOIP_CITY_RAW_BYTES)
                    .expect("stream-decompress & parse real DB-IP City Lite 28-bit MMDB");
            assert_eq!(city_reader.database_type, "DBIP-City-Lite");
            assert!(!gz_copy.exists(), "temp gz file must be cleaned up");
            assert!(final_city.exists(), "final city mmdb must be persisted");

            let city_res = GeoIpResolver::load_with_cache(
                GeoIpMode::Auto,
                GeoIpEdition::City,
                None,
                None,
                Some(real_tmp.path()),
            );
            assert!(!city_res.needs_auto_refresh(GeoIpEdition::City));
            assert!(city_res.status().has_geo_db);
            assert!(city_res.status().requires_dbip_attribution);

            let us = city_res.lookup("8.8.8.8".parse().unwrap());
            assert_eq!(us.country.as_deref(), Some("US"));
            assert!(us.region.is_some());
            assert!(us.city.is_some());

            let cn_v4 = city_res.lookup("223.5.5.5".parse().unwrap());
            assert_eq!(cn_v4.country.as_deref(), Some("CN"));
            assert!(cn_v4.region.is_some());
            assert!(cn_v4.city.is_some());

            let cn_v6 = city_res.lookup("2400:3200::1".parse().unwrap());
            assert_eq!(cn_v6.country.as_deref(), Some("CN"));
            assert!(cn_v6.city.is_some());

            let jp = city_res.lookup("210.130.1.1".parse().unwrap());
            assert_eq!(jp.country.as_deref(), Some("JP"));
            assert!(jp.city.is_some());

            let priv_ip = city_res.lookup("172.18.0.1".parse().unwrap());
            assert_eq!(priv_ip.country, None);
            assert_eq!(priv_ip.city, None);
        }
    }

    #[tokio::test]
    async fn http_stream_download_handles_404_fallback_stale_tmp_cleanup_and_hotswap() {
        use axum::Router;
        use axum::http::StatusCode;
        use axum::routing::get;
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        // Build synthetic DBIP-City-Lite MMDB (MSB=1 -> JP / Tokyo / Shibuya)
        let mut data = Vec::new();
        let push_s = |v: &mut Vec<u8>, s: &str| {
            v.push(0x40 | (s.len() as u8));
            v.extend_from_slice(s.as_bytes());
        };
        data.push(0xe3);
        push_s(&mut data, "country");
        data.push(0xe1);
        push_s(&mut data, "iso_code");
        push_s(&mut data, "JP");
        push_s(&mut data, "subdivisions");
        data.push(0x01);
        data.push(0x04);
        data.push(0xe1);
        push_s(&mut data, "names");
        data.push(0xe1);
        push_s(&mut data, "en");
        push_s(&mut data, "Tokyo");
        push_s(&mut data, "city");
        data.push(0xe1);
        push_s(&mut data, "names");
        data.push(0xe1);
        push_s(&mut data, "en");
        push_s(&mut data, "Shibuya");

        let mut meta = Vec::new();
        meta.push(0xe4);
        push_s(&mut meta, "node_count");
        meta.push(0xc1);
        meta.push(1);
        push_s(&mut meta, "record_size");
        meta.push(0xa1);
        meta.push(24);
        push_s(&mut meta, "ip_version");
        meta.push(0xa1);
        meta.push(4);
        push_s(&mut meta, "database_type");
        push_s(&mut meta, "DBIP-City-Lite");

        let mut raw = Vec::new();
        raw.extend_from_slice(&[0x00, 0x00, 0x01, 0x00, 0x00, 17]);
        raw.extend_from_slice(&[0u8; DATA_SECTION_SEPARATOR_SIZE]);
        raw.extend_from_slice(&data);
        raw.extend_from_slice(MMDB_METADATA_MARKER);
        raw.extend_from_slice(&meta);

        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw).unwrap();
        let gz_payload = Arc::new(enc.finish().unwrap());

        let gz_serve = Arc::clone(&gz_payload);
        let app = Router::new()
            .route(
                "/not-published.mmdb.gz",
                get(|| async { StatusCode::NOT_FOUND }),
            )
            .route(
                "/dbip-city-lite.mmdb.gz",
                get(move || {
                    let body = Arc::clone(&gz_serve);
                    async move { (StatusCode::OK, (*body).clone()) }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let srv = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(crate::net_guard::SsrfSafeDnsResolver::new(true)))
            .build()
            .unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let stale_tmp = tmp.path().join("crashed-prev.gz.tmp");
        {
            let f = std::fs::File::create(&stale_tmp).unwrap();
            std::fs::write(&stale_tmp, b"partial").unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(20 * 60))
                .unwrap();
        }
        let active_peer_tmp = tmp.path().join("rolling-peer-inflight.gz.tmp");
        std::fs::write(&active_peer_tmp, b"inflight").unwrap();

        let resolver = GeoIpResolver::load_with_cache(
            GeoIpMode::Auto,
            GeoIpEdition::City,
            None,
            None,
            Some(tmp.path()),
        );
        assert!(resolver.needs_auto_refresh(GeoIpEdition::City));
        assert_eq!(
            resolver.lookup("210.130.1.1".parse().unwrap()).country,
            None
        );

        let urls = vec![
            format!("http://{addr}/not-published.mmdb.gz"),
            format!("http://{addr}/dbip-city-lite.mmdb.gz"),
        ];
        let ok = resolver
            .fetch_and_install_urls(&http, &urls, GeoIpEdition::City, Some(tmp.path()), true)
            .await;
        srv.abort();

        assert!(ok, "must fall back past 404 and install valid gzipped MMDB");
        assert!(
            !stale_tmp.exists(),
            "stale (>15m) *.tmp file must be cleaned up"
        );
        assert!(
            active_peer_tmp.exists(),
            "fresh (<15m) *.tmp from a concurrent rolling-upgrade pod must NOT be deleted"
        );
        assert!(tmp.path().join(AUTO_DBIP_CITY_FILENAME).exists());
        assert!(!resolver.needs_auto_refresh(GeoIpEdition::City));
        let st = resolver.status();
        assert!(st.has_geo_db);
        assert!(st.auto_cached);
        assert!(st.requires_dbip_attribution);
        assert_eq!(st.database_type.as_deref(), Some("DBIP-City-Lite"));

        let hit = resolver.lookup("210.130.1.1".parse().unwrap());
        assert_eq!(hit.country.as_deref(), Some("JP"));
        assert_eq!(hit.region.as_deref(), Some("Tokyo"));
        assert_eq!(hit.city.as_deref(), Some("Shibuya"));
    }
}
