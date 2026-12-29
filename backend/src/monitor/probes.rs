//! SSRF-safe active network probing (HTTPS & TCP) and X.509 TLS certificate expiry inspection
//! for OarChat Beacon.

use crate::error::{ApiError, ApiResult};
use crate::net_guard::{SsrfSafeDnsResolver, ensure_ssrf_safe_url, resolve_ssrf_safe_addrs};
use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, Error as RustlsError, SignatureScheme};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const TCP_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(2500);
const TLS_ATTEMPT_TIMEOUT: Duration = Duration::from_millis(2500);
const PROBE_OVERALL_BUDGET: Duration = Duration::from_secs(8);

fn build_probe_http_client(allow_loopback: bool) -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(TCP_ATTEMPT_TIMEOUT)
        .timeout(PROBE_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .dns_resolver(Arc::new(SsrfSafeDnsResolver::new(allow_loopback)))
        .user_agent("oarchat-beacon-probe/1.0")
        .build()
        .expect("failed to build beacon probe HTTP client")
}

static PROBE_HTTP_CLIENT_STRICT: LazyLock<reqwest::Client> =
    LazyLock::new(|| build_probe_http_client(false));
static PROBE_HTTP_CLIENT_LOOPBACK: LazyLock<reqwest::Client> =
    LazyLock::new(|| build_probe_http_client(true));

fn probe_http_client(allow_loopback: bool) -> &'static reqwest::Client {
    if allow_loopback {
        &PROBE_HTTP_CLIENT_LOOPBACK
    } else {
        &PROBE_HTTP_CLIENT_STRICT
    }
}

/// Builds a synthetic HTTP(S) URL for a parsed TCP `host:port` target so that `url.port()`
/// is ALWAYS `Some(port)` (using `https://` when `port == 80` so default-port elision cannot
/// mask port parsing) and verifies no query, fragment, userinfo, or non-root path was injected.
fn build_verified_tcp_synthetic_url(host: &str, port: u16) -> Option<reqwest::Url> {
    let scheme = if port == 80 { "https" } else { "http" };
    let url = reqwest::Url::parse(&format!("{scheme}://{host}:{port}/")).ok()?;
    if url.port() != Some(port)
        || url.query().is_some()
        || url.fragment().is_some()
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.host_str().is_none()
    {
        return None;
    }
    Some(url)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProbeCheckOutcome {
    pub status: &'static str,
    pub bar: u8,
    pub latency_ms: Option<f64>,
    pub ssl_days_left: Option<i32>,
}

/// Parses a `host:port` TCP target (supporting `[ipv6]:port` and `hostname:port`).
pub fn parse_tcp_target(target: &str) -> Option<(String, u16)> {
    let trimmed = target.trim();
    if trimmed.is_empty()
        || trimmed.contains("://")
        || trimmed.contains('/')
        || trimmed.contains('@')
        || trimmed.contains('?')
        || trimmed.contains('#')
        || trimmed
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
    {
        return None;
    }
    let (host, port_str) = if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr, tail) = rest.split_once(']')?;
        let port_str = tail.strip_prefix(':')?;
        if addr.is_empty() || addr.parse::<std::net::Ipv6Addr>().is_err() {
            return None;
        }
        (format!("[{addr}]"), port_str)
    } else {
        let (h, p) = trimmed.rsplit_once(':')?;
        if h.is_empty() || h.contains(':') {
            return None;
        }
        (h.to_string(), p)
    };
    let port: u16 = port_str.parse().ok().filter(|&p| p > 0)?;
    build_verified_tcp_synthetic_url(&host, port)?;
    Some((host, port))
}

