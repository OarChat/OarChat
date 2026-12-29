//! Shared SSRF & IP classification guard for link previews, remote imports,
//! storage health probes, and dynamic endpoint validation.

use anyhow::{Result, ensure};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

const DNS_RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);

/// Canonicalizes IPv4-mapped IPv6 addresses (`::ffff:a.b.c.d`) to `IpAddr::V4`.
pub fn canonicalize_ip(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    }
}

/// Returns `true` iff `ip` is a globally routable public IPv4 address.
pub fn is_public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(ip.is_loopback()
        || ip.is_private()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_documentation()
        || ip.is_unspecified()
        || ip.is_multicast()
        || a == 0 // 0.0.0.0/8 "this network" (RFC 1122)
        || a >= 240 // 240.0.0.0/4 reserved / Class E
        || (a == 100 && (64..=127).contains(&b)) // 100.64.0.0/10 CGNAT (RFC 6598)
        || (a == 192 && b == 0 && c == 0) // 192.0.0.0/24 IETF protocol assignments (RFC 6890)
        || (a == 192 && b == 88 && c == 99) // 192.88.99.0/24 deprecated 6to4 relay anycast (RFC 7526)
        || (a == 198 && matches!(b, 18 | 19))) // 198.18.0.0/15 benchmarking (RFC 2544)
}

/// Returns `true` iff `ip` is a globally routable public IPv6 address (or a public
/// IPv4-mapped IPv6 address), rejecting loopback, unspecified, multicast, ULA,
/// link-local, site-local, IPv4-compatible `::/96`, NAT64 (`64:ff9b::/96` &
/// `64:ff9b:1::/48`), discard (`100::/64`), 6to4 (`2002::/16`), Teredo & IETF
/// special-purpose (`2001::/23`, incl. Teredo/Benchmarking/ORCHID), documentation
/// (`2001:db8::/32`, `3fff::/20`), and all non-Global-Unicast space outside `2000::/3`.
pub fn is_public_ipv6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_ipv4(v4);
    }
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    let s = ip.segments();
    // Strictly require Global Unicast space `2000::/3`.
    // Automatically rejects ::/96, 64:ff9b::/96, 64:ff9b:1::/48, 100::/64,
    // 5f00::/16, fc00::/7, fe80::/10, fec0::/10, ff00::/8, and unallocated space.
    if (s[0] & 0xe000) != 0x2000 {
        return false;
    }
    // Reject transition/tunnel/special-purpose/documentation prefixes inside 2000::/3:
    // - 2002::/16 (6to4)
    // - 2001:0000::/23 (IETF Protocol Assignments: Teredo 2001:0::/32, Benchmarking 2001:2::/48,
    //   ORCHID 2001:10::/28, ORCHIDv2 2001:20::/28, AMT 2001:3::/32, etc.)
    // - 2001:0db8::/32 (Documentation, RFC 3849)
    // - 3fff::/20 (Documentation, RFC 9637)
    let is_special = s[0] == 0x2002
        || (s[0] == 0x2001 && (s[1] & 0xfe00) == 0x0000)
        || (s[0] == 0x2001 && s[1] == 0x0db8)
        || (s[0] == 0x3fff && (s[1] & 0xf000) == 0x0000);
    !is_special
}

/// Returns `true` iff `ip` is globally routable public IPv4 or IPv6.
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_ipv4(v4),
        IpAddr::V6(v6) => is_public_ipv6(v6),
    }
}

/// Returns `true` iff `ip` is forbidden for SSRF-protected outbound requests.
pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    !is_public_ip(ip)
}

/// Returns `true` iff `ip` is a loopback address (`127.0.0.0/8`, `::1`, or `::ffff:127.x.x.x`).
pub fn is_loopback_ip(ip: IpAddr) -> bool {
    canonicalize_ip(ip).is_loopback()
}

/// Returns `true` iff `ip` is a known cloud instance metadata IP address that must NEVER
/// be contacted, even when private-LAN or loopback opt-in is enabled.
pub fn is_cloud_metadata_ip(ip: IpAddr) -> bool {
    match canonicalize_ip(ip) {
        IpAddr::V4(v4) => matches!(
            v4.octets(),
            [169, 254, 169, 254] // AWS / GCP / Azure / DigitalOcean / OpenStack IMDS
                | [169, 254, 170, 2] // AWS ECS task metadata
                | [169, 254, 169, 253] // AWS AmazonProvidedDNS / IMDS neighbor
                | [169, 254, 169, 123] // AWS Time Sync
                | [100, 100, 100, 200] // Alibaba Cloud metadata
                | [192, 0, 0, 192] // Oracle Cloud legacy metadata
        ),
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // AWS EC2 IPv6 IMDSv2 / metadata / time / DNS ULA block (`fd00:ec2::/32`, incl. `fd00:ec2::254`)
            s[0] == 0xfd00 && s[1] == 0x0ec2
        }
    }
}

