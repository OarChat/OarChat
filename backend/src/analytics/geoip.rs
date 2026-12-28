//! Pure-Rust offline MaxMind `.mmdb` reader (GeoLite2 & DB-IP Lite), built-in
//! datacenter ASN/CIDR intelligence, IPv4 `/24` & IPv6 `/64` subnet extraction,
//! and peppered HMAC pseudonymization (with GDPR `consent_free` daily salt mode).

use crate::analytics::config::GeoIpMode;
use crate::dynamic_config::{IpNet, parse_cidr_or_ip};
use chrono::Utc;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;
use std::sync::LazyLock;

type HmacSha256 = Hmac<Sha256>;

const MMDB_METADATA_MARKER: &[u8] = b"\xab\xcd\xefMaxMind.com";
const DATA_SECTION_SEPARATOR_SIZE: usize = 16;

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

/// Thread-safe offline GeoIP + ASN resolver.
#[derive(Debug)]
pub struct GeoIpResolver {
    city_db: Option<MmdbReader>,
    asn_db: Option<MmdbReader>,
    mode: GeoIpMode,
}

impl GeoIpResolver {
    pub fn load(mode: GeoIpMode, city_path: Option<&Path>, asn_path: Option<&Path>) -> Self {
        if mode == GeoIpMode::Disabled {
            return Self {
                city_db: None,
                asn_db: None,
                mode,
            };
        }
        let city_db = city_path.and_then(|p| match MmdbReader::from_file(p) {
            Some(r) => {
                tracing::info!(path = %p.display(), db_type = %r.database_type, "loaded offline GeoIP .mmdb database");
                Some(r)
            }
            None => {
                tracing::warn!(path = %p.display(), "ANALYTICS_GEOIP_PATH unreadable or invalid .mmdb; falling back to zero-config degradation");
                None
            }
        });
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
            city_db,
            asn_db,
            mode,
        }
    }

    pub fn disabled() -> Self {
        Self {
            city_db: None,
            asn_db: None,
            mode: GeoIpMode::Disabled,
        }
    }

    pub fn status(&self) -> GeoIpStatus {
        let db_type = self
            .city_db
            .as_ref()
            .or(self.asn_db.as_ref())
            .map(|r| r.database_type.clone());
        let is_dbip_name = |db: Option<&MmdbReader>| {
            db.is_some_and(|r| {
                let low = r.database_type.to_ascii_lowercase();
                low.contains("dbip") || low.contains("db-ip")
            })
        };
        let is_dbip = self.mode == GeoIpMode::DbIpLite
            || is_dbip_name(self.city_db.as_ref())
            || is_dbip_name(self.asn_db.as_ref());
        GeoIpStatus {
            loaded: self.city_db.is_some() || self.asn_db.is_some(),
            mode: self.mode.as_str(),
            database_type: db_type,
            requires_dbip_attribution: is_dbip,
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> GeoLookupResult {
        let canon = canonicalize_ip(ip);
        let mut res = GeoLookupResult::default();

        if let Some(ref db) = self.city_db
            && let Some(val) = db.lookup(canon)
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
                .map(|s| s.to_ascii_uppercase());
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
}