/// Validates a probe kind and target against syntax and SSRF policy before persistence.
pub fn validate_probe_target(
    raw_kind: &str,
    raw_target: &str,
    allow_loopback: bool,
) -> ApiResult<(&'static str, String)> {
    let kind = match raw_kind.trim().to_ascii_lowercase().as_str() {
        "" | "https" | "http" => "https",
        "tcp" => "tcp",
        _ => {
            return Err(ApiError::bad_request(
                "monitor_probe_kind_unsupported",
                "Probe kind must be https or tcp",
            ));
        }
    };
    let target = raw_target.trim();
    if target.is_empty() || target.len() > 256 || target.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "monitor_probe_invalid",
            "Probe target is invalid",
        ));
    }
    match kind {
        "https" => {
            let parsed = reqwest::Url::parse(target).map_err(|_| {
                ApiError::bad_request(
                    "monitor_probe_scheme",
                    "HTTP/HTTPS probe target must be a valid https:// or http:// URL",
                )
            })?;
            if !matches!(parsed.scheme(), "https" | "http") {
                return Err(ApiError::bad_request(
                    "monitor_probe_scheme",
                    "HTTP/HTTPS probe target must begin with https:// or http://",
                ));
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                return Err(ApiError::bad_request(
                    "monitor_probe_credentials_forbidden",
                    "HTTP/HTTPS probe target must not embed credentials",
                ));
            }
            ensure_ssrf_safe_url(&parsed, allow_loopback).map_err(|reason| {
                ApiError::bad_request(
                    "monitor_probe_ssrf_blocked",
                    format!("Probe target blocked by SSRF policy: {reason}"),
                )
            })?;
            let actual_kind = if parsed.scheme() == "http" {
                "http"
            } else {
                "https"
            };
            Ok((actual_kind, parsed.to_string()))
        }
        "tcp" => {
            let (host, port) = parse_tcp_target(target).ok_or_else(|| {
                ApiError::bad_request(
                    "monitor_probe_tcp_invalid",
                    "TCP probe target must be in host:port format",
                )
            })?;
            let synthetic = build_verified_tcp_synthetic_url(&host, port).ok_or_else(|| {
                ApiError::bad_request(
                    "monitor_probe_tcp_invalid",
                    "TCP probe target host is invalid",
                )
            })?;
            ensure_ssrf_safe_url(&synthetic, allow_loopback).map_err(|reason| {
                ApiError::bad_request(
                    "monitor_probe_ssrf_blocked",
                    format!("Probe target blocked by SSRF policy: {reason}"),
                )
            })?;
            Ok(("tcp", format!("{host}:{port}")))
        }
        _ => unreachable!(),
    }
}

/// Executes a single SSRF-safe HTTPS or TCP probe and returns real latency, health status,
/// availability bar slot (`0`=down, `1`=ok, `2`=warn), and optional TLS certificate expiry days.
pub async fn execute_probe(
    probe_kind: &str,
    target: &str,
    allow_loopback: bool,
) -> ProbeCheckOutcome {
    let fut = async {
        match probe_kind {
            "tcp" => execute_tcp_probe(target, allow_loopback).await,
            "https" | "http" => execute_https_probe(target, allow_loopback).await,
            _ => ProbeCheckOutcome {
                status: "down",
                bar: 0,
                latency_ms: None,
                ssl_days_left: None,
            },
        }
    };
    tokio::time::timeout(PROBE_OVERALL_BUDGET, fut)
        .await
        .unwrap_or(ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        })
}