/// Returns `true` iff `ip` is an RFC 1918 IPv4 private address (`10/8`, `172.16/12`, `192.168/16`)
/// or IPv6 Unique Local Address (`fc00::/7`), explicitly EXCLUDING link-local / cloud metadata
/// (`169.254.0.0/16`, `fe80::/10`, `fd00:ec2::/32`), CGNAT (`100.64.0.0/10`), unspecified,
/// multicast, and tunnel transition prefixes.
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    if is_cloud_metadata_ip(ip) {
        return false;
    }
    match canonicalize_ip(ip) {
        IpAddr::V4(v4) => v4.is_private(),
        IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
    }
}

pub fn normalize_host(raw: &str) -> String {
    raw.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// Cloud instance metadata hostnames that must NEVER be contacted, even when an operator
/// explicitly opts into private-LAN S3/MinIO or internal mail webhook endpoints.
pub fn is_cloud_metadata_hostname(host: &str) -> bool {
    let h = normalize_host(host);
    matches!(
        h.as_str(),
        "metadata.google.internal"
            | "metadata.goog"
            | "metadata"
            | "instance-data"
            | "instance-data.ec2.internal"
            | "metadata.azure.internal"
            | "metadata.tencentyun.com"
            | "metadata.aliyun.com"
            | "metadata.nic.internal"
            | "metadata.packet.net"
            | "metadata.platformequinix.com"
    ) || h.ends_with(".metadata.google.internal")
        || h.ends_with(".metadata.goog")
        || h.ends_with(".metadata.azure.internal")
        || h.ends_with(".instance-data.ec2.internal")
        || (h.starts_with("metadata.") && h.ends_with(".internal"))
}

pub fn is_blocked_internal_hostname(host: &str) -> bool {
    let h = normalize_host(host);
    h.is_empty()
        || is_cloud_metadata_hostname(&h)
        || h == "localhost"
        || [".localhost", ".local", ".internal", ".home.arpa"]
            .iter()
            .any(|suffix| h.ends_with(suffix))
}

fn ip_allowed_by_policy(ip: IpAddr, allow_loopback: bool, allow_private_lan: bool) -> bool {
    if is_cloud_metadata_ip(ip) {
        return false;
    }
    is_public_ip(ip)
        || (allow_loopback && is_loopback_ip(ip))
        || (allow_private_lan && is_private_lan_ip(ip))
}

fn hostname_allowed_by_policy(
    host_norm: &str,
    allow_loopback: bool,
    allow_private_lan: bool,
) -> bool {
    if host_norm.is_empty() || is_cloud_metadata_hostname(host_norm) {
        return false;
    }
    if !is_blocked_internal_hostname(host_norm) {
        return true;
    }
    let is_local_name = host_norm == "localhost" || host_norm.ends_with(".localhost");
    (allow_loopback && is_local_name) || (allow_private_lan && !is_local_name)
}

fn validate_raw_url_host_against_policy(
    raw_host: &str,
    allow_loopback: bool,
    allow_private_lan: bool,
) -> std::result::Result<(), String> {
    let raw = raw_host.trim();
    if raw.is_empty() {
        return Err("target URL is missing a host".to_string());
    }
    if raw.starts_with('[') || raw.ends_with(']') {
        let inner = raw
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .ok_or_else(|| format!("blocked malformed bracketed host `{raw}` by SSRF policy"))?;
        let ip = inner
            .parse::<IpAddr>()
            .map_err(|_| format!("blocked malformed IPv6 literal `{raw}` by SSRF policy"))?;
        if !ip_allowed_by_policy(ip, allow_loopback, allow_private_lan) {
            return Err(format!(
                "blocked non-public IP literal `{ip}` by SSRF policy"
            ));
        }
        return Ok(());
    }
    if let Ok(ip) = raw.parse::<IpAddr>() {
        if !ip_allowed_by_policy(ip, allow_loopback, allow_private_lan) {
            return Err(format!(
                "blocked non-public IP literal `{ip}` by SSRF policy"
            ));
        }
        return Ok(());
    }
    let host_norm = normalize_host(raw);
    if raw.starts_with('.')
        || raw.ends_with("..")
        || host_norm.is_empty()
        || host_norm.split('.').any(str::is_empty)
    {
        return Err(format!("blocked malformed hostname `{raw}` by SSRF policy"));
    }
    if host_norm.parse::<IpAddr>().is_ok()
        || host_norm
            .rsplit('.')
            .next()
            .is_some_and(|tld| !tld.is_empty() && tld.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(format!(
            "blocked trailing-dot or numeric-TLD IP literal `{raw}` by SSRF policy"
        ));
    }
    if !hostname_allowed_by_policy(&host_norm, allow_loopback, allow_private_lan) {
        return Err(format!(
            "blocked internal hostname `{host_norm}` by SSRF policy"
        ));
    }
    Ok(())
}

/// Validates a target URL against SSRF policy BEFORE `reqwest` opens a connection.
///
/// Important: `reqwest` / `hyper-util` skips custom `reqwest::dns::Resolve` implementations
/// when the URL host is an IP literal (e.g. `http://169.254.169.254/` or
/// `http://[::ffff:10.0.0.1]/`). Callers MUST pair `SsrfSafeDnsResolver` with this pre-flight
/// URL check on construction and/or request dispatch.
pub fn ensure_ssrf_safe_url(
    url: &reqwest::Url,
    allow_loopback: bool,
) -> std::result::Result<(), String> {
    ensure_ssrf_safe_url_with_private_lan(url, allow_loopback, false)
}

pub fn ensure_ssrf_safe_url_with_private_lan(
    url: &reqwest::Url,
    allow_loopback: bool,
    allow_private_lan: bool,
) -> std::result::Result<(), String> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "blocked non-HTTP(S) URL scheme `{}` by SSRF policy",
            url.scheme()
        ));
    }
    let raw_host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| "target URL is missing a host".to_string())?;
    validate_raw_url_host_against_policy(raw_host, allow_loopback, allow_private_lan)
}

/// Resolves `url` via DNS and enforces SSRF IP rules on EVERY returned address.
///
/// - When `allow_loopback` is `false` (production/staging, link preview, remote import),
///   every resolved IP must satisfy `is_public_ip`.
/// - When `allow_loopback` is `true` (local dev/test storage or mock provider probes only),
///   loopback (`127.0.0.0/8`, `::1`) is permitted while private RFC1918, link-local / cloud
///   metadata (`169.254.169.254`), ULA, NAT64, 6to4, Teredo, and `0.0.0.0` remain blocked.
pub async fn resolve_ssrf_safe_addrs(
    url: &reqwest::Url,
    allow_loopback: bool,
) -> Result<(String, Vec<SocketAddr>)> {
    resolve_ssrf_safe_addrs_with_private_lan(url, allow_loopback, false).await
}

pub async fn resolve_ssrf_safe_addrs_with_private_lan(
    url: &reqwest::Url,
    allow_loopback: bool,
    allow_private_lan: bool,
) -> Result<(String, Vec<SocketAddr>)> {
    let raw_host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow::anyhow!("target URL is missing a host"))?;
    let host_norm = normalize_host(raw_host);
    let trimmed_host = raw_host.trim_matches(['[', ']']);
    validate_raw_url_host_against_policy(raw_host, allow_loopback, allow_private_lan)
        .map_err(|msg| anyhow::anyhow!(msg))?;

    let port = url.port_or_known_default().unwrap_or(443);
    let resolved = tokio::time::timeout(
        DNS_RESOLVE_TIMEOUT,
        tokio::net::lookup_host((trimmed_host, port)),
    )
    .await
    .map_err(|_| anyhow::anyhow!("DNS resolution timed out for `{host_norm}`"))?
    .map_err(|e| anyhow::anyhow!("failed to resolve `{host_norm}`: {e}"))?;

    let addrs: Vec<SocketAddr> = resolved.collect();
    ensure!(
        !addrs.is_empty(),
        "DNS returned no addresses for `{host_norm}`"
    );

    for addr in &addrs {
        let ip = addr.ip();
        ensure!(
            ip_allowed_by_policy(ip, allow_loopback, allow_private_lan),
            "resolved address `{ip}` for `{host_norm}` is blocked by SSRF policy"
        );
    }

    Ok((trimmed_host.to_string(), addrs))
}

/// Connection-time SSRF-safe DNS resolver for `reqwest::Client`.
///
/// Re-validates EVERY DNS-resolved IP on EVERY outbound TCP connection attempt,
/// preventing DNS rebinding while staying compatible with cloud/CDN IP rotation.
///
/// NOTE: `reqwest` / `hyper-util` bypasses `Resolve` for IP-literal URLs (such as
/// `http://169.254.169.254/` or `http://[::ffff:10.0.0.1]/`). Always pair this resolver
/// with `ensure_ssrf_safe_url` (or `validate_endpoint_ssrf_static`) before issuing requests.
#[derive(Debug, Clone, Copy)]
pub struct SsrfSafeDnsResolver {
    pub allow_loopback: bool,
    pub allow_private_lan: bool,
}

impl SsrfSafeDnsResolver {
    pub fn new(allow_loopback: bool) -> Self {
        Self {
            allow_loopback,
            allow_private_lan: false,
        }
    }