async fn execute_tcp_probe_addrs(
    addrs: &[std::net::SocketAddr],
    per_attempt: Duration,
) -> ProbeCheckOutcome {
    for &addr in addrs.iter().take(4) {
        let attempt_started = Instant::now();
        if let Ok(Ok(_stream)) = tokio::time::timeout(per_attempt, TcpStream::connect(addr)).await {
            let ms = (attempt_started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
            let (status, bar) = if ms >= 1000.0 { ("warn", 2) } else { ("ok", 1) };
            return ProbeCheckOutcome {
                status,
                bar,
                latency_ms: Some(ms),
                ssl_days_left: None,
            };
        }
    }
    ProbeCheckOutcome {
        status: "down",
        bar: 0,
        latency_ms: None,
        ssl_days_left: None,
    }
}

async fn execute_tcp_probe(target: &str, allow_loopback: bool) -> ProbeCheckOutcome {
    let Some((host, port)) = parse_tcp_target(target) else {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    };
    let Some(synthetic) = build_verified_tcp_synthetic_url(&host, port) else {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    };
    if ensure_ssrf_safe_url(&synthetic, allow_loopback).is_err() {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    }
    let Ok((_, addrs)) = resolve_ssrf_safe_addrs(&synthetic, allow_loopback).await else {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    };

    execute_tcp_probe_addrs(&addrs, TCP_ATTEMPT_TIMEOUT).await
}

async fn send_http_probe_measuring_single_rtt(
    client: &reqwest::Client,
    url: &reqwest::Url,
) -> Result<(u16, f64), reqwest::Error> {
    let head_started = Instant::now();
    let head_resp = client.head(url.clone()).send().await?;
    let head_code = head_resp.status();
    drop(head_resp);
    if head_code != reqwest::StatusCode::METHOD_NOT_ALLOWED
        && head_code != reqwest::StatusCode::NOT_IMPLEMENTED
    {
        let ms = (head_started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
        return Ok((head_code.as_u16(), ms));
    }

    // Reset timer before fallback GET so 405/501 endpoints do not double-count RTT,
    // and drop immediately after status headers arrive without reading the body (avoiding
    // `Range: bytes=0-0`, which causes 0-byte `/healthz` responses to return HTTP 416).
    let get_started = Instant::now();
    let get_resp = client.get(url.clone()).send().await?;
    let get_code = get_resp.status().as_u16();
    drop(get_resp);
    let ms = (get_started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0;
    Ok((get_code, ms))
}

async fn execute_https_probe(target: &str, allow_loopback: bool) -> ProbeCheckOutcome {
    let Ok(url) = reqwest::Url::parse(target) else {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    };
    if ensure_ssrf_safe_url(&url, allow_loopback).is_err() {
        return ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left: None,
        };
    }

    let client = probe_http_client(allow_loopback);
    let tls_fut = async {
        if url.scheme() == "https" {
            tokio::time::timeout(
                Duration::from_secs(4),
                fetch_tls_cert_days_left(&url, allow_loopback),
            )
            .await
            .ok()
            .flatten()
        } else {
            None
        }
    };

    // Run TLS leaf expiry inspection concurrently with the HTTP probe so HTTPS probes
    // do not pay serial double-handshake wall time.
    let (ssl_days_left, http_res) =
        tokio::join!(tls_fut, send_http_probe_measuring_single_rtt(client, &url));

    match http_res {
        Ok((code, ms)) => {
            if code < 400 {
                if ssl_days_left.is_some_and(|d| d <= 0) {
                    ProbeCheckOutcome {
                        status: "down",
                        bar: 0,
                        latency_ms: Some(ms),
                        ssl_days_left,
                    }
                } else if ms >= 2000.0 || ssl_days_left.is_some_and(|d| d <= 14) {
                    ProbeCheckOutcome {
                        status: "warn",
                        bar: 2,
                        latency_ms: Some(ms),
                        ssl_days_left,
                    }
                } else {
                    ProbeCheckOutcome {
                        status: "ok",
                        bar: 1,
                        latency_ms: Some(ms),
                        ssl_days_left,
                    }
                }
            } else {
                ProbeCheckOutcome {
                    status: "down",
                    bar: 0,
                    latency_ms: Some(ms),
                    ssl_days_left,
                }
            }
        }
        Err(_) => ProbeCheckOutcome {
            status: "down",
            bar: 0,
            latency_ms: None,
            ssl_days_left,
        },
    }
}

/// Read-only certificate-capture verifier used solely to inspect peer X.509 `notAfter`
/// timestamps (including expired/self-signed certs) without ever transmitting application data.
#[derive(Debug)]
struct LeafCertCaptureVerifier {
    leaf_der: Mutex<Option<Vec<u8>>>,
}

impl ServerCertVerifier for LeafCertCaptureVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        if let Ok(mut guard) = self.leaf_der.lock() {
            *guard = Some(end_entity.as_ref().to_vec());
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        probe_tls_crypto_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[expect(
    deprecated,
    reason = "backend intentionally stays on ring (no aws-lc-sys/cmake build dep); probe only inspects leaf cert expiry"
)]
fn probe_tls_crypto_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

async fn fetch_tls_cert_days_left(url: &reqwest::Url, allow_loopback: bool) -> Option<i32> {
    let host = url.host_str()?.trim_matches(['[', ']']);
    let server_name = ServerName::try_from(host.to_string()).ok()?;
    let (_, addrs) = resolve_ssrf_safe_addrs(url, allow_loopback).await.ok()?;

    let verifier = Arc::new(LeafCertCaptureVerifier {
        leaf_der: Mutex::new(None),
    });
    let config = ClientConfig::builder_with_provider(Arc::new(probe_tls_crypto_provider()))
        .with_safe_default_protocol_versions()
        .ok()?
        .dangerous()
        .with_custom_certificate_verifier(verifier.clone())
        .with_no_client_auth();
    let connector = TlsConnector::from(Arc::new(config));

    for addr in addrs.into_iter().take(4) {
        if let Ok(mut guard) = verifier.leaf_der.lock() {
            *guard = None;
        }
        let Ok(Ok(tcp)) = tokio::time::timeout(TLS_ATTEMPT_TIMEOUT, TcpStream::connect(addr)).await
        else {
            continue;
        };
        if tokio::time::timeout(
            TLS_ATTEMPT_TIMEOUT,
            connector.connect(server_name.clone(), tcp),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .is_none()
        {
            continue;
        }
        let Some(der) = verifier.leaf_der.lock().ok().and_then(|g| g.clone()) else {
            continue;
        };
        if let Some(not_after) = parse_x509_not_after(&der) {
            // Round positive sub-24h validity up to `1` day so valid certificates expiring
            // in e.g. 23h are never falsely reported as `0` (already expired / down).
            let secs = (not_after - Utc::now()).num_seconds();
            let days = if secs > 0 {
                secs.saturating_add(86_399) / 86_400
            } else {
                secs / 86_400
            };
            return Some(days.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32);
        }
    }
    None
}

fn read_der_tlv(input: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let tag = *input.first()?;
    let len_byte = *input.get(1)?;
    let (len, header_len) = if len_byte < 0x80 {
        (usize::from(len_byte), 2usize)
    } else {
        let count = usize::from(len_byte & 0x7f);
        if count == 0 || count > 4 {
            return None;
        }
        let len_bytes = input.get(2..2 + count)?;
        let mut len = 0usize;
        for &b in len_bytes {
            len = len.checked_shl(8)?.checked_add(usize::from(b))?;
        }
        (len, 2 + count)
    };
    let end = header_len.checked_add(len)?;
    let val = input.get(header_len..end)?;
    let rest = input.get(end..)?;
    Some((tag, val, rest))
}

fn parse_asn1_time(tag: u8, bytes: &[u8]) -> Option<DateTime<Utc>> {
    let s = std::str::from_utf8(bytes).ok()?;
    let body = s.strip_suffix('Z')?;
    let (year, rest) = match tag {
        // UTCTime: YYMMDDHHMMSSZ (RFC 5280 §4.1.2.5.1: 50..=99 -> 1950..=1999, 00..=49 -> 2000..=2049)
        0x17 if body.len() == 12 => {
            let yy: i32 = body.get(0..2)?.parse().ok()?;
            let yr = if yy >= 50 { 1900 + yy } else { 2000 + yy };
            (yr, &body[2..])
        }
        // GeneralizedTime: YYYYMMDDHHMMSSZ
        0x18 if body.len() == 14 => {
            let yr: i32 = body.get(0..4)?.parse().ok()?;
            (yr, &body[4..])
        }
        _ => return None,
    };
    let month: u32 = rest.get(0..2)?.parse().ok()?;
    let day: u32 = rest.get(2..4)?.parse().ok()?;
    let hour: u32 = rest.get(4..6)?.parse().ok()?;
    let min: u32 = rest.get(6..8)?.parse().ok()?;
    let sec: u32 = rest.get(8..10)?.parse().ok()?;
    let date = NaiveDate::from_ymd_opt(year, month, day)?;
    let time = NaiveTime::from_hms_opt(hour, min, sec)?;
    Some(DateTime::from_naive_utc_and_offset(
        NaiveDateTime::new(date, time),
        Utc,
    ))
}

/// Extracts `TBSCertificate.validity.notAfter` from a DER-encoded X.509 certificate (RFC 5280).
pub fn parse_x509_not_after(cert_der: &[u8]) -> Option<DateTime<Utc>> {
    let (cert_tag, cert_val, _) = read_der_tlv(cert_der)?;
    if cert_tag != 0x30 {
        return None;
    }
    let (tbs_tag, mut tbs, _) = read_der_tlv(cert_val)?;
    if tbs_tag != 0x30 {
        return None;
    }
    // Optional explicit [0] version tag
    let (first_tag, _, after_first) = read_der_tlv(tbs)?;
    if first_tag == 0xA0 {
        tbs = after_first;
    }
    // serialNumber (INTEGER)
    let (serial_tag, _, rest) = read_der_tlv(tbs)?;
    if serial_tag != 0x02 {
        return None;
    }
    // signature (AlgorithmIdentifier SEQUENCE)
    let (sig_tag, _, rest) = read_der_tlv(rest)?;
    if sig_tag != 0x30 {
        return None;
    }
    // issuer (Name SEQUENCE)
    let (issuer_tag, _, rest) = read_der_tlv(rest)?;
    if issuer_tag != 0x30 {
        return None;
    }
    // validity (SEQUENCE { notBefore, notAfter })
    let (val_tag, val_body, _) = read_der_tlv(rest)?;
    if val_tag != 0x30 {
        return None;
    }
    let (_nb_tag, _nb_val, after_nb) = read_der_tlv(val_body)?;
    let (na_tag, na_val, _) = read_der_tlv(after_nb)?;
    parse_asn1_time(na_tag, na_val)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut out = vec![tag];
        let len = content.len();
        if len < 0x80 {
            out.push(len as u8);
        } else if len <= 0xff {
            out.push(0x81);
            out.push(len as u8);
        } else {
            out.push(0x82);
            out.push((len >> 8) as u8);
            out.push((len & 0xff) as u8);
        }
        out.extend_from_slice(content);
        out
    }

    fn build_synthetic_cert(with_v3_version: bool, not_after_tag: u8, not_after: &[u8]) -> Vec<u8> {
        let mut tbs_body = Vec::new();
        if with_v3_version {
            let v3 = der_tlv(0x02, &[0x02]);
            tbs_body.extend(der_tlv(0xA0, &v3));
        }
        tbs_body.extend(der_tlv(0x02, &[0x01])); // serial
        tbs_body.extend(der_tlv(0x30, &[])); // signature alg
        tbs_body.extend(der_tlv(0x30, &[])); // issuer
        let mut validity = Vec::new();
        validity.extend(der_tlv(0x17, b"250101000000Z"));
        validity.extend(der_tlv(not_after_tag, not_after));
        tbs_body.extend(der_tlv(0x30, &validity));
        let tbs = der_tlv(0x30, &tbs_body);
        der_tlv(0x30, &tbs)
    }

    #[test]
    fn parses_x509_utctime_and_generalized_time_not_after() {
        let cert_v3 = build_synthetic_cert(true, 0x17, b"270615123045Z");
        let dt = parse_x509_not_after(&cert_v3).expect("valid v3 UTCTime");
        assert_eq!(dt.to_rfc3339(), "2027-06-15T12:30:45+00:00");

        let cert_v1 = build_synthetic_cert(false, 0x18, b"20520102030405Z");
        let dt2 = parse_x509_not_after(&cert_v1).expect("valid v1 GeneralizedTime");
        assert_eq!(dt2.to_rfc3339(), "2052-01-02T03:04:05+00:00");

        assert!(parse_x509_not_after(&[]).is_none());
        assert!(parse_x509_not_after(&[0x30, 0x82, 0xff, 0xff]).is_none());
    }

    #[test]
    fn validates_probe_targets_and_blocks_ssrf() {
        assert_eq!(
            validate_probe_target("https", "https://example.com/healthz", false)
                .unwrap()
                .0,
            "https"
        );
        assert_eq!(
            validate_probe_target("https", "http://example.com/healthz", false)
                .unwrap()
                .0,
            "http"
        );
        assert!(validate_probe_target("tcp", "example.com:443", false).is_ok());
        assert!(validate_probe_target("tcp", "example.com:80", false).is_ok());
        assert!(validate_probe_target("icmp", "1.1.1.1", false).is_err());
        assert!(validate_probe_target("https", "http://169.254.169.254/latest", false).is_err());
        assert!(validate_probe_target("tcp", "169.254.169.254:80", true).is_err());
        assert!(validate_probe_target("tcp", "127.0.0.1:8080", false).is_err());
        assert!(validate_probe_target("tcp", "127.0.0.1:8080", true).is_ok());
        assert!(validate_probe_target("tcp", "example.com:0", false).is_err());
        assert!(validate_probe_target("https", "ftp://example.com", false).is_err());
        assert!(validate_probe_target("tcp", "example.com?foo=bar:443", false).is_err());
        assert!(validate_probe_target("tcp", "example.com#frag:443", false).is_err());
    }

    #[test]
    fn parse_tcp_target_rejects_query_fragment_and_malformed_ports() {
        assert_eq!(
            parse_tcp_target("example.com:443"),
            Some(("example.com".to_string(), 443))
        );
        assert_eq!(
            parse_tcp_target("example.com:80"),
            Some(("example.com".to_string(), 80))
        );
        assert_eq!(
            parse_tcp_target("[2001:4860:4860::8888]:80"),
            Some(("[2001:4860:4860::8888]".to_string(), 80))
        );
        assert_eq!(
            parse_tcp_target("[2001:4860:4860::8888]:443"),
            Some(("[2001:4860:4860::8888]".to_string(), 443))
        );
        // Reject `?` and `#` anywhere in host or port
        assert_eq!(parse_tcp_target("example.com?a=1:443"), None);
        assert_eq!(parse_tcp_target("example.com:443?a=1"), None);
        assert_eq!(parse_tcp_target("example.com#frag:443"), None);
        assert_eq!(parse_tcp_target("example.com:443#frag"), None);
        assert_eq!(parse_tcp_target("127.0.0.1?@example.com:80"), None);
        assert_eq!(parse_tcp_target("127.0.0.1#:80"), None);
        assert_eq!(parse_tcp_target("[::1]:443?x=1"), None);
        assert_eq!(parse_tcp_target("[::1]:443#x"), None);
        // Reject missing/zero/non-numeric ports, paths, schemes, credentials
        assert_eq!(parse_tcp_target("example.com:0"), None);
        assert_eq!(parse_tcp_target("example.com"), None);
        assert_eq!(parse_tcp_target("user@example.com:443"), None);
        assert_eq!(parse_tcp_target("example.com/path:443"), None);
        assert_eq!(parse_tcp_target("http://example.com:443"), None);
    }

    #[tokio::test]
    async fn tcp_multi_ip_probe_measures_only_winning_addr_latency() {
        let live_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let live_addr = live_listener.local_addr().unwrap();
        let accept_handle = tokio::spawn(async move {
            let _ = live_listener.accept().await;
        });

        // Closed/unreachable loopback port first (or simulated slow timeout via blackhole):
        // bind and drop to get a closed port, or hold a saturated backlog / non-accepting addr.
        let closed_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let closed_addr = closed_listener.local_addr().unwrap();
        drop(closed_listener);

        let outcome =
            execute_tcp_probe_addrs(&[closed_addr, live_addr], Duration::from_millis(200)).await;
        let _ = accept_handle.await;
        assert_eq!(outcome.status, "ok");
        assert!(
            outcome.latency_ms.unwrap_or(9999.0) < 150.0,
            "winning address latency must not include prior failed address elapsed time: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn http_fallback_get_does_not_send_range_header_to_empty_healthz() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = [0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let resp = if req.starts_with("HEAD ") {
                    "HTTP/1.1 405 Method Not Allowed\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else if req.to_ascii_lowercase().contains("\r\nrange:") {
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = sock.write_all(resp.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let url = reqwest::Url::parse(&format!("http://{addr}/healthz")).unwrap();
        let (code, _ms) = send_http_probe_measuring_single_rtt(&client, &url)
            .await
            .expect("fallback GET must succeed");
        let _ = server.await;
        assert_eq!(
            code, 200,
            "0-byte /healthz returning 405 on HEAD must receive 200 (not 416) on fallback GET"
        );
    }

    #[test]
    fn http_probe_rejects_embedded_credentials() {
        let err = validate_probe_target("https", "https://user:secret@example.com/healthz", false)
            .expect_err("embedded HTTP credentials must be rejected");
        assert!(format!("{err:?}").contains("monitor_probe_credentials_forbidden"));

        let err_user_only =
            validate_probe_target("https", "https://token@example.com/healthz", false)
                .expect_err("embedded HTTP username must be rejected");
        assert!(format!("{err_user_only:?}").contains("monitor_probe_credentials_forbidden"));
    }
}