    pub fn with_private_lan(allow_loopback: bool, allow_private_lan: bool) -> Self {
        Self {
            allow_loopback,
            allow_private_lan,
        }
    }

    pub fn for_env(app_env: &str) -> Self {
        Self {
            allow_loopback: !crate::config::is_deployed_env(app_env),
            allow_private_lan: false,
        }
    }
}

impl reqwest::dns::Resolve for SsrfSafeDnsResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let allow_loopback = self.allow_loopback;
        let allow_private_lan = self.allow_private_lan;
        let host = name.as_str().to_string();
        Box::pin(async move {
            let host_norm = normalize_host(&host);
            let trimmed = host.trim_matches(['[', ']']);
            if let Ok(ip) = trimmed.parse::<IpAddr>() {
                if !ip_allowed_by_policy(ip, allow_loopback, allow_private_lan) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!("blocked non-public IP `{ip}` by SSRF policy"),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                let addrs: reqwest::dns::Addrs = Box::new(std::iter::once(SocketAddr::new(ip, 0)));
                return Ok(addrs);
            }
            if !hostname_allowed_by_policy(&host_norm, allow_loopback, allow_private_lan) {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("blocked internal hostname `{host_norm}` by SSRF policy"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let resolved =
                tokio::time::timeout(DNS_RESOLVE_TIMEOUT, tokio::net::lookup_host((trimmed, 0)))
                    .await
                    .map_err(|_| {
                        Box::new(std::io::Error::new(
                            std::io::ErrorKind::TimedOut,
                            format!("DNS resolution timed out for `{host_norm}`"),
                        )) as Box<dyn std::error::Error + Send + Sync>
                    })?
                    .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)?;
            let mut safe_addrs = Vec::new();
            for addr in resolved {
                let ip = addr.ip();
                if !ip_allowed_by_policy(ip, allow_loopback, allow_private_lan) {
                    return Err(Box::new(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        format!(
                            "blocked resolved non-public IP `{ip}` for `{host_norm}` by SSRF policy"
                        ),
                    ))
                        as Box<dyn std::error::Error + Send + Sync>);
                }
                safe_addrs.push(addr);
            }
            if safe_addrs.is_empty() {
                return Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("DNS returned no addresses for `{host_norm}`"),
                ))
                    as Box<dyn std::error::Error + Send + Sync>);
            }
            let addrs: reqwest::dns::Addrs = Box::new(safe_addrs.into_iter());
            Ok(addrs)
        })
    }
}

/// Returns `true` if `entry` is an overly broad or malformed CIDR for `ADMIN_ALLOWED_CIDRS`
/// in deployed environments (`production` / `staging`).
///
/// Pure loopback CIDRs (`127.0.0.0/8` with prefix `8..=32`, or `::1/128`) are allowed because
/// they can never admit external traffic. Non-loopback IPv4 prefixes `< /16` (such as `0.0.0.0/0`,
/// `10.0.0.0/8`, `172.16.0.0/12`) and non-loopback IPv6 prefixes `< /48` (such as `::/0`,
/// `fc00::/7`) are rejected.
pub fn is_overly_broad_admin_cidr(entry: &str) -> bool {
    let trimmed = entry.trim();
    if trimmed.is_empty() {
        return true;
    }
    match trimmed.split_once('/') {
        Some((ip_s, pfx_s)) => match (ip_s.trim().parse::<IpAddr>(), pfx_s.trim().parse::<u8>()) {
            (Ok(IpAddr::V4(v4)), Ok(p)) if p <= 32 => !(p >= 16 || (v4.is_loopback() && p >= 8)),
            (Ok(IpAddr::V6(v6)), Ok(p)) if p <= 128 => !(p >= 48 || (v6.is_loopback() && p == 128)),
            _ => true,
        },
        None => trimmed.parse::<IpAddr>().is_err(),
    }
}

/// Reads an HTTP response body with a strict byte ceiling to prevent OOM DoS from
/// hostile or misconfigured remote endpoints (OIDC IdPs, JWKS endpoints, push servers).
pub async fn read_bounded_response_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> std::result::Result<Vec<u8>, String> {
    if let Some(cl) = resp.content_length()
        && cl > max_bytes as u64
    {
        return Err(format!(
            "remote response Content-Length {cl} exceeds limit of {max_bytes} bytes"
        ));
    }
    let mut buf = Vec::with_capacity(
        resp.content_length()
            .and_then(|cl| usize::try_from(cl).ok())
            .unwrap_or(0)
            .min(max_bytes)
            .min(64 * 1024),
    );
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("failed reading remote HTTP response: {e}"))?
    {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "remote response exceeded maximum size of {max_bytes} bytes"
            ));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

/// Reads a UTF-8 HTTP response body with a strict byte ceiling (lossy decoding for diagnostics).
pub async fn read_bounded_response_text(
    resp: reqwest::Response,
    max_bytes: usize,
) -> std::result::Result<String, String> {
    let bytes = read_bounded_response_bytes(resp, max_bytes).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn build_dns_txt_query(tx_id: u16, fqdn: &str) -> Result<Vec<u8>> {
    let mut pkt = Vec::with_capacity(80);
    pkt.extend_from_slice(&tx_id.to_be_bytes());
    pkt.extend_from_slice(&[0x01, 0x00]); // RD=1 standard query
    // QDCOUNT=1, ANCOUNT=0, NSCOUNT=0, ARCOUNT=1 (EDNS0 OPT record advertising 4096-byte UDP payload)
    pkt.extend_from_slice(&[0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01]);
    for label in fqdn.trim_end_matches('.').split('.') {
        ensure!(
            !label.is_empty() && label.len() <= 63,
            "invalid DNS label in `{fqdn}`"
        );
        pkt.push(label.len() as u8);
        pkt.extend_from_slice(label.as_bytes());
    }
    pkt.push(0);
    pkt.extend_from_slice(&16u16.to_be_bytes()); // QTYPE = TXT
    pkt.extend_from_slice(&1u16.to_be_bytes()); // QCLASS = IN
    // RFC 6891 EDNS0 OPT pseudo-RR: NAME=0, TYPE=41, CLASS=4096 (UDP size), TTL=0, RDLEN=0
    pkt.push(0x00);
    pkt.extend_from_slice(&41u16.to_be_bytes());
    pkt.extend_from_slice(&4096u16.to_be_bytes());
    pkt.extend_from_slice(&0u32.to_be_bytes());
    pkt.extend_from_slice(&0u16.to_be_bytes());
    Ok(pkt)
}

fn skip_dns_name(pkt: &[u8], mut offset: usize) -> Option<usize> {
    let mut hops = 0usize;
    loop {
        let len = *pkt.get(offset)?;
        if len == 0 {
            return Some(offset + 1);
        }
        if (len & 0xc0) == 0xc0 {
            let _ = *pkt.get(offset + 1)?;
            return Some(offset + 2);
        }
        offset = offset.checked_add(1 + usize::from(len))?;
        if offset > pkt.len() || hops > 64 {
            return None;
        }
        hops += 1;
    }
}

fn parse_dns_txt_response(pkt: &[u8], expected_tx_id: u16) -> Result<Vec<String>> {
    ensure!(pkt.len() >= 12, "truncated DNS response header");
    let tx_id = u16::from_be_bytes([pkt[0], pkt[1]]);
    ensure!(tx_id == expected_tx_id, "DNS transaction ID mismatch");
    let rcode = pkt[3] & 0x0f;
    if rcode == 3 {
        // NXDOMAIN -> zero TXT records
        return Ok(Vec::new());
    }
    ensure!(rcode == 0, "DNS query returned error rcode {rcode}");
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);
    let mut off = 12usize;
    for _ in 0..qdcount {
        off = skip_dns_name(pkt, off).ok_or_else(|| anyhow::anyhow!("malformed DNS question"))?;
        off = off
            .checked_add(4)
            .filter(|&n| n <= pkt.len())
            .ok_or_else(|| anyhow::anyhow!("truncated DNS question"))?;
    }
    let mut records = Vec::new();
    for _ in 0..ancount {
        off = skip_dns_name(pkt, off).ok_or_else(|| anyhow::anyhow!("malformed DNS answer"))?;
        if off + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[off], pkt[off + 1]]);
        let rclass = u16::from_be_bytes([pkt[off + 2], pkt[off + 3]]);
        let rdlen = usize::from(u16::from_be_bytes([pkt[off + 8], pkt[off + 9]]));
        off += 10;
        if off + rdlen > pkt.len() {
            break;
        }
        let rdata = &pkt[off..off + rdlen];
        off += rdlen;
        if rtype == 16 && rclass == 1 {
            let mut pos = 0usize;
            let mut combined = String::new();
            while pos < rdata.len() {
                let seg_len = usize::from(rdata[pos]);
                pos += 1;
                if pos + seg_len > rdata.len() {
                    break;
                }
                combined.push_str(&String::from_utf8_lossy(&rdata[pos..pos + seg_len]));
                pos += seg_len;
            }
            if !combined.is_empty() {
                records.push(combined);
            }
        }
    }
    Ok(records)
}

fn system_dns_servers() -> Vec<SocketAddr> {
    let mut servers = Vec::new();
    if let Ok(raw) = std::fs::read_to_string("/etc/resolv.conf") {
        for line in raw.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("nameserver")
                && let Some(ip_str) = rest.split_whitespace().next()
                && let Ok(ip) = ip_str.parse::<IpAddr>()
            {
                servers.push(SocketAddr::new(ip, 53));
            }
        }
    }
    if servers.is_empty() {
        servers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(1, 1, 1, 1)), 53));
        servers.push(SocketAddr::new(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8)), 53));
    }
    servers
}

async fn lookup_dns_txt_tcp(server: SocketAddr, query: &[u8], tx_id: u16) -> Result<Vec<String>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect(server),
    )
    .await
    .map_err(|_| anyhow::anyhow!("DNS TCP connect timed out"))??;
    let qlen = u16::try_from(query.len()).map_err(|_| anyhow::anyhow!("DNS query too long"))?;
    let mut framed = Vec::with_capacity(2 + query.len());
    framed.extend_from_slice(&qlen.to_be_bytes());
    framed.extend_from_slice(query);
    tokio::time::timeout(Duration::from_secs(3), stream.write_all(&framed))
        .await
        .map_err(|_| anyhow::anyhow!("DNS TCP write timed out"))??;
    let mut len_buf = [0u8; 2];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut len_buf))
        .await
        .map_err(|_| anyhow::anyhow!("DNS TCP length read timed out"))??;
    let resp_len = usize::from(u16::from_be_bytes(len_buf));
    ensure!(resp_len <= 65_535, "DNS TCP response length out of bounds");
    let mut resp_buf = vec![0u8; resp_len];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut resp_buf))
        .await
        .map_err(|_| anyhow::anyhow!("DNS TCP body read timed out"))??;
    parse_dns_txt_response(&resp_buf, tx_id)
}

/// Queries DNS TXT records for `fqdn` using pure-Rust RFC 1035/6891 UDP (EDNS0 4096) with
/// automatic RFC 1035 TCP fallback on `TC=1` truncation. Never contacts public resolvers when
/// `/etc/resolv.conf` already configures nameservers and returns an authoritative empty/NXDOMAIN answer.
pub async fn lookup_dns_txt_records(fqdn: &str) -> Result<Vec<String>> {
    let tx_id: u16 = rand::random();
    let query = build_dns_txt_query(tx_id, fqdn)?;
    let mut last_err = anyhow::anyhow!("no DNS resolvers available");
    for server in system_dns_servers().into_iter().take(3) {
        let bind_addr = match server {
            SocketAddr::V4(_) => "0.0.0.0:0",
            SocketAddr::V6(_) => "[::]:0",
        };
        let Ok(sock) = tokio::net::UdpSocket::bind(bind_addr).await else {
            continue;
        };
        if sock.connect(server).await.is_err() {
            continue;
        }
        if sock.send(&query).await.is_err() {
            continue;
        }
        let mut buf = [0u8; 4096];
        match tokio::time::timeout(Duration::from_secs(3), sock.recv(&mut buf)).await {
            Ok(Ok(n)) => {
                // RFC 1035 §4.1.1: TC bit (0x02 in flags byte 2) -> retry same server over TCP
                if n >= 12 && (buf[2] & 0x02) != 0 {
                    match lookup_dns_txt_tcp(server, &query, tx_id).await {
                        Ok(records) => return Ok(records),
                        Err(e) => {
                            last_err = e;
                            continue;
                        }
                    }
                }
                match parse_dns_txt_response(&buf[..n], tx_id) {
                    Ok(records) => return Ok(records),
                    Err(e) => last_err = e,
                }
            }
            Ok(Err(e)) => last_err = e.into(),
            Err(_) => last_err = anyhow::anyhow!("DNS TXT lookup timed out for `{fqdn}`"),
        }
    }
    Err(last_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_txt_query_and_response_parser_roundtrip() {
        let q = build_dns_txt_query(0x4242, "_oarchat-verification.acme.example").unwrap();
        assert_eq!(&q[0..2], &[0x42, 0x42]);
        // EDNS0 OPT additional record is 11 bytes at tail of query
        let q_question = &q[12..q.len() - 11];
        // Craft minimal valid DNS response with 1 question + 1 TXT answer
        let mut resp = Vec::new();
        resp.extend_from_slice(&[0x42, 0x42, 0x81, 0x80, 0x00, 0x01, 0x00, 0x01, 0, 0, 0, 0]);
        resp.extend_from_slice(q_question); // echo question
        resp.extend_from_slice(&[0xc0, 0x0c]); // pointer to question name
        resp.extend_from_slice(&16u16.to_be_bytes()); // TXT
        resp.extend_from_slice(&1u16.to_be_bytes()); // IN
        resp.extend_from_slice(&300u32.to_be_bytes()); // TTL
        let txt = b"oarchat-verify=abc123def456";
        let rdata_len = (1 + txt.len()) as u16;
        resp.extend_from_slice(&rdata_len.to_be_bytes());
        resp.push(txt.len() as u8);
        resp.extend_from_slice(txt);
        let parsed = parse_dns_txt_response(&resp, 0x4242).unwrap();
        assert_eq!(parsed, vec!["oarchat-verify=abc123def456".to_string()]);
    }

    #[test]
    fn blocks_ipv6_transition_tunnel_nat64_and_special_prefixes() {
        let blocked = [
            "::1",
            "::",
            "::169.254.169.254",
            "::ffff:127.0.0.1",
            "::ffff:169.254.169.254",
            "::ffff:10.0.0.1",
            "64:ff9b::169.254.169.254", // NAT64 well-known
            "64:ff9b:1::10.0.0.1",      // NAT64 local-use
            "2002:a9fe:a9fe::1",        // 6to4 mapping metadata IPv4
            "2002:7f00:0001::1",        // 6to4 mapping 127.0.0.1
            "2001:0::1",                // Teredo
            "2001:2::1",                // Benchmarking
            "2001:10::1",               // ORCHID
            "2001:20::1",               // ORCHIDv2
            "2001:db8::1",              // Documentation (RFC 3849)
            "3fff::1",                  // Documentation (RFC 9637)
            "100::1",                   // Discard-only (RFC 6666)
            "fc00::1",                  // ULA
            "fd12:3456:789a::1",        // ULA
            "fe80::1",                  // Link-local
            "fec0::1",                  // Site-local
            "ff02::1",                  // Multicast
            "5f00::1",                  // SRv6 SID
            "169.254.169.254",          // AWS/GCP/Azure metadata
            "127.0.0.1",                // Loopback
            "10.0.0.1",                 // RFC1918
            "172.16.0.1",               // RFC1918
            "192.168.1.1",              // RFC1918
            "100.64.0.1",               // CGNAT
            "192.0.0.1",                // IETF protocol
            "192.88.99.1",              // 6to4 relay anycast
            "198.18.0.1",               // Benchmarking
            "0.0.0.0",                  // Unspecified
            "240.0.0.1",                // Reserved
        ];
        for raw in blocked {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_public_ip(ip), "expected `{raw}` to be blocked");
            assert!(is_forbidden_ip(ip), "expected `{raw}` to be forbidden");
        }

        let allowed = [
            "1.1.1.1",
            "8.8.8.8",
            "93.184.216.34",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2607:f8b0:4005:80b::200e",
            "240e:1f:1::1",
            "2a00:1450:4001:827::200e",
            "::ffff:93.184.216.34",
        ];
        for raw in allowed {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(is_public_ip(ip), "expected `{raw}` to be allowed");
            assert!(!is_forbidden_ip(ip), "expected `{raw}` not to be forbidden");
        }
    }

    #[test]
    fn admin_cidr_width_guard_rejects_broad_ranges_and_allows_narrow_or_loopback() {
        for broad in [
            "0.0.0.0/0",
            "10.0.0.0/8",
            "172.16.0.0/12",
            "192.0.0.0/15",
            "127.0.0.0/7",
            "::/0",
            "fc00::/7",
            "fd00::/8",
            "2001:db8::/32",
            "10.0.0.1/33",
            "::1/129",
            "*",
            "",
        ] {
            assert!(
                is_overly_broad_admin_cidr(broad),
                "expected `{broad}` to be rejected as overly broad or invalid"
            );
        }
        for narrow in [
            "127.0.0.1",
            "127.0.0.1/32",
            "127.0.0.0/8",
            "::1",
            "::1/128",
            "10.20.0.0/16",
            "192.168.10.0/24",
            "203.0.113.5/32",
            "2001:db8:abcd::/48",
            "2001:db8:abcd:1::/64",
        ] {
            assert!(
                !is_overly_broad_admin_cidr(narrow),
                "expected `{narrow}` to be allowed"
            );
        }
    }

    #[tokio::test]
    async fn ssrf_safe_dns_resolver_blocks_private_metadata_and_prod_loopback() {
        use reqwest::dns::Resolve;
        let prod = SsrfSafeDnsResolver::for_env("production");
        for blocked in [
            "127.0.0.1",
            "localhost",
            "169.254.169.254",
            "10.0.0.1",
            "metadata.google.internal",
        ] {
            let name: reqwest::dns::Name = blocked.parse().unwrap();
            assert!(
                prod.resolve(name).await.is_err(),
                "prod resolver must block `{blocked}`"
            );
        }

        let dev = SsrfSafeDnsResolver::for_env("development");
        let lb: reqwest::dns::Name = "127.0.0.1".parse().unwrap();
        assert!(
            dev.resolve(lb).await.is_ok(),
            "dev resolver allows loopback"
        );
        for still_blocked in ["169.254.169.254", "10.0.0.1", "metadata.google.internal"] {
            let name: reqwest::dns::Name = still_blocked.parse().unwrap();
            assert!(
                dev.resolve(name).await.is_err(),
                "dev resolver must still block `{still_blocked}`"
            );
        }
    }

    #[test]
    fn ensure_ssrf_safe_url_blocks_ip_literals_and_metadata_even_with_private_lan_opt_in() {
        for blocked_prod in [
            "http://169.254.169.254/latest/meta-data/",
            "http://[::ffff:10.0.0.1]/admin",
            "http://[64:ff9b::169.254.169.254]/",
            "http://127.0.0.1:8091/",
            "http://[::1]:8091/",
            "http://10.0.0.5:9000/",
            "https://metadata.google.internal/",
            "ftp://93.184.216.34/file",
        ] {
            let url = reqwest::Url::parse(blocked_prod).unwrap();
            assert!(
                ensure_ssrf_safe_url(&url, false).is_err(),
                "prod URL check must reject `{blocked_prod}`"
            );
        }

        // Dev loopback opt-in allows 127.0.0.1 but still rejects RFC1918 and cloud metadata
        assert!(
            ensure_ssrf_safe_url(
                &reqwest::Url::parse("http://127.0.0.1:9000/").unwrap(),
                true
            )
            .is_ok()
        );
        assert!(
            ensure_ssrf_safe_url(&reqwest::Url::parse("http://10.0.0.5:9000/").unwrap(), true)
                .is_err()
        );

        // Explicit private-LAN opt-in allows RFC1918 / internal MinIO hosts while STILL blocking cloud metadata
        assert!(
            ensure_ssrf_safe_url_with_private_lan(
                &reqwest::Url::parse("https://10.0.0.5:9000/").unwrap(),
                false,
                true,
            )
            .is_ok()
        );
        assert!(
            ensure_ssrf_safe_url_with_private_lan(
                &reqwest::Url::parse("https://minio.internal:9000/").unwrap(),
                false,
                true,
            )
            .is_ok()
        );
        for always_blocked in [
            "http://169.254.169.254/latest/meta-data/",
            "http://169.254.170.2/v2/credentials/",
            "http://169.254.169.253/",
            "http://100.100.100.200/latest/meta-data/",
            "http://[fd00:ec2::254]/latest/meta-data/",
            "http://[fe80::1]/",
            "https://metadata.google.internal/",
            "https://instance-data.ec2.internal/",
            "https://metadata.azure.internal/",
            "https://metadata.tencentyun.com/",
        ] {
            let url = reqwest::Url::parse(always_blocked).unwrap();
            assert!(
                ensure_ssrf_safe_url_with_private_lan(&url, true, true).is_err(),
                "cloud metadata `{always_blocked}` must NEVER be permitted"
            );
        }
    }

    #[test]
    fn ensure_ssrf_safe_url_blocks_trailing_dot_double_dot_and_numeric_tld_ip_bypasses() {
        for prod_blocked in [
            "https://169.254.169.254./latest/meta-data/",
            "https://169.254.169.254../latest/meta-data/",
            "https://127.0.0.1./hook",
            "https://127.0.0.1../hook",
            "https://10.0.0.1./hook",
            "https://10.0.0.1../hook",
            "https://100.64.0.5./hook",
            "https://100.64.0.5../hook",
            "https://2130706433../hook",
            "https://example..com/hook",
            "https://hooks.example.com../hook",
            "https://.localhost/hook",
        ] {
            let url = reqwest::Url::parse(prod_blocked).unwrap();
            assert!(
                ensure_ssrf_safe_url(&url, false).is_err(),
                "prod URL check must reject `{prod_blocked}`"
            );
        }

        // Even with loopback + private-LAN opt-in, double-dot IP literals, empty labels,
        // numeric-TLD domain forms, and cloud metadata remain strictly rejected.
        for always_invalid in [
            "https://169.254.169.254./latest/meta-data/",
            "https://169.254.169.254../latest/meta-data/",
            "https://127.0.0.1../hook",
            "https://10.0.0.1../hook",
            "https://2130706433../hook",
            "https://example..com/hook",
            "https://hooks.example.com../hook",
            "https://.localhost/hook",
        ] {
            let url = reqwest::Url::parse(always_invalid).unwrap();
            assert!(
                ensure_ssrf_safe_url_with_private_lan(&url, true, true).is_err(),
                "double-dot / empty-label / metadata bypass `{always_invalid}` must be rejected"
            );
        }

        // Valid single-trailing-dot public FQDN (`hooks.example.com.`) remains permitted.
        let valid_fqdn = reqwest::Url::parse("https://hooks.example.com./services/hook").unwrap();
        assert!(ensure_ssrf_safe_url(&valid_fqdn, false).is_ok());
    }
}
