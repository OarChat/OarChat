//! Pure Rust Desktop & Mobile Auto-Updater built on `nsh-updater`
//! targeting GitHub Releases (`OarChat/OarChat`) with Quiet Precision v5.0 UI.
//!
//! Architecture & UX principles:
//! - Background quiet check 15s after startup + every 4 hours (never pops startup modal,
//!   never inserts a shifting chat header banner).
//! - Default auto-download & `install_on_quit()` staging: downloads signed `zstd` delta
//!   patches in the background and surfaces a calm ceramic card at the bottom of the
//!   236pt channel sidebar (plus a subtle dot in the 56pt icon rail when dismissed).
//! - Explicit manual entry points: macOS/desktop app menu (`OarChat ▸ Check for Updates…`),
//!   Command Palette (`⌘K`), and `Settings → Advanced / About`.
//! - All disk I/O, manifest verification, and Markdown parsing execute off the Engine thread.

use crate::state::{
    ActiveOverlay as Ov, ClientStore, DesktopUpdateChannel, DesktopUpdateInfo, DesktopUpdateState,
    InstallBlockedReason,
};
use crate::{with_icon_btn_feedback_store, with_row_press_feedback_touch};
use nsh_core::prelude::*;
use oarchat_markdown::{InlineNode, MarkdownBlock, inline_nodes_to_plain_text};
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as BVar, OarChatDialogIconTone, OarChatScrollExt,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, oarchat_action_button,
    oarchat_brand_mark, oarchat_button, oarchat_rich_dialog_reactive, oarchat_switch,
    oarchat_tooltip, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};

pub const GITHUB_REPO: &str = "OarChat/OarChat";
pub const GITHUB_RELEASES_URL: &str = "https://github.com/OarChat/OarChat/releases";
pub const OFFICIAL_DOWNLOAD_URL: &str = "https://oarchat.com/download/";
pub const OFFICIAL_CHANGELOG_URL: &str = "https://oarchat.com/changelog/";
pub const GITHUB_LATEST_MANIFEST_URL: &str =
    "https://github.com/OarChat/OarChat/releases/latest/download/latest.json";
pub const GITHUB_LATEST_SIGNATURE_URL: &str =
    "https://github.com/OarChat/OarChat/releases/latest/download/latest.json.sig";
/// Official Ed25519 release signing public key pinned in `apps/oarchat/nsh.json`.
pub const OFFICIAL_UPDATER_PUBLIC_KEY: &str = "Bg/waAazy9NHwqmRPPS+1FzWGhjzyh9vie9WnFJdA1Q=";
pub const DEFAULT_APP_VERSION: &str = "1.0.0";
/// Optional iOS App Store listing URL injected at build time (`OARCHAT_IOS_APP_STORE_URL`).
/// Kept `None` until the iOS listing is live so iOS never points "Update in App Store"
/// at external GitHub Releases links.
pub const IOS_APP_STORE_URL: Option<&str> = option_env!("OARCHAT_IOS_APP_STORE_URL");

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const STARTUP_QUIET_CHECK_DELAY_SECS: u64 = 15;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const PERIODIC_QUIET_CHECK_SECS: u64 = 4 * 60 * 60;
#[cfg(not(target_arch = "wasm32"))]
const UPDATE_MANIFEST_FETCH_TIMEOUT_SECS: u64 = 15;
#[cfg(not(target_arch = "wasm32"))]
const UPDATE_NOTES_FETCH_TIMEOUT_SECS: u64 = 8;
#[cfg(not(target_arch = "wasm32"))]
const UPDATE_HEAD_FETCH_TIMEOUT_SECS: u64 = 10;
#[cfg(not(target_arch = "wasm32"))]
const UPDATE_DOWNLOAD_FALLBACK_TIMEOUT_SECS: u64 = 300;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const MAX_UPDATE_ARCHIVE_BYTES: u64 = 512 * 1024 * 1024;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
const MAX_NATIVE_FETCH_FALLBACK_BYTES: usize = 256 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_ANDROID_APK_BYTES: u64 = 256 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
const MAX_NOTES_BYTES: usize = 512 * 1024;
const MAX_FALLBACK_NOTES_LINES: usize = 200;
const MAX_FALLBACK_NOTES_BYTES: usize = 64 * 1024;

#[cfg(not(target_arch = "wasm32"))]
fn bound_release_notes(notes: Option<String>) -> Option<String> {
    let raw = notes?;
    if raw.trim().is_empty() {
        return None;
    }
    if raw.len() <= MAX_NOTES_BYTES {
        return Some(raw);
    }
    let mut end = MAX_NOTES_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let truncated = raw[..end].trim_end();
    (!truncated.is_empty()).then(|| truncated.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
struct SharedWithTimeout<F, D> {
    fut: std::pin::Pin<Box<F>>,
    deadline: std::pin::Pin<Box<D>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<F, D> std::future::Future for SharedWithTimeout<F, D>
where
    F: std::future::Future,
    D: std::future::Future<Output = ()>,
{
    type Output = Result<F::Output, ()>;

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Self::Output> {
        if let std::task::Poll::Ready(val) = self.fut.as_mut().poll(cx) {
            return std::task::Poll::Ready(Ok(val));
        }
        if self.deadline.as_mut().poll(cx).is_ready() {
            return std::task::Poll::Ready(Err(()));
        }
        std::task::Poll::Pending
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn with_timeout_shared<F: std::future::Future>(
    dur: std::time::Duration,
    fut: F,
) -> Result<F::Output, ()> {
    SharedWithTimeout {
        fut: Box::pin(fut),
        deadline: Box::pin(timer(dur)),
    }
    .await
}

#[cfg(not(target_arch = "wasm32"))]
struct TempFileGuard {
    path: std::path::PathBuf,
    armed: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl TempFileGuard {
    fn new(path: std::path::PathBuf) -> Self {
        Self { path, armed: true }
    }
    fn path(&self) -> &std::path::Path {
        &self.path
    }
    fn disarm(&mut self) {
        self.armed = false;
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Captures the app-private base directory strictly on the NSH Engine thread so
/// background `blocking(...)` tasks never invoke `nsh_core::prelude::data_dir()`
/// (which panics outside the reactive runtime) or `nsh_core::cache_dir()` (which
/// returns `None` off the Engine thread).
#[cfg(not(target_arch = "wasm32"))]
fn capture_updates_base_dir(prefer_cache: bool) -> Option<std::path::PathBuf> {
    if prefer_cache {
        nsh_core::cache_dir().or_else(crate::live_api_ext::capture_engine_data_dir)
    } else {
        crate::live_api_ext::capture_engine_data_dir()
            .or_else(nsh_core::cache_dir)
            .or_else(oarchat_nshm::platform_app_data_dir)
    }
}

/// Returns an app-private directory for staging update downloads from an
/// Engine-thread-captured `base` directory, avoiding predictable world-writable
/// `/tmp/updates` paths if `data_dir()` / `cache_dir()` are absent. Safe to run
/// on any blocking worker thread.
#[cfg(not(target_arch = "wasm32"))]
fn resolve_private_updates_dir(
    base: Option<std::path::PathBuf>,
) -> Result<std::path::PathBuf, String> {
    if let Some(dir) = base {
        return Ok(dir.join("updates"));
    }
    // On Android, `/tmp` is outside `FilesProvider`'s configured cache/files roots,
    // so falling back to `temp_dir()` would download an APK that cannot be shared with
    // the system installer. Fail closed instead.
    #[cfg(target_os = "android")]
    {
        return Err("i18n:updaterErrorInstallDirNotWritable".to_string());
    }
    #[cfg(not(target_os = "android"))]
    {
        let dir = std::env::temp_dir().join(format!(
            "oarchat-updates-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .recursive(false)
                .mode(0o700)
                .create(&dir)
                .map_err(|_| "i18n:updaterErrorInstallDirNotWritable".to_string())?;
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(&dir)
                .map_err(|_| "i18n:updaterErrorInstallDirNotWritable".to_string())?;
        }
        Ok(dir)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn localize_updater_error(store: ClientStore, raw: &str) -> String {
    if let Some(key) = raw.strip_prefix("i18n:") {
        return store.tr(key);
    }
    raw.to_string()
}

/// Returns `true` on native desktop targets that support self-updating (`macos`, `windows`, `linux`).
#[inline]
pub const fn is_desktop_updater_target() -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))
}

/// Returns `true` when compiled for desktop AND running under a desktop OS environment
/// (excludes mobile/web targets and headless iOS/Android simulated environments).
#[inline]
pub fn is_desktop_updater_active() -> bool {
    is_desktop_updater_target() && nsh_core::prelude::os().is_desktop()
}

/// Returns `true` on native mobile targets (`ios`, `android`) or simulated mobile OS
/// environments (excludes `wasm32` web builds and native desktop OS).
#[inline]
pub fn is_mobile_updater_active() -> bool {
    !cfg!(target_arch = "wasm32")
        && (cfg!(any(target_os = "ios", target_os = "android"))
            || matches!(
                nsh_core::prelude::os(),
                nsh_core::platform::Os::Ios | nsh_core::platform::Os::Android
            ))
}

/// Returns `true` when running on Android (or simulated Android OS in headless tests).
#[inline]
pub fn is_android_updater_env() -> bool {
    cfg!(target_os = "android")
        || matches!(nsh_core::prelude::os(), nsh_core::platform::Os::Android)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemVer {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<String>,
}

fn is_valid_semver_ident(seg: &str) -> bool {
    !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn parse_semver(raw: &str) -> Option<ParsedSemVer> {
    let raw_trimmed = raw.trim();
    let trimmed = raw_trimmed.strip_prefix('v').unwrap_or(raw_trimmed);
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    let (without_build, build) = match trimmed.split_once('+') {
        Some((l, r)) => (l, Some(r)),
        None => (trimmed, None),
    };
    if let Some(b) = build
        && (b.is_empty() || !b.split('.').all(is_valid_semver_ident))
    {
        return None;
    }
    let (core, pre_raw) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let parse_num = |s: &str| -> Option<u64> {
        if s.is_empty()
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let major = parse_num(parts.next()?)?;
    let minor = parse_num(parts.next()?)?;
    let patch = parse_num(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let prerelease = match pre_raw {
        None => Vec::new(),
        Some(p) => {
            if p.is_empty() {
                return None;
            }
            let segs: Vec<String> = p.split('.').map(ToOwned::to_owned).collect();
            if !segs.iter().all(|s| {
                is_valid_semver_ident(s)
                    && !(s.len() > 1 && s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit()))
            }) {
                return None;
            }
            segs
        }
    };
    Some(ParsedSemVer {
        major,
        minor,
        patch,
        prerelease,
    })
}

/// Returns `true` iff `raw` is a strictly valid SemVer 2.0.0 string (`X.Y.Z[-pre][+build]`)
/// safe to embed in URLs and local filenames (zero path separators or traversal characters).
pub fn is_valid_semver(raw: &str) -> bool {
    parse_semver(raw).is_some()
}

/// Compares two SemVer 2.0.0 strings (`X.Y.Z[-pre][+build]`) and returns `true` iff `candidate > current`.
pub fn is_semver_newer(candidate: &str, current: &str) -> bool {
    use std::cmp::Ordering;
    let (Some(cand), Some(curr)) = (parse_semver(candidate), parse_semver(current)) else {
        return false;
    };
    match (cand.major, cand.minor, cand.patch).cmp(&(curr.major, curr.minor, curr.patch)) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match (cand.prerelease.is_empty(), curr.prerelease.is_empty()) {
            // Stable release has higher precedence than any prerelease of the same core version.
            (true, false) => true,
            (false, true) | (true, true) => false,
            (false, false) => {
                for (a, b) in cand.prerelease.iter().zip(curr.prerelease.iter()) {
                    let a_num = a
                        .bytes()
                        .all(|c| c.is_ascii_digit())
                        .then(|| a.parse::<u128>().ok())
                        .flatten();
                    let b_num = b
                        .bytes()
                        .all(|c| c.is_ascii_digit())
                        .then(|| b.parse::<u128>().ok())
                        .flatten();
                    let ord = match (a_num, b_num) {
                        (Some(x), Some(y)) => x.cmp(&y),
                        (Some(_), None) => Ordering::Less,
                        (None, Some(_)) => Ordering::Greater,
                        (None, None) => a.cmp(b),
                    };
                    if ord != Ordering::Equal {
                        return ord == Ordering::Greater;
                    }
                }
                cand.prerelease.len() > curr.prerelease.len()
            }
        },
    }
}

/// Strictly parses an `https://` URL into `(host_lower, path_without_query_fragment)`,
/// rejecting credentials (`@`), backslashes, control chars, explicit ports, and dot-segment traversal.
fn parse_strict_https_url(url: &str) -> Option<(String, &str)> {
    if url.is_empty()
        || url
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
    {
        return None;
    }
    let rest = url.strip_prefix("https://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() || authority.contains('@') || authority.contains(':') {
        return None;
    }
    let after_auth = &rest[authority_end..];
    let path = after_auth.split(['?', '#']).next().unwrap_or("");
    if !path.is_empty() && !path.starts_with('/') {
        return None;
    }
    // Reject `.` and `..` path segments (including percent-encoded `%2e` / `%2f` / `%5c`).
    let path_lower = path.to_ascii_lowercase();
    if path_lower.contains("%2e") || path_lower.contains("%2f") || path_lower.contains("%5c") {
        return None;
    }
    for seg in path.split('/') {
        if seg == "." || seg == ".." {
            return None;
        }
    }
    Some((authority.to_ascii_lowercase(), path))
}

/// Resolves an HTTP redirect `Location` header (absolute `https://...`, origin-relative
/// `/...`, or path-relative) against `cur_url`, rejecting scheme-relative `//`, non-HTTPS
/// schemes, backslashes, control/whitespace chars, and dot-segment traversal. Callers must
/// still validate the returned absolute URL with `is_trusted_updater_url`.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
fn resolve_updater_redirect_url(cur_url: &str, location: &str) -> Option<String> {
    let loc = location.trim();
    if loc.is_empty()
        || loc
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace() || b == b'\\')
    {
        return None;
    }
    let (cur_host, cur_path) = parse_strict_https_url(cur_url)?;
    let resolved = if loc.starts_with("https://") {
        loc.to_string()
    } else {
        if loc.starts_with("//") || loc.contains("://") || loc.starts_with('#') {
            return None;
        }
        let first_seg = loc.split(['/', '?', '#']).next().unwrap_or("");
        if first_seg.contains(':') {
            return None;
        }
        if loc.starts_with('/') {
            format!("https://{cur_host}{loc}")
        } else if loc.starts_with('?') {
            let base_path = if cur_path.is_empty() { "/" } else { cur_path };
            format!("https://{cur_host}{base_path}{loc}")
        } else {
            let dir = match cur_path.rfind('/') {
                Some(pos) => &cur_path[..=pos],
                None => "/",
            };
            format!("https://{cur_host}{dir}{loc}")
        }
    };
    parse_strict_https_url(&resolved)?;
    Some(resolved)
}

/// Returns `true` iff `url` is a canonical `https://github.com/OarChat/OarChat/releases` URL
/// with no path traversal, userinfo, backslashes, or control characters.
pub fn is_trusted_github_release_url(url: &str) -> bool {
    let Some((host, path)) = parse_strict_https_url(url) else {
        return false;
    };
    if host != "github.com" {
        return false;
    }
    path == "/OarChat/OarChat/releases" || path.starts_with("/OarChat/OarChat/releases/")
}

/// Returns `true` iff `url` is a canonical `https://oarchat.com/download` or `/changelog`
/// URL on the official OarChat website.
pub fn is_trusted_official_website_url(url: &str) -> bool {
    let Some((host, path)) = parse_strict_https_url(url) else {
        return false;
    };
    if host != "oarchat.com" {
        return false;
    }
    path == "/download"
        || path.starts_with("/download/")
        || path == "/changelog"
        || path.starts_with("/changelog/")
}

/// Returns `true` iff `url` is a valid HTTPS URL on OarChat's GitHub Releases path
/// or GitHub's official release asset CDNs.
pub fn is_trusted_github_asset_url(url: &str) -> bool {
    let Some((host, path)) = parse_strict_https_url(url) else {
        return false;
    };
    if host == "github.com" {
        return path == "/OarChat/OarChat/releases"
            || path.starts_with("/OarChat/OarChat/releases/");
    }
    matches!(
        host.as_str(),
        "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "github-releases.githubusercontent.com"
    )
}

/// Rejects loopback, link-local, RFC1918/CGNAT/reserved IPv4s (including non-canonical
/// hex/octal/integer/shorthand IPv4 encodings), `.localhost`/`.local`/`.internal`/`.home.arpa`
/// names, single-label intranet hostnames, and raw IPv6 literals so custom signed channel
/// redirects cannot hit local/LAN/metadata targets (S5C-2).
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
fn is_public_https_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty()
        || h == "localhost"
        || h.ends_with(".localhost")
        || h.ends_with(".local")
        || h.ends_with(".localdomain")
        || h.ends_with(".internal")
        || h.ends_with(".home.arpa")
        || h.ends_with(".lan")
        || h.ends_with(".home")
        || h.ends_with(".corp")
        || h.starts_with('[')
        || h.contains(':')
        || !h.contains('.')
    {
        return false;
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.iter().any(|l| l.is_empty()) {
        return false;
    }
    // Reject any numeric-looking host (integer IPv4 like `2130706433`, hex `0x7f000001`,
    // octal `0177.0.0.1`, shorthand `127.1`) unless it is a strict canonical 4-octet decimal
    // IPv4 address with no leading zeros AND is globally routable.
    let all_numeric_like = labels.iter().all(|l| {
        l.bytes().all(|b| b.is_ascii_digit())
            || l.strip_prefix("0x")
                .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()))
    });
    if all_numeric_like {
        if labels.len() != 4
            || labels.iter().any(|l| {
                !l.bytes().all(|b| b.is_ascii_digit()) || (l.len() > 1 && l.starts_with('0'))
            })
        {
            return false;
        }
        let Ok(ip) = h.parse::<std::net::Ipv4Addr>() else {
            return false;
        };
        let oct = ip.octets();
        let is_cgnat = oct[0] == 100 && (64..=127).contains(&oct[1]);
        let is_this_network = oct[0] == 0;
        let is_benchmark = oct[0] == 198 && matches!(oct[1], 18 | 19);
        let is_doc = (oct[0] == 192 && oct[1] == 0 && oct[2] == 2)
            || (oct[0] == 198 && oct[1] == 51 && oct[2] == 100)
            || (oct[0] == 203 && oct[1] == 0 && oct[2] == 113);
        let is_reserved = oct[0] >= 240;
        if ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || ip.is_multicast()
            || is_cgnat
            || is_this_network
            || is_benchmark
            || is_doc
            || is_reserved
        {
            return false;
        }
    }
    true
}

/// Validates an updater download URL: default GitHub channels strictly pin OarChat's
/// GitHub Releases and official asset CDNs, while cryptographically signed custom
/// channels (e.g. a configured `beta` channel with a pinned Ed25519 `publicKey`)
/// allow any strict public `https://` URL (rejecting loopback/private LAN hosts;
/// payload integrity is enforced by Ed25519 + SHA-256).
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
fn is_trusted_updater_url(url: &str, allow_signed_custom_https: bool) -> bool {
    if allow_signed_custom_https {
        parse_strict_https_url(url).is_some_and(|(host, _)| is_public_https_host(&host))
    } else {
        is_trusted_github_asset_url(url)
    }
}

/// Returns `true` iff `url` is a valid HTTPS Apple App Store listing URL.
pub fn is_trusted_app_store_url(url: &str) -> bool {
    let Some((host, path)) = parse_strict_https_url(url) else {
        return false;
    };
    host == "apps.apple.com" && path.starts_with('/') && path.len() > 1
}

/// Resolves a manifest-relative URL (such as `notes.zh-CN.md`) against `base_manifest_url`.
pub fn resolve_manifest_relative_url(base_manifest_url: &str, candidate: &str) -> Option<String> {
    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("https://") {
        return is_trusted_github_release_url(trimmed).then(|| trimmed.to_string());
    }
    if trimmed.contains("://") || trimmed.starts_with('/') || trimmed.contains('\\') {
        return None;
    }
    let prefix_end = base_manifest_url.rfind('/')?;
    let resolved = format!("{}/{}", &base_manifest_url[..prefix_end], trimmed);
    is_trusted_github_release_url(&resolved).then_some(resolved)
}

/// Returns the configured, validated iOS App Store URL if one was compiled in.
pub fn configured_ios_app_store_url() -> Option<&'static str> {
    IOS_APP_STORE_URL.filter(|u| is_trusted_app_store_url(u))
}

/// Builds the official signed Android APK download URL on GitHub Releases for a strictly valid SemVer `version`
/// (rejecting `+build` metadata which is invalid in GitHub release tag/asset names).
pub fn try_android_apk_download_url(version: &str) -> Option<String> {
    let raw_trimmed = version.trim();
    let clean_ver = raw_trimmed.strip_prefix('v').unwrap_or(raw_trimmed);
    if clean_ver.contains('+') || !is_valid_semver(clean_ver) {
        return None;
    }
    Some(format!(
        "https://github.com/{GITHUB_REPO}/releases/download/v{clean_ver}/OarChat-v{clean_ver}-android.apk"
    ))
}

/// Builds the official signed Android APK download URL on GitHub Releases for `version`.
pub fn android_apk_download_url(version: &str) -> String {
    try_android_apk_download_url(version).unwrap_or_else(|| OFFICIAL_DOWNLOAD_URL.to_string())
}

/// Builds a direct platform installer URL (`.dmg` on macOS, `-setup.exe` on Windows,
/// signed `.apk` on Android) for a signed release when in-place replacement is unavailable,
/// falling back to the official website download page (`https://oarchat.com/download/`).
pub fn direct_installer_fallback_url(
    version: &str,
    signed_configured: bool,
    explicit: Option<&str>,
) -> String {
    let raw_trimmed = version.trim();
    let clean_ver = raw_trimmed.strip_prefix('v').unwrap_or(raw_trimmed);
    if !signed_configured || clean_ver.contains('+') || !is_valid_semver(clean_ver) {
        return OFFICIAL_DOWNLOAD_URL.to_string();
    }
    if cfg!(target_os = "android") {
        return android_apk_download_url(clean_ver);
    }
    if cfg!(target_os = "macos") {
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => "universal",
        };
        return format!(
            "https://github.com/{GITHUB_REPO}/releases/download/v{clean_ver}/OarChat-{clean_ver}-macos-{arch}.dmg"
        );
    }
    if cfg!(target_os = "windows") {
        let arch = match std::env::consts::ARCH {
            "aarch64" => "aarch64",
            _ => "x86_64",
        };
        return format!(
            "https://github.com/{GITHUB_REPO}/releases/download/v{clean_ver}/OarChat-{clean_ver}-windows-{arch}-setup.exe"
        );
    }
    if let Some(u) =
        explicit.filter(|u| is_trusted_official_website_url(u) || is_trusted_github_release_url(u))
    {
        return u.to_string();
    }
    OFFICIAL_DOWNLOAD_URL.to_string()
}

/// Picks the localized action button key matching `can_install` and `blocked_reason`.
pub fn primary_available_action_key(
    can_install: bool,
    blocked_reason: InstallBlockedReason,
) -> &'static str {
    if can_install {
        return "updaterActionDownloadInstall";
    }
    match blocked_reason {
        InstallBlockedReason::ReadOnlyVolume
        | InstallBlockedReason::AppSandboxed
        | InstallBlockedReason::PermissionDenied => {
            if cfg!(target_os = "macos") {
                "updaterActionDownloadDmg"
            } else if cfg!(target_os = "windows") {
                "updaterActionDownloadSetupExe"
            } else {
                "updaterActionDownloadInstaller"
            }
        }
        InstallBlockedReason::MobileAppStore => "updaterActionOpenAppStore",
        InstallBlockedReason::UnsignedOrDev | InstallBlockedReason::None => {
            "updaterActionOpenWebsite"
        }
    }
}

/// Returns `true` iff the running macOS process is inside App Sandbox (`APP_SANDBOX_CONTAINER_ID`),
/// where Seatbelt rejects staging directories next to `/Applications/OarChat.app` with `EPERM`.
pub fn is_macos_app_sandboxed() -> bool {
    cfg!(target_os = "macos") && std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
}

/// Returns `true` iff `path` is inside macOS Gatekeeper App Translocation (always read-only).
pub fn is_app_translocation_path(path: &std::path::Path) -> bool {
    path.to_string_lossy().contains("/AppTranslocation/")
}

/// Classifies non-writable macOS mount / Gatekeeper App Translocation paths so the UI
/// distinguishes a read-only DMG mount (`/Volumes/...`) from a general permissions error.
/// Callers MUST probe `can_install()` first for non-translocated `/Volumes/` paths so
/// apps installed on writable external APFS/SSD volumes can still self-update cleanly.
pub fn classify_exe_path_blocked(path: &std::path::Path) -> Option<InstallBlockedReason> {
    let raw = path.to_string_lossy();
    if raw.starts_with("/Volumes/") || raw.contains("/AppTranslocation/") {
        return Some(InstallBlockedReason::ReadOnlyVolume);
    }
    None
}

/// Human-readable platform tag shown in the release notes trust strip (e.g. `macOS arm64`).
pub fn desktop_platform_label() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    format!("{os} {arch}")
}

/// Initial app version reported by NSH `app_info()` (from `nsh.json`), falling back to `1.0.0`.
pub fn initial_app_version() -> String {
    app_info()
        .and_then(|info| info.version)
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_APP_VERSION.to_string())
}

/// Formats byte counts cleanly for progress bars and package badges (`4.2 MB`, `860 KB`, `1.2 GB`).
pub fn format_update_bytes(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2}\u{00A0}GB", b / GB)
    } else if b >= MB {
        format!("{:.1}\u{00A0}MB", b / MB)
    } else if b >= KB {
        format!("{:.0}\u{00A0}KB", b / KB)
    } else {
        format!("{bytes}\u{00A0}B")
    }
}

/// Computes download percentage in `0..=100` when total byte size is known.
pub fn download_percent(received: u64, total: Option<u64>) -> Option<u8> {
    let total = total.filter(|&t| t > 0)?;
    let pct = ((received as f64 / total as f64) * 100.0).round() as u64;
    Some(pct.min(100) as u8)
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
mod engine {
    use super::*;
    use crate::state::SettingsSection;
    use nsh_core::platform::{HttpBody, HttpCache};
    use nsh_core::runtime::{UpdatePrompt, set_update_presenter};
    use oarchat_markdown::ParsedMessageContent;
    use serde::{Deserialize, Serialize};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    async fn run_off_engine<T: Send + 'static>(
        f: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        blocking(f).await.ok()
    }

    /// Spawns an updater async task detached from any transient view/button `Owner`
    /// (via `crate::live_api::spawn_app`), so reactive re-renders triggered by setting
    /// `DesktopUpdateState::{Checking, Downloading, Installing}` or closing Settings /
    /// Command Palette / Dialog never prematurely cancel an in-flight check, download,
    /// install, or preference write.
    pub(super) fn spawn_updater_task(future: impl std::future::Future<Output = ()> + 'static) {
        crate::live_api::spawn_app(future);
    }

    pub(super) async fn with_timeout<F: std::future::Future>(
        dur: Duration,
        fut: F,
    ) -> Result<F::Output, ()> {
        with_timeout_shared(dur, fut).await
    }

    const PREFS_FILENAME: &str = "oarchat-updater.json";

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub(super) struct UpdaterPrefs {
        #[serde(default = "default_auto_download")]
        pub auto_download: bool,
        #[serde(default = "default_channel")]
        pub channel: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub skipped_version: Option<String>,
    }

    fn default_auto_download() -> bool {
        true
    }
    fn default_channel() -> String {
        "stable".to_string()
    }

    impl Default for UpdaterPrefs {
        fn default() -> Self {
            Self {
                auto_download: true,
                channel: default_channel(),
                skipped_version: None,
            }
        }
    }

    impl UpdaterPrefs {
        pub(super) fn path(dir: &Path) -> PathBuf {
            dir.join("updates").join(PREFS_FILENAME)
        }

        pub(super) fn load_from(dir: Option<&Path>) -> Self {
            dir.and_then(|d| std::fs::read(Self::path(d)).ok())
                .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
                .unwrap_or_default()
        }

        pub(super) fn save_to(&self, dir: Option<&Path>) {
            let Some(dir) = dir else { return };
            let _io_guard = PREFS_FILE_IO_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let path = Self::path(dir);
            let tmp_seq = PREFS_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let tmp_path = dir.join(format!(
                "updater_prefs.json.tmp.{}.{tmp_seq}",
                std::process::id()
            ));
            let res = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| {
                    serde_json::to_vec_pretty(self)
                        .map_err(std::io::Error::other)
                        .and_then(|bytes| {
                            use std::io::Write as _;
                            let mut f = std::fs::File::create(&tmp_path)?;
                            f.write_all(&bytes)?;
                            f.sync_all()?;
                            drop(f);
                            std::fs::rename(&tmp_path, &path)
                        })
                });
            if res.is_err() {
                let _ = std::fs::remove_file(&tmp_path);
            }
        }
    }

    static PREFS_FILE_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static PREFS_TMP_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    #[derive(Default)]
    pub(super) struct PrefsWriteQueue {
        state: std::sync::Mutex<(Option<(PathBuf, UpdaterPrefs)>, bool)>,
    }

    impl PrefsWriteQueue {
        pub(super) const fn new() -> Self {
            Self {
                state: std::sync::Mutex::new((None, false)),
            }
        }
        /// Enqueues the latest preference snapshot, coalescing any superseded
        /// pending write. Returns `true` if the caller should spawn a single
        /// serialized drain loop (`drain_blocking`).
        pub(super) fn enqueue(&self, dir: PathBuf, prefs: UpdaterPrefs) -> bool {
            let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            g.0 = Some((dir, prefs));
            if g.1 {
                false
            } else {
                g.1 = true;
                true
            }
        }
        /// Drains all enqueued preference snapshots sequentially on a background
        /// thread so rapid toggles always persist atomically in order and end
        /// with the newest value on disk.
        pub(super) fn drain_blocking(&self) {
            loop {
                let next = {
                    let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    match g.0.take() {
                        Some(item) => item,
                        None => {
                            g.1 = false;
                            return;
                        }
                    }
                };
                next.1.save_to(Some(&next.0));
            }
        }
    }

    static PREFS_WRITE_QUEUE: PrefsWriteQueue = PrefsWriteQueue::new();

    pub(super) fn is_download_or_install_active(state: &DesktopUpdateState) -> bool {
        matches!(
            state,
            DesktopUpdateState::Downloading { .. }
                | DesktopUpdateState::Installing(_)
                | DesktopUpdateState::ReadyToRestart(_)
        )
    }

    #[derive(Debug, Clone)]
    pub(super) struct PackagedConfigMeta {
        config: nsh_updater::Config,
        raw_bytes: Vec<u8>,
    }

    pub(super) struct StagedDirectUpdate {
        pub(super) version: String,
        pub(super) staged: nsh_updater::install::Staged,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(super) struct ActiveCheckContext {
        pub seq: u64,
        pub manual: bool,
        pub channel: DesktopUpdateChannel,
        pub presented: bool,
        pub superseded: bool,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct PendingCheck {
        pub manual: bool,
        pub channel: DesktopUpdateChannel,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum CheckDecision {
        Ignore,
        OpenDialogOnly,
        MergedIntoInFlight {
            set_checking_state: bool,
        },
        QueuedBehindSuperseded {
            set_checking_state: bool,
        },
        StartNew {
            seq: u64,
            channel: DesktopUpdateChannel,
        },
    }

    #[derive(Default, Clone, Debug)]
    pub(super) struct CheckCoordinator {
        next_seq: u64,
        pub in_flight: Option<ActiveCheckContext>,
        pub pending: Option<PendingCheck>,
    }

    impl CheckCoordinator {
        pub(super) fn request_check(
            &mut self,
            cur_state: &DesktopUpdateState,
            manual: bool,
            channel: DesktopUpdateChannel,
        ) -> CheckDecision {
            // Never start any check over an active download/install or staged ReadyToRestart update.
            if is_download_or_install_active(cur_state) {
                return if manual {
                    CheckDecision::OpenDialogOnly
                } else {
                    CheckDecision::Ignore
                };
            }

            if let Some(active) = self.in_flight.as_mut() {
                if !manual {
                    return CheckDecision::Ignore;
                }
                if active.channel == channel && !active.superseded {
                    let was_manual = active.manual;
                    active.manual = true;
                    return CheckDecision::MergedIntoInFlight {
                        set_checking_state: !was_manual
                            && !matches!(cur_state, DesktopUpdateState::Checking),
                    };
                }
                active.superseded = true;
                self.pending = Some(PendingCheck {
                    manual: true,
                    channel,
                });
                return CheckDecision::QueuedBehindSuperseded {
                    set_checking_state: !matches!(cur_state, DesktopUpdateState::Checking),
                };
            }

            if !manual && cur_state.is_busy() {
                return CheckDecision::Ignore;
            }

            self.next_seq = self.next_seq.wrapping_add(1);
            let seq = self.next_seq;
            self.in_flight = Some(ActiveCheckContext {
                seq,
                manual,
                channel,
                presented: false,
                superseded: false,
            });
            CheckDecision::StartNew { seq, channel }
        }

        /// Invalidates any concurrent in-flight or queued check when a download or
        /// install starts so no late presenter callback or manifest check can
        /// overwrite `Downloading` / `Installing` / `ReadyToRestart` or trigger a
        /// duplicate download.
        pub(super) fn on_download_started(&mut self) {
            if let Some(active) = self.in_flight.as_mut() {
                active.superseded = true;
            }
            self.pending = None;
        }

        pub(super) fn on_presenter_called(
            &mut self,
            cur_state: &DesktopUpdateState,
        ) -> Option<(u64, bool, DesktopUpdateChannel)> {
            if is_download_or_install_active(cur_state) {
                self.on_download_started();
                return None;
            }
            let active = self.in_flight.as_mut()?;
            if active.superseded {
                return None;
            }
            active.presented = true;
            Some((active.seq, active.manual, active.channel))
        }

        #[cfg(test)]
        pub(super) fn should_run_manual_fallback(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<DesktopUpdateChannel> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            if active.seq == seq && !active.superseded && !active.presented && active.manual {
                Some(active.channel)
            } else {
                None
            }
        }

        pub(super) fn can_commit_manifest_result(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<bool> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            (active.seq == seq && !active.superseded && !active.presented).then_some(active.manual)
        }

        pub(super) fn should_run_readonly_manifest_check(
            &self,
            seq: u64,
            cur_state: &DesktopUpdateState,
        ) -> Option<DesktopUpdateChannel> {
            if is_download_or_install_active(cur_state) {
                return None;
            }
            let active = self.in_flight.as_ref()?;
            (active.seq == seq && !active.superseded && !active.presented).then_some(active.channel)
        }

        pub(super) fn on_channel_changed(&mut self, new_channel: DesktopUpdateChannel) {
            if let Some(active) = self.in_flight.as_mut()
                && active.channel != new_channel
            {
                active.superseded = true;
                if active.manual {
                    self.pending = Some(PendingCheck {
                        manual: true,
                        channel: new_channel,
                    });
                }
            } else if let Some(pending) = self.pending.as_mut() {
                pending.channel = new_channel;
            }
        }

        /// Marks the check with `seq` complete, returning `(was_superseded, next_pending)`.
        pub(super) fn finish_check(&mut self, seq: u64) -> (bool, Option<PendingCheck>) {
            let Some(active) = self.in_flight.as_ref() else {
                return (false, None);
            };
            if active.seq != seq {
                return (false, None);
            }
            let was_superseded = active.superseded;
            self.in_flight = None;
            (was_superseded, self.pending.take())
        }
    }

    #[derive(Debug, Clone)]
    struct PrefetchedReleaseMeta {
        version: String,
        is_delta: bool,
        download_size: Option<u64>,
        parsed_notes: Option<Arc<ParsedMessageContent>>,
        url: Option<String>,
    }

    #[derive(Default, Clone)]
    pub(super) struct UpdaterRuntime {
        pub(super) prompt: Option<UpdatePrompt>,
        pub(super) packaged: Option<PackagedConfigMeta>,
        pub(super) packaged_loaded: bool,
        pub(super) coordinator: CheckCoordinator,
        prefetched_meta: Option<PrefetchedReleaseMeta>,
        pub(super) verified_available: Option<(nsh_updater::Available, bool)>,
        pub(super) staged_direct: Option<Arc<std::sync::Mutex<Option<StagedDirectUpdate>>>>,
        quit_in_progress: bool,
        quit_hooks_registered: bool,
        wired: bool,
    }

    /// Fail-closed policy: in-app auto-download, self-install, and restart are
    /// permitted ONLY when BOTH the install location is writable (`prompt_can_install`)
    /// AND the packaged `nsh-updater.json` pins a valid trusted Ed25519 `publicKey`
    /// (`signed_configured`), guaranteeing that NSH verified `latest.json.sig`.
    /// Without a configured trusted public key, the client degrades safely to opening
    /// the GitHub Releases page and never downloads or self-installs unsigned packages.
    pub(super) fn can_self_install_verified(
        prompt_can_install: bool,
        signed_configured: bool,
    ) -> bool {
        prompt_can_install && signed_configured
    }

    pub(super) fn is_trusted_github_release_url(url: &str) -> bool {
        super::is_trusted_github_release_url(url)
    }

    pub(super) fn safe_fallback_url(explicit: Option<&str>, signed_configured: bool) -> String {
        if let Some(u) = explicit {
            if is_trusted_official_website_url(u) {
                return u.to_string();
            }
            if signed_configured && is_trusted_github_release_url(u) {
                return u.to_string();
            }
        }
        OFFICIAL_DOWNLOAD_URL.to_string()
    }

    /// Evaluates whether the running installation can perform verified in-place self-updates,
    /// returning `(can_install, blocked_reason)`. Must run off the Engine thread (`blocking`).
    pub(super) fn detect_install_capability(
        packaged: Option<&PackagedConfigMeta>,
    ) -> (bool, InstallBlockedReason) {
        let Some(meta) = packaged else {
            return (false, InstallBlockedReason::UnsignedOrDev);
        };
        if !is_packaged_signing_configured(Some(meta)) {
            return (false, InstallBlockedReason::UnsignedOrDev);
        }
        let exe_opt = std::env::current_exe().ok();
        let canon_opt = exe_opt.as_ref().and_then(|p| p.canonicalize().ok());
        // Gatekeeper App Translocation is always read-only; writable external `/Volumes/`
        // drives are allowed to proceed to `can_install()`.
        if exe_opt.as_deref().is_some_and(is_app_translocation_path)
            || canon_opt.as_deref().is_some_and(is_app_translocation_path)
        {
            return (false, InstallBlockedReason::ReadOnlyVolume);
        }
        if is_macos_app_sandboxed() {
            return (false, InstallBlockedReason::AppSandboxed);
        }
        match nsh_updater::install::Installation::current(&meta.config.id, &meta.raw_bytes) {
            Some(inst) if inst.can_install() => (true, InstallBlockedReason::None),
            Some(_) => {
                let reason = exe_opt
                    .as_deref()
                    .and_then(classify_exe_path_blocked)
                    .or_else(|| canon_opt.as_deref().and_then(classify_exe_path_blocked))
                    .unwrap_or(InstallBlockedReason::PermissionDenied);
                (false, reason)
            }
            None => (false, InstallBlockedReason::UnsignedOrDev),
        }
    }

    fn is_packaged_signing_configured(packaged: Option<&PackagedConfigMeta>) -> bool {
        packaged.is_some_and(|p| {
            p.config
                .public_key
                .as_deref()
                .is_some_and(|k| !k.trim().is_empty())
        })
    }

    fn runtime_signing_configured() -> bool {
        global::<UpdaterRuntime>()
            .with_untracked(|rt| is_packaged_signing_configured(rt.packaged.as_ref()))
    }

    fn apply_packaged_config(store: ClientStore, packaged: Option<PackagedConfigMeta>) {
        let signed = is_packaged_signing_configured(packaged.as_ref());
        batch(|| {
            if let Some(ref meta) = packaged {
                store.desktop_app_version.set(meta.config.version.clone());
                store
                    .desktop_update_beta_available
                    .set(meta.config.channels.contains_key("beta"));
            }
            store.desktop_update_signed_configured.set(signed);
        });
        global::<UpdaterRuntime>().update(|rt| {
            rt.packaged = packaged;
            rt.packaged_loaded = true;
        });
    }

    async fn ensure_packaged_config_loaded(store: ClientStore) {
        let loaded = global::<UpdaterRuntime>().with_untracked(|rt| rt.packaged_loaded);
        if loaded {
            return;
        }
        if let Some(packaged) = run_off_engine(read_packaged_config).await {
            apply_packaged_config(store, packaged);
        }
    }

    fn packaged_config_path() -> Option<PathBuf> {
        let exe = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .or_else(|_| std::env::current_exe())
            .ok()?;
        let parent = exe.parent()?;
        let root = if cfg!(target_os = "macos") {
            let bundle = parent.parent()?.parent()?;
            bundle.extension().filter(|e| *e == "app")?;
            bundle
        } else {
            parent
        };
        let nsh_dir = if cfg!(target_os = "macos") {
            root.join("Contents/Resources/nsh")
        } else {
            root.join("nsh")
        };
        Some(nsh_dir.join("assets").join(nsh_updater::CONFIG_ASSET))
    }

    fn read_packaged_config() -> Option<PackagedConfigMeta> {
        let path = packaged_config_path()?;
        let bytes = std::fs::read(path).ok()?;
        let config = nsh_updater::Config::parse(&bytes).ok()?;
        // Clean up any post-update leftovers (notably on Windows) off the Engine thread
        // even when subsequent checks find the app already up-to-date.
        if let Some(inst) = nsh_updater::install::Installation::current(&config.id, &bytes) {
            inst.remove_leftovers();
        }
        Some(PackagedConfigMeta {
            config,
            raw_bytes: bytes,
        })
    }

    fn fallback_github_config(current_version: String) -> nsh_updater::Config {
        let mut cfg = nsh_updater::Config::default();
        cfg.id = "com.omachat.omachatApp".to_string();
        cfg.version = current_version;
        cfg.name = Some("OarChat".to_string());
        cfg.github = Some(GITHUB_REPO.to_string());
        cfg
    }

    fn effective_config_for_channel(
        store: ClientStore,
        ch: DesktopUpdateChannel,
    ) -> nsh_updater::Config {
        let base = global::<UpdaterRuntime>().with_untracked(|rt| {
            rt.packaged
                .as_ref()
                .map(|p| p.config.clone())
                .unwrap_or_else(|| {
                    fallback_github_config(store.desktop_app_version.get_untracked())
                })
        });
        if ch == DesktopUpdateChannel::Beta {
            base.channel("beta").unwrap_or(base)
        } else {
            base
        }
    }

    fn current_prefs(store: ClientStore) -> UpdaterPrefs {
        UpdaterPrefs {
            auto_download: store.desktop_update_auto_download.get_untracked(),
            channel: store
                .desktop_update_channel
                .get_untracked()
                .as_str()
                .to_string(),
            skipped_version: store.desktop_update_skipped_version.get_untracked(),
        }
    }

    pub(super) fn persist_prefs_async(store: ClientStore) {
        let Some(dir) = data_dir() else { return };
        let prefs = current_prefs(store);
        if PREFS_WRITE_QUEUE.enqueue(dir, prefs) {
            spawn_updater_task(async move {
                let _ = run_off_engine(|| PREFS_WRITE_QUEUE.drain_blocking()).await;
            });
        }
    }

    async fn parse_notes_off_engine(notes: Option<String>) -> Option<Arc<ParsedMessageContent>> {
        let raw = notes.filter(|s| !s.trim().is_empty())?;
        // Bound notes size before Markdown parsing as defense-in-depth (F-ddaf7ae00a).
        if raw.len() > MAX_NOTES_BYTES {
            return None;
        }
        run_off_engine(move || Arc::new(oarchat_markdown::parse_message(&raw))).await
    }

    fn is_on_settings_about(store: ClientStore) -> bool {
        store.settings_open.get_untracked()
            && store.settings_section.get_untracked() == SettingsSection::About
    }

    fn update_info_parsed_notes(
        store: ClientStore,
        version: String,
        parsed: Arc<ParsedMessageContent>,
    ) {
        store.desktop_update_state.update(|st| {
            let matches = |info: &mut DesktopUpdateInfo| {
                if info.version == version {
                    info.parsed_notes = Some(parsed.clone());
                }
            };
            match st {
                DesktopUpdateState::Available(i)
                | DesktopUpdateState::Downloading { info: i, .. }
                | DesktopUpdateState::ReadyToRestart(i)
                | DesktopUpdateState::Installing(i)
                | DesktopUpdateState::Skipped(i) => matches(i),
                DesktopUpdateState::Failed { info: Some(i), .. } => matches(i),
                _ => {}
            }
        });
    }

    fn enrich_info_from_manifest(
        store: ClientStore,
        version: String,
        is_delta: bool,
        download_size: Option<u64>,
        fallback_url: Option<String>,
    ) {
        store.desktop_update_state.update(|st| {
            let apply = |info: &mut DesktopUpdateInfo| {
                if info.version == version {
                    info.is_delta = is_delta;
                    if download_size.is_some() {
                        info.download_size = download_size;
                    }
                    if let Some(ref u) = fallback_url
                        && (info.url == GITHUB_RELEASES_URL || info.url == OFFICIAL_DOWNLOAD_URL)
                    {
                        info.url = u.clone();
                    }
                }
            };
            match st {
                DesktopUpdateState::Available(i)
                | DesktopUpdateState::Downloading { info: i, .. }
                | DesktopUpdateState::ReadyToRestart(i)
                | DesktopUpdateState::Installing(i)
                | DesktopUpdateState::Skipped(i) => apply(i),
                DesktopUpdateState::Failed { info: Some(i), .. } => apply(i),
                _ => {}
            }
        });
    }

    enum BoundedUreqErr {
        Fatal(String),
        Transport,
    }

    fn parse_content_range_total(header_val: &str) -> Option<u64> {
        let (_, total) = header_val.rsplit_once('/')?;
        let total = total.trim();
        (total != "*").then(|| total.parse::<u64>().ok()).flatten()
    }

    /// Streams an updater GET response via `ureq` while strictly bounding memory to
    /// `max_bytes + 1` bytes BEFORE buffering and validating every redirect hop against
    /// `is_trusted_updater_url` (F-ddaf7ae00a).
    fn fetch_url_bytes_bounded_ureq(
        url: &str,
        timeout: Duration,
        max_bytes: usize,
        allow_signed_custom_https: bool,
    ) -> Result<(u16, Vec<u8>), BoundedUreqErr> {
        use std::io::Read as _;
        if !is_trusted_updater_url(url, allow_signed_custom_https) {
            return Err(BoundedUreqErr::Fatal(
                "i18n:updaterErrorInvalidUrl".to_string(),
            ));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .proxy(ureq::Proxy::try_from_env())
            .timeout_global(Some(timeout))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();

        let mut cur_url = url.to_string();
        let mut resp = None;
        for _ in 0..=10 {
            let r = agent
                .get(&cur_url)
                .header("User-Agent", "OarChat-Desktop")
                .call()
                .map_err(|_| BoundedUreqErr::Transport)?;
            let st = r.status().as_u16();
            if matches!(st, 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|raw| resolve_updater_redirect_url(&cur_url, raw))
                    .filter(|resolved| is_trusted_updater_url(resolved, allow_signed_custom_https))
                    .ok_or_else(|| {
                        BoundedUreqErr::Fatal("i18n:updaterErrorInvalidUrl".to_string())
                    })?;
                cur_url = loc;
                continue;
            }
            resp = Some(r);
            break;
        }
        let mut r = resp.ok_or_else(|| {
            BoundedUreqErr::Fatal("i18n:updaterErrorTooManyRedirects".to_string())
        })?;
        let status = r.status().as_u16();
        if let Some(cl) = r
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            && cl > max_bytes as u64
        {
            return Err(BoundedUreqErr::Fatal(
                "i18n:updaterErrorTooLarge".to_string(),
            ));
        }
        let cap = max_bytes.min(64 * 1024);
        let mut body = Vec::with_capacity(cap);
        let limit = (max_bytes as u64).saturating_add(1);
        r.body_mut()
            .as_reader()
            .take(limit)
            .read_to_end(&mut body)
            .map_err(|_| BoundedUreqErr::Transport)?;
        if body.len() > max_bytes {
            return Err(BoundedUreqErr::Fatal(
                "i18n:updaterErrorTooLarge".to_string(),
            ));
        }
        Ok((status, body))
    }

    async fn fetch_url_bytes(
        url: &str,
        timeout: Duration,
        timeout_msg: &str,
        max_bytes: usize,
        allow_signed_custom_https: bool,
    ) -> Result<(u16, Vec<u8>), String> {
        if !is_trusted_updater_url(url, allow_signed_custom_https) {
            return Err("i18n:updaterErrorInvalidUrl".to_string());
        }
        if !cfg!(test) {
            let url_owned = url.to_string();
            let ureq_res = with_timeout(
                timeout,
                run_off_engine(move || {
                    fetch_url_bytes_bounded_ureq(
                        &url_owned,
                        timeout,
                        max_bytes,
                        allow_signed_custom_https,
                    )
                }),
            )
            .await;
            match ureq_res {
                Ok(Some(Ok(v))) => return Ok(v),
                Ok(Some(Err(BoundedUreqErr::Fatal(e)))) => return Err(e),
                Err(()) => return Err(timeout_msg.to_string()),
                // System-proxy-aware fallback via NSH OS HTTP stack when direct ureq fails to connect,
                // bounded with an explicit `Range` request so Range-capable servers never stream an
                // unbounded body into memory.
                Ok(Some(Err(BoundedUreqErr::Transport))) | Ok(None) => {}
            }
        }
        let mut cur_url = url.to_string();
        let mut final_resp = None;
        for _ in 0..=10 {
            let req = fetch(HttpRequest {
                method: "GET".to_string(),
                url: cur_url.clone(),
                headers: vec![
                    ("User-Agent".to_string(), "OarChat-Desktop".to_string()),
                    ("Range".to_string(), format!("bytes=0-{max_bytes}")),
                ],
                body: HttpBody::Empty,
                follow_redirects: false,
                cache: HttpCache::NoStore,
            });
            let r = match with_timeout(timeout, req).await {
                Ok(Ok(resp)) => resp,
                Ok(Err(e)) => return Err(e),
                Err(()) => return Err(timeout_msg.to_string()),
            };
            if matches!(r.status(), 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .head
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                    .map(|(_, v)| v.trim().to_string())
                    .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                let next = resolve_updater_redirect_url(&cur_url, &loc)
                    .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                if !is_trusted_updater_url(&next, allow_signed_custom_https) {
                    return Err("i18n:updaterErrorInvalidUrl".to_string());
                }
                cur_url = next;
                continue;
            }
            final_resp = Some(r);
            break;
        }
        let resp = final_resp.ok_or_else(|| "i18n:updaterErrorTooManyRedirects".to_string())?;
        if !resp.head.url.trim().is_empty()
            && !is_trusted_updater_url(&resp.head.url, allow_signed_custom_https)
        {
            return Err("i18n:updaterErrorInvalidUrl".to_string());
        }
        let range_exceeds = resp
            .head
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
            .and_then(|(_, v)| parse_content_range_total(v))
            .is_some_and(|total| total > max_bytes as u64);
        if range_exceeds || resp.body.len() > max_bytes {
            return Err("i18n:updaterErrorTooLarge".to_string());
        }
        let status = if resp.status() == 206 {
            200
        } else {
            resp.status()
        };
        Ok((status, resp.body))
    }

    enum ManifestOutcome {
        UpToDate,
        Available(Box<nsh_updater::Available>),
        Error(String),
    }

    async fn inspect_manifest_via_fetch(
        config: nsh_updater::Config,
        locale_tag: String,
        timeout_msg: String,
    ) -> ManifestOutcome {
        let manifest_url = config.manifest_url();
        if manifest_url.is_empty() {
            return ManifestOutcome::UpToDate;
        }
        let signed_cfg = config.public_key.is_some();
        let allow_signed_custom_https =
            signed_cfg && config.github.is_none() && config.url.is_some();
        let manifest_timeout = Duration::from_secs(UPDATE_MANIFEST_FETCH_TIMEOUT_SECS);
        let (status, manifest_bytes) = match fetch_url_bytes(
            &manifest_url,
            manifest_timeout,
            &timeout_msg,
            1024 * 1024,
            allow_signed_custom_https,
        )
        .await
        {
            Ok(v) => v,
            Err(e) => return ManifestOutcome::Error(e),
        };
        if status == 404 {
            // No published GitHub Release carrying `latest.json` yet.
            return ManifestOutcome::UpToDate;
        }
        if !(200..300).contains(&status) {
            return ManifestOutcome::Error(format!("HTTP {status}"));
        }
        let sig_bytes = if let Some(sig_url) = config.signature_url() {
            match fetch_url_bytes(
                &sig_url,
                manifest_timeout,
                &timeout_msg,
                16 * 1024,
                allow_signed_custom_https,
            )
            .await
            {
                Ok((st, bytes)) if (200..300).contains(&st) => Some(bytes),
                Ok((st, _)) => return ManifestOutcome::Error(format!("HTTP {st}")),
                Err(e) => return ManifestOutcome::Error(e),
            }
        } else {
            None
        };
        let platform = nsh_updater::platform();
        let checked = run_off_engine(move || {
            config
                .check(&manifest_bytes, sig_bytes.as_deref(), &platform)
                .map_err(|e| e.to_string())
        })
        .await
        .unwrap_or_else(|| Err("i18n:updaterErrorCancelled".to_string()));
        let mut avail = match checked {
            Ok(Some(a)) => a,
            Ok(None) => return ManifestOutcome::UpToDate,
            Err(e) => return ManifestOutcome::Error(e),
        };
        let notes_timeout = Duration::from_secs(UPDATE_NOTES_FETCH_TIMEOUT_SECS);
        if let Some(notes_file) =
            nsh_updater::notes_for(&avail.localized_notes, &locale_tag).cloned()
            && (signed_cfg || is_trusted_github_release_url(&notes_file.url))
            && let Ok((st, bytes)) = fetch_url_bytes(
                &notes_file.url,
                notes_timeout,
                &timeout_msg,
                MAX_NOTES_BYTES,
                allow_signed_custom_https,
            )
            .await
            && (200..300).contains(&st)
            && let Some(Ok(localized)) = run_off_engine(move || {
                nsh_updater::open_notes(&notes_file, bytes).map_err(|e| e.to_string())
            })
            .await
        {
            avail.notes = Some(localized);
        }
        ManifestOutcome::Available(Box::new(avail))
    }

    fn spawn_manifest_metadata_enrichment(
        store: ClientStore,
        version: String,
        channel: DesktopUpdateChannel,
        signed: bool,
    ) {
        let cfg = effective_config_for_channel(store, channel);
        let loc = store.locale.get_untracked().code().to_string();
        let timeout_msg = store.tr("updaterErrorTimeout");
        spawn_updater_task(async move {
            if let ManifestOutcome::Available(avail) =
                inspect_manifest_via_fetch(cfg, loc, timeout_msg).await
                && avail.version == version
            {
                let is_delta = avail.delta.is_some();
                let size = avail.delta.as_ref().map(|d| d.size).or(avail.size);
                let url = if signed && is_trusted_github_release_url(&avail.url) {
                    Some(avail.url)
                } else {
                    None
                };
                enrich_info_from_manifest(store, version, is_delta, size, url);
            }
        });
    }

    enum DownloadStageErr {
        /// Transport / connect / proxy / 5xx error where native OS `fetch()` (System Proxy) may succeed.
        Transport(String),
        /// Recoverable delta mismatch (e.g. modified base bundle or missing delta asset) -> try full archive.
        DeltaFallback,
        /// Non-retryable verification, disk, or 4xx error.
        Fatal(String),
    }

    impl DownloadStageErr {
        fn into_message(self) -> String {
            match self {
                Self::Transport(s) | Self::Fatal(s) => s,
                Self::DeltaFallback => "i18n:updaterErrorDownloadFailed".to_string(),
            }
        }
    }

    fn stream_https_verified_file(
        url: &str,
        dest: &Path,
        sha256: &str,
        expected_size: Option<u64>,
        allow_signed_custom_https: bool,
        progress_tx: &tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>,
    ) -> Result<(), DownloadStageErr> {
        use std::io::{Read as _, Write as _};
        if !is_trusted_updater_url(url, allow_signed_custom_https) {
            return Err(DownloadStageErr::Fatal(
                "i18n:updaterErrorInvalidUrl".to_string(),
            ));
        }
        if expected_size.is_some_and(|sz| sz > MAX_UPDATE_ARCHIVE_BYTES) {
            return Err(DownloadStageErr::Fatal(
                "i18n:updaterErrorTooLarge".to_string(),
            ));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .proxy(ureq::Proxy::try_from_env())
            .timeout_resolve(Some(Duration::from_secs(12)))
            .timeout_connect(Some(Duration::from_secs(18)))
            .timeout_send_request(Some(Duration::from_secs(18)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();

        let mut cur_url = url.to_string();
        let mut resp = None;
        for _ in 0..=10 {
            let r = agent
                .get(&cur_url)
                .header("User-Agent", "OarChat-Desktop")
                .header("Accept-Encoding", "identity")
                .call()
                .map_err(|_| {
                    DownloadStageErr::Transport("i18n:updaterErrorDownloadFailed".to_string())
                })?;
            let st = r.status().as_u16();
            if matches!(st, 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|raw| resolve_updater_redirect_url(&cur_url, raw))
                    .filter(|resolved| is_trusted_updater_url(resolved, allow_signed_custom_https))
                    .ok_or_else(|| {
                        DownloadStageErr::Fatal("i18n:updaterErrorInvalidUrl".to_string())
                    })?;
                cur_url = loc;
                continue;
            }
            if st >= 500 || st == 408 || st == 429 {
                return Err(DownloadStageErr::Transport(format!("HTTP {st}")));
            }
            if !(200..300).contains(&st) {
                return Err(DownloadStageErr::Fatal(format!("HTTP {st}")));
            }
            resp = Some(r);
            break;
        }
        let resp = resp.ok_or_else(|| {
            DownloadStageErr::Fatal("i18n:updaterErrorTooManyRedirects".to_string())
        })?;
        let header_content_len = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let content_len = header_content_len.or(expected_size);
        let max_bytes = expected_size
            .map(|sz| sz.min(MAX_UPDATE_ARCHIVE_BYTES))
            .unwrap_or(MAX_UPDATE_ARCHIVE_BYTES);
        if content_len.is_some_and(|cl| cl > max_bytes) {
            return Err(DownloadStageErr::Fatal(
                "i18n:updaterErrorTooLarge".to_string(),
            ));
        }

        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
        }
        let mut guard = TempFileGuard::new(dest.to_path_buf());
        let mut file = std::fs::File::create(guard.path())
            .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
        let mut reader = resp.into_body().into_reader();
        let mut check = nsh_updater::Download::new(sha256, expected_size);
        let mut buf = [0u8; 32 * 1024];
        let mut received: u64 = 0;
        let mut last_emit: u64 = 0;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    received = received.saturating_add(n as u64);
                    if received > max_bytes {
                        drop(file);
                        return Err(DownloadStageErr::Fatal(
                            "i18n:updaterErrorTooLarge".to_string(),
                        ));
                    }
                    check.update(&buf[..n]).map_err(|_| {
                        DownloadStageErr::Fatal("i18n:updaterErrorVerificationFailed".to_string())
                    })?;
                    file.write_all(&buf[..n])
                        .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                    if received.saturating_sub(last_emit) >= 64 * 1024
                        || content_len.is_some_and(|tot| received >= tot)
                    {
                        last_emit = received;
                        let _ = progress_tx.send((received, content_len));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    drop(file);
                    return Err(DownloadStageErr::Transport(
                        "i18n:updaterErrorIncompleteDownload".to_string(),
                    ));
                }
            }
        }
        if header_content_len.is_some_and(|cl| received != cl) {
            drop(file);
            return Err(DownloadStageErr::Transport(
                "i18n:updaterErrorIncompleteDownload".to_string(),
            ));
        }
        file.sync_all()
            .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
        drop(file);
        if check.finish().is_err() {
            return Err(DownloadStageErr::Fatal(
                "i18n:updaterErrorVerificationFailed".to_string(),
            ));
        }
        guard.disarm();
        let _ = progress_tx.send((received, content_len.or(Some(received))));
        Ok(())
    }

    /// Downloads (preferring signed zstd delta patch with seamless full-archive fallback),
    /// verifies SHA-256 + Ed25519-signed manifest hashes + macOS `codesign`, and stages
    /// the verified update directly beside the running installation off the Engine thread.
    fn download_and_stage_verified(
        avail: &nsh_updater::Available,
        meta: &PackagedConfigMeta,
        updates_dir: &Path,
        allow_signed_custom_https: bool,
        progress_tx: tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>,
    ) -> Result<StagedDirectUpdate, DownloadStageErr> {
        use std::io::BufWriter;
        let inst = nsh_updater::install::Installation::current(&meta.config.id, &meta.raw_bytes)
            .ok_or_else(|| {
                DownloadStageErr::Fatal("i18n:updaterErrorInstallNotFound".to_string())
            })?;
        if !inst.can_install() {
            return Err(DownloadStageErr::Fatal(
                "i18n:updaterErrorInstallDirNotWritable".to_string(),
            ));
        }
        std::fs::create_dir_all(updates_dir).map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
        let nonce = uuid::Uuid::new_v4().simple().to_string();

        // 1. Try zstd delta patch when offered by the signed manifest and installed base matches.
        let mut staged_archive: Option<TempFileGuard> = None;
        let mut delta_transport_err: Option<String> = None;
        if let Some(ref delta) = avail.delta
            && is_trusted_updater_url(&delta.url, allow_signed_custom_https)
        {
            let base_guard =
                TempFileGuard::new(updates_dir.join(format!("direct-delta-{nonce}.base")));
            let patch_guard =
                TempFileGuard::new(updates_dir.join(format!("direct-delta-{nonce}.patch")));
            let mut out_guard =
                TempFileGuard::new(updates_dir.join(format!("direct-delta-{nonce}.tar")));
            let delta_attempt: Result<(), DownloadStageErr> = (|| {
                let bf = std::fs::File::create(base_guard.path())
                    .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                let actual_base = inst
                    .delta_base(BufWriter::new(bf))
                    .map_err(|_| DownloadStageErr::DeltaFallback)?;
                if actual_base != delta.base.to_ascii_lowercase() {
                    return Err(DownloadStageErr::DeltaFallback);
                }
                match stream_https_verified_file(
                    &delta.url,
                    patch_guard.path(),
                    &delta.sha256,
                    Some(delta.size),
                    allow_signed_custom_https,
                    &progress_tx,
                ) {
                    Ok(()) => {}
                    Err(DownloadStageErr::Fatal(ref msg)) if msg == "HTTP 404" => {
                        return Err(DownloadStageErr::DeltaFallback);
                    }
                    Err(other) => return Err(other),
                }
                let base_bytes = std::fs::read(base_guard.path())
                    .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                let patch_file = std::fs::File::open(patch_guard.path())
                    .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                let out_file = std::fs::File::create(out_guard.path())
                    .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                nsh_updater::delta::apply(
                    &base_bytes,
                    patch_file,
                    BufWriter::new(out_file),
                    &delta.result,
                )
                .map_err(|_| DownloadStageErr::DeltaFallback)?;
                Ok(())
            })();
            match delta_attempt {
                Ok(()) => staged_archive = Some(out_guard),
                Err(DownloadStageErr::Transport(msg)) => {
                    delta_transport_err = Some(msg);
                }
                Err(DownloadStageErr::DeltaFallback) => {
                    // Base modified or delta unavailable -> fall back cleanly to full archive.
                }
                Err(DownloadStageErr::Fatal(msg)) => {
                    out_guard.disarm();
                    let _ = std::fs::remove_file(out_guard.path());
                    return Err(DownloadStageErr::Fatal(msg));
                }
            }
        }
        // If streaming the delta failed due to a network/proxy error, bail out early so
        // `download_and_stage_via_native_fetch` can retry the small delta patch through
        // macOS NSURLSession / Windows WinHTTP (honoring GUI System Proxy) instead of
        // wasting time trying a huge full archive over the same broken direct socket.
        if staged_archive.is_none()
            && let Some(err) = delta_transport_err
        {
            return Err(DownloadStageErr::Transport(err));
        }

        // 2. Fallback to full signed archive verified against manifest SHA-256.
        let archive_guard = match staged_archive {
            Some(g) => g,
            None => {
                let sha256 = avail
                    .sha256
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .ok_or_else(|| {
                        DownloadStageErr::Fatal("i18n:updaterErrorVerificationFailed".to_string())
                    })?;
                let ext = if avail.url.ends_with(".zip") {
                    "zip"
                } else {
                    "tar.gz"
                };
                let full_path = updates_dir.join(format!("direct-archive-{nonce}.{ext}"));
                stream_https_verified_file(
                    &avail.url,
                    &full_path,
                    sha256,
                    avail.size,
                    allow_signed_custom_https,
                    &progress_tx,
                )?;
                TempFileGuard::new(full_path)
            }
        };

        // 3. Stage beside installation (validates runnable executable & macOS codesign).
        // `archive_guard` deletes the temporary archive automatically on drop.
        let staged = inst
            .stage(archive_guard.path())
            .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
        Ok(StagedDirectUpdate {
            version: avail.version.clone(),
            staged,
        })
    }

    /// System-proxy-aware fallback using NSH's native OS HTTP stack (`NSURLSession` on macOS,
    /// `WinHTTP` on Windows) whenever direct `ureq` fails with a transport/proxy error.
    /// Applies the identical SHA-256 + Ed25519-signed manifest hash + `codesign` checks.
    async fn download_and_stage_via_native_fetch(
        store: ClientStore,
        avail: nsh_updater::Available,
        meta: PackagedConfigMeta,
        updates_dir: PathBuf,
        allow_signed_custom_https: bool,
    ) -> Result<StagedDirectUpdate, String> {
        use std::io::BufWriter;
        let ver = avail.version.clone();
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let timeout_msg = store.tr("updaterErrorTimeout");
        let fetch_asset = |url: String, expected_sz: Option<u64>, tmsg: String| async move {
            if !is_trusted_updater_url(&url, allow_signed_custom_https) {
                return Err("i18n:updaterErrorInvalidUrl".to_string());
            }
            if expected_sz.is_some_and(|sz| sz > MAX_NATIVE_FETCH_FALLBACK_BYTES as u64) {
                return Err("i18n:updaterErrorTooLarge".to_string());
            }
            let mut cur_url = url;
            let mut final_resp = None;
            for _ in 0..=10 {
                let req = fetch(HttpRequest {
                    method: "GET".to_string(),
                    url: cur_url.clone(),
                    headers: vec![
                        ("User-Agent".to_string(), "OarChat-Desktop".to_string()),
                        ("Accept-Encoding".to_string(), "identity".to_string()),
                        (
                            "Range".to_string(),
                            format!("bytes=0-{MAX_NATIVE_FETCH_FALLBACK_BYTES}"),
                        ),
                    ],
                    body: HttpBody::Empty,
                    follow_redirects: false,
                    cache: HttpCache::NoStore,
                });
                let r = match with_timeout(
                    Duration::from_secs(UPDATE_DOWNLOAD_FALLBACK_TIMEOUT_SECS),
                    req,
                )
                .await
                {
                    Ok(Ok(r)) => r,
                    Ok(Err(e)) => return Err(e),
                    Err(()) => return Err(tmsg.clone()),
                };
                if matches!(r.status(), 301 | 302 | 303 | 307 | 308) {
                    let loc = r
                        .head
                        .headers
                        .iter()
                        .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                        .map(|(_, v)| v.trim().to_string())
                        .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                    let next = resolve_updater_redirect_url(&cur_url, &loc)
                        .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                    if !is_trusted_updater_url(&next, allow_signed_custom_https) {
                        return Err("i18n:updaterErrorInvalidUrl".to_string());
                    }
                    cur_url = next;
                    continue;
                }
                final_resp = Some(r);
                break;
            }
            let resp = final_resp.ok_or_else(|| "i18n:updaterErrorTooManyRedirects".to_string())?;
            if !resp.head.url.trim().is_empty()
                && !is_trusted_updater_url(&resp.head.url, allow_signed_custom_https)
            {
                return Err("i18n:updaterErrorInvalidUrl".to_string());
            }
            if !(200..300).contains(&resp.status()) {
                return Err(format!("HTTP {}", resp.status()));
            }
            let range_exceeds = resp
                .head
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
                .and_then(|(_, v)| parse_content_range_total(v))
                .is_some_and(|total| total > MAX_NATIVE_FETCH_FALLBACK_BYTES as u64);
            if range_exceeds || resp.body.len() > MAX_NATIVE_FETCH_FALLBACK_BYTES {
                return Err("i18n:updaterErrorTooLarge".to_string());
            }
            Ok(resp.body)
        };

        // 1. Prefer small zstd delta patch through native OS HTTP stack when base matches.
        if let Some(delta) = avail.delta.clone()
            && is_trusted_updater_url(&delta.url, allow_signed_custom_https)
        {
            let base_path = updates_dir.join(format!("proxy-delta-{nonce}.base"));
            let meta_c = meta.clone();
            let base_path_c = base_path.clone();
            let delta_base_expected = delta.base.to_ascii_lowercase();
            let base_ok = run_off_engine(move || {
                let _ = std::fs::create_dir_all(base_path_c.parent().unwrap_or(Path::new(".")));
                let inst = nsh_updater::install::Installation::current(
                    &meta_c.config.id,
                    &meta_c.raw_bytes,
                )?;
                let bf = std::fs::File::create(&base_path_c).ok()?;
                let actual = inst.delta_base(BufWriter::new(bf)).ok()?;
                Some(actual == delta_base_expected)
            })
            .await
            .flatten()
            .unwrap_or(false);

            if base_ok {
                let fetched =
                    fetch_asset(delta.url.clone(), Some(delta.size), timeout_msg.clone()).await;
                if let Ok(patch_bytes) = fetched {
                    let received = patch_bytes.len() as u64;
                    store.desktop_update_state.update(|st| {
                        if let DesktopUpdateState::Downloading {
                            info: cur,
                            received: r,
                            total: t,
                        } = st
                            && cur.version == ver
                        {
                            *r = received;
                            *t = Some(received);
                            cur.download_size = Some(received);
                        }
                    });
                    let meta_c = meta.clone();
                    let updates_dir_c = updates_dir.clone();
                    let ver_c = ver.clone();
                    let nonce_c = nonce.clone();
                    let base_path_c = base_path.clone();
                    let staged =
                        run_off_engine(move || -> Result<StagedDirectUpdate, DownloadStageErr> {
                            let _base_cleanup = TempFileGuard::new(base_path_c.clone());
                            let mut check =
                                nsh_updater::Download::new(&delta.sha256, Some(delta.size));
                            check.update(&patch_bytes).map_err(|_| {
                                DownloadStageErr::Fatal(
                                    "i18n:updaterErrorVerificationFailed".to_string(),
                                )
                            })?;
                            check.finish().map_err(|_| {
                                DownloadStageErr::Fatal(
                                    "i18n:updaterErrorVerificationFailed".to_string(),
                                )
                            })?;
                            let base_bytes = std::fs::read(&base_path_c)
                                .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                            let out_guard = TempFileGuard::new(
                                updates_dir_c.join(format!("proxy-delta-{nonce_c}.tar")),
                            );
                            let out_file = std::fs::File::create(out_guard.path())
                                .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                            nsh_updater::delta::apply(
                                &base_bytes,
                                std::io::Cursor::new(&patch_bytes),
                                BufWriter::new(out_file),
                                &delta.result,
                            )
                            .map_err(|_| DownloadStageErr::DeltaFallback)?;
                            let inst = nsh_updater::install::Installation::current(
                                &meta_c.config.id,
                                &meta_c.raw_bytes,
                            )
                            .ok_or_else(|| {
                                DownloadStageErr::Fatal(
                                    "i18n:updaterErrorInstallNotFound".to_string(),
                                )
                            })?;
                            let staged = inst
                                .stage(out_guard.path())
                                .map_err(|e| DownloadStageErr::Fatal(e.to_string()))?;
                            Ok(StagedDirectUpdate {
                                version: ver_c,
                                staged,
                            })
                        })
                        .await;
                    match staged {
                        Some(Ok(staged_upd)) => return Ok(staged_upd),
                        Some(Err(DownloadStageErr::Fatal(err))) => return Err(err),
                        Some(Err(DownloadStageErr::DeltaFallback)) => {}
                        Some(Err(DownloadStageErr::Transport(_))) | None => {}
                    }
                } else {
                    let _ = run_off_engine(move || {
                        let _ = std::fs::remove_file(&base_path);
                    })
                    .await;
                }
            } else {
                let _ = run_off_engine(move || {
                    let _ = std::fs::remove_file(&base_path);
                })
                .await;
            }
        }

        // 2. Full signed archive through native OS HTTP stack.
        let sha256 = avail
            .sha256
            .clone()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| "i18n:updaterErrorVerificationFailed".to_string())?;
        let bytes = fetch_asset(avail.url.clone(), avail.size, timeout_msg).await?;
        let received = bytes.len() as u64;
        store.desktop_update_state.update(|st| {
            if let DesktopUpdateState::Downloading {
                info: cur,
                received: r,
                total: t,
            } = st
                && cur.version == ver
            {
                *r = received;
                *t = Some(received);
                cur.download_size = Some(received);
            }
        });
        let ext = if avail.url.ends_with(".zip") {
            "zip"
        } else {
            "tar.gz"
        };
        let expected_size = avail.size;
        run_off_engine(move || -> Result<StagedDirectUpdate, String> {
            let mut check = nsh_updater::Download::new(&sha256, expected_size);
            check
                .update(&bytes)
                .map_err(|_| "i18n:updaterErrorVerificationFailed".to_string())?;
            check
                .finish()
                .map_err(|_| "i18n:updaterErrorVerificationFailed".to_string())?;
            std::fs::create_dir_all(&updates_dir).map_err(|e| e.to_string())?;
            let full_guard =
                TempFileGuard::new(updates_dir.join(format!("proxy-archive-{nonce}.{ext}")));
            std::fs::write(full_guard.path(), &bytes).map_err(|e| e.to_string())?;
            let inst =
                nsh_updater::install::Installation::current(&meta.config.id, &meta.raw_bytes)
                    .ok_or_else(|| "i18n:updaterErrorInstallNotFound".to_string())?;
            let staged = inst.stage(full_guard.path()).map_err(|e| e.to_string())?;
            Ok(StagedDirectUpdate {
                version: ver,
                staged,
            })
        })
        .await
        .unwrap_or_else(|| Err("i18n:updaterErrorCancelled".to_string()))
    }

    /// Finishes any staged update off the Engine thread (flushing local cache first)
    /// and then exits the desktop app. Safe to call from `on_quit_request`,
    /// Windows/Linux last-window-closed handlers, or OS logout/shutdown hooks.
    pub(super) fn finish_staged_and_quit() {
        let mut slot = None;
        let mut already_quitting = false;
        global::<UpdaterRuntime>().update(|rt| {
            if rt.quit_in_progress {
                already_quitting = true;
                return;
            }
            slot = rt.staged_direct.take();
            if slot.is_some() {
                rt.quit_in_progress = true;
            }
        });
        if already_quitting {
            return;
        }
        let Some(arc) = slot else {
            nsh_core::element::desktop::quit();
            return;
        };
        spawn_updater_task(async move {
            crate::local_cache::flush_for_app_restart_async().await;
            nsh_core::restart::remember_program();
            let _ = blocking(move || {
                if let Ok(mut guard) = arc.lock()
                    && let Some(staged_upd) = guard.take()
                {
                    let _ = staged_upd.staged.finish();
                }
            })
            .await;
            nsh_core::element::desktop::quit();
        });
    }

    /// Registers a root-owned `on_quit_request` handler (including OS logout/shutdown
    /// requests via `QuitRequestOptions::default().system(true)`) so quit-time installation
    /// runs to completion off the Engine thread WITHOUT racing `on_app_quit`'s 200ms `QUIT_TIMEOUT`.
    /// Idempotent so calling it from root `OarChatRoot()` takes ownership on the root `Owner`
    /// while `wire()` skips duplicate registration.
    pub(super) fn register_direct_quit_request_hook() {
        let mut should_register = false;
        global::<UpdaterRuntime>().update(|rt| {
            if !rt.quit_hooks_registered {
                rt.quit_hooks_registered = true;
                should_register = true;
            }
        });
        if !should_register {
            return;
        }
        nsh_core::element::desktop::set_quit_request_options(
            nsh_core::desktop::QuitRequestOptions::default().system(true),
        );
        nsh_core::element::desktop::on_quit_request(finish_staged_and_quit);
    }

    /// Spawns `new_exe` after this process exits when an update changed the executable/bundle path
    /// (so `nsh_core::restart::remember_program()`'s cached old path is not re-launched).
    fn spawn_renamed_exe_after_exit(new_exe: &Path) -> std::io::Result<()> {
        use std::ffi::OsString;
        use std::process::{Command, Stdio};
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let pid = std::process::id();
        #[cfg(unix)]
        let mut cmd = {
            use std::os::unix::process::CommandExt as _;
            let target_args: Vec<OsString> = if cfg!(target_os = "macos")
                && let Some(bundle) = new_exe
                    .parent()
                    .filter(|p| p.file_name().is_some_and(|n| n == "MacOS"))
                    .and_then(Path::parent)
                    .filter(|p| p.file_name().is_some_and(|n| n == "Contents"))
                    .and_then(Path::parent)
                    .filter(|p| p.extension().is_some_and(|e| e == "app"))
            {
                let mut v: Vec<OsString> = vec![
                    "/usr/bin/open".into(),
                    "-n".into(),
                    bundle.as_os_str().to_owned(),
                ];
                if !args.is_empty() {
                    v.push("--args".into());
                    v.extend(args);
                }
                v
            } else {
                std::iter::once(new_exe.as_os_str().to_owned())
                    .chain(args)
                    .collect()
            };
            let script = "i=0; while kill -0 \"$0\" 2>/dev/null && [ $i -lt 100 ]; do sleep 0.1; i=$((i+1)); done; exec \"$@\"";
            let mut c = Command::new("/bin/sh");
            c.arg("-c")
                .arg(script)
                .arg(pid.to_string())
                .args(target_args)
                .process_group(0);
            c
        };
        #[cfg(not(unix))]
        let mut cmd = {
            let mut c = Command::new(new_exe);
            c.args(args)
                .env(nsh_core::restart::WAIT_FOR_ENV, pid.to_string());
            c
        };
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
    }

    pub(super) fn run_direct_verified_download(
        store: ClientStore,
        avail: nsh_updater::Available,
        meta: PackagedConfigMeta,
        info: DesktopUpdateInfo,
        allow_signed_custom_https: bool,
    ) {
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
        let ver = info.version.clone();
        let fallback_url = OFFICIAL_DOWNLOAD_URL.to_string();
        let base_dir = capture_updates_base_dir(false);
        batch(|| {
            store.desktop_update_sidebar_dismissed.set(false);
            store
                .desktop_update_state
                .set(DesktopUpdateState::Downloading {
                    info: info.clone(),
                    received: 0,
                    total: info.download_size,
                });
        });

        spawn_updater_task(async move {
            let updates_dir =
                match run_off_engine(move || resolve_private_updates_dir(base_dir)).await {
                    Some(Ok(dir)) => dir,
                    Some(Err(err)) => {
                        let msg = localize_updater_error(store, &err);
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(info),
                            message: msg,
                            fallback_url,
                        });
                        return;
                    }
                    None => {
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(info),
                            message: store.tr("updaterErrorCancelled"),
                            fallback_url,
                        });
                        return;
                    }
                };
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Option<u64>)>();
            let work_ver = ver.clone();
            let avail_stream = avail.clone();
            let meta_stream = meta.clone();
            let dir_stream = updates_dir.clone();
            let mut work = Box::pin(blocking(move || {
                download_and_stage_verified(
                    &avail_stream,
                    &meta_stream,
                    &dir_stream,
                    allow_signed_custom_https,
                    tx,
                )
            }));
            let mut rx_open = true;
            let stream_result = loop {
                tokio::select! {
                    biased;
                    res = &mut work => break res,
                    msg = rx.recv(), if rx_open => match msg {
                        Some((received, total)) => {
                            store.desktop_update_state.update(|st| {
                                if let DesktopUpdateState::Downloading {
                                    info: cur,
                                    received: r,
                                    total: t,
                                } = st
                                    && cur.version == work_ver
                                {
                                    *r = received;
                                    if let Some(tot) = total {
                                        *t = Some(tot);
                                        cur.download_size = Some(tot);
                                    }
                                }
                            });
                        }
                        None => {
                            rx_open = false;
                        }
                    }
                }
            };
            while let Ok((received, total)) = rx.try_recv() {
                store.desktop_update_state.update(|st| {
                    if let DesktopUpdateState::Downloading {
                        info: cur,
                        received: r,
                        total: t,
                    } = st
                        && cur.version == work_ver
                    {
                        *r = received;
                        if let Some(tot) = total {
                            *t = Some(tot);
                            cur.download_size = Some(tot);
                        }
                    }
                });
            }

            let final_result: Result<StagedDirectUpdate, String> = match stream_result {
                Ok(Ok(staged_upd)) => Ok(staged_upd),
                Ok(Err(DownloadStageErr::Transport(_))) => {
                    // Retry through native OS HTTP stack (macOS NSURLSession / Windows WinHTTP)
                    // so users behind GUI System Proxy (Clash/Surge/Corporate PAC) succeed seamlessly.
                    download_and_stage_via_native_fetch(
                        store,
                        avail,
                        meta,
                        updates_dir,
                        allow_signed_custom_https,
                    )
                    .await
                }
                Ok(Err(err)) => Err(err.into_message()),
                Err(err) => Err(err.to_string()),
            };

            match final_result {
                Ok(staged_upd) => {
                    let arc = Arc::new(std::sync::Mutex::new(Some(staged_upd)));
                    let mut prev_staged = None;
                    global::<UpdaterRuntime>().update(|rt| {
                        prev_staged = rt.staged_direct.replace(arc);
                    });
                    // Offload `Staged::drop` (`fs::remove_dir_all`) off the Engine/UI thread.
                    if let Some(prev) = prev_staged {
                        spawn_updater_task(async move {
                            let _ = blocking(move || drop(prev)).await;
                        });
                    }
                    let latest_info = store
                        .desktop_update_state
                        .get_untracked()
                        .info()
                        .filter(|i| i.version == ver)
                        .cloned()
                        .unwrap_or(info);
                    batch(|| {
                        store.desktop_update_sidebar_dismissed.set(false);
                        store
                            .desktop_update_state
                            .set(DesktopUpdateState::ReadyToRestart(latest_info));
                    });
                }
                Err(err) => {
                    let msg = localize_updater_error(store, &err);
                    let latest_info = store
                        .desktop_update_state
                        .get_untracked()
                        .info()
                        .cloned()
                        .unwrap_or(info);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(latest_info),
                        message: msg,
                        fallback_url,
                    });
                }
            }
        });
    }

    pub(super) fn run_prompt_download(
        store: ClientStore,
        prompt: UpdatePrompt,
        info: DesktopUpdateInfo,
    ) {
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
        let ver = info.version.clone();
        let fallback_url = OFFICIAL_DOWNLOAD_URL.to_string();
        batch(|| {
            store.desktop_update_sidebar_dismissed.set(false);
            store
                .desktop_update_state
                .set(DesktopUpdateState::Downloading {
                    info: info.clone(),
                    received: 0,
                    total: info.download_size,
                });
        });
        let dl_fut = prompt.download(move |received, total| {
            store.desktop_update_state.update(|st| {
                if let DesktopUpdateState::Downloading {
                    info: cur,
                    received: r,
                    total: t,
                } = st
                    && cur.version == ver
                {
                    *r = received;
                    if let Some(tot) = total {
                        *t = Some(tot);
                        cur.download_size = Some(tot);
                    }
                }
            });
        });
        let ver_done = info.version.clone();
        spawn_updater_task(async move {
            match dl_fut.await {
                Ok(()) => match prompt.install_on_quit().await {
                    Ok(()) => {
                        let latest_info = store
                            .desktop_update_state
                            .get_untracked()
                            .info()
                            .filter(|i| i.version == ver_done)
                            .cloned()
                            .unwrap_or(info);
                        batch(|| {
                            store.desktop_update_sidebar_dismissed.set(false);
                            store
                                .desktop_update_state
                                .set(DesktopUpdateState::ReadyToRestart(latest_info));
                        });
                    }
                    Err(err) => {
                        let latest_info = store
                            .desktop_update_state
                            .get_untracked()
                            .info()
                            .cloned()
                            .unwrap_or(info);
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(latest_info),
                            message: err,
                            fallback_url,
                        });
                    }
                },
                Err(err) => {
                    let latest_info = store
                        .desktop_update_state
                        .get_untracked()
                        .info()
                        .cloned()
                        .unwrap_or(info);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(latest_info),
                        message: err,
                        fallback_url,
                    });
                }
            }
        });
    }

    pub(super) struct UpdatePromptPayload<'a> {
        pub current_version: &'a str,
        pub version: &'a str,
        pub notes: Option<&'a str>,
        pub can_install: bool,
    }

    /// Core presenter callback invoked by `set_update_presenter`.
    /// Always returns `true` (consumed) — including for superseded/stale checks —
    /// so NSH 0.10.1 (`runtime/updater/prompt.rs`) NEVER falls back to opening its
    /// unlocalized default OS alert dialog (`ask_in_alert`) for an obsolete channel.
    pub(super) fn present_update_payload(
        store: ClientStore,
        payload: UpdatePromptPayload<'_>,
        raw_prompt: Option<&UpdatePrompt>,
    ) -> bool {
        let cur_state = store.desktop_update_state.get_untracked();
        let mut active_ctx = None;
        global::<UpdaterRuntime>().update(|rt| {
            active_ctx = rt.coordinator.on_presenter_called(&cur_state);
        });
        let Some((_seq, is_manual, check_channel)) = active_ctx else {
            // Superseded or stale check (e.g. channel switched or download started mid-flight):
            // return `true` (consumed without UI) so NSH never pops its fallback alert.
            return true;
        };
        let signed = runtime_signing_configured();
        let verified_installable = can_self_install_verified(payload.can_install, signed);
        let mut prefetched = None;
        global::<UpdaterRuntime>().update(|rt| {
            rt.prompt = if verified_installable {
                raw_prompt.cloned()
            } else {
                None
            };
            if rt
                .prefetched_meta
                .as_ref()
                .is_some_and(|m| m.version == payload.version)
            {
                prefetched = rt.prefetched_meta.take();
            }
        });
        let cur_ver = if payload.current_version.trim().is_empty() {
            store.desktop_app_version.get_untracked()
        } else {
            payload.current_version.to_string()
        };
        let (prefetched_notes, prefetched_delta, prefetched_size, prefetched_url) = match prefetched
        {
            Some(meta) => (
                meta.parsed_notes,
                meta.is_delta,
                meta.download_size,
                meta.url,
            ),
            None => (None, false, None, None),
        };
        let has_prefetched = prefetched_url.is_some() || prefetched_size.is_some();
        let blocked_reason = if verified_installable {
            InstallBlockedReason::None
        } else if !signed {
            InstallBlockedReason::UnsignedOrDev
        } else if is_macos_app_sandboxed() {
            InstallBlockedReason::AppSandboxed
        } else {
            std::env::current_exe()
                .ok()
                .and_then(|p| classify_exe_path_blocked(&p))
                .unwrap_or(InstallBlockedReason::PermissionDenied)
        };
        let info = DesktopUpdateInfo {
            version: payload.version.to_string(),
            current_version: cur_ver,
            notes: bound_release_notes(payload.notes.map(ToOwned::to_owned)),
            parsed_notes: prefetched_notes,
            url: prefetched_url
                .unwrap_or_else(|| direct_installer_fallback_url(payload.version, signed, None)),
            can_install: verified_installable,
            is_signed: signed,
            is_delta: prefetched_delta,
            download_size: prefetched_size,
            platform_label: desktop_platform_label(),
            blocked_reason,
        };
        if info.parsed_notes.is_none() && info.notes.is_some() {
            let ver = info.version.clone();
            let raw_notes = info.notes.clone();
            spawn_updater_task(async move {
                if let Some(parsed) = parse_notes_off_engine(raw_notes).await {
                    update_info_parsed_notes(store, ver, parsed);
                }
            });
        }
        if !has_prefetched {
            spawn_manifest_metadata_enrichment(store, info.version.clone(), check_channel, signed);
        }

        let skipped = store.desktop_update_skipped_version.get_untracked();
        if !is_manual && skipped.as_deref() == Some(info.version.as_str()) {
            store
                .desktop_update_state
                .set(DesktopUpdateState::Skipped(info));
            return true;
        }

        let auto_dl = store.desktop_update_auto_download.get_untracked();
        if auto_dl
            && verified_installable
            && let Some(prompt) = raw_prompt
        {
            run_prompt_download(store, prompt.clone(), info);
            if is_manual {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            }
        } else {
            batch(|| {
                store.desktop_update_sidebar_dismissed.set(false);
                store
                    .desktop_update_state
                    .set(DesktopUpdateState::Available(info));
                if is_manual {
                    store.overlay.set(Some(Ov::DesktopUpdateDialog));
                }
            });
        }
        true
    }

    pub(super) fn wire(store: ClientStore) {
        let already_wired = global::<UpdaterRuntime>().with_untracked(|rt| rt.wired);
        if already_wired {
            return;
        }
        global::<UpdaterRuntime>().update(|rt| rt.wired = true);
        register_direct_quit_request_hook();

        // 1. Install our Quiet Precision presenter so `prompt_for_update` never opens
        //    the unlocalized default Sparkle window or native English OS alerts.
        set_update_presenter(move |prompt: &UpdatePrompt| {
            present_update_payload(
                store,
                UpdatePromptPayload {
                    current_version: &prompt.current_version,
                    version: &prompt.version,
                    notes: prompt.notes.as_deref(),
                    can_install: prompt.can_install,
                },
                Some(prompt),
            )
        });

        // 2. Hydrate persisted preferences & packaged `nsh-updater.json` off the UI thread.
        let dir = data_dir();
        spawn_updater_task(async move {
            let loaded = run_off_engine(move || {
                oarchat_nshm::migrate_macos_sandbox_data_if_needed();
                let prefs = UpdaterPrefs::load_from(dir.as_deref());
                let packaged = read_packaged_config();
                (prefs, packaged)
            })
            .await;
            if let Some((prefs, packaged)) = loaded {
                batch(|| {
                    store.desktop_update_auto_download.set(prefs.auto_download);
                    store
                        .desktop_update_channel
                        .set(DesktopUpdateChannel::from_name(&prefs.channel));
                    store
                        .desktop_update_skipped_version
                        .set(prefs.skipped_version);
                });
                apply_packaged_config(store, packaged);
            }
        });

        // 3. Schedule silent startup check (+15s) and periodic 4h checks (never during screenshot runs).
        if std::env::var_os("OARCHAT_SCREENSHOT_SCENARIO").is_none() {
            spawn_updater_task(async move {
                timer(Duration::from_secs(STARTUP_QUIET_CHECK_DELAY_SECS)).await;
                check(store, false);
                loop {
                    timer(Duration::from_secs(PERIODIC_QUIET_CHECK_SECS)).await;
                    check(store, false);
                }
            });
        }
    }

    pub(super) fn on_channel_changed(channel: DesktopUpdateChannel) {
        global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_channel_changed(channel));
    }

    pub(super) fn check(store: ClientStore, manual: bool) {
        let ch = store.desktop_update_channel.get_untracked();
        check_on_channel(store, manual, ch);
    }

    fn check_on_channel(store: ClientStore, manual: bool, ch: DesktopUpdateChannel) {
        let cur_state = store.desktop_update_state.get_untracked();
        let mut decision = CheckDecision::Ignore;
        global::<UpdaterRuntime>().update(|rt| {
            decision = rt.coordinator.request_check(&cur_state, manual, ch);
        });

        match decision {
            CheckDecision::Ignore => {}
            CheckDecision::OpenDialogOnly => {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            }
            CheckDecision::MergedIntoInFlight { set_checking_state }
            | CheckDecision::QueuedBehindSuperseded { set_checking_state } => {
                if set_checking_state {
                    store.desktop_update_state.set(DesktopUpdateState::Checking);
                }
            }
            CheckDecision::StartNew { seq, channel } => {
                store.desktop_update_check_seq.set(seq);
                if manual {
                    store.desktop_update_state.set(DesktopUpdateState::Checking);
                }
                spawn_serialized_check(store, seq, channel);
            }
        }
    }

    async fn run_check_body(store: ClientStore, seq: u64, locale_tag: String) {
        // Ensure packaged `nsh-updater.json` (and its pinned `publicKey`) is loaded
        // before verifying the manifest or invoking NSH's native update prompt.
        ensure_packaged_config_loaded(store).await;

        let cur_state = store.desktop_update_state.get_untracked();
        let Some(active_channel) = global::<UpdaterRuntime>().with_untracked(|rt| {
            rt.coordinator
                .should_run_readonly_manifest_check(seq, &cur_state)
        }) else {
            return;
        };

        // 1. Fetch & cryptographically verify `latest.json` (+ `latest.json.sig` when
        //    `publicKey` is pinned) ONCE with a bounded timeout.
        //    - UpToDate: finishes in a single network pass (no redundant second fetch).
        //    - Error / Timeout: surfaces cleanly within `UPDATE_MANIFEST_FETCH_TIMEOUT_SECS`.
        //    - Available: stages signed delta/full packages directly via `nsh-updater`
        //      (never invokes NSH's built-in OS alert prompt).
        let cfg = effective_config_for_channel(store, active_channel);
        let current_version = cfg.version.clone();
        let signed_configured = runtime_signing_configured();
        let signed = cfg.public_key.is_some();
        let allow_signed_custom_https = signed && cfg.github.is_none() && cfg.url.is_some();
        let timeout_msg = store.tr("updaterErrorTimeout");
        let outcome = inspect_manifest_via_fetch(cfg, locale_tag.clone(), timeout_msg).await;

        let cur_state = store.desktop_update_state.get_untracked();
        let Some(is_manual) = global::<UpdaterRuntime>()
            .with_untracked(|rt| rt.coordinator.can_commit_manifest_result(seq, &cur_state))
        else {
            return;
        };

        match outcome {
            ManifestOutcome::UpToDate => {
                store
                    .desktop_update_last_checked_at
                    .set(Some(chrono::Utc::now()));
                if is_manual {
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::UpToDate {
                            current_version: current_version.clone(),
                        });
                    if matches!(store.overlay.get_untracked(), Some(Ov::DesktopUpdateDialog)) {
                        store.close_overlay();
                    }
                    if !is_on_settings_about(store) {
                        store.show_toast(
                            store.tr_args("updaterToastUpToDate", &[("version", &current_version)]),
                            OpsToastTone::Info,
                        );
                    }
                }
            }
            ManifestOutcome::Error(err) => {
                if is_manual {
                    let localized = localize_updater_error(store, &err);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: None,
                        message: localized.clone(),
                        fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                    });
                    if !is_on_settings_about(store) {
                        store.show_toast(
                            store.tr_args("updaterToastCheckFailed", &[("error", &localized)]),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
            ManifestOutcome::Available(avail) => {
                store
                    .desktop_update_last_checked_at
                    .set(Some(chrono::Utc::now()));
                let bounded_notes = bound_release_notes(avail.notes.clone());
                let parsed_notes = parse_notes_off_engine(bounded_notes.clone()).await;
                let is_delta = avail.delta.is_some();
                let download_size = avail.delta.as_ref().map(|d| d.size).or(avail.size);
                let packaged_clone =
                    global::<UpdaterRuntime>().with_untracked(|rt| rt.packaged.clone());
                let (local_can_install, blocked_reason) =
                    run_off_engine(move || detect_install_capability(packaged_clone.as_ref()))
                        .await
                        .unwrap_or((false, InstallBlockedReason::UnsignedOrDev));
                let verified_installable =
                    can_self_install_verified(local_can_install, signed_configured && signed);
                let safe_url =
                    direct_installer_fallback_url(&avail.version, signed, Some(&avail.url));
                let avail_clone = (*avail).clone();

                // Commit the verified `Available` result ONLY after verifying `seq` is still
                // active so a stale check can never overwrite `verified_available`.
                let cur_state_after = store.desktop_update_state.get_untracked();
                let still_manual = global::<UpdaterRuntime>().with_untracked(|rt| {
                    rt.coordinator
                        .can_commit_manifest_result(seq, &cur_state_after)
                });
                if let Some(is_manual_now) = still_manual {
                    global::<UpdaterRuntime>().update(|rt| {
                        rt.verified_available = verified_installable
                            .then_some((avail_clone.clone(), allow_signed_custom_https));
                    });
                    let info = DesktopUpdateInfo {
                        version: avail.version,
                        current_version,
                        notes: bounded_notes,
                        parsed_notes,
                        url: safe_url,
                        can_install: verified_installable,
                        is_signed: signed,
                        is_delta,
                        download_size,
                        platform_label: desktop_platform_label(),
                        blocked_reason,
                    };
                    let skipped = store.desktop_update_skipped_version.get_untracked();
                    if !is_manual_now && skipped.as_deref() == Some(info.version.as_str()) {
                        store
                            .desktop_update_state
                            .set(DesktopUpdateState::Skipped(info));
                    } else if verified_installable
                        && !is_manual_now
                        && store.desktop_update_auto_download.get_untracked()
                        && let Some(meta) =
                            global::<UpdaterRuntime>().with_untracked(|rt| rt.packaged.clone())
                    {
                        // Background silent auto-download via verified direct installer.
                        run_direct_verified_download(
                            store,
                            avail_clone,
                            meta,
                            info,
                            allow_signed_custom_https,
                        );
                    } else {
                        batch(|| {
                            store.desktop_update_sidebar_dismissed.set(false);
                            store
                                .desktop_update_state
                                .set(DesktopUpdateState::Available(info));
                            if is_manual_now {
                                store.overlay.set(Some(Ov::DesktopUpdateDialog));
                            }
                        });
                    }
                }
            }
        }
    }

    fn spawn_serialized_check(store: ClientStore, seq: u64, _channel: DesktopUpdateChannel) {
        let locale_tag = store.locale.get_untracked().code().to_string();
        spawn_updater_task(async move {
            run_check_body(store, seq, locale_tag).await;

            let mut finished = (false, None);
            global::<UpdaterRuntime>().update(|rt| {
                finished = rt.coordinator.finish_check(seq);
            });
            let (_was_superseded, next_pending) = finished;
            let cur_state = store.desktop_update_state.get_untracked();
            if let Some(pending) = next_pending
                && !is_download_or_install_active(&cur_state)
            {
                check_on_channel(store, pending.manual, pending.channel);
            } else if matches!(cur_state, DesktopUpdateState::Checking) {
                // Guarantee a completed check can never strand the UI in `Checking`.
                store.desktop_update_state.set(DesktopUpdateState::Idle);
            }
        });
    }

    pub(super) fn retry_failed(store: ClientStore) {
        let cur_state = store.desktop_update_state.get_untracked();
        if let DesktopUpdateState::Failed {
            info: Some(info), ..
        } = cur_state
            && info.is_signed
            && info.can_install
            && runtime_signing_configured()
        {
            let (prompt, verified_avail, packaged) =
                global::<UpdaterRuntime>().with_untracked(|rt| {
                    (
                        rt.prompt.clone(),
                        rt.verified_available.clone(),
                        rt.packaged.clone(),
                    )
                });
            if let Some(prompt) = prompt
                && can_self_install_verified(prompt.can_install, true)
                && prompt.version == info.version
            {
                run_prompt_download(store, prompt, info);
                return;
            }
            if let (Some((avail, allow_signed_custom_https)), Some(meta)) =
                (verified_avail, packaged)
                && avail.version == info.version
            {
                run_direct_verified_download(store, avail, meta, info, allow_signed_custom_https);
                return;
            }
        }
        check(store, true);
    }

    pub(super) fn start_download(store: ClientStore) {
        let cur_state = store.desktop_update_state.get_untracked();
        if is_download_or_install_active(&cur_state) {
            return;
        }
        let Some(info) = cur_state.info().cloned() else {
            check(store, true);
            return;
        };
        let signed = runtime_signing_configured();
        let (prompt, verified_avail, packaged) = global::<UpdaterRuntime>().with_untracked(|rt| {
            (
                rt.prompt.clone(),
                rt.verified_available.clone(),
                rt.packaged.clone(),
            )
        });
        if let Some(prompt) = prompt
            && info.is_signed
            && info.can_install
            && can_self_install_verified(prompt.can_install, signed)
            && prompt.version == info.version
        {
            global::<UpdaterRuntime>().update(|rt| rt.coordinator.on_download_started());
            run_prompt_download(store, prompt, info);
            return;
        }
        if let (Some((avail, allow_signed_custom_https)), Some(meta)) = (verified_avail, packaged)
            && info.is_signed
            && info.can_install
            && signed
            && avail.version == info.version
        {
            run_direct_verified_download(store, avail, meta, info, allow_signed_custom_https);
            return;
        }
        open_fallback_url(
            store,
            Some(&direct_installer_fallback_url(
                &info.version,
                signed && info.is_signed,
                Some(&info.url),
            )),
        );
    }

    pub(super) fn install_and_restart(store: ClientStore) {
        let cur_state = store.desktop_update_state.get_untracked();
        if matches!(cur_state, DesktopUpdateState::Installing(_)) {
            return;
        }
        let Some(info) = cur_state.info().cloned() else {
            return;
        };
        let signed = runtime_signing_configured();
        let (prompt, staged_slot) = global::<UpdaterRuntime>()
            .with_untracked(|rt| (rt.prompt.clone(), rt.staged_direct.clone()));
        if let Some(prompt) = prompt.filter(|p| {
            info.is_signed
                && info.can_install
                && can_self_install_verified(p.can_install, signed)
                && p.version == info.version
        }) {
            global::<UpdaterRuntime>().update(|rt| {
                rt.coordinator.on_download_started();
                rt.quit_in_progress = true;
            });
            let fallback_url = OFFICIAL_DOWNLOAD_URL.to_string();
            store
                .desktop_update_state
                .set(DesktopUpdateState::Installing(info.clone()));
            store.persist_boot_snapshot();
            spawn_updater_task(async move {
                crate::local_cache::flush_for_app_restart_async().await;
                if let Err(err) = prompt.install_and_restart().await {
                    global::<UpdaterRuntime>().update(|rt| rt.quit_in_progress = false);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(info),
                        message: err.clone(),
                        fallback_url,
                    });
                    store.show_toast(
                        store.tr_args("updaterToastInstallFailed", &[("error", &err)]),
                        OpsToastTone::Error,
                    );
                }
            });
            return;
        }

        if let Some(arc) = staged_slot
            && info.is_signed
            && info.can_install
            && signed
            && arc
                .lock()
                .ok()
                .is_some_and(|g| g.as_ref().is_some_and(|s| s.version == info.version))
        {
            // Immediately clear `staged_direct` AND mark `quit_in_progress = true` before
            // swapping on disk so concurrent `⌘Q`/`Ctrl+Q`/window-close/logout hooks never
            // kill the process mid-replacement or call `remember_program()` after deletion.
            global::<UpdaterRuntime>().update(|rt| {
                rt.coordinator.on_download_started();
                rt.staged_direct = None;
                rt.quit_in_progress = true;
            });
            let fallback_url = OFFICIAL_DOWNLOAD_URL.to_string();
            store
                .desktop_update_state
                .set(DesktopUpdateState::Installing(info.clone()));
            store.persist_boot_snapshot();
            spawn_updater_task(async move {
                crate::local_cache::flush_for_app_restart_async().await;
                // CRITICAL: Remember the user-facing bundle/executable path BEFORE `finish()`
                // swaps `Contents` / renames `.exe` to `.nsh-updater-old-*`, so `restart()`
                // launches the NEW binary rather than the moved/deleted old executable.
                let prev_exe = std::env::current_exe().ok();
                nsh_core::restart::remember_program();
                let finish_res = blocking(move || {
                    let mut guard = arc
                        .lock()
                        .map_err(|_| "i18n:updaterErrorStagedUnavailable".to_string())?;
                    let staged = guard
                        .take()
                        .ok_or_else(|| "i18n:updaterErrorStagedUnavailable".to_string())?;
                    staged.staged.finish().map_err(|e| e.to_string())
                })
                .await;
                match finish_res {
                    Ok(Ok(new_exe)) => {
                        let same_path = prev_exe.as_deref().is_some_and(|p| p == new_exe.as_path());
                        if same_path || spawn_renamed_exe_after_exit(&new_exe).is_err() {
                            nsh_core::element::desktop::restart();
                        } else {
                            nsh_core::element::desktop::quit();
                        }
                    }
                    Ok(Err(err)) => {
                        global::<UpdaterRuntime>().update(|rt| rt.quit_in_progress = false);
                        let msg = localize_updater_error(store, &err);
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(info),
                            message: msg.clone(),
                            fallback_url,
                        });
                        store.show_toast(
                            store.tr_args("updaterToastInstallFailed", &[("error", &msg)]),
                            OpsToastTone::Error,
                        );
                    }
                    Err(err) => {
                        global::<UpdaterRuntime>().update(|rt| rt.quit_in_progress = false);
                        let msg = err.to_string();
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: Some(info),
                            message: msg.clone(),
                            fallback_url,
                        });
                        store.show_toast(
                            store.tr_args("updaterToastInstallFailed", &[("error", &msg)]),
                            OpsToastTone::Error,
                        );
                    }
                }
            });
            return;
        }

        open_fallback_url(
            store,
            Some(&direct_installer_fallback_url(
                &info.version,
                signed && info.is_signed,
                Some(&info.url),
            )),
        );
    }

    pub(super) fn open_fallback_url(store: ClientStore, explicit: Option<&str>) {
        let signed = runtime_signing_configured();
        let url = safe_fallback_url(explicit, signed);
        let toast_key = if is_trusted_official_website_url(&url) {
            "updaterToastOpeningWebsite"
        } else {
            "updaterToastOpeningDownload"
        };
        store.show_toast(store.tr(toast_key), OpsToastTone::Info);
        spawn_updater_task(async move {
            let _ = open_url(url).await;
        });
    }

    #[cfg(test)]
    pub(super) fn test_prefs_roundtrip(dir: &Path) -> UpdaterPrefs {
        let prefs = UpdaterPrefs {
            auto_download: false,
            channel: "beta".to_string(),
            skipped_version: Some("1.1.0".to_string()),
        };
        prefs.save_to(Some(dir));
        UpdaterPrefs::load_from(Some(dir))
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod mobile_engine {
    use super::*;
    use nsh_core::platform::{HttpBody, HttpCache};
    use serde::{Deserialize, Serialize};
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    const MIN_VALID_APK_BYTES: u64 = 64 * 1024;
    const APK_ZIP_MAGIC: [u8; 4] = [b'P', b'K', 0x03, 0x04];
    const ZIP_EOCD_SIG: [u8; 4] = [b'P', b'K', 0x05, 0x06];

    #[derive(Debug, Clone, Default, Serialize, Deserialize)]
    struct MobileUpdaterPrefs {
        #[serde(default)]
        skipped_version: Option<String>,
    }

    #[derive(Debug, Clone)]
    struct VerifiedAndroidAsset {
        version: String,
        url: String,
        sha256: Option<String>,
        expected_size: Option<u64>,
    }

    #[derive(Default, Clone)]
    struct MobileUpdaterRuntime {
        wired: bool,
        checking: bool,
        manual_requested: bool,
        staged_apk_path: Option<(String, PathBuf)>,
        verified_android_asset: Option<VerifiedAndroidAsset>,
    }

    /// Resolves an Android platform entry from an Ed25519-signed manifest with
    /// NSH 0.11.0 ABI-aware precedence: `android-<arch>` (plus legacy `android-arm64`
    /// for `aarch64`), falling back to the universal `"android"` entry.
    pub(super) fn parse_android_platform_entry_for_arch(
        root: &serde_json::Value,
        base_url: &str,
        arch: &str,
    ) -> Option<(String, String, Option<u64>)> {
        let map = root.get("platforms")?.as_object()?;
        let arch_key = format!("android-{arch}");
        let mut keys: Vec<&str> = Vec::with_capacity(3);
        keys.push(&arch_key);
        if arch == "aarch64" {
            keys.push("android-arm64");
        }
        keys.push("android");
        let entry = keys.into_iter().find_map(|k| map.get(k))?;
        let raw_url = entry.get("url")?.as_str()?;
        let resolved = resolve_manifest_relative_url(base_url, raw_url)?;
        let sha256 = entry
            .get("sha256")
            .and_then(|s| s.as_str())
            .map(str::trim)
            .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(ToOwned::to_owned)?;
        let size = entry.get("size").and_then(|s| s.as_u64());
        Some((resolved, sha256, size))
    }

    static MOBILE_PREFS_IO_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static MOBILE_PREFS_TMP_COUNTER: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    static MOBILE_PREFS_WRITE_QUEUE: std::sync::Mutex<(
        Option<(PathBuf, MobileUpdaterPrefs)>,
        bool,
    )> = std::sync::Mutex::new((None, false));

    fn save_mobile_prefs_blocking(dir: &std::path::Path, prefs: &MobileUpdaterPrefs) {
        use std::io::Write as _;
        let _io = MOBILE_PREFS_IO_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let path = dir.join("updater_prefs.json");
        let seq = MOBILE_PREFS_TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!("updater_prefs.{}.{seq}.tmp", std::process::id()));
        let res = std::fs::create_dir_all(dir).and_then(|()| {
            let bytes = serde_json::to_vec(prefs).map_err(std::io::Error::other)?;
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            std::fs::rename(&tmp, &path)
        });
        if res.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    pub(super) fn persist_skipped_async(store: ClientStore) {
        let Some(dir) = data_dir() else { return };
        let prefs = MobileUpdaterPrefs {
            skipped_version: store.desktop_update_skipped_version.get_untracked(),
        };
        let should_spawn = {
            let mut q = MOBILE_PREFS_WRITE_QUEUE
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            q.0 = Some((dir, prefs));
            if q.1 {
                false
            } else {
                q.1 = true;
                true
            }
        };
        if should_spawn {
            crate::live_api::spawn_app(async move {
                let _ = blocking(move || {
                    loop {
                        let next = {
                            let mut q = MOBILE_PREFS_WRITE_QUEUE
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            match q.0.take() {
                                Some(item) => item,
                                None => {
                                    q.1 = false;
                                    return;
                                }
                            }
                        };
                        save_mobile_prefs_blocking(&next.0, &next.1);
                    }
                })
                .await;
            });
        }
    }

    pub(super) fn wire(store: ClientStore) {
        if !is_mobile_updater_active() {
            return;
        }
        let already = global::<MobileUpdaterRuntime>().with_untracked(|rt| rt.wired);
        if already {
            return;
        }
        global::<MobileUpdaterRuntime>().update(|rt| rt.wired = true);
        if let Some(dir) = data_dir() {
            crate::live_api::spawn_app(async move {
                let loaded = blocking(move || {
                    std::fs::read(dir.join("updater_prefs.json"))
                        .ok()
                        .and_then(|b| serde_json::from_slice::<MobileUpdaterPrefs>(&b).ok())
                })
                .await
                .ok()
                .flatten();
                if let Some(prefs) = loaded {
                    store
                        .desktop_update_skipped_version
                        .set(prefs.skipped_version);
                }
            });
        }
        if std::env::var_os("OARCHAT_SCREENSHOT_SCENARIO").is_none() {
            crate::live_api::spawn_app(async move {
                timer(Duration::from_secs(15)).await;
                check(store, false);
            });
        }
    }

    async fn fetch_mobile_trusted(
        method: &str,
        url: &str,
        user_agent: &str,
        timeout: Duration,
        max_bytes: usize,
        timeout_msg: &str,
    ) -> Result<nsh_core::prelude::HttpResponse, String> {
        if !is_trusted_github_asset_url(url) {
            return Err("i18n:updaterErrorInvalidUrl".to_string());
        }
        let mut headers = vec![
            ("User-Agent".to_string(), user_agent.to_string()),
            ("Accept-Encoding".to_string(), "identity".to_string()),
        ];
        if method.eq_ignore_ascii_case("GET") && max_bytes > 0 {
            headers.push(("Range".to_string(), format!("bytes=0-{max_bytes}")));
        }
        let mut cur_url = url.to_string();
        let mut final_resp = None;
        for _ in 0..=10 {
            let req = fetch(HttpRequest {
                method: method.to_string(),
                url: cur_url.clone(),
                headers: headers.clone(),
                body: HttpBody::Empty,
                follow_redirects: false,
                cache: HttpCache::NoStore,
            });
            let r = match with_timeout_shared(timeout, req).await {
                Ok(Ok(r)) => r,
                Ok(Err(e)) => return Err(e),
                Err(()) => return Err(timeout_msg.to_string()),
            };
            if matches!(r.status(), 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .head
                    .headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("location"))
                    .map(|(_, v)| v.trim().to_string())
                    .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                let next = resolve_updater_redirect_url(&cur_url, &loc)
                    .ok_or_else(|| "i18n:updaterErrorInvalidUrl".to_string())?;
                if !is_trusted_github_asset_url(&next) {
                    return Err("i18n:updaterErrorInvalidUrl".to_string());
                }
                cur_url = next;
                continue;
            }
            final_resp = Some(r);
            break;
        }
        let resp = final_resp.ok_or_else(|| "i18n:updaterErrorTooManyRedirects".to_string())?;
        if !resp.head.url.trim().is_empty() && !is_trusted_github_asset_url(&resp.head.url) {
            return Err("i18n:updaterErrorInvalidUrl".to_string());
        }
        let range_exceeds = resp
            .head
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-range"))
            .and_then(|(_, v)| {
                let (_, total) = v.rsplit_once('/')?;
                let total = total.trim();
                (total != "*").then(|| total.parse::<u64>().ok()).flatten()
            })
            .is_some_and(|total| total > max_bytes as u64);
        if range_exceeds || resp.body.len() > max_bytes {
            return Err("i18n:updaterErrorTooLarge".to_string());
        }
        Ok(resp)
    }

    pub(super) fn check(store: ClientStore, manual: bool) {
        let cur = store.desktop_update_state.get_untracked();
        if matches!(
            cur,
            DesktopUpdateState::Downloading { .. }
                | DesktopUpdateState::Installing(_)
                | DesktopUpdateState::ReadyToRestart(_)
        ) {
            if manual {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            }
            return;
        }
        let mut already_busy = false;
        global::<MobileUpdaterRuntime>().update(|rt| {
            if rt.checking {
                already_busy = true;
                if manual {
                    rt.manual_requested = true;
                }
            } else {
                rt.checking = true;
                rt.manual_requested = manual;
            }
        });
        if already_busy {
            if manual {
                store.desktop_update_state.set(DesktopUpdateState::Checking);
            }
            return;
        }
        if manual {
            store.desktop_update_state.set(DesktopUpdateState::Checking);
        }
        let cur_ver = store.desktop_app_version.get_untracked();
        let locale_code = store.locale.get_untracked().code().to_string();
        let timeout_msg = store.tr("updaterErrorTimeout");
        let is_android = is_android_updater_env();

        crate::live_api::spawn_app(async move {
            // On iOS, until an official App Store listing URL is configured at build time,
            // never surface external GitHub Releases update prompts (App Store policy compliance).
            if !is_android && configured_ios_app_store_url().is_none() {
                let mut effective_manual = manual;
                global::<MobileUpdaterRuntime>().update(|rt| {
                    effective_manual = effective_manual || rt.manual_requested;
                    rt.checking = false;
                    rt.manual_requested = false;
                });
                let cur_now = store.desktop_update_state.get_untracked();
                if matches!(
                    cur_now,
                    DesktopUpdateState::Downloading { .. }
                        | DesktopUpdateState::Installing(_)
                        | DesktopUpdateState::ReadyToRestart(_)
                ) {
                    return;
                }
                if effective_manual {
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::UpToDate {
                            current_version: cur_ver.clone(),
                        });
                    if matches!(store.overlay.get_untracked(), Some(Ov::DesktopUpdateDialog)) {
                        store.close_overlay();
                    }
                    store.show_toast(
                        store.tr("updaterErrorIosAppStorePending"),
                        OpsToastTone::Info,
                    );
                }
                return;
            }

            let manifest_timeout = Duration::from_secs(UPDATE_MANIFEST_FETCH_TIMEOUT_SECS);
            let res: Result<Option<(DesktopUpdateInfo, Option<VerifiedAndroidAsset>)>, String> =
                async {
                    let resp = fetch_mobile_trusted(
                        "GET",
                        GITHUB_LATEST_MANIFEST_URL,
                        "OarChat-Mobile",
                        manifest_timeout,
                        1024 * 1024,
                        &timeout_msg,
                    )
                    .await?;
                    if resp.status() == 404 {
                        return Ok(None);
                    }
                    if !(200..300).contains(&resp.status()) {
                        return Err(format!("HTTP {}", resp.status()));
                    }
                    // Cryptographically verify Ed25519 signature against the pinned official release key.
                    let sig_resp = fetch_mobile_trusted(
                        "GET",
                        GITHUB_LATEST_SIGNATURE_URL,
                        "OarChat-Mobile",
                        manifest_timeout,
                        16 * 1024,
                        &timeout_msg,
                    )
                    .await?;
                    if !(200..300).contains(&sig_resp.status()) {
                        return Err(format!("HTTP {}", sig_resp.status()));
                    }
                    let manifest_bytes = resp.body;
                    let sig_bytes = sig_resp.body;
                    let verify_bytes = manifest_bytes.clone();
                    let sig_ok = blocking(move || {
                        nsh_updater::verify(OFFICIAL_UPDATER_PUBLIC_KEY, &verify_bytes, &sig_bytes)
                            .map_err(|_| "i18n:updaterErrorVerificationFailed".to_string())
                    })
                    .await
                    .map_err(|_| "i18n:updaterErrorCancelled".to_string())?;
                    verify_ok(sig_ok)?;

                    let val: serde_json::Value =
                        serde_json::from_slice(&manifest_bytes).map_err(|e| e.to_string())?;
                    let next_ver = val
                        .get("version")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or_default()
                        .to_string();
                    if !is_valid_semver(&next_ver) || !is_semver_newer(&next_ver, &cur_ver) {
                        return Ok(None);
                    }

                    // Fail-closed: Android updates MUST carry a manifest-verified SHA-256
                    // either embedded in `latest.json` or in the sibling Ed25519-signed
                    // `android-latest.json` + `android-latest.json.sig` published by
                    // `release-android.yml`. Never downgrade to an unverified APK URL.
                    let parse_android_platform_entry =
                        |root: &serde_json::Value, base_url: &str| {
                            parse_android_platform_entry_for_arch(
                                root,
                                base_url,
                                std::env::consts::ARCH,
                            )
                        };
                    let mut signed_android_entry =
                        parse_android_platform_entry(&val, GITHUB_LATEST_MANIFEST_URL);

                    if is_android && signed_android_entry.is_none() {
                        let clean_next = next_ver
                            .trim()
                            .strip_prefix('v')
                            .unwrap_or(next_ver.trim());
                        if clean_next.contains('+') {
                            return Ok(None);
                        }
                        let android_manifest_url = format!(
                            "https://github.com/{GITHUB_REPO}/releases/download/v{clean_next}/android-latest.json"
                        );
                        let android_sig_url = format!("{android_manifest_url}.sig");
                        let am_resp = fetch_mobile_trusted(
                            "GET",
                            &android_manifest_url,
                            "OarChat-Android",
                            manifest_timeout,
                            256 * 1024,
                            &timeout_msg,
                        )
                        .await?;
                        if am_resp.status() == 404 {
                            // Android APK + signed manifest have not finished publishing for this release yet.
                            return Ok(None);
                        }
                        if !(200..300).contains(&am_resp.status()) {
                            return Err(format!("HTTP {}", am_resp.status()));
                        }
                        let asig_resp = fetch_mobile_trusted(
                            "GET",
                            &android_sig_url,
                            "OarChat-Android",
                            manifest_timeout,
                            16 * 1024,
                            &timeout_msg,
                        )
                        .await?;
                        if asig_resp.status() == 404 {
                            return Ok(None);
                        }
                        if !(200..300).contains(&asig_resp.status()) {
                            return Err(format!("HTTP {}", asig_resp.status()));
                        }
                        let am_bytes = am_resp.body;
                        let asig_bytes = asig_resp.body;
                        let am_verify = am_bytes.clone();
                        let am_sig_ok = blocking(move || {
                            nsh_updater::verify(
                                OFFICIAL_UPDATER_PUBLIC_KEY,
                                &am_verify,
                                &asig_bytes,
                            )
                            .map_err(|_| "i18n:updaterErrorVerificationFailed".to_string())
                        })
                        .await
                        .map_err(|_| "i18n:updaterErrorCancelled".to_string())?;
                        verify_ok(am_sig_ok)?;
                        let am_val: serde_json::Value = serde_json::from_slice(&am_bytes)
                            .map_err(|_| "i18n:updaterErrorVerificationFailed".to_string())?;
                        let am_ver = am_val
                            .get("version")
                            .and_then(|v| v.as_str())
                            .map(|s| {
                                let s = s.trim();
                                s.strip_prefix('v').unwrap_or(s)
                            });
                        if am_ver != Some(clean_next) {
                            return Err("i18n:updaterErrorVerificationFailed".to_string());
                        }
                        signed_android_entry = Some(
                            parse_android_platform_entry(&am_val, &android_manifest_url)
                                .ok_or_else(|| "i18n:updaterErrorVerificationFailed".to_string())?,
                        );
                    }

                    let mut download_size = signed_android_entry.as_ref().and_then(|(_, _, sz)| *sz);
                    let mut android_asset = None;
                    let mut asset_is_signed = false;
                    if is_android {
                        let Some((apk_url, apk_sha256, _)) = signed_android_entry else {
                            return Ok(None);
                        };
                        asset_is_signed = true;
                        if let Ok(head_resp) = fetch_mobile_trusted(
                            "HEAD",
                            &apk_url,
                            "OarChat-Android",
                            Duration::from_secs(UPDATE_HEAD_FETCH_TIMEOUT_SECS),
                            64 * 1024,
                            &timeout_msg,
                        )
                        .await
                        {
                            if head_resp.status() == 404 {
                                return Ok(None);
                            }
                            if (200..300).contains(&head_resp.status()) && download_size.is_none() {
                                download_size = head_resp
                                    .head
                                    .headers
                                    .iter()
                                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                    .and_then(|(_, v)| v.trim().parse::<u64>().ok())
                                    .filter(|&sz| {
                                        (MIN_VALID_APK_BYTES..=MAX_ANDROID_APK_BYTES).contains(&sz)
                                    });
                            }
                        }
                        android_asset = Some(VerifiedAndroidAsset {
                            version: next_ver.clone(),
                            url: apk_url,
                            sha256: Some(apk_sha256),
                            expected_size: download_size,
                        });
                    }

                    // Prefer localized release notes verified against manifest SHA-256 via `nsh_updater::open_notes`.
                    let mut notes = val
                        .get("notes")
                        .and_then(|v| v.as_str())
                        .map(ToOwned::to_owned);
                    if let Some(loc_val) = val.get("localizedNotes")
                        && let Ok(mut loc_map) = serde_json::from_value::<
                            BTreeMap<String, nsh_updater::NotesFile>,
                        >(loc_val.clone())
                    {
                        for file in loc_map.values_mut() {
                            if let Some(resolved) =
                                resolve_manifest_relative_url(GITHUB_LATEST_MANIFEST_URL, &file.url)
                            {
                                file.url = resolved;
                            } else {
                                file.url.clear();
                            }
                        }
                        if let Some(notes_file) =
                            nsh_updater::notes_for(&loc_map, &locale_code).cloned()
                            && is_trusted_github_release_url(&notes_file.url)
                            && let Ok(nresp) = fetch_mobile_trusted(
                                "GET",
                                &notes_file.url,
                                "OarChat-Mobile",
                                Duration::from_secs(UPDATE_NOTES_FETCH_TIMEOUT_SECS),
                                MAX_NOTES_BYTES,
                                &timeout_msg,
                            )
                            .await
                            && (200..300).contains(&nresp.status())
                            && let Ok(Ok(verified_txt)) = blocking(move || {
                                nsh_updater::open_notes(&notes_file, nresp.body)
                                    .map_err(|e| e.to_string())
                            })
                            .await
                            && !verified_txt.trim().is_empty()
                        {
                            notes = Some(verified_txt);
                        }
                    }
                    let notes = bound_release_notes(notes);
                    let parsed_notes = match notes
                        .clone()
                        .filter(|n| !n.trim().is_empty() && n.len() <= MAX_NOTES_BYTES)
                    {
                        Some(raw) => blocking(move || Arc::new(oarchat_markdown::parse_message(&raw)))
                            .await
                            .ok(),
                        None => None,
                    };
                    let (url, can_install, blocked_reason, platform_label) = if is_android {
                        let Some(asset) = android_asset.as_ref() else {
                            return Ok(None);
                        };
                        let verified = asset_is_signed && asset.sha256.is_some();
                        (
                            asset.url.clone(),
                            verified,
                            if verified {
                                InstallBlockedReason::None
                            } else {
                                InstallBlockedReason::UnsignedOrDev
                            },
                            "Android".to_string(),
                        )
                    } else {
                        let Some(app_store_url) = configured_ios_app_store_url() else {
                            return Ok(None);
                        };
                        (
                            app_store_url.to_string(),
                            false,
                            InstallBlockedReason::MobileAppStore,
                            "iOS".to_string(),
                        )
                    };
                    Ok(Some((
                        DesktopUpdateInfo {
                            version: next_ver,
                            current_version: cur_ver.clone(),
                            notes,
                            parsed_notes,
                            url,
                            can_install,
                            is_signed: asset_is_signed,
                            is_delta: false,
                            download_size,
                            platform_label,
                            blocked_reason,
                        },
                        android_asset,
                    )))
                }
                .await;

            let mut effective_manual = manual;
            global::<MobileUpdaterRuntime>().update(|rt| {
                effective_manual = effective_manual || rt.manual_requested;
                rt.checking = false;
                rt.manual_requested = false;
            });
            // Never overwrite an active download, staged ReadyToRestart, or Installing state
            // that started while this check's `.await`s were in flight.
            let cur_now = store.desktop_update_state.get_untracked();
            if matches!(
                cur_now,
                DesktopUpdateState::Downloading { .. }
                    | DesktopUpdateState::Installing(_)
                    | DesktopUpdateState::ReadyToRestart(_)
            ) {
                if effective_manual {
                    store.overlay.set(Some(Ov::DesktopUpdateDialog));
                }
                return;
            }
            match res {
                Ok(Some((info, android_asset))) => {
                    if let Some(asset) = android_asset {
                        global::<MobileUpdaterRuntime>().update(|rt| {
                            rt.verified_android_asset = Some(asset);
                        });
                    }
                    store
                        .desktop_update_last_checked_at
                        .set(Some(chrono::Utc::now()));
                    let skipped = store.desktop_update_skipped_version.get_untracked();
                    if !effective_manual && skipped.as_deref() == Some(info.version.as_str()) {
                        store
                            .desktop_update_state
                            .set(DesktopUpdateState::Skipped(info));
                    } else {
                        batch(|| {
                            store
                                .desktop_update_state
                                .set(DesktopUpdateState::Available(info));
                            if effective_manual {
                                store.overlay.set(Some(Ov::DesktopUpdateDialog));
                            }
                        });
                    }
                }
                Ok(None) => {
                    store
                        .desktop_update_last_checked_at
                        .set(Some(chrono::Utc::now()));
                    if effective_manual {
                        store
                            .desktop_update_state
                            .set(DesktopUpdateState::UpToDate {
                                current_version: cur_ver.clone(),
                            });
                        if matches!(store.overlay.get_untracked(), Some(Ov::DesktopUpdateDialog)) {
                            store.close_overlay();
                        }
                        store.show_toast(
                            store.tr_args("updaterToastUpToDate", &[("version", &cur_ver)]),
                            OpsToastTone::Info,
                        );
                    }
                }
                Err(err) => {
                    if effective_manual {
                        let localized = localize_updater_error(store, &err);
                        store.desktop_update_state.set(DesktopUpdateState::Failed {
                            info: None,
                            message: localized.clone(),
                            fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                        });
                        store.show_toast(
                            store.tr_args("updaterToastCheckFailed", &[("error", &localized)]),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        });
    }

    fn verify_ok(res: Result<(), String>) -> Result<(), String> {
        res
    }

    enum ApkStreamErr {
        Transport,
        Fatal(String),
    }

    pub(super) fn validate_apk_header_and_size(path: &std::path::Path) -> Result<u64, String> {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
        let len = meta.len();
        if len < MIN_VALID_APK_BYTES {
            return Err("i18n:updaterErrorIncompleteDownload".to_string());
        }
        if len > MAX_ANDROID_APK_BYTES {
            return Err("i18n:updaterErrorTooLarge".to_string());
        }
        let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut magic = [0u8; 4];
        f.read_exact(&mut magic).map_err(|e| e.to_string())?;
        if magic != APK_ZIP_MAGIC {
            return Err("i18n:updaterErrorVerificationFailed".to_string());
        }
        // Verify ZIP End-of-Central-Directory signature (`PK\x05\x06`) near EOF so truncated
        // downloads (even > 64 KiB without Content-Length) are rejected before launching installer.
        let tail_len = len.min(65_557) as usize;
        f.seek(SeekFrom::End(-(tail_len as i64)))
            .map_err(|e| e.to_string())?;
        let mut tail = vec![0u8; tail_len];
        f.read_exact(&mut tail).map_err(|e| e.to_string())?;
        let has_eocd = tail.windows(4).rev().any(|w| w == ZIP_EOCD_SIG);
        if !has_eocd {
            return Err("i18n:updaterErrorIncompleteDownload".to_string());
        }
        Ok(len)
    }

    fn stream_apk_file(
        url: &str,
        dest: &std::path::Path,
        expected_sha256: Option<&str>,
        expected_size: Option<u64>,
        progress_tx: tokio::sync::mpsc::UnboundedSender<(u64, Option<u64>)>,
    ) -> Result<(), ApkStreamErr> {
        use std::io::{Read as _, Write as _};
        if !is_trusted_github_asset_url(url) {
            return Err(ApkStreamErr::Fatal(
                "i18n:updaterErrorInvalidUrl".to_string(),
            ));
        }
        if expected_size.is_some_and(|sz| sz > MAX_ANDROID_APK_BYTES) {
            return Err(ApkStreamErr::Fatal("i18n:updaterErrorTooLarge".to_string()));
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .proxy(ureq::Proxy::try_from_env())
            .timeout_resolve(Some(Duration::from_secs(12)))
            .timeout_connect(Some(Duration::from_secs(18)))
            .timeout_send_request(Some(Duration::from_secs(18)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();
        let mut cur_url = url.to_string();
        let mut resp = None;
        for _ in 0..=10 {
            let r = agent
                .get(&cur_url)
                .header("User-Agent", "OarChat-Android")
                .header("Accept-Encoding", "identity")
                .call()
                .map_err(|_| ApkStreamErr::Transport)?;
            let st = r.status().as_u16();
            if matches!(st, 301 | 302 | 303 | 307 | 308) {
                let loc = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                    .ok_or_else(|| {
                        ApkStreamErr::Fatal("i18n:updaterErrorInvalidUrl".to_string())
                    })?;
                let next = resolve_updater_redirect_url(&cur_url, &loc).ok_or_else(|| {
                    ApkStreamErr::Fatal("i18n:updaterErrorInvalidUrl".to_string())
                })?;
                if !is_trusted_github_asset_url(&next) {
                    return Err(ApkStreamErr::Fatal(
                        "i18n:updaterErrorInvalidUrl".to_string(),
                    ));
                }
                cur_url = next;
                continue;
            }
            if st >= 500 || st == 408 || st == 429 {
                return Err(ApkStreamErr::Transport);
            }
            if !(200..300).contains(&st) {
                return Err(ApkStreamErr::Fatal(format!("HTTP {st}")));
            }
            resp = Some(r);
            break;
        }
        let resp = resp
            .ok_or_else(|| ApkStreamErr::Fatal("i18n:updaterErrorTooManyRedirects".to_string()))?;
        let header_total = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());
        let total = header_total.or(expected_size);
        let max_bytes = expected_size
            .map(|sz| sz.min(MAX_ANDROID_APK_BYTES))
            .unwrap_or(MAX_ANDROID_APK_BYTES);
        if total.is_some_and(|t| t > max_bytes) {
            return Err(ApkStreamErr::Fatal("i18n:updaterErrorTooLarge".to_string()));
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| ApkStreamErr::Fatal(e.to_string()))?;
        }
        let tmp_path = dest.with_extension(format!("apk.part.{}", uuid::Uuid::new_v4().simple()));
        let mut guard = TempFileGuard::new(tmp_path);
        let mut file =
            std::fs::File::create(guard.path()).map_err(|e| ApkStreamErr::Fatal(e.to_string()))?;
        let mut reader = resp.into_body().into_reader();
        let mut check = expected_sha256.map(|sha| nsh_updater::Download::new(sha, expected_size));
        let mut buf = [0u8; 32 * 1024];
        let mut received: u64 = 0;
        let mut last_emit: u64 = 0;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    received = received.saturating_add(n as u64);
                    if received > max_bytes {
                        drop(file);
                        return Err(ApkStreamErr::Fatal("i18n:updaterErrorTooLarge".to_string()));
                    }
                    if let Some(ref mut verifier) = check
                        && verifier.update(&buf[..n]).is_err()
                    {
                        drop(file);
                        return Err(ApkStreamErr::Fatal(
                            "i18n:updaterErrorVerificationFailed".to_string(),
                        ));
                    }
                    file.write_all(&buf[..n])
                        .map_err(|e| ApkStreamErr::Fatal(e.to_string()))?;
                    if received.saturating_sub(last_emit) >= 64 * 1024
                        || total.is_some_and(|tot| received >= tot)
                    {
                        last_emit = received;
                        let _ = progress_tx.send((received, total));
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    drop(file);
                    return Err(ApkStreamErr::Transport);
                }
            }
        }
        if header_total.is_some_and(|cl| received != cl) {
            drop(file);
            return Err(ApkStreamErr::Transport);
        }
        file.sync_all()
            .map_err(|e| ApkStreamErr::Fatal(e.to_string()))?;
        drop(file);
        if let Some(verifier) = check
            && verifier.finish().is_err()
        {
            return Err(ApkStreamErr::Fatal(
                "i18n:updaterErrorVerificationFailed".to_string(),
            ));
        }
        if let Err(err) = validate_apk_header_and_size(guard.path()) {
            return Err(ApkStreamErr::Fatal(err));
        }
        std::fs::rename(guard.path(), dest).map_err(|e| ApkStreamErr::Fatal(e.to_string()))?;
        guard.disarm();
        prune_stale_android_apks(dest);
        let _ = progress_tx.send((received, total.or(Some(received))));
        Ok(())
    }

    /// Removes older cached `OarChat-v*-android.apk` installers in `updates/` so prior
    /// releases do not accumulate in Android `cache_dir`.
    fn prune_stale_android_apks(keep: &std::path::Path) {
        let Some(dir) = keep.parent() else { return };
        let keep_name = keep.file_name();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if Some(name.as_os_str()) == keep_name {
                continue;
            }
            let s = name.to_string_lossy();
            if s.starts_with("OarChat-v") && s.ends_with("-android.apk") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    pub(super) fn retry_failed(store: ClientStore) {
        let cur = store.desktop_update_state.get_untracked();
        if let DesktopUpdateState::Failed {
            info: Some(info), ..
        } = cur
            && is_android_updater_env()
            && info.is_signed
            && info.can_install
            && global::<MobileUpdaterRuntime>().with_untracked(|rt| {
                rt.verified_android_asset
                    .as_ref()
                    .is_some_and(|a| a.version == info.version && a.sha256.is_some())
            })
        {
            start_download(store);
            return;
        }
        check(store, true);
    }

    pub(super) fn start_download(store: ClientStore) {
        let cur = store.desktop_update_state.get_untracked();
        if matches!(
            cur,
            DesktopUpdateState::Downloading { .. } | DesktopUpdateState::Installing(_)
        ) {
            return;
        }
        let Some(info) = cur.info().cloned() else {
            check(store, true);
            return;
        };
        if !is_android_updater_env() || !info.can_install {
            if !is_android_updater_env()
                || info.blocked_reason == InstallBlockedReason::MobileAppStore
            {
                if let Some(store_url) = configured_ios_app_store_url() {
                    store.show_toast(store.tr("updaterToastOpeningAppStore"), OpsToastTone::Info);
                    let target = store_url.to_string();
                    crate::live_api::spawn_app(async move {
                        let _ = open_url(target).await;
                    });
                } else {
                    store.show_toast(
                        store.tr("updaterErrorIosAppStorePending"),
                        OpsToastTone::Info,
                    );
                }
                return;
            }
            let url = if matches!(
                info.blocked_reason,
                InstallBlockedReason::UnsignedOrDev | InstallBlockedReason::None
            ) {
                OFFICIAL_DOWNLOAD_URL.to_string()
            } else if is_trusted_official_website_url(&info.url)
                || is_trusted_github_release_url(&info.url)
            {
                info.url
            } else {
                OFFICIAL_DOWNLOAD_URL.to_string()
            };
            let toast_key = if is_trusted_official_website_url(&url) {
                "updaterToastOpeningWebsite"
            } else {
                "updaterToastOpeningDownload"
            };
            store.show_toast(store.tr(toast_key), OpsToastTone::Info);
            crate::live_api::spawn_app(async move {
                let _ = open_url(url).await;
            });
            return;
        }
        let ver = info.version.clone();
        let raw_trimmed = ver.trim();
        let clean_ver = raw_trimmed
            .strip_prefix('v')
            .unwrap_or(raw_trimmed)
            .to_string();
        if clean_ver.contains('+') || !is_valid_semver(&clean_ver) {
            store.desktop_update_state.set(DesktopUpdateState::Failed {
                info: Some(info),
                message: store.tr("updaterErrorInvalidUrl"),
                fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
            });
            return;
        }
        let verified_asset = global::<MobileUpdaterRuntime>()
            .with_untracked(|rt| rt.verified_android_asset.clone())
            .filter(|a| a.version == ver);
        // Fail-closed: never download or install an Android APK without an Ed25519-signed
        // manifest-verified SHA-256 digest.
        let Some(expected_sha256) = info
            .is_signed
            .then(|| verified_asset.as_ref().and_then(|a| a.sha256.clone()))
            .flatten()
        else {
            store.desktop_update_state.set(DesktopUpdateState::Failed {
                info: Some(info),
                message: store.tr("updaterErrorVerificationFailed"),
                fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
            });
            return;
        };
        let apk_url = match verified_asset.as_ref().map(|a| a.url.clone()) {
            Some(u)
                if u.to_ascii_lowercase().ends_with(".apk") && is_trusted_github_asset_url(&u) =>
            {
                u
            }
            _ => {
                store.desktop_update_state.set(DesktopUpdateState::Failed {
                    info: Some(info),
                    message: store.tr("updaterErrorInvalidUrl"),
                    fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                });
                return;
            }
        };
        let expected_sha256 = Some(expected_sha256);
        let expected_size = verified_asset
            .as_ref()
            .and_then(|a| a.expected_size)
            .or(info.download_size);
        let timeout_msg = store.tr("updaterErrorTimeout");
        let base_dir = capture_updates_base_dir(true);
        store
            .desktop_update_state
            .set(DesktopUpdateState::Downloading {
                info: info.clone(),
                received: 0,
                total: info.download_size,
            });
        crate::live_api::spawn_app(async move {
            let apk_path = match blocking(move || resolve_private_updates_dir(base_dir)).await {
                Ok(Ok(dir)) => dir.join(format!("OarChat-v{clean_ver}-android.apk")),
                Ok(Err(err)) => {
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(info),
                        message: localize_updater_error(store, &err),
                        fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                    });
                    return;
                }
                Err(_) => {
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(info),
                        message: store.tr("updaterErrorCancelled"),
                        fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                    });
                    return;
                }
            };
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(u64, Option<u64>)>();
            let path_bg = apk_path.clone();
            let url_bg = apk_url.clone();
            let sha_bg = expected_sha256.clone();
            let mut work = Box::pin(blocking(move || {
                stream_apk_file(&url_bg, &path_bg, sha_bg.as_deref(), expected_size, tx)
            }));
            let mut rx_open = true;
            let stream_res = loop {
                tokio::select! {
                    biased;
                    r = &mut work => break r,
                    msg = rx.recv(), if rx_open => match msg {
                        Some((received, total)) => {
                            store.desktop_update_state.update(|st| {
                                if let DesktopUpdateState::Downloading {
                                    info: cur,
                                    received: r,
                                    total: t,
                                } = st
                                    && cur.version == ver
                                {
                                    *r = received;
                                    if let Some(tot) = total {
                                        *t = Some(tot);
                                        cur.download_size = Some(tot);
                                    }
                                }
                            });
                        }
                        None => {
                            rx_open = false;
                        }
                    }
                }
            };
            while let Ok((received, total)) = rx.try_recv() {
                store.desktop_update_state.update(|st| {
                    if let DesktopUpdateState::Downloading {
                        info: cur,
                        received: r,
                        total: t,
                    } = st
                        && cur.version == ver
                    {
                        *r = received;
                        if let Some(tot) = total {
                            *t = Some(tot);
                            cur.download_size = Some(tot);
                        }
                    }
                });
            }
            let final_res: Result<(), String> = match stream_res {
                Ok(Ok(())) => Ok(()),
                Ok(Err(ApkStreamErr::Transport)) => {
                    // System-proxy fallback via Android's native HTTP stack (bounded by timeout & size cap).
                    match fetch_mobile_trusted(
                        "GET",
                        &apk_url,
                        "OarChat-Android",
                        Duration::from_secs(UPDATE_DOWNLOAD_FALLBACK_TIMEOUT_SECS),
                        MAX_ANDROID_APK_BYTES as usize,
                        &timeout_msg,
                    )
                    .await
                    {
                        Ok(resp) if (200..300).contains(&resp.status()) => {
                            let header_cl = resp
                                .head
                                .headers
                                .iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                                .and_then(|(_, v)| v.trim().parse::<u64>().ok());
                            let bytes = resp.body;
                            let total = bytes.len() as u64;
                            if header_cl.is_some_and(|cl| cl != total) {
                                Err("i18n:updaterErrorIncompleteDownload".to_string())
                            } else {
                                let path_c = apk_path.clone();
                                let sha_c = expected_sha256.clone();
                                let wrote = blocking(move || -> Result<(), String> {
                                    if let Some(ref sha) = sha_c {
                                        let mut verifier =
                                            nsh_updater::Download::new(sha, expected_size);
                                        verifier.update(&bytes).map_err(|_| {
                                            "i18n:updaterErrorVerificationFailed".to_string()
                                        })?;
                                        verifier.finish().map_err(|_| {
                                            "i18n:updaterErrorVerificationFailed".to_string()
                                        })?;
                                    }
                                    if let Some(parent) = path_c.parent() {
                                        std::fs::create_dir_all(parent)
                                            .map_err(|e| e.to_string())?;
                                    }
                                    let tmp = path_c.with_extension(format!(
                                        "apk.part.{}",
                                        uuid::Uuid::new_v4().simple()
                                    ));
                                    let mut guard = TempFileGuard::new(tmp);
                                    {
                                        use std::io::Write as _;
                                        let mut f = std::fs::File::create(guard.path())
                                            .map_err(|e| e.to_string())?;
                                        f.write_all(&bytes).map_err(|e| e.to_string())?;
                                        f.sync_all().map_err(|e| e.to_string())?;
                                    }
                                    validate_apk_header_and_size(guard.path())?;
                                    std::fs::rename(guard.path(), &path_c)
                                        .map_err(|e| e.to_string())?;
                                    guard.disarm();
                                    prune_stale_android_apks(&path_c);
                                    Ok(())
                                })
                                .await
                                .map_err(|_| "i18n:updaterErrorCancelled".to_string())
                                .and_then(|r| r);
                                if wrote.is_ok() {
                                    store.desktop_update_state.update(|st| {
                                        if let DesktopUpdateState::Downloading {
                                            info: cur,
                                            received: r,
                                            total: t,
                                        } = st
                                            && cur.version == ver
                                        {
                                            *r = total;
                                            *t = Some(total);
                                            cur.download_size = Some(total);
                                        }
                                    });
                                }
                                wrote
                            }
                        }
                        Ok(resp) => Err(format!("HTTP {}", resp.status())),
                        Err(e) => Err(e),
                    }
                }
                Ok(Err(ApkStreamErr::Fatal(err))) => Err(err),
                Err(err) => Err(err.to_string()),
            };
            match final_res {
                Ok(()) => {
                    let latest = store
                        .desktop_update_state
                        .get_untracked()
                        .info()
                        .cloned()
                        .unwrap_or(info);
                    global::<MobileUpdaterRuntime>().update(|rt| {
                        rt.staged_apk_path = Some((latest.version.clone(), apk_path.clone()));
                    });
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::ReadyToRestart(latest));
                    install_staged_apk(store);
                }
                Err(err) => {
                    let localized = localize_updater_error(store, &err);
                    store.desktop_update_state.set(DesktopUpdateState::Failed {
                        info: Some(info),
                        message: localized,
                        fallback_url: OFFICIAL_DOWNLOAD_URL.to_string(),
                    });
                }
            }
        });
    }

    pub(super) fn install_staged_apk(store: ClientStore) {
        let Some(info) = store.desktop_update_state.get_untracked().info().cloned() else {
            return;
        };
        let staged =
            global::<MobileUpdaterRuntime>().with_untracked(|rt| rt.staged_apk_path.clone());
        let Some((_, apk_path)) = staged.filter(|(v, _)| *v == info.version) else {
            start_download(store);
            return;
        };
        crate::live_api::spawn_app(async move {
            let check_path = apk_path.clone();
            let validation = blocking(move || {
                if !check_path.is_file() {
                    return Ok(false);
                }
                match oarchat_nshm::validate_android_apk_path(&check_path) {
                    Ok(()) => Ok(true),
                    Err(err) => {
                        let _ = std::fs::remove_file(&check_path);
                        Err(err)
                    }
                }
            })
            .await;
            match validation {
                Ok(Ok(false)) => {
                    // Android OS cleared cache_dir; clear stale path and re-download seamlessly.
                    global::<MobileUpdaterRuntime>().update(|rt| {
                        rt.staged_apk_path = None;
                    });
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::Available(info));
                    start_download(store);
                    return;
                }
                Ok(Err(_)) => {
                    // Cached APK was corrupted on disk; we already removed the bad file above,
                    // so reset back to `Available` so the user can cleanly download a fresh copy.
                    global::<MobileUpdaterRuntime>().update(|rt| {
                        rt.staged_apk_path = None;
                    });
                    store
                        .desktop_update_state
                        .set(DesktopUpdateState::Available(info));
                    let msg = store.tr("updaterErrorVerificationFailed");
                    store.show_toast(
                        store.tr_args("updaterToastInstallFailed", &[("error", &msg)]),
                        OpsToastTone::Error,
                    );
                    return;
                }
                Err(_) => return,
                Ok(Ok(true)) => {}
            }
            // Check foreground lifecycle on the Engine thread BEFORE launching the Activity:
            // Android 10+ BAL silently drops `startActivity` while backgrounded even when
            // `NshView.presentingActivity()` still returns a stopped Activity.
            let outcome = if nsh_core::prelude::lifecycle() != nsh_core::platform::Lifecycle::Active
            {
                oarchat_nshm::AndroidApkInstallOutcome::DeferredInBackground
            } else {
                // Persist boot snapshot, flush any dirty rotated refresh tokens to
                // AndroidKeyStore/SharedPreferences, and checkpoint SQLite WAL BEFORE
                // handing off to Android's PackageInstaller (which SIGKILLs the process
                // during package replacement).
                if store.auth_stage.get_untracked() == crate::state::AuthStage::Authenticated {
                    store.persist_boot_snapshot();
                }
                crate::local_cache::flush_for_app_restart_async().await;
                if nsh_core::prelude::lifecycle() != nsh_core::platform::Lifecycle::Active {
                    oarchat_nshm::AndroidApkInstallOutcome::DeferredInBackground
                } else {
                    // `nsh::presenting_activity(env)` reads a thread-local `CURRENT` only set on
                    // the Android UI main thread inside `run_on_main_thread`.
                    nsh_core::prelude::run_on_main_thread(move || {
                        oarchat_nshm::launch_android_apk_installer(&apk_path)
                    })
                    .await
                    .unwrap_or(oarchat_nshm::AndroidApkInstallOutcome::Unavailable)
                }
            };
            match outcome {
                oarchat_nshm::AndroidApkInstallOutcome::Launched => {
                    store.show_toast(
                        store.tr("updaterMobileToastApkLaunched"),
                        OpsToastTone::Info,
                    );
                }
                oarchat_nshm::AndroidApkInstallOutcome::NeedsUnknownSourcesPermission => {
                    store.show_toast(
                        store.tr("updaterMobileToastApkPermission"),
                        OpsToastTone::Warning,
                    );
                }
                oarchat_nshm::AndroidApkInstallOutcome::DeferredInBackground => {
                    store.show_toast(
                        store.tr("updaterMobileToastApkDeferred"),
                        OpsToastTone::Info,
                    );
                }
                oarchat_nshm::AndroidApkInstallOutcome::Unavailable => {
                    store.show_toast(store.tr("updaterToastOpeningWebsite"), OpsToastTone::Info);
                    let _ = open_url(OFFICIAL_DOWNLOAD_URL.to_string()).await;
                }
                oarchat_nshm::AndroidApkInstallOutcome::Failed(err) => {
                    store.show_toast(
                        store.tr_args("updaterToastInstallFailed", &[("error", &err)]),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }
}

/// Registers desktop `on_quit_request` + `QuitRequestOptions::default().system(true)` on
/// the caller's `Owner` (MUST be called from root `OarChatRoot()` outside `window().content(...)`
/// so quit handlers outlive window teardown).
pub fn register_root_quit_hooks() {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::register_direct_quit_request_hook();
}

/// Finishes any staged desktop update off the Engine thread and quits the app.
/// Used by `on_quit_request` as well as Windows/Linux last-window-closed handlers.
pub fn finish_staged_and_quit() {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::finish_staged_and_quit();
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    nsh_core::element::desktop::quit();
}

/// Initializes the auto-updater runtime on desktop and mobile (presenter, persisted prefs, quiet schedule).
pub fn wire_desktop_updater(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::wire(store);
        return;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::wire(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Triggers an update check (`manual = true` surfaces UpToDate / Error / Dialog feedback).
pub fn check_for_updates(store: ClientStore, manual: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::check(store, manual);
        return;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::check(store, manual);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = (store, manual);
}

/// Starts downloading the currently available update (direct in-app on desktop & Android,
/// App Store on iOS, or direct installer download when read-only).
pub fn start_update_download(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::start_download(store);
        return;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::start_download(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Installs the staged update and restarts the app (or launches Android APK installer).
pub fn install_and_restart_update(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::install_staged_apk(store);
        return;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::install_and_restart(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Keeps the staged update for quit-time installation and closes the modal.
pub fn defer_install_on_quit(store: ClientStore) {
    store.persist_boot_snapshot();
    crate::local_cache::checkpoint_wal_background();
    store.close_overlay();
    store.show_toast(store.tr("updaterToastInstallOnQuit"), OpsToastTone::Info);
}

/// Marks the currently offered version as skipped for future quiet checks.
pub fn skip_current_update(store: ClientStore) {
    let Some(info) = store.desktop_update_state.get_untracked().info().cloned() else {
        store.close_overlay();
        return;
    };
    let ver = info.version.clone();
    batch(|| {
        store.desktop_update_skipped_version.set(Some(ver.clone()));
        store
            .desktop_update_state
            .set(DesktopUpdateState::Skipped(info));
        store.close_overlay();
    });
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::persist_skipped_async(store);
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    if !is_mobile_updater_active() {
        engine::persist_prefs_async(store);
    }
    store.show_toast(
        store.tr_args("updaterToastSkipped", &[("version", &ver)]),
        OpsToastTone::Info,
    );
}

/// Retries a failed update: resumes direct download immediately when verified
/// release metadata is already cached for the failed version, otherwise runs a
/// fresh manual update check.
pub fn retry_failed_update(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::retry_failed(store);
        return;
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    engine::retry_failed(store);
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    let _ = store;
}

/// Opens the official OarChat website download page (`https://oarchat.com/download/`)
/// in the system browser. On iOS, follows App Store policy (never opens external download links).
pub fn open_official_download_page(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // iOS App Store policy: never open external download pages on iOS.
        if is_mobile_updater_active() && !is_android_updater_env() {
            if let Some(store_url) = configured_ios_app_store_url() {
                let target = store_url.to_string();
                crate::live_api::spawn_app(async move {
                    let _ = open_url(target).await;
                });
                store.show_toast(store.tr("updaterToastOpeningAppStore"), OpsToastTone::Info);
            } else {
                store.show_toast(
                    store.tr("updaterErrorIosAppStorePending"),
                    OpsToastTone::Info,
                );
            }
            return;
        }
        let target = OFFICIAL_DOWNLOAD_URL.to_string();
        crate::live_api::spawn_app(async move {
            let _ = open_url(target).await;
        });
        store.show_toast(store.tr("updaterToastOpeningWebsite"), OpsToastTone::Info);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = store;
    }
}

/// Backwards-compatible alias opening the official OarChat website download page.
pub fn open_github_releases_fallback(store: ClientStore) {
    open_official_download_page(store);
}

/// Opens the changelog page for the offered release. On iOS, routes to the App Store listing.
pub fn open_release_notes_page(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if is_mobile_updater_active() && !is_android_updater_env() {
            if let Some(store_url) = configured_ios_app_store_url() {
                let target = store_url.to_string();
                crate::live_api::spawn_app(async move {
                    let _ = open_url(target).await;
                });
                store.show_toast(store.tr("updaterToastOpeningAppStore"), OpsToastTone::Info);
            } else {
                store.show_toast(
                    store.tr("updaterErrorIosAppStorePending"),
                    OpsToastTone::Info,
                );
            }
            return;
        }
        let target = OFFICIAL_CHANGELOG_URL.to_string();
        crate::live_api::spawn_app(async move {
            let _ = open_url(target).await;
        });
        store.show_toast(store.tr("updaterToastOpeningChangelog"), OpsToastTone::Info);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = store;
    }
}

/// Updates the auto-download-on-quit toggle (quiet inline state, no toast per Toast Restraint).
pub fn set_auto_download_pref(store: ClientStore, enabled: bool) {
    store.desktop_update_auto_download.set(enabled);
    #[cfg(not(target_arch = "wasm32"))]
    if is_mobile_updater_active() {
        mobile_engine::persist_skipped_async(store);
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    if !is_mobile_updater_active() {
        engine::persist_prefs_async(store);
    }
}

/// Switches the active release channel (`Stable` / `Beta`) quietly without toast noise.
pub fn set_update_channel_pref(store: ClientStore, channel: DesktopUpdateChannel) {
    if store.desktop_update_channel.get_untracked() == channel {
        return;
    }
    batch(|| {
        store.desktop_update_channel.set(channel);
        if matches!(
            store.desktop_update_state.get_untracked(),
            DesktopUpdateState::UpToDate { .. } | DesktopUpdateState::Skipped(_)
        ) {
            store.desktop_update_state.set(DesktopUpdateState::Idle);
        }
    });
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        engine::on_channel_changed(channel);
        engine::persist_prefs_async(store);
    }
}

/// Reactive application menu label (`OarChat ▸ Check for Updates…` / `Restart to Update vX.Y.Z…`).
pub fn desktop_updater_menu_label(store: ClientStore) -> String {
    match store.desktop_update_state.get() {
        DesktopUpdateState::ReadyToRestart(info) => {
            store.tr_args("updaterMenuRestart", &[("version", &info.version)])
        }
        DesktopUpdateState::Available(info) => {
            store.tr_args("updaterMenuAvailable", &[("version", &info.version)])
        }
        _ => store.tr("updaterMenuCheck"),
    }
}

/// Handles clicking the `OarChat ▸ Check for Updates…` desktop application menu item.
pub fn handle_desktop_updater_menu_select(store: ClientStore) {
    match store.desktop_update_state.get_untracked() {
        DesktopUpdateState::Available(_)
        | DesktopUpdateState::Downloading { .. }
        | DesktopUpdateState::ReadyToRestart(_) => {
            store.overlay.set(Some(Ov::DesktopUpdateDialog));
        }
        _ => check_for_updates(store, true),
    }
}

// ============================================================================
// Quiet Precision v5.0 Desktop Updater UI Components
// ============================================================================

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}
fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}
fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn oarchat_app_icon_squircle(size_pt: f32) -> View {
    let rad = (size_pt * 0.27).round();
    let mark = (size_pt * 0.5).round();
    view()
        .flex_shrink_0()
        .w(px(size_pt))
        .h(px(size_pt))
        .rounded(px(rad))
        .bg(P::ink())
        .border_1()
        .border_color(P::line_strong())
        .items_center()
        .justify_center()
        .child(oarchat_brand_mark(mark, P::on_ink()))
}

fn progress_bar_track(pct: u8) -> View {
    let clamped = pct.min(100) as f32;
    view()
        .w_full()
        .h(px(4.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden()
        .child(
            view()
                .h_full()
                .w(percentage(clamped))
                .rounded(px(R::FULL))
                .bg(P::brand_surface()),
        )
}

fn status_pill(id: &str, label: String, tone: StatusPillTone) -> View {
    let (bg, border, fg) = match tone {
        StatusPillTone::Neutral => (P::subtle(), P::line(), P::ink2()),
        StatusPillTone::Green => (P::green_soft(), P::green_border(), P::green_text()),
        StatusPillTone::Accent => (P::accent_soft(), P::accent_border(), P::accent()),
        StatusPillTone::Amber => (P::amber_soft(), P::amber_border(), P::amber_text()),
        StatusPillTone::Error => (P::red_soft(), P::danger_border(), P::red_text()),
    };
    view()
        .test_id(id)
        .h(px(20.0))
        .px(px(7.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .justify_center()
        .child(tm(label, 11.0, fg).tabular_nums())
}

#[derive(Clone, Copy)]
enum StatusPillTone {
    Neutral,
    Green,
    Accent,
    Amber,
    Error,
}

fn blocked_banner_key(reason: InstallBlockedReason) -> Option<&'static str> {
    match reason {
        InstallBlockedReason::ReadOnlyVolume => Some("updaterDialogReadOnlyBanner"),
        InstallBlockedReason::AppSandboxed => Some("updaterDialogSandboxBanner"),
        InstallBlockedReason::PermissionDenied => Some("updaterDialogPermissionBanner"),
        InstallBlockedReason::UnsignedOrDev => Some("updaterDialogUnsignedBanner"),
        InstallBlockedReason::None | InstallBlockedReason::MobileAppStore => None,
    }
}

fn is_env_blocked(info: &DesktopUpdateInfo) -> bool {
    !info.can_install
        && matches!(
            info.blocked_reason,
            InstallBlockedReason::ReadOnlyVolume
                | InstallBlockedReason::AppSandboxed
                | InstallBlockedReason::PermissionDenied
        )
}

fn block_plain_text(block: &MarkdownBlock) -> String {
    match block {
        MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. } => {
            inline_nodes_to_plain_text(inlines)
        }
        MarkdownBlock::List { items, .. } => items
            .iter()
            .flat_map(|it| it.blocks.iter().map(block_plain_text))
            .collect::<Vec<_>>()
            .join(" "),
        MarkdownBlock::BlockQuote(bs)
        | MarkdownBlock::Callout { blocks: bs, .. }
        | MarkdownBlock::Details { blocks: bs, .. } => bs
            .iter()
            .map(block_plain_text)
            .collect::<Vec<_>>()
            .join(" "),
        MarkdownBlock::CodeCard { code, .. } => code.clone(),
        MarkdownBlock::MathBlock(m) => m.clone(),
        MarkdownBlock::Table(_) | MarkdownBlock::ThematicBreak => String::new(),
    }
}

/// Stable-sorts unordered release-note bullets so current-OS and cross-platform items
/// appear ahead of bullets dedicated exclusively to a different operating system.
pub fn reorder_release_notes_for_platform(
    blocks: &[MarkdownBlock],
    current_os: nsh_core::platform::Os,
) -> Vec<MarkdownBlock> {
    fn item_bucket(raw: &str, os: nsh_core::platform::Os) -> u8 {
        let low = raw.to_ascii_lowercase();
        let has_win = low.contains("windows") || low.contains(".exe") || low.contains("msi");
        let has_mac = low.contains("macos") || low.contains(".dmg") || low.contains("darwin");
        let has_lin = low.contains("linux") || low.contains(".appimage") || low.contains(".deb");
        let has_and = low.contains("android") || low.contains(".apk");
        let has_ios = low.contains("ios")
            || low.contains("iphone")
            || low.contains("ipad")
            || low.contains("app store");
        let matches_cur = match os {
            nsh_core::platform::Os::MacOs => has_mac,
            nsh_core::platform::Os::Windows => has_win,
            nsh_core::platform::Os::Linux => has_lin,
            nsh_core::platform::Os::Android => has_and,
            nsh_core::platform::Os::Ios => has_ios,
            _ => false,
        };
        let matches_other = match os {
            nsh_core::platform::Os::MacOs => has_win || has_lin || has_and || has_ios,
            nsh_core::platform::Os::Windows => has_mac || has_lin || has_and || has_ios,
            nsh_core::platform::Os::Linux => has_win || has_mac || has_and || has_ios,
            nsh_core::platform::Os::Android => has_win || has_mac || has_lin || has_ios,
            nsh_core::platform::Os::Ios => has_win || has_mac || has_lin || has_and,
            _ => false,
        };
        if matches_cur {
            0
        } else if matches_other {
            2
        } else {
            1
        }
    }

    blocks
        .iter()
        .map(|b| match b {
            MarkdownBlock::List {
                ordered_start: None,
                items,
            } => {
                let mut reordered = items.clone();
                reordered.sort_by_key(|it| {
                    let txt = it
                        .blocks
                        .iter()
                        .map(block_plain_text)
                        .collect::<Vec<_>>()
                        .join(" ");
                    item_bucket(&txt, current_os)
                });
                MarkdownBlock::List {
                    ordered_start: None,
                    items: reordered,
                }
            }
            other => other.clone(),
        })
        .collect()
}

/// Subtle 34×34 update button in the 56pt desktop Icon Rail (visible whenever an update
/// is available, downloading, ready, or failed — remains reachable after sidebar dismissal).
pub fn desktop_updater_rail_button(store: ClientStore) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().child(dynamic(move || {
        let st = store.desktop_update_state.get();
        if !st.shows_rail_indicator() {
            return view();
        }
        let (icon_fg, dot_bg) = match &st {
            DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
                (P::green_text(), P::green_dot())
            }
            DesktopUpdateState::Available(info) if is_env_blocked(info) => {
                (P::amber_text(), P::amber())
            }
            DesktopUpdateState::Failed { .. } => (P::red_text(), P::red()),
            _ => (P::accent(), P::brand_surface()),
        };
        let b = ui_pressable("rail-update-trigger", move || {
            store.overlay.set(Some(Ov::DesktopUpdateDialog));
        })
        .window_drag(false)
        .relative()
        .w(px(34.0))
        .h(px(34.0))
        .rounded(px(R::SM))
        .items_center()
        .justify_center();
        let b = with_icon_btn_feedback_store(b, store)
            .tooltip(oarchat_tooltip(move || {
                SharedString::from(store.tr("updaterRailTooltip"))
            }))
            .child(tide_icon(I::ArrowUp, 16.0, icon_fg))
            .child(
                view()
                    .test_id("rail-update-dot")
                    .absolute()
                    .top(px(5.0))
                    .right(px(5.0))
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(dot_bg)
                    .border_1()
                    .border_color(P::canvas()),
            );
        view()
            .flex_col()
            .items_center()
            .child(b)
            .child(view().h(px(4.0)))
    }))
}

/// Quiet ceramic update notice card mounted above the bottom user footer of the 236pt
/// desktop channel sidebar (`workspace_channel_sidebar`). Zero chat-feed layout shift.
pub fn desktop_updater_sidebar_card(store: ClientStore, lpad: f32, rpad: f32) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().w_full().child(dynamic(move || {
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        if store.desktop_update_sidebar_dismissed.get() || !st.shows_sidebar_card() {
            return view();
        }
        let vp = store.viewport.get_untracked();
        let desktop_vp = ViewportProfile {
            is_touch: false,
            ..vp
        };
        let sidebar_pri_var = if store.overlay.get().is_some()
            || store.inline_editing_message_id.get().is_some()
            || store.email_reply_open_msg.get().is_some()
            || matches!(
                store.right_panel.get(),
                crate::state::RightPanel::ChannelSettings
                    | crate::state::RightPanel::ChannelNotebook
                    | crate::state::RightPanel::ChannelIssues
            ) {
            BVar::Secondary
        } else {
            BVar::Primary
        };
        let (dot_color, title_txt, sub_txt, sub_color, prog_pct, open_on_tap, actions_row) =
            match st {
                DesktopUpdateState::ReadyToRestart(info) => {
                    let pri = oarchat_action_button(
                        "sidebar-update-primary-btn",
                        None,
                        store.t("updaterActionRestart"),
                        sidebar_pri_var,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || install_and_restart_update(store),
                    )
                    .flex_1()
                    .min_h(px(28.0))
                    .px(px(10.0));
                    let det = oarchat_action_button(
                        "sidebar-update-details-btn",
                        None,
                        store.t("updaterActionDetails"),
                        BVar::Soft,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
                    )
                    .min_h(px(28.0))
                    .px(px(10.0));
                    (
                        P::green_dot(),
                        store.tr_args("updaterCardReadyTitle", &[("version", &info.version)]),
                        store.tr("updaterCardReadySub"),
                        P::ink3(),
                        None,
                        false,
                        Some(ui_row(6.0).w_full().child(pri).child(det)),
                    )
                }
                DesktopUpdateState::Installing(info) => (
                    P::green_dot(),
                    store.tr_args("updaterCardReadyTitle", &[("version", &info.version)]),
                    store.tr("updaterActionInstalling"),
                    P::ink3(),
                    Some(100u8),
                    false,
                    None,
                ),
                DesktopUpdateState::Available(info) => {
                    let blocked = is_env_blocked(&info);
                    let (sub, sub_fg, dot) = if blocked {
                        (
                            store.tr("updaterCardReadOnlySub"),
                            P::amber_text(),
                            P::amber(),
                        )
                    } else {
                        let s = match info.download_size {
                            Some(sz) if info.is_delta => store.tr_args(
                                "updaterCardAvailableSizeSub",
                                &[("size", &format_update_bytes(sz))],
                            ),
                            Some(sz) => store.tr_args(
                                "updaterCardAvailableFullSizeSub",
                                &[("size", &format_update_bytes(sz))],
                            ),
                            None => store.tr("updaterCardAvailableSub"),
                        };
                        (s, P::ink3(), P::brand_surface())
                    };
                    let pri_lbl = if info.can_install {
                        "updaterActionDownload"
                    } else if blocked {
                        "updaterActionDownloadInstaller"
                    } else {
                        "updaterActionOpenWebsite"
                    };
                    let pri = oarchat_action_button(
                        "sidebar-update-primary-btn",
                        None,
                        store.t(pri_lbl),
                        sidebar_pri_var,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || start_update_download(store),
                    )
                    .flex_1()
                    .min_h(px(28.0))
                    .px(px(10.0));
                    let det = oarchat_action_button(
                        "sidebar-update-details-btn",
                        None,
                        store.t("updaterActionDetails"),
                        BVar::Soft,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
                    )
                    .min_h(px(28.0))
                    .px(px(10.0));
                    (
                        dot,
                        store.tr_args("updaterCardAvailableTitle", &[("version", &info.version)]),
                        sub,
                        sub_fg,
                        None,
                        false,
                        Some(ui_row(6.0).w_full().child(pri).child(det)),
                    )
                }
                DesktopUpdateState::Downloading {
                    info,
                    received,
                    total,
                } => {
                    let pct = download_percent(received, total);
                    let recv_str = format_update_bytes(received);
                    let sub = match (total, pct) {
                        (Some(tot), Some(p)) => store.tr_args(
                            "updaterCardDownloadingPctSub",
                            &[
                                ("received", &recv_str),
                                ("total", &format_update_bytes(tot)),
                                ("pct", &p.to_string()),
                            ],
                        ),
                        _ => store
                            .tr_args("updaterCardDownloadingBytesSub", &[("received", &recv_str)]),
                    };
                    (
                        P::brand_surface(),
                        store.tr_args("updaterCardDownloadingTitle", &[("version", &info.version)]),
                        sub,
                        P::ink3(),
                        Some(pct.unwrap_or(18)),
                        true,
                        None,
                    )
                }
                DesktopUpdateState::Failed { .. } => {
                    let retry = oarchat_action_button(
                        "sidebar-update-primary-btn",
                        None,
                        store.t("updaterActionRetry"),
                        BVar::Secondary,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || retry_failed_update(store),
                    )
                    .flex_1()
                    .min_h(px(28.0))
                    .px(px(10.0));
                    let det = oarchat_action_button(
                        "sidebar-update-details-btn",
                        None,
                        store.t("updaterActionDetails"),
                        BVar::Soft,
                        desktop_vp,
                        true,
                        false,
                        false,
                        move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
                    )
                    .min_h(px(28.0))
                    .px(px(10.0));
                    (
                        P::red(),
                        store.tr("updaterCardErrorTitle"),
                        store.tr("updaterCardErrorSub"),
                        P::ink3(),
                        None,
                        false,
                        Some(ui_row(6.0).w_full().child(retry).child(det)),
                    )
                }
                _ => return view(),
            };

        let dismiss_btn = ui_pressable("sidebar-update-dismiss-btn", move || {
            store.desktop_update_sidebar_dismissed.set(true);
        })
        .flex_shrink_0()
        .w(px(20.0))
        .h(px(20.0))
        .rounded(px(5.0))
        .items_center()
        .justify_center()
        .hover(|s| s.bg(P::subtle()))
        .tooltip(oarchat_tooltip(move || {
            SharedString::from(store.tr("updaterCardDismissTooltip"))
        }))
        .child(tide_icon(I::Close, 11.5, P::ink3()));

        let header_info = ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(R::FULL))
                            .bg(dot_color),
                    )
                    .child(tsb(title_txt, 12.0, P::ink()).truncate().tabular_nums()),
            )
            .child(
                tc(sub_txt, 11.0, sub_color)
                    .line_height(px(16.0))
                    .truncate()
                    .tabular_nums(),
            );

        let mut card = ui_col(9.0)
            .test_id("sidebar-update-card")
            .w_full()
            .px(px(12.0))
            .py(px(11.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .shadow_2xs();
        if open_on_tap {
            let tap_area = ui_pressable("sidebar-update-progress-open", move || {
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            })
            .w_full()
            .flex_col()
            .gap(px(9.0))
            .child(header_info);
            let tap_area = if let Some(pct) = prog_pct {
                tap_area.child(progress_bar_track(pct))
            } else {
                tap_area
            };
            card = card.child(
                ui_row(6.0)
                    .w_full()
                    .items_start()
                    .justify_between()
                    .child(view().flex_1().min_w(px(0.0)).child(tap_area))
                    .child(dismiss_btn),
            );
        } else {
            let header = ui_row(6.0)
                .w_full()
                .items_start()
                .justify_between()
                .child(header_info)
                .child(dismiss_btn);
            card = card.child(header);
            if let Some(pct) = prog_pct {
                card = card.child(progress_bar_track(pct));
            }
        }
        if let Some(acts) = actions_row {
            card = card.child(acts);
        }

        view()
            .w_full()
            .pl(px(lpad))
            .pr(px(rpad))
            .pb(px(8.0))
            .child(card)
    }))
}

/// Status dot shown next to `Settings → Advanced / About` in settings navigation.
pub fn desktop_updater_nav_dot(store: ClientStore) -> View {
    if !is_desktop_updater_active() && !is_mobile_updater_active() {
        return view();
    }
    view().child(dynamic(move || {
        let st = store.desktop_update_state.get();
        if !st.shows_settings_dot() {
            return view();
        }
        let color = match &st {
            DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
                P::green_dot()
            }
            DesktopUpdateState::Available(info) if is_env_blocked(info) => P::amber(),
            _ => P::brand_surface(),
        };
        view()
            .test_id("settings-about-update-dot")
            .flex_shrink_0()
            .w(px(7.0))
            .h(px(7.0))
            .rounded(px(R::FULL))
            .bg(color)
    }))
}

fn render_inline_text(inlines: &[InlineNode], sz: f32, color: AdaptiveColor, lh: f32) -> Text {
    let mut root = text("")
        .text_size(px(sz))
        .text_color(color)
        .line_height(px(lh));
    for node in inlines {
        match node {
            InlineNode::Text(s) => root = root.child(text(s.clone())),
            InlineNode::Code(code) => {
                root = root.child(
                    text(format!(" {code} "))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(P::ink()),
                );
            }
            InlineNode::Strong(inner) => {
                root = root.child(
                    text(inline_nodes_to_plain_text(inner))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::ink()),
                );
            }
            InlineNode::Emphasis(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)).italic());
            }
            InlineNode::Strikethrough(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)).line_through());
            }
            InlineNode::Link { label, url } => {
                let txt = inline_nodes_to_plain_text(label);
                let shown = if txt.is_empty() { url.clone() } else { txt };
                root = root.child(text(shown).text_color(P::accent()));
            }
            InlineNode::Math(m) => root = root.child(text(m.clone())),
            InlineNode::Spoiler(inner) => {
                root = root.child(text(inline_nodes_to_plain_text(inner)));
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => {
                root = root.child(text("\n"));
            }
        }
    }
    root
}

fn render_markdown_blocks(blocks: &[MarkdownBlock], compact: bool) -> View {
    let body_sz = if compact { 14.0 } else { 13.0 };
    let body_lh = if compact { 22.0 } else { 21.0 };
    let mut col = ui_col(10.0).w_full();
    for block in blocks {
        match block {
            MarkdownBlock::Heading { level, inlines } => {
                let sz = if *level <= 2 { 13.5 } else { 13.0 };
                col = col.child(
                    tsb(inline_nodes_to_plain_text(inlines), sz, P::ink())
                        .line_height(px(20.0))
                        .pt(px(2.0)),
                );
            }
            MarkdownBlock::Paragraph(inlines) => {
                col = col.child(render_inline_text(inlines, body_sz, P::ink2(), body_lh));
            }
            MarkdownBlock::List {
                ordered_start,
                items,
            } => {
                let mut list_col = ui_col(10.0).w_full();
                for (idx, item) in items.iter().enumerate() {
                    let marker = match ordered_start {
                        Some(start) => tm(format!("{}.", start + idx as u64), body_sz, P::ink3())
                            .line_height(px(body_lh))
                            .tabular_nums()
                            .into_element(),
                        None => view()
                            .flex_shrink_0()
                            .w(px(5.0))
                            .h(px(5.0))
                            .mt(px(if compact { 8.5 } else { 8.0 }))
                            .rounded(px(R::FULL))
                            .bg(P::accent())
                            .into_element(),
                    };
                    let mut item_body = ui_col(4.0).flex_1().min_w(px(0.0));
                    for sub in &item.blocks {
                        match sub {
                            MarkdownBlock::Paragraph(inlines) => {
                                item_body = item_body.child(render_inline_text(
                                    inlines,
                                    body_sz,
                                    P::ink2(),
                                    body_lh,
                                ));
                            }
                            other => {
                                item_body = item_body.child(render_markdown_blocks(
                                    std::slice::from_ref(other),
                                    compact,
                                ));
                            }
                        }
                    }
                    list_col = list_col.child(
                        ui_row(9.0)
                            .w_full()
                            .items_start()
                            .child(marker)
                            .child(item_body),
                    );
                }
                col = col.child(list_col);
            }
            MarkdownBlock::CodeCard { code, .. } => {
                col = col.child(
                    view()
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .bg(P::code_surface())
                        .border_1()
                        .border_color(P::line())
                        .child(tc(code.clone(), 12.0, P::ink()).line_height(px(18.0))),
                );
            }
            MarkdownBlock::BlockQuote(inner) => {
                col = col.child(
                    view()
                        .w_full()
                        .pl(px(10.0))
                        .border_l_1()
                        .border_color(P::quote_accent_bar())
                        .child(render_markdown_blocks(inner, compact)),
                );
            }
            MarkdownBlock::ThematicBreak => {
                col = col.child(view().w_full().py(px(2.0)).child(ui_divider()));
            }
            MarkdownBlock::Callout { blocks: inner, .. }
            | MarkdownBlock::Details { blocks: inner, .. } => {
                col = col.child(render_markdown_blocks(inner, compact));
            }
            MarkdownBlock::MathBlock(m) => {
                col = col.child(tc(m.clone(), 12.0, P::ink2()));
            }
            MarkdownBlock::Table(_) => {}
        }
    }
    col
}

fn render_release_notes_box(
    store: ClientStore,
    info: Option<&DesktopUpdateInfo>,
    compact: bool,
) -> View {
    let body_sz = if compact { 14.0 } else { 13.0 };
    let body_lh = if compact { 22.0 } else { 21.0 };
    let inner = match info {
        Some(i) if i.parsed_notes.is_some() => {
            let parsed = i.parsed_notes.as_ref().unwrap();
            let ordered =
                reorder_release_notes_for_platform(&parsed.blocks, nsh_core::prelude::os());
            render_markdown_blocks(&ordered, compact)
        }
        Some(i) if i.notes.as_deref().is_some_and(|n| !n.trim().is_empty()) => {
            // Plain line fallback before async background parse lands (never runs pulldown-cmark on UI thread).
            // Cap rendered lines and bytes so synchronous UI rendering is always strictly bounded.
            let raw = i.notes.as_deref().unwrap_or_default();
            let mut col = ui_col(8.0).w_full();
            let mut rendered_lines = 0usize;
            let mut rendered_bytes = 0usize;
            for line in raw.lines() {
                if rendered_lines >= MAX_FALLBACK_NOTES_LINES
                    || rendered_bytes >= MAX_FALLBACK_NOTES_BYTES
                {
                    break;
                }
                let t = line.trim();
                if t.is_empty() {
                    continue;
                }
                let budget = MAX_FALLBACK_NOTES_BYTES.saturating_sub(rendered_bytes);
                let t = if t.len() > budget {
                    let mut end = budget;
                    while end > 0 && !t.is_char_boundary(end) {
                        end -= 1;
                    }
                    &t[..end]
                } else {
                    t
                };
                if t.is_empty() {
                    break;
                }
                rendered_lines += 1;
                rendered_bytes = rendered_bytes.saturating_add(t.len());
                if let Some(h) = t
                    .strip_prefix("### ")
                    .or_else(|| t.strip_prefix("## "))
                    .or_else(|| t.strip_prefix("# "))
                {
                    col = col.child(tsb(h.to_string(), 13.0, P::ink()).line_height(px(20.0)));
                } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    col = col.child(
                        ui_row(9.0)
                            .w_full()
                            .items_start()
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .w(px(5.0))
                                    .h(px(5.0))
                                    .mt(px(if compact { 8.5 } else { 8.0 }))
                                    .rounded(px(R::FULL))
                                    .bg(P::accent()),
                            )
                            .child(
                                tc(b.to_string(), body_sz, P::ink2())
                                    .line_height(px(body_lh))
                                    .flex_1(),
                            ),
                    );
                } else {
                    col = col.child(tc(t.to_string(), body_sz, P::ink2()).line_height(px(body_lh)));
                }
            }
            col
        }
        _ => view().w_full().child(
            tc(store.tr("updaterDialogNotesEmpty"), body_sz, P::ink3()).line_height(px(body_lh)),
        ),
    };

    let full_link = ui_pressable("desktop-update-full-notes-link", move || {
        open_release_notes_page(store);
    })
    .flex_shrink_0()
    .min_h(px(if compact { 44.0 } else { 24.0 }))
    .px(px(6.0))
    .rounded(px(R::XS))
    .items_center()
    .justify_center()
    .hover(|s| s.bg(P::well()))
    .child(tm(
        store.tr("updaterDialogFullNotesLink"),
        12.0,
        P::accent(),
    ));

    let header_bar = ui_row(8.0)
        .w_full()
        .px(px(14.0))
        .py(px(if compact { 6.0 } else { 7.0 }))
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(tsb(store.tr("updaterDialogNotesHeader"), 12.0, P::ink3()))
        .child(full_link);

    view()
        .w_full()
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col()
        .child(header_bar)
        .child(
            scroll()
                .test_id("desktop-update-notes-scroll")
                .w_full()
                .max_h(px(if compact { 220.0 } else { 252.0 }))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(view().w_full().px(px(16.0)).py(px(14.0)).child(inner)),
        )
}

/// Centered `OarChatDialog` showing brand squircle header, calm 1-line metadata strip,
/// contextual status banner, generously padded release notes, and single primary CTA.
pub fn desktop_updater_dialog_view(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let compact = vp.is_compact_overlay();

    let title_txt = move || {
        let st = store.desktop_update_state.get();
        let next_ver = st
            .info()
            .map(|i| i.version.clone())
            .unwrap_or_else(|| store.desktop_app_version.get());
        SharedString::from(match &st {
            DesktopUpdateState::Checking => store.tr("updaterSettingsStatusChecking"),
            DesktopUpdateState::ReadyToRestart(_) | DesktopUpdateState::Installing(_) => {
                store.tr_args("updaterDialogReadyTitle", &[("version", &next_ver)])
            }
            DesktopUpdateState::Downloading { .. } => {
                store.tr_args("updaterDialogDownloadingTitle", &[("version", &next_ver)])
            }
            DesktopUpdateState::Failed { .. } => store.tr("updaterDialogErrorTitle"),
            _ => store.tr_args("updaterDialogAvailableTitle", &[("version", &next_ver)]),
        })
    };

    let info_memo = computed(move || store.desktop_update_state.with(|st| st.info().cloned()));

    // Clean typographic metadata strip right under the title (replaces 4 cluttered pills)
    let sub_el = view()
        .w_full()
        .pt(px(2.0))
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let info = info_memo.get();
            let cur_ver = info
                .as_ref()
                .map(|i| i.current_version.clone())
                .unwrap_or_else(|| store.desktop_app_version.get());
            let version_label = match info.as_ref() {
                Some(i) => store.tr_args(
                    "updaterDialogVersionDiff",
                    &[("current", &cur_ver), ("next", &i.version)],
                ),
                None => format!("v{cur_ver}"),
            };
            let mut row = ui_row(6.0)
                .test_id("updater-meta-strip")
                .w_full()
                .flex_wrap()
                .items_center()
                .child(tm(version_label, 12.0, P::ink2()).tabular_nums());
            if let Some(ref i) = info {
                if let Some(sz) = i.download_size {
                    let sz_s = format_update_bytes(sz);
                    let lbl = if i.is_delta {
                        store.tr_args("updaterDialogDeltaBadge", &[("size", &sz_s)])
                    } else {
                        store.tr_args("updaterDialogArchiveSizeBadge", &[("size", &sz_s)])
                    };
                    row = row.child(
                        ui_row(5.0)
                            .items_center()
                            .child(tc("·", 12.0, P::ink4()))
                            .child(
                                tc(lbl, 12.0, P::ink3())
                                    .test_id("updater-badge-size")
                                    .tabular_nums(),
                            ),
                    );
                }
                if !i.platform_label.is_empty() {
                    row = row.child(
                        ui_row(5.0)
                            .items_center()
                            .child(tc("·", 12.0, P::ink4()))
                            .child(
                                tc(i.platform_label.clone(), 12.0, P::ink3())
                                    .test_id("updater-badge-platform"),
                            ),
                    );
                }
                if i.is_signed {
                    let verified = ui_row(4.0)
                        .test_id("updater-badge-signed")
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::green_soft())
                        .border_1()
                        .border_color(P::green_border())
                        .items_center()
                        .tooltip(oarchat_tooltip(move || {
                            SharedString::from(store.tr("updaterDialogSignedTooltip"))
                        }))
                        .child(tide_icon(I::Shield, 11.5, P::green_text()))
                        .child(tm(
                            store.tr("updaterDialogSignedBadge"),
                            11.0,
                            P::green_text(),
                        ));
                    row = row.child(verified);
                }
            }
            row
        }))
        .into_element();

    // Contextual status strip (Downloading progress / Ready emerald / Blocked amber / Error red)
    let status_slot = dynamic(move || {
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        match st {
            DesktopUpdateState::Checking => view().w_full().pb(px(12.0)).child(
                ui_row(9.0)
                    .test_id("desktop-update-dialog-checking")
                    .w_full()
                    .px(px(14.0))
                    .py(px(11.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .child(
                        tc(store.tr("updaterSettingsDescChecking"), 12.0, P::ink2())
                            .line_height(px(19.0))
                            .flex_1(),
                    ),
            ),
            DesktopUpdateState::Downloading {
                received, total, ..
            } => {
                let pct = download_percent(received, total);
                let pct_lbl = match (total, pct) {
                    (Some(tot), Some(p)) => format!(
                        "{} / {} · {}%",
                        format_update_bytes(received),
                        format_update_bytes(tot),
                        p
                    ),
                    _ => format_update_bytes(received),
                };
                view().w_full().pb(px(12.0)).child(
                    ui_col(8.0)
                        .test_id("desktop-update-dialog-progress")
                        .w_full()
                        .px(px(14.0))
                        .py(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .justify_between()
                                .items_center()
                                .child(tm(
                                    store.tr("updaterDialogDownloadingStatus"),
                                    12.0,
                                    P::ink(),
                                ))
                                .child(tm(pct_lbl, 12.0, P::ink2()).tabular_nums()),
                        )
                        .child(progress_bar_track(pct.unwrap_or(20))),
                )
            }
            DesktopUpdateState::ReadyToRestart(info) | DesktopUpdateState::Installing(info) => {
                let banner_txt = if is_android_updater_env() {
                    store.tr("updaterMobileCardReadySubAndroid")
                } else {
                    store.tr_args("updaterDialogReadyBanner", &[("version", &info.version)])
                };
                view().w_full().pb(px(12.0)).child(
                    ui_row(9.0)
                        .test_id("desktop-update-dialog-ready")
                        .w_full()
                        .px(px(14.0))
                        .py(px(11.0))
                        .rounded(px(R::MD))
                        .bg(P::green_soft())
                        .border_1()
                        .border_color(P::green_border())
                        .items_start()
                        .child(view().pt(px(2.0)).flex_shrink_0().child(tide_icon(
                            I::CheckCircle,
                            15.0,
                            P::green_text(),
                        )))
                        .child(
                            tc(banner_txt, 12.0, P::green_text())
                                .line_height(px(19.0))
                                .flex_1(),
                        ),
                )
            }
            DesktopUpdateState::Available(info) if !info.can_install => {
                let Some(key) = blocked_banner_key(info.blocked_reason) else {
                    return view();
                };
                view().w_full().pb(px(12.0)).child(
                    ui_row(9.0)
                        .test_id("desktop-update-dialog-blocked")
                        .w_full()
                        .px(px(14.0))
                        .py(px(11.0))
                        .rounded(px(R::MD))
                        .bg(P::amber_soft())
                        .border_1()
                        .border_color(P::amber_border())
                        .items_start()
                        .child(view().pt(px(2.0)).flex_shrink_0().child(tide_icon(
                            I::AlertTriangle,
                            15.0,
                            P::amber_text(),
                        )))
                        .child(
                            tc(store.tr(key), 12.0, P::amber_text())
                                .line_height(px(19.0))
                                .flex_1(),
                        ),
                )
            }
            DesktopUpdateState::Failed { message, .. } => view().w_full().pb(px(12.0)).child(
                ui_row(9.0)
                    .test_id("desktop-update-dialog-error")
                    .w_full()
                    .px(px(14.0))
                    .py(px(11.0))
                    .rounded(px(R::MD))
                    .bg(P::red_soft())
                    .border_1()
                    .border_color(P::danger_border())
                    .items_start()
                    .child(view().pt(px(2.0)).flex_shrink_0().child(tide_icon(
                        I::AlertCircle,
                        15.0,
                        P::red_text(),
                    )))
                    .child(
                        tc(message, 12.0, P::red_text())
                            .line_height(px(19.0))
                            .flex_1(),
                    ),
            ),
            _ => view(),
        }
    });

    let notes_slot = dynamic(move || {
        let _loc = store.locale.get();
        let info = info_memo.get();
        render_release_notes_box(store, info.as_ref(), compact)
    });

    let body = ui_col(0.0).w_full().child(status_slot).child(notes_slot);

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum UpdaterFooterKind {
        Checking,
        Available(bool, InstallBlockedReason),
        Downloading,
        ReadyToRestart,
        Installing,
        Failed,
    }
    let footer_kind = computed(move || {
        store.desktop_update_state.with(|st| match st {
            DesktopUpdateState::Checking => UpdaterFooterKind::Checking,
            DesktopUpdateState::ReadyToRestart(_) => UpdaterFooterKind::ReadyToRestart,
            DesktopUpdateState::Installing(_) => UpdaterFooterKind::Installing,
            DesktopUpdateState::Downloading { .. } => UpdaterFooterKind::Downloading,
            DesktopUpdateState::Failed { .. } => UpdaterFooterKind::Failed,
            DesktopUpdateState::Available(info) => {
                UpdaterFooterKind::Available(info.can_install, info.blocked_reason)
            }
            other => UpdaterFooterKind::Available(
                other.info().is_some_and(|i| i.can_install),
                other
                    .info()
                    .map(|i| i.blocked_reason)
                    .unwrap_or(InstallBlockedReason::None),
            ),
        })
    });
    let show_skip = computed(move || {
        store
            .desktop_update_state
            .with(|st| matches!(st, DesktopUpdateState::Available(_)))
    });

    // Desktop footer leading slot (Skip This Version / quiet status hint)
    let footer_leading = (!compact).then(|| {
        dynamic(move || {
            let _loc = store.locale.get();
            match footer_kind.get() {
                UpdaterFooterKind::Available(_, _) if show_skip.get() => oarchat_button(
                    "desktop-update-skip-btn",
                    store.t("updaterDialogSkipVersion"),
                    BVar::Ghost,
                    vp,
                    move || skip_current_update(store),
                ),
                UpdaterFooterKind::Downloading => view().child(tc(
                    store.tr("updaterDialogDownloadingFootHint"),
                    12.0,
                    P::ink3(),
                )),
                UpdaterFooterKind::ReadyToRestart if !is_android_updater_env() => {
                    view().child(tc(store.tr("updaterDialogReadyFootHint"), 12.0, P::ink3()))
                }
                _ => view(),
            }
        })
        .into_element()
    });

    // Footer actions (strictly at most ONE Primary CTA; full-width >= 44pt stacked on compact/mobile)
    let footer_actions = dynamic(move || {
        let _loc = store.locale.get();
        let kind = footer_kind.get();
        let android_env = is_android_updater_env();
        let mk_btn = |id: &'static str,
                      lbl: String,
                      var: BVar,
                      enabled: bool,
                      cb: Box<dyn Fn() + 'static>| {
            let b = oarchat_action_button(id, None, lbl, var, vp, enabled, compact, false, cb);
            if compact {
                b.w_full().min_h(px(44.0))
            } else {
                b
            }
        };

        match kind {
            UpdaterFooterKind::Checking => {
                let busy = mk_btn(
                    "desktop-update-primary-btn",
                    store.tr("updaterSettingsCheckingBtn"),
                    BVar::Secondary,
                    false,
                    Box::new(|| {}),
                );
                if compact {
                    ui_col(8.0).w_full().child(busy)
                } else {
                    ui_row(8.0).child(busy)
                }
            }
            UpdaterFooterKind::ReadyToRestart => {
                let ver = info_memo
                    .get_untracked()
                    .map(|i| i.version)
                    .unwrap_or_default();
                let pri_lbl = if android_env {
                    store.tr_args("updaterActionInstallApkNow", &[("version", &ver)])
                } else {
                    store.tr("updaterActionRestart")
                };
                let sec_lbl = if android_env {
                    store.tr("updaterDialogRemindLater")
                } else {
                    store.tr("updaterDialogInstallOnQuit")
                };
                let later = mk_btn(
                    "desktop-update-secondary-btn",
                    sec_lbl,
                    BVar::Secondary,
                    true,
                    Box::new(move || {
                        if android_env {
                            store.close_overlay();
                        } else {
                            defer_install_on_quit(store);
                        }
                    }),
                );
                let pri = mk_btn(
                    "desktop-update-primary-btn",
                    pri_lbl,
                    BVar::Primary,
                    true,
                    Box::new(move || install_and_restart_update(store)),
                );
                if compact {
                    ui_col(8.0).w_full().child(pri).child(later)
                } else {
                    ui_row(8.0).child(later).child(pri)
                }
            }
            UpdaterFooterKind::Installing => {
                let busy = mk_btn(
                    "desktop-update-primary-btn",
                    store.tr("updaterActionInstalling"),
                    BVar::Primary,
                    false,
                    Box::new(|| {}),
                );
                if compact {
                    ui_col(8.0).w_full().child(busy)
                } else {
                    ui_row(8.0).child(busy)
                }
            }
            UpdaterFooterKind::Downloading => {
                let hide = mk_btn(
                    "desktop-update-secondary-btn",
                    store.tr("updaterDialogContinueBackground"),
                    BVar::Secondary,
                    true,
                    Box::new(move || store.close_overlay()),
                );
                if compact {
                    ui_col(8.0).w_full().child(hide)
                } else {
                    ui_row(8.0).child(hide)
                }
            }
            UpdaterFooterKind::Failed => {
                let is_ios_env = is_mobile_updater_active() && !android_env;
                let retry = mk_btn(
                    "desktop-update-primary-btn",
                    store.tr("updaterActionRetry"),
                    BVar::Primary,
                    true,
                    Box::new(move || retry_failed_update(store)),
                );
                if is_ios_env {
                    if configured_ios_app_store_url().is_some() {
                        let store_btn = mk_btn(
                            "desktop-update-secondary-btn",
                            store.tr("updaterActionOpenAppStore"),
                            BVar::Secondary,
                            true,
                            Box::new(move || open_official_download_page(store)),
                        );
                        if compact {
                            ui_col(8.0).w_full().child(retry).child(store_btn)
                        } else {
                            ui_row(8.0).child(store_btn).child(retry)
                        }
                    } else if compact {
                        ui_col(8.0).w_full().child(retry)
                    } else {
                        ui_row(8.0).child(retry)
                    }
                } else {
                    let website = mk_btn(
                        "desktop-update-secondary-btn",
                        store.tr("updaterActionOpenWebsite"),
                        BVar::Secondary,
                        true,
                        Box::new(move || open_official_download_page(store)),
                    );
                    if compact {
                        ui_col(8.0).w_full().child(retry).child(website)
                    } else {
                        ui_row(8.0).child(website).child(retry)
                    }
                }
            }
            UpdaterFooterKind::Available(can_install, blocked_reason) => {
                let later = mk_btn(
                    "desktop-update-secondary-btn",
                    store.tr("updaterDialogRemindLater"),
                    BVar::Secondary,
                    true,
                    Box::new(move || store.close_overlay()),
                );
                let pri_key = primary_available_action_key(can_install, blocked_reason);
                let pri = mk_btn(
                    "desktop-update-primary-btn",
                    store.tr(pri_key),
                    BVar::Primary,
                    true,
                    Box::new(move || start_update_download(store)),
                );
                if compact {
                    let mut col = ui_col(8.0).w_full().child(pri).child(later);
                    if show_skip.get() {
                        col = col.child(mk_btn(
                            "desktop-update-skip-btn",
                            store.tr("updaterDialogSkipVersion"),
                            BVar::Ghost,
                            true,
                            Box::new(move || skip_current_update(store)),
                        ));
                    }
                    col
                } else {
                    ui_row(8.0).child(later).child(pri)
                }
            }
        }
    });

    let can_close = move || {
        !matches!(
            store.desktop_update_state.get(),
            DesktopUpdateState::Installing(_)
        )
    };
    oarchat_rich_dialog_reactive(
        "dialog-desktop-update",
        Some((I::ArrowUp, OarChatDialogIconTone::BrandMark)),
        title_txt,
        Some(sub_el),
        504.0,
        vp,
        can_close,
        move || store.close_overlay(),
        body,
        footer_leading,
        footer_actions,
    )
}

/// Settings → Advanced / About "Software Updates" card (desktop targets only).
pub fn desktop_updater_settings_card(store: ClientStore, narrow_row: bool, compact: bool) -> View {
    if !is_desktop_updater_active() {
        return view();
    }
    view().w_full().child(dynamic(move || {
        let vp = store.viewport.get_untracked();
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        let cur_ver = store.desktop_app_version.get();
        let beta_avail = store.desktop_update_beta_available.get();
        let channel = store.desktop_update_channel.get();
        let checked_recently = store.desktop_update_last_checked_at.get().is_some();

        let title_sz = if narrow_row { 15.0 } else { 14.0 };
        let desc_sz = if narrow_row { 13.0 } else { 12.0 };
        let desc_lh = if narrow_row { 19.0 } else { 18.0 };

        let (
            pill_label,
            pill_tone,
            desc_text,
            show_notes_btn,
            pri_spec,
            progress_meta,
            blocked_notice_key,
        ) = match &st {
            DesktopUpdateState::Idle => (
                None,
                StatusPillTone::Neutral,
                store.tr("updaterSettingsDescIdle"),
                false,
                Some((
                    store.tr("updaterSettingsCheckBtn"),
                    BVar::Secondary,
                    true,
                    0u8,
                )),
                None,
                None,
            ),
            DesktopUpdateState::Checking => (
                Some(store.tr("updaterSettingsStatusChecking")),
                StatusPillTone::Neutral,
                store.tr("updaterSettingsDescChecking"),
                false,
                Some((
                    store.tr("updaterSettingsCheckingBtn"),
                    BVar::Secondary,
                    false,
                    0u8,
                )),
                None,
                None,
            ),
            DesktopUpdateState::UpToDate { .. } => (
                Some(store.tr("updaterSettingsStatusUpToDate")),
                StatusPillTone::Green,
                if checked_recently {
                    store.tr("updaterSettingsDescCheckedJustNow")
                } else {
                    store.tr("updaterSettingsDescUpToDate")
                },
                false,
                Some((
                    store.tr("updaterSettingsCheckBtn"),
                    BVar::Secondary,
                    true,
                    0u8,
                )),
                None,
                None,
            ),
            DesktopUpdateState::Available(info) => {
                let blocked = is_env_blocked(info);
                let desc = if !info.can_install {
                    store.tr_args("updaterSettingsDescReadOnly", &[("version", &info.version)])
                } else if info.is_delta {
                    if let Some(sz) = info.download_size {
                        store.tr_args(
                            "updaterSettingsDescAvailableSize",
                            &[("size", &format_update_bytes(sz))],
                        )
                    } else {
                        store.tr_args(
                            "updaterSettingsDescAvailable",
                            &[("version", &info.version)],
                        )
                    }
                } else {
                    store.tr_args(
                        "updaterSettingsDescAvailable",
                        &[("version", &info.version)],
                    )
                };
                let notice = (!info.can_install)
                    .then(|| blocked_banner_key(info.blocked_reason))
                    .flatten();
                (
                    Some(store.tr_args(
                        "updaterSettingsStatusAvailable",
                        &[("version", &info.version)],
                    )),
                    if blocked {
                        StatusPillTone::Amber
                    } else {
                        StatusPillTone::Accent
                    },
                    desc,
                    true,
                    Some((
                        store.tr(primary_available_action_key(
                            info.can_install,
                            info.blocked_reason,
                        )),
                        BVar::Primary,
                        true,
                        1u8,
                    )),
                    None,
                    notice,
                )
            }
            DesktopUpdateState::Downloading {
                info,
                received,
                total,
            } => {
                let pct = download_percent(*received, *total);
                let pill = match pct {
                    Some(p) => store.tr_args(
                        "updaterSettingsStatusDownloading",
                        &[("pct", &p.to_string())],
                    ),
                    None => store.tr("updaterSettingsStatusDownloadingPlain"),
                };
                let bytes_lbl = match (total, pct) {
                    (Some(tot), Some(p)) => format!(
                        "{} / {} · {}%",
                        format_update_bytes(*received),
                        format_update_bytes(*tot),
                        p
                    ),
                    _ => format_update_bytes(*received),
                };
                let prog_lbl = store.tr_args(
                    if info.is_delta {
                        "updaterSettingsProgressLabel"
                    } else {
                        "updaterSettingsProgressLabelFull"
                    },
                    &[("current", &info.current_version), ("next", &info.version)],
                );
                (
                    Some(pill),
                    StatusPillTone::Accent,
                    store.tr("updaterSettingsDescDownloading"),
                    false,
                    None,
                    Some((prog_lbl, bytes_lbl, pct.unwrap_or(20))),
                    None,
                )
            }
            DesktopUpdateState::ReadyToRestart(info) => (
                Some(store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)])),
                StatusPillTone::Green,
                store.tr_args("updaterSettingsDescReady", &[("version", &info.version)]),
                true,
                Some((store.tr("updaterActionRestart"), BVar::Primary, true, 2u8)),
                None,
                None,
            ),
            DesktopUpdateState::Installing(info) => (
                Some(store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)])),
                StatusPillTone::Green,
                store.tr("updaterActionInstalling"),
                false,
                Some((
                    store.tr("updaterActionInstalling"),
                    BVar::Primary,
                    false,
                    2u8,
                )),
                None,
                None,
            ),
            DesktopUpdateState::Skipped(info) => (
                Some(store.tr_args(
                    "updaterSettingsStatusSkipped",
                    &[("version", &info.version)],
                )),
                StatusPillTone::Neutral,
                store.tr_args("updaterSettingsDescSkipped", &[("version", &info.version)]),
                true,
                Some((
                    if info.can_install {
                        store.tr_args(
                            "updaterSettingsInstallSkippedBtn",
                            &[("version", &info.version)],
                        )
                    } else {
                        store.tr(primary_available_action_key(false, info.blocked_reason))
                    },
                    BVar::Secondary,
                    true,
                    1u8,
                )),
                None,
                None,
            ),
            DesktopUpdateState::Failed { message, .. } => (
                Some(store.tr("updaterSettingsStatusError")),
                StatusPillTone::Error,
                store.tr_args("updaterSettingsDescError", &[("error", message)]),
                false,
                Some((store.tr("updaterActionRetry"), BVar::Secondary, true, 3u8)),
                None,
                None,
            ),
        };

        let mut title_row = ui_row(8.0)
            .items_center()
            .flex_wrap()
            .child(
                tsb(store.tr("updaterSettingsAppName"), title_sz, P::ink()).line_height(px(22.0)),
            )
            .child(
                tm(format!("v{cur_ver}"), 12.0, P::ink3())
                    .test_id("about-update-current-version-pill")
                    .tabular_nums(),
            );
        if let Some(pl) = pill_label {
            title_row = title_row.child(status_pill("about-update-status-pill", pl, pill_tone));
        }

        let info_col = ui_row(12.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(oarchat_app_icon_squircle(44.0))
            .child(
                ui_col(3.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(title_row)
                    .child(tc(desc_text, desc_sz, P::ink3()).line_height(px(desc_lh))),
            );

        let mut actions = ui_row(8.0).flex_shrink_0().items_center();
        if matches!(st, DesktopUpdateState::Failed { .. }) {
            actions = actions.child(oarchat_action_button(
                "about-update-website-btn",
                None,
                store.t("updaterActionOpenWebsite"),
                BVar::Secondary,
                vp,
                true,
                false,
                false,
                move || open_official_download_page(store),
            ));
        } else if show_notes_btn {
            actions = actions.child(oarchat_action_button(
                "about-update-notes-btn",
                None,
                store.t("updaterSettingsViewNotesBtn"),
                BVar::Secondary,
                vp,
                true,
                false,
                false,
                move || store.overlay.set(Some(Ov::DesktopUpdateDialog)),
            ));
        }
        if let Some((lbl, var, enabled, action_kind)) = pri_spec {
            actions = actions.child(dynamic(move || {
                let eff_var = if var == BVar::Primary && store.overlay.get().is_some() {
                    BVar::Secondary
                } else {
                    var
                };
                oarchat_action_button(
                    "about-update-primary-btn",
                    None,
                    lbl.clone(),
                    eff_var,
                    vp,
                    enabled,
                    compact,
                    false,
                    move || match action_kind {
                        1 => start_update_download(store),
                        2 => install_and_restart_update(store),
                        3 => retry_failed_update(store),
                        _ => check_for_updates(store, true),
                    },
                )
            }));
        }

        let top_row = if compact {
            ui_col(12.0)
                .test_id("about-update-status-row")
                .w_full()
                .px(px(16.0))
                .py(px(16.0))
                .child(info_col)
                .child(actions)
        } else {
            ui_row(14.0)
                .test_id("about-update-status-row")
                .w_full()
                .min_h(px(74.0))
                .px(px(16.0))
                .py(px(14.0))
                .items_center()
                .justify_between()
                .child(info_col)
                .child(actions)
        };

        // Row 2: Auto-download & install on quit switch (quiet toggle, zero toast)
        let auto_row = ui_row(12.0)
            .test_id("about-update-auto-row")
            .w_full()
            .min_h(px(58.0))
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tm(store.tr("updaterSettingsAutoTitle"), title_sz, P::ink())
                            .line_height(px(22.0)),
                    )
                    .child(
                        tc(store.tr("updaterSettingsAutoDesc"), desc_sz, P::ink3())
                            .line_height(px(desc_lh)),
                    ),
            )
            .child(oarchat_switch(
                "about-update-auto-switch",
                store.desktop_update_auto_download,
                move |next| set_auto_download_pref(store, next),
            ));

        let mut card = view()
            .test_id("about-software-updates-card")
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_col()
            .child(top_row);

        if let Some(notice_key) = blocked_notice_key {
            card = card.child(
                ui_row(9.0)
                    .test_id("about-update-blocked-banner")
                    .w_full()
                    .px(px(16.0))
                    .py(px(11.0))
                    .bg(P::amber_soft())
                    .border_t_1()
                    .border_color(P::amber_border())
                    .items_start()
                    .child(view().pt(px(2.0)).flex_shrink_0().child(tide_icon(
                        I::AlertTriangle,
                        14.5,
                        P::amber_text(),
                    )))
                    .child(
                        tc(store.tr(notice_key), 12.0, P::amber_text())
                            .line_height(px(18.0))
                            .flex_1(),
                    ),
            );
        }

        if let Some((prog_lbl, bytes_lbl, pct)) = progress_meta {
            card = card.child(
                ui_col(6.0)
                    .test_id("about-update-progress-strip")
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .bg(P::subtle())
                    .border_t_1()
                    .border_color(P::line())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(tc(prog_lbl, 12.0, P::ink2()))
                            .child(tm(bytes_lbl, 11.0, P::ink3()).tabular_nums()),
                    )
                    .child(progress_bar_track(pct)),
            );
        }

        card = card
            .child(view().w_full().pl(px(16.0)).child(ui_divider()))
            .child(auto_row);

        // Optional Row 3: Stable / Beta channel segmented control (shown whenever beta channel is declared)
        if beta_avail {
            let seg_btn = |tid: &'static str, ch: DesktopUpdateChannel, lbl_key: &'static str| {
                let active = channel == ch;
                let b = ui_pressable(tid, move || set_update_channel_pref(store, ch))
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(R::XS))
                    .bg(if active {
                        P::surface()
                    } else {
                        P::transparent()
                    })
                    .items_center()
                    .justify_center()
                    .child(tm(
                        store.tr(lbl_key),
                        12.0,
                        if active { P::ink() } else { P::ink3() },
                    ));
                if active {
                    b.border_1().border_color(P::line()).shadow_2xs()
                } else {
                    with_row_press_feedback_touch(b, vp.is_touch)
                }
            };
            let seg = ui_row(2.0)
                .p(px(2.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(seg_btn(
                    "about-update-channel-stable",
                    DesktopUpdateChannel::Stable,
                    "updaterSettingsChannelStable",
                ))
                .child(seg_btn(
                    "about-update-channel-beta",
                    DesktopUpdateChannel::Beta,
                    "updaterSettingsChannelBeta",
                ));
            let ch_row = ui_row(12.0)
                .test_id("about-update-channel-row")
                .w_full()
                .min_h(px(58.0))
                .px(px(16.0))
                .py(px(12.0))
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            tm(store.tr("updaterSettingsChannelTitle"), title_sz, P::ink())
                                .line_height(px(22.0)),
                        )
                        .child(
                            tc(store.tr("updaterSettingsChannelDesc"), desc_sz, P::ink3())
                                .line_height(px(desc_lh)),
                        ),
                )
                .child(seg);
            card = card
                .child(view().w_full().pl(px(16.0)).child(ui_divider()))
                .child(ch_row);
        }

        ui_col(8.0)
            .w_full()
            .child(tsb(
                store.tr("updaterSettingsSectionTitle"),
                T::CAPTION,
                P::ink3(),
            ))
            .child(card)
    }))
}

/// Touch-native Settings → Advanced / About "Software Updates" card for iOS & Android.
/// Uses full-width >= 44pt tappable rows with ChevronRight, Carbon Squircle icon,
/// single full-width Primary CTA, and safe wrapping at 320px @ 130% text scale.
pub fn mobile_updater_settings_card(store: ClientStore, _narrow_row: bool) -> View {
    if !is_mobile_updater_active() {
        return view();
    }
    view().w_full().child(dynamic(move || {
        let vp = store.viewport.get_untracked();
        let _loc = store.locale.get();
        let st = store.desktop_update_state.get();
        let cur_ver = store.desktop_app_version.get();
        let checked_recently = store.desktop_update_last_checked_at.get().is_some();
        let android_env = is_android_updater_env();

        let (pill_label, pill_tone, desc_text, row_opens_dialog, cta_spec, progress_meta) =
            match &st {
                DesktopUpdateState::Idle => (
                    None,
                    StatusPillTone::Neutral,
                    store.tr("updaterSettingsDescIdle"),
                    false,
                    None,
                    None,
                ),
                DesktopUpdateState::Checking => (
                    Some(store.tr("updaterSettingsStatusChecking")),
                    StatusPillTone::Neutral,
                    store.tr("updaterSettingsDescChecking"),
                    false,
                    None,
                    None,
                ),
                DesktopUpdateState::UpToDate { .. } => (
                    Some(store.tr("updaterSettingsStatusUpToDate")),
                    StatusPillTone::Green,
                    if checked_recently {
                        store.tr("updaterSettingsDescCheckedJustNow")
                    } else {
                        store.tr("updaterSettingsDescUpToDate")
                    },
                    false,
                    None,
                    None,
                ),
                DesktopUpdateState::Available(info) => {
                    let sub = if android_env {
                        store.tr_args(
                            "updaterMobileCardAvailableSubAndroid",
                            &[("current", &info.current_version)],
                        )
                    } else {
                        store.tr_args(
                            "updaterMobileCardAvailableSubIos",
                            &[("current", &info.current_version)],
                        )
                    };
                    (
                        Some(store.tr_args(
                            "updaterSettingsStatusAvailable",
                            &[("version", &info.version)],
                        )),
                        StatusPillTone::Accent,
                        sub,
                        true,
                        Some((
                            store.tr(primary_available_action_key(
                                info.can_install,
                                info.blocked_reason,
                            )),
                            BVar::Primary,
                            true,
                            1u8,
                        )),
                        None,
                    )
                }
                DesktopUpdateState::Downloading {
                    info,
                    received,
                    total,
                } => {
                    let pct = download_percent(*received, *total);
                    let pill = match pct {
                        Some(p) => store.tr_args(
                            "updaterSettingsStatusDownloading",
                            &[("pct", &p.to_string())],
                        ),
                        None => store.tr("updaterSettingsStatusDownloadingPlain"),
                    };
                    let bytes_lbl = match (total, pct) {
                        (Some(tot), Some(p)) => format!(
                            "{} / {} · {}%",
                            format_update_bytes(*received),
                            format_update_bytes(*tot),
                            p
                        ),
                        _ => format_update_bytes(*received),
                    };
                    let prog_lbl = store.tr_args(
                        "updaterDialogVersionDiff",
                        &[("current", &info.current_version), ("next", &info.version)],
                    );
                    (
                        Some(pill),
                        StatusPillTone::Accent,
                        store.tr("updaterSettingsDescDownloading"),
                        true,
                        None,
                        Some((prog_lbl, bytes_lbl, pct.unwrap_or(20))),
                    )
                }
                DesktopUpdateState::ReadyToRestart(info) => (
                    Some(
                        store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)]),
                    ),
                    StatusPillTone::Green,
                    store.tr("updaterMobileCardReadySubAndroid"),
                    true,
                    Some((
                        store.tr_args("updaterActionInstallApkNow", &[("version", &info.version)]),
                        BVar::Primary,
                        true,
                        2u8,
                    )),
                    None,
                ),
                DesktopUpdateState::Installing(info) => (
                    Some(
                        store.tr_args("updaterSettingsStatusReady", &[("version", &info.version)]),
                    ),
                    StatusPillTone::Green,
                    store.tr("updaterActionInstalling"),
                    false,
                    Some((
                        store.tr("updaterActionInstalling"),
                        BVar::Primary,
                        false,
                        2u8,
                    )),
                    None,
                ),
                DesktopUpdateState::Skipped(info) => (
                    Some(store.tr_args(
                        "updaterSettingsStatusSkipped",
                        &[("version", &info.version)],
                    )),
                    StatusPillTone::Neutral,
                    store.tr_args("updaterSettingsDescSkipped", &[("version", &info.version)]),
                    true,
                    Some((
                        store.tr(primary_available_action_key(
                            info.can_install,
                            info.blocked_reason,
                        )),
                        BVar::Secondary,
                        true,
                        1u8,
                    )),
                    None,
                ),
                DesktopUpdateState::Failed { info, message, .. } => (
                    Some(store.tr("updaterSettingsStatusError")),
                    StatusPillTone::Error,
                    store.tr_args("updaterSettingsDescError", &[("error", message)]),
                    info.is_some(),
                    Some((store.tr("updaterActionRetry"), BVar::Secondary, true, 3u8)),
                    None,
                ),
            };

        let mut title_row = ui_row(6.0)
            .items_center()
            .flex_wrap()
            .child(tsb(store.tr("updaterSettingsAppName"), 15.0, P::ink()).line_height(px(22.0)))
            .child(
                tm(format!("v{cur_ver}"), 12.0, P::ink3())
                    .test_id("mobile-update-current-version")
                    .tabular_nums(),
            );
        if let Some(pl) = pill_label {
            title_row = title_row.child(status_pill("mobile-update-status-pill", pl, pill_tone));
        }

        let hero_row = with_row_press_feedback_touch(
            ui_pressable("mobile-update-status-row", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                if row_opens_dialog {
                    store.overlay.set(Some(Ov::DesktopUpdateDialog));
                } else {
                    check_for_updates(store, true);
                }
            })
            .w_full()
            .min_h(px(64.0))
            .px(px(16.0))
            .py(px(14.0))
            .flex_row()
            .gap(px(12.0))
            .items_center()
            .justify_between()
            .child(oarchat_app_icon_squircle(40.0))
            .child(
                ui_col(3.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(title_row)
                    .child(tc(desc_text, 13.0, P::ink3()).line_height(px(19.0))),
            )
            .child(tide_icon(I::ChevronRight, 16.0, P::ink3())),
            true,
        );

        let mut card = view()
            .test_id("mobile-software-updates-card")
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_col()
            .child(hero_row);

        if let Some((prog_lbl, bytes_lbl, pct)) = progress_meta {
            card = card.child(
                ui_col(6.0)
                    .test_id("mobile-update-progress-strip")
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .bg(P::subtle())
                    .border_t_1()
                    .border_color(P::line())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(tc(prog_lbl, 12.0, P::ink2()).tabular_nums())
                            .child(tm(bytes_lbl, 12.0, P::ink3()).tabular_nums()),
                    )
                    .child(progress_bar_track(pct)),
            );
        }

        let is_failed = matches!(st, DesktopUpdateState::Failed { .. });
        if let Some((lbl, var, enabled, action_kind)) = cta_spec {
            let touch_vp = ViewportProfile {
                is_touch: true,
                ..vp
            };
            let cta = dynamic(move || {
                let eff_var = if var == BVar::Primary && store.overlay.get().is_some() {
                    BVar::Secondary
                } else {
                    var
                };
                oarchat_action_button(
                    "mobile-update-primary-btn",
                    None,
                    lbl.clone(),
                    eff_var,
                    touch_vp,
                    enabled,
                    true,
                    false,
                    move || match action_kind {
                        1 => start_update_download(store),
                        2 => install_and_restart_update(store),
                        3 => retry_failed_update(store),
                        _ => check_for_updates(store, true),
                    },
                )
                .w_full()
                .min_h(px(44.0))
            });
            let mut cta_col = ui_col(8.0).w_full().child(cta);
            if is_failed && android_env {
                cta_col = cta_col.child(
                    oarchat_action_button(
                        "mobile-update-website-btn",
                        None,
                        store.t("updaterActionOpenWebsite"),
                        BVar::Secondary,
                        touch_vp,
                        true,
                        true,
                        false,
                        move || open_official_download_page(store),
                    )
                    .w_full()
                    .min_h(px(44.0)),
                );
            } else if is_failed && !android_env && configured_ios_app_store_url().is_some() {
                cta_col = cta_col.child(
                    oarchat_action_button(
                        "mobile-update-appstore-btn",
                        None,
                        store.t("updaterActionOpenAppStore"),
                        BVar::Secondary,
                        touch_vp,
                        true,
                        true,
                        false,
                        move || open_official_download_page(store),
                    )
                    .w_full()
                    .min_h(px(44.0)),
                );
            }
            card = card.child(
                view()
                    .w_full()
                    .px(px(16.0))
                    .pt(px(2.0))
                    .pb(px(14.0))
                    .child(cta_col),
            );
        }

        ui_col(8.0)
            .w_full()
            .child(tsb(
                store.tr("updaterSettingsSectionTitle"),
                T::CAPTION,
                P::ink3(),
            ))
            .child(card)
    }))
}

#[cfg(all(
    test,
    any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )
))]
mod tests {
    use super::*;

    #[test]
    fn formats_update_sizes_and_percentages_cleanly() {
        assert_eq!(format_update_bytes(512), "512\u{00A0}B");
        assert_eq!(format_update_bytes(850_000), "850\u{00A0}KB");
        assert_eq!(format_update_bytes(4_200_000), "4.2\u{00A0}MB");
        assert_eq!(format_update_bytes(1_250_000_000), "1.25\u{00A0}GB");
        assert_eq!(download_percent(2_100_000, Some(4_200_000)), Some(50));
        assert_eq!(download_percent(5_000_000, Some(4_200_000)), Some(100));
        assert_eq!(download_percent(100, Some(0)), None);
        assert_eq!(download_percent(100, None), None);
    }

    #[test]
    fn github_updater_config_resolves_oarchat_manifest() {
        let mut cfg = nsh_updater::Config::default();
        cfg.id = "com.omachat.omachatApp".to_string();
        cfg.version = "1.0.0".to_string();
        cfg.github = Some(GITHUB_REPO.to_string());
        cfg.validate().expect("valid GitHub updater config");
        assert_eq!(cfg.manifest_url(), GITHUB_LATEST_MANIFEST_URL);

        let platform = nsh_updater::platform();
        let manifest = serde_json::to_vec(&serde_json::json!({
            "id": "com.omachat.omachatApp",
            "version": "1.1.0",
            "notes": "### Highlights\n- Desktop self-updater",
            "platforms": {
                platform.clone(): {
                    "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v1.1.0/OarChat-1.1.0-{platform}.tar.gz"),
                    "sha256": "deadbeef",
                    "size": 12_345_678,
                    "deltas": [{
                        "from": "1.0.0",
                        "base": "aaaa",
                        "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v1.1.0/OarChat-1.1.0-{platform}.from-1.0.0.patch"),
                        "sha256": "bbbb",
                        "size": 4_200_000,
                        "result": "cccc"
                    }]
                }
            }
        }))
        .unwrap();

        let available = cfg
            .check(&manifest, None, &platform)
            .expect("manifest check succeeds")
            .expect("newer version offered");
        assert_eq!(available.version, "1.1.0");
        assert_eq!(available.size, Some(12_345_678));
        assert_eq!(available.delta.as_ref().map(|d| d.size), Some(4_200_000));

        // Same version returns None (up to date)
        cfg.version = "1.1.0".to_string();
        assert!(cfg.check(&manifest, None, &platform).unwrap().is_none());
    }

    #[test]
    fn updater_prefs_persist_and_reload_from_data_dir() {
        let dir = std::env::temp_dir().join(format!("oarchat-updater-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let reloaded = engine::test_prefs_roundtrip(&dir);
        assert!(!reloaded.auto_download);
        assert_eq!(reloaded.channel, "beta");
        assert_eq!(reloaded.skipped_version.as_deref(), Some("1.1.0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_install_fails_closed_without_trusted_public_key() {
        assert!(!engine::can_self_install_verified(true, false));
        assert!(!engine::can_self_install_verified(false, true));
        assert!(!engine::can_self_install_verified(false, false));
        assert!(engine::can_self_install_verified(true, true));

        // Unsigned builds always fall back to the official website download page, never arbitrary URLs.
        assert_eq!(
            engine::safe_fallback_url(
                Some("https://github.com/OarChat/OarChat/releases/download/v1.1.0/app.dmg"),
                false
            ),
            OFFICIAL_DOWNLOAD_URL
        );
        assert_eq!(
            engine::safe_fallback_url(Some("https://evil.example/payload.dmg"), true),
            OFFICIAL_DOWNLOAD_URL
        );
        assert_eq!(
            engine::safe_fallback_url(Some(OFFICIAL_DOWNLOAD_URL), false),
            OFFICIAL_DOWNLOAD_URL
        );
        assert_eq!(
            engine::safe_fallback_url(
                Some("https://github.com/OarChat/OarChat/releases/tag/v1.1.0"),
                true
            ),
            "https://github.com/OarChat/OarChat/releases/tag/v1.1.0"
        );
    }

    #[test]
    fn check_coordinator_serializes_silent_manual_channel_switch_and_ready_to_restart() {
        let mut coord = engine::CheckCoordinator::default();
        let idle = DesktopUpdateState::Idle;

        // 1. Silent check starts and blocks a second overlapping silent check.
        let d1 = coord.request_check(&idle, false, DesktopUpdateChannel::Stable);
        let seq1 = match d1 {
            engine::CheckDecision::StartNew { seq, channel } => {
                assert_eq!(channel, DesktopUpdateChannel::Stable);
                seq
            }
            other => panic!("expected StartNew, got {other:?}"),
        };
        assert_eq!(
            coord.request_check(&idle, false, DesktopUpdateChannel::Stable),
            engine::CheckDecision::Ignore
        );

        // 2. Manual check on the SAME channel merges into the in-flight silent check.
        assert_eq!(
            coord.request_check(&idle, true, DesktopUpdateChannel::Stable),
            engine::CheckDecision::MergedIntoInFlight {
                set_checking_state: true,
            }
        );
        // If presenter does not fire, manual fallback now runs on Stable.
        assert_eq!(
            coord.should_run_manual_fallback(seq1, &idle),
            Some(DesktopUpdateChannel::Stable)
        );
        // If presenter DOES fire, it observes the merged manual intent.
        assert_eq!(
            coord.on_presenter_called(&idle),
            Some((seq1, true, DesktopUpdateChannel::Stable))
        );
        assert_eq!(coord.should_run_manual_fallback(seq1, &idle), None);
        assert_eq!(coord.finish_check(seq1), (false, None));

        // 3. Silent check on Stable followed by manual check on Beta supersedes Stable & queues Beta.
        let seq2 = match coord.request_check(&idle, false, DesktopUpdateChannel::Stable) {
            engine::CheckDecision::StartNew { seq, .. } => seq,
            other => panic!("expected StartNew, got {other:?}"),
        };
        assert_eq!(
            coord.request_check(&idle, true, DesktopUpdateChannel::Beta),
            engine::CheckDecision::QueuedBehindSuperseded {
                set_checking_state: true,
            }
        );
        // Late presenter callback from the superseded Stable check is ignored.
        assert_eq!(coord.on_presenter_called(&idle), None);
        assert_eq!(coord.can_commit_manifest_result(seq2, &idle), None);
        assert_eq!(coord.should_run_readonly_manifest_check(seq2, &idle), None);
        // Finishing seq2 drains the queued Beta manual check.
        assert_eq!(
            coord.finish_check(seq2),
            (
                true,
                Some(engine::PendingCheck {
                    manual: true,
                    channel: DesktopUpdateChannel::Beta,
                })
            )
        );

        // 4. ReadyToRestart blocks silent checks and only opens the dialog for manual checks.
        let ready = DesktopUpdateState::ReadyToRestart(DesktopUpdateInfo {
            version: "1.2.0".into(),
            current_version: "1.0.0".into(),
            notes: None,
            parsed_notes: None,
            url: GITHUB_RELEASES_URL.into(),
            can_install: true,
            blocked_reason: InstallBlockedReason::None,
            is_signed: true,
            is_delta: false,
            download_size: None,
            platform_label: "macOS arm64".into(),
        });
        assert_eq!(
            coord.request_check(&ready, false, DesktopUpdateChannel::Stable),
            engine::CheckDecision::Ignore
        );
        assert_eq!(
            coord.request_check(&ready, true, DesktopUpdateChannel::Stable),
            engine::CheckDecision::OpenDialogOnly
        );
    }

    #[test]
    fn presenter_callback_returns_consumed_true_when_superseded_and_unsigned_never_self_installs() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn PresenterCallbackContractFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_update_auto_download.set(true);
            store.desktop_update_state.set(DesktopUpdateState::Idle);
            store.overlay.set(None);

            // 1. Start a Stable check, then switch channel to Beta (superseding Stable).
            //    When the stale Stable presenter callback fires, it MUST return `true`
            //    (consumed with no UI) so NSH's `prompt_for_update` does NOT open `ask_in_alert`,
            //    and MUST NOT mutate UI state or store a prompt handle.
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                rt.prompt = None;
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    false,
                    DesktopUpdateChannel::Stable,
                );
                rt.coordinator
                    .on_channel_changed(DesktopUpdateChannel::Beta);
            });

            let consumed_superseded = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.1.0-stale",
                    notes: Some("stale channel release"),
                    can_install: true,
                },
                None,
            );
            assert!(
                consumed_superseded,
                "superseded presenter MUST return true (consumed) so NSH never pops default alert"
            );
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                DesktopUpdateState::Idle,
                "superseded presenter must not mutate desktop_update_state"
            );
            assert_eq!(store.overlay.get_untracked(), None);

            // 2. Active unsigned manual check (missing publicKey):
            //    Presenter returns `true`, sets `can_install = false`, `is_signed = false`,
            //    `url = OFFICIAL_DOWNLOAD_URL`, never auto-downloads even with auto_download = true.
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    true,
                    DesktopUpdateChannel::Stable,
                );
            });
            let consumed_unsigned = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.2.0",
                    notes: Some("unsigned release"),
                    can_install: true,
                },
                None,
            );
            assert!(consumed_unsigned);
            match store.desktop_update_state.get_untracked() {
                DesktopUpdateState::Available(info) => {
                    assert_eq!(info.version, "1.2.0");
                    assert!(
                        !info.can_install,
                        "unsigned build must disallow self-install"
                    );
                    assert!(!info.is_signed);
                    assert_eq!(info.url, OFFICIAL_DOWNLOAD_URL);
                }
                other => panic!("expected Available (read-only), got {other:?}"),
            }
            assert_eq!(store.overlay.get_untracked(), Some(Ov::DesktopUpdateDialog));

            view().child(text("presenter-contract-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<PresenterCallbackContractFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start PresenterCallbackContractFixture");
        app.wait_for("text:presenter-contract-ok")
            .expect("presenter callback contract regression passed");
    }

    #[test]
    fn download_start_invalidates_concurrent_silent_check_and_blocks_late_presenter_or_manifest() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn DownloadInvalidatesSilentCheckFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_update_auto_download.set(true);
            let avail_info = DesktopUpdateInfo {
                version: "1.2.0".into(),
                current_version: "1.0.0".into(),
                notes: Some("Release 1.2.0".into()),
                parsed_notes: None,
                url: GITHUB_RELEASES_URL.into(),
                can_install: true,
                blocked_reason: InstallBlockedReason::None,
                is_signed: true,
                is_delta: false,
                download_size: Some(4_096),
                platform_label: "macOS arm64".into(),
            };
            store
                .desktop_update_state
                .set(DesktopUpdateState::Available(avail_info.clone()));

            // 1. Background periodic silent check begins while `Available(1.2.0)` is displayed.
            let mut silent_seq = 0;
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                if let engine::CheckDecision::StartNew { seq, .. } = rt.coordinator.request_check(
                    &DesktopUpdateState::Available(avail_info.clone()),
                    false,
                    DesktopUpdateChannel::Stable,
                ) {
                    silent_seq = seq;
                }
            });
            assert!(silent_seq > 0);

            // 2. User starts downloading 1.2.0 -> coordinator invalidates concurrent silent check.
            let downloading_state = DesktopUpdateState::Downloading {
                info: avail_info.clone(),
                received: 1_024,
                total: Some(4_096),
            };
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator.on_download_started();
            });
            store.desktop_update_state.set(downloading_state.clone());

            // 3. Late presenter callback AND late manifest result from silent check MUST NOT
            //    overwrite `Downloading` (nor kick off a second download) and presenter MUST
            //    return `true` (consumed) so NSH never pops a fallback OS dialog.
            let consumed = engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.3.0-late",
                    notes: Some("late silent check"),
                    can_install: true,
                },
                None,
            );
            assert!(consumed);
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                downloading_state,
                "late presenter must not overwrite active Downloading state"
            );
            global::<engine::UpdaterRuntime>().with_untracked(|rt| {
                assert_eq!(
                    rt.coordinator
                        .can_commit_manifest_result(silent_seq, &downloading_state),
                    None
                );
                assert_eq!(
                    rt.coordinator
                        .should_run_readonly_manifest_check(silent_seq, &downloading_state),
                    None
                );
            });

            // 4. Even if a silent check were somehow still marked non-superseded when state
            //    is ReadyToRestart, late presenter MUST reject and leave ReadyToRestart intact.
            let ready_state = DesktopUpdateState::ReadyToRestart(avail_info);
            store.desktop_update_state.set(ready_state.clone());
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                let _ = rt.coordinator.request_check(
                    &DesktopUpdateState::Idle,
                    false,
                    DesktopUpdateChannel::Stable,
                );
            });
            assert!(engine::present_update_payload(
                store,
                engine::UpdatePromptPayload {
                    current_version: "1.0.0",
                    version: "1.4.0-late",
                    notes: None,
                    can_install: true,
                },
                None,
            ));
            assert_eq!(
                store.desktop_update_state.get_untracked(),
                ready_state,
                "late presenter must never overwrite ReadyToRestart"
            );

            view().child(text("download-invalidates-silent-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DownloadInvalidatesSilentCheckFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start DownloadInvalidatesSilentCheckFixture");
        app.wait_for("text:download-invalidates-silent-ok")
            .expect("download-start silent-check invalidation regression passed");
    }

    #[test]
    fn concurrent_prefs_writes_are_serialized_atomic_and_preserve_latest_value() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        let dir = std::env::temp_dir().join(format!(
            "oarchat-updater-prefs-concurrent-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");

        let queue = Arc::new(engine::PrefsWriteQueue::new());
        let done = Arc::new(AtomicBool::new(false));
        let reader_dir = dir.clone();
        let reader_done = done.clone();
        let reader_handle = std::thread::spawn(move || {
            let path = reader_dir.join("updater_prefs.json");
            while !reader_done.load(Ordering::Acquire) {
                if let Ok(bytes) = std::fs::read(&path) {
                    assert!(
                        serde_json::from_slice::<engine::UpdaterPrefs>(&bytes).is_ok(),
                        "atomic prefs write must never expose truncated or corrupted JSON: {:?}",
                        String::from_utf8_lossy(&bytes)
                    );
                }
            }
        });

        let mut handles = Vec::new();
        for i in 0..40u32 {
            let q = queue.clone();
            let d = dir.clone();
            let prefs = engine::UpdaterPrefs {
                auto_download: i % 2 == 0,
                channel: if i % 3 == 0 {
                    "beta".to_string()
                } else {
                    "stable".to_string()
                },
                skipped_version: Some(format!("1.0.{i}")),
            };
            if q.enqueue(d, prefs) {
                handles.push(std::thread::spawn(move || q.drain_blocking()));
            }
        }
        // Final deterministic write representing the latest user preference toggle.
        let latest = engine::UpdaterPrefs {
            auto_download: false,
            channel: "beta".to_string(),
            skipped_version: Some("9.9.9-final".to_string()),
        };
        if queue.enqueue(dir.clone(), latest.clone()) {
            handles.push(std::thread::spawn({
                let q = queue.clone();
                move || q.drain_blocking()
            }));
        }
        for h in handles {
            h.join().expect("prefs writer thread");
        }
        done.store(true, Ordering::Release);
        reader_handle.join().expect("prefs reader thread");

        let on_disk = engine::UpdaterPrefs::load_from(Some(&dir));
        assert_eq!(
            on_disk.auto_download, latest.auto_download,
            "latest auto_download preference must win"
        );
        assert_eq!(
            on_disk.channel, latest.channel,
            "latest channel preference must win"
        );
        assert_eq!(
            on_disk.skipped_version, latest.skipped_version,
            "latest skipped_version preference must win"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn settings_card_manual_check_survives_owner_disposal_and_never_sticks_in_checking() {
        use nsh_engine::{EngineConfig, FetchEvent, FetchEvents, FetchTask, HttpHead, Network};
        use nsh_testing::{Headless, windowed_root};
        use std::sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        };
        use std::time::Duration;

        struct NoopFetchTask;
        impl FetchTask for NoopFetchTask {
            fn send(&mut self, _: Vec<u8>) {}
            fn finish(&mut self) {}
            fn pause(&mut self, _: bool) {}
            fn cancel(self: Box<Self>) {}
        }

        enum MockResponse {
            OkJson(Vec<u8>),
            Fail(&'static str),
        }

        struct MockUpdaterNetwork {
            response: Arc<Mutex<MockResponse>>,
            hits: Arc<AtomicUsize>,
        }

        impl Network for MockUpdaterNetwork {
            fn fetch(
                &self,
                request: nsh_core::platform::HttpRequest,
                mut events: FetchEvents,
            ) -> Box<dyn FetchTask> {
                self.hits.fetch_add(1, Ordering::SeqCst);
                let reply = match &*self.response.lock().unwrap() {
                    MockResponse::OkJson(bytes) => Ok(bytes.clone()),
                    MockResponse::Fail(msg) => Err((*msg).to_string()),
                };
                let url = request.url;
                // Deliver asynchronously after the reactive flush so the settings card's
                // `dynamic` re-render disposes the clicked button's `Owner` while the
                // HTTP request is in flight (the exact trigger that previously cancelled
                // the updater task and permanently stranded the UI in `Checking`).
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(20));
                    match reply {
                        Ok(body) => {
                            events(FetchEvent::Head(HttpHead {
                                status: 200,
                                status_text: "OK".into(),
                                redirected: false,
                                url,
                                headers: vec![("content-type".into(), "application/json".into())],
                            }));
                            events(FetchEvent::Data(body));
                            events(FetchEvent::End);
                        }
                        Err(err) => {
                            events(FetchEvent::Failed(err));
                        }
                    }
                });
                Box::new(NoopFetchTask)
            }
        }

        let platform = nsh_updater::platform();
        let make_manifest = |ver: &str| {
            serde_json::to_vec(&serde_json::json!({
                "id": "com.omachat.omachatApp",
                "version": ver,
                "notes": format!("### Release {ver}\n- Fix stuck update check"),
                "platforms": {
                    platform.clone(): {
                        "url": format!("https://github.com/{GITHUB_REPO}/releases/download/v{ver}/OarChat-{ver}-{platform}.tar.gz"),
                        "sha256": "deadbeef",
                        "size": 12_345_678
                    }
                }
            }))
            .unwrap()
        };

        let response = Arc::new(Mutex::new(MockResponse::OkJson(make_manifest("1.0.1"))));
        let hits = Arc::new(AtomicUsize::new(0));

        #[component]
        fn SettingsCardManualCheckFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.desktop_app_version.set("1.0.1".into());
            store.desktop_update_state.set(DesktopUpdateState::Idle);
            store.overlay.set(None);
            global::<engine::UpdaterRuntime>().update(|rt| {
                rt.coordinator = engine::CheckCoordinator::default();
                rt.packaged = None;
                rt.packaged_loaded = true;
                rt.prompt = None;
            });

            // Mount inside a `dynamic` that reads `desktop_update_state` (mirroring
            // `settings_about`), so clicking `about-update-primary-btn` immediately
            // disposes the button's `Owner` on the transition `Idle -> Checking`.
            let card = dynamic(move || {
                let _ = store.desktop_update_state.get();
                desktop_updater_settings_card(store, false, false)
            });
            let state_probe = dynamic(move || {
                let tag = match store.desktop_update_state.get() {
                    DesktopUpdateState::Idle => "state:idle".to_string(),
                    DesktopUpdateState::Checking => "state:checking".to_string(),
                    DesktopUpdateState::UpToDate { current_version } => {
                        format!("state:up_to_date:{current_version}")
                    }
                    DesktopUpdateState::Available(info) => {
                        format!(
                            "state:available:{}:overlay={}",
                            info.version,
                            matches!(store.overlay.get(), Some(Ov::DesktopUpdateDialog))
                        )
                    }
                    DesktopUpdateState::Failed { message, .. } => {
                        format!("state:failed:{message}")
                    }
                    other => format!("state:other:{other:?}"),
                };
                text(tag)
            });

            view()
                .w(px(760.0))
                .flex_col()
                .gap(px(8.0))
                .child(card)
                .child(state_probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<SettingsCardManualCheckFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(800.0), Points(480.0));
        cfg.network = Some(Arc::new(MockUpdaterNetwork {
            response: response.clone(),
            hits: hits.clone(),
        }));
        let mut app = Headless::start(cfg).expect("start SettingsCardManualCheckFixture");
        app.wait_for("text:state:idle").expect("initial idle state");

        // 1. Click "Check for updates" when server returns v1.0.1 (already up to date).
        //    Must survive Owner disposal and resolve to UpToDate in a single HTTP request.
        app.press("id:about-update-primary-btn")
            .expect("click Check for updates");
        app.wait_for("text:state:up_to_date:1.0.1")
            .expect("manual check must complete as UpToDate instead of hanging in Checking");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "up-to-date check must complete in a single manifest fetch"
        );

        // 2. Simulate network failure on retry: must transition cleanly to Failed and
        //    keep Retry unlocked (not stuck in Checking).
        *response.lock().unwrap() = MockResponse::Fail("simulated offline");
        app.press("id:about-update-primary-btn")
            .expect("click Check for updates again");
        app.wait_for("text:state:failed:simulated offline")
            .expect("failed check must surface error and unlock retry");
        app.wait_for("id:about-update-website-btn")
            .expect("official website download button shown on error");

        // 3. Click Retry when server advertises v1.2.0: must resolve cleanly to Available
        //    and open the DesktopUpdateDialog.
        *response.lock().unwrap() = MockResponse::OkJson(make_manifest("1.2.0"));
        app.press("id:about-update-primary-btn")
            .expect("click Retry");
        app.wait_for("text:state:available:1.2.0:overlay=true")
            .expect("retry must complete as Available and open release dialog");
    }

    #[test]
    fn with_timeout_aborts_stalled_future_and_resolves_ready_future() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use std::time::Duration;

        #[component]
        fn TimeoutFixture() -> impl IntoElement {
            let status = signal("running".to_string());
            engine::spawn_updater_task(async move {
                let immediate = engine::with_timeout(Duration::from_secs(5), async { 42u32 }).await;
                assert_eq!(immediate, Ok(42));

                let stalled =
                    engine::with_timeout(Duration::from_millis(30), std::future::pending::<u32>())
                        .await;
                assert_eq!(stalled, Err(()));

                status.set("timeout-ok".to_string());
            });
            view().child(text(move || status.get()))
        }

        let mut cfg = EngineConfig::new(windowed_root::<TimeoutFixture>());
        cfg.viewport = Size::new(Points(320.0), Points(120.0));
        let mut app = Headless::start(cfg).expect("start TimeoutFixture");
        app.wait_for("text:timeout-ok")
            .expect("with_timeout must resolve ready futures and time out stalled ones");
    }

    #[test]
    fn classifies_read_only_volumes_action_labels_semver_and_platform_note_ordering() {
        use std::path::Path;

        // 1. Read-only DMG / Gatekeeper translocation path detection.
        assert!(is_app_translocation_path(Path::new(
            "/private/var/folders/xx/AppTranslocation/ABC/d/OarChat.app/Contents/MacOS/OarChat"
        )));
        assert!(!is_app_translocation_path(Path::new(
            "/Volumes/ExternalSSD/OarChat.app/Contents/MacOS/OarChat"
        )));
        assert_eq!(
            classify_exe_path_blocked(Path::new(
                "/Volumes/OarChat/OarChat.app/Contents/MacOS/OarChat"
            )),
            Some(InstallBlockedReason::ReadOnlyVolume)
        );
        assert_eq!(
            classify_exe_path_blocked(Path::new(
                "/private/var/folders/xx/AppTranslocation/ABC/d/OarChat.app/Contents/MacOS/OarChat"
            )),
            Some(InstallBlockedReason::ReadOnlyVolume)
        );
        assert_eq!(
            classify_exe_path_blocked(Path::new(
                "/Applications/OarChat.app/Contents/MacOS/OarChat"
            )),
            None
        );

        // 2. SemVer 2.0.0 comparison (including numeric prerelease precedence & invalid suffixes).
        assert!(is_semver_newer("1.0.3", "1.0.2"));
        assert!(is_semver_newer("v1.1.0", "1.0.9"));
        assert!(is_semver_newer("1.0.3", "1.0.3-beta.1"));
        assert!(is_semver_newer("1.0.3-beta.10", "1.0.3-beta.2"));
        assert!(!is_semver_newer("1.0.3-beta.2", "1.0.3-beta.10"));
        assert!(!is_semver_newer("2.0.0-/../../evil", "1.0.0"));
        assert!(!is_valid_semver("2.0.0-/../../evil"));
        assert!(!is_valid_semver("vvvv1.0.3"));
        assert!(!is_valid_semver("01.02.03"));
        assert!(!is_valid_semver("1.0.3-01"));
        assert!(is_valid_semver("1.0.3-beta.10"));
        assert!(is_valid_semver("1.0.3+build.1"));
        assert_eq!(try_android_apk_download_url("1.0.3+build.1"), None);
        assert_eq!(
            direct_installer_fallback_url("1.0.3+build.1", true, None),
            OFFICIAL_DOWNLOAD_URL
        );
        assert!(is_trusted_official_website_url(OFFICIAL_DOWNLOAD_URL));
        assert!(is_trusted_official_website_url(
            "https://oarchat.com/download"
        ));
        assert!(is_trusted_official_website_url(OFFICIAL_CHANGELOG_URL));
        assert!(!is_trusted_official_website_url(
            "http://oarchat.com/download/"
        ));
        assert!(!is_trusted_official_website_url(
            "https://oarchat.com.evil.example/download/"
        ));
        assert!(!is_trusted_official_website_url(
            "https://oarchat.com/download/../evil"
        ));
        assert!(!is_semver_newer("1.0.2", "1.0.2"));
        assert!(!is_semver_newer("1.0.2", "1.0.3"));

        // 2b. Structured GitHub Releases URL & traversal validation.
        assert!(is_trusted_github_release_url(
            "https://github.com/OarChat/OarChat/releases/tag/v1.0.3"
        ));
        assert!(is_trusted_github_asset_url(
            "https://github.com/OarChat/OarChat/releases/download/v1.0.3/OarChat-v1.0.3-android.apk"
        ));
        assert!(is_trusted_github_asset_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(!is_trusted_github_asset_url(
            "https://github.com/attacker/evil/releases/download/v1/malware.apk"
        ));
        assert!(!is_trusted_github_asset_url(
            "https://codeload.github.com/OarChat/OarChat/zip/refs/tags/v1.0.3"
        ));
        #[cfg(any(
            target_os = "macos",
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            assert!(is_trusted_updater_url(
                "https://updates.oarchat.com/beta/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url(
                "https://localhost/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url(
                "https://127.0.0.1/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url(
                "https://10.0.0.1/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url(
                "https://192.168.1.1/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url(
                "https://169.254.169.254/latest.json",
                true
            ));
            assert!(!is_trusted_updater_url("https://[::1]/latest.json", true));

            // Relative redirect resolution against cur_url before trust check.
            let rel_custom = resolve_updater_redirect_url(
                "https://updates.oarchat.com/beta/latest.json",
                "/updates/v2/latest.json",
            );
            assert_eq!(
                rel_custom.as_deref(),
                Some("https://updates.oarchat.com/updates/v2/latest.json")
            );
            assert!(is_trusted_updater_url(rel_custom.as_deref().unwrap(), true));

            let rel_path = resolve_updater_redirect_url(
                "https://updates.oarchat.com/beta/latest.json",
                "v2/latest.json",
            );
            assert_eq!(
                rel_path.as_deref(),
                Some("https://updates.oarchat.com/beta/v2/latest.json")
            );
            assert!(is_trusted_updater_url(rel_path.as_deref().unwrap(), true));

            let rel_gh = resolve_updater_redirect_url(
                "https://github.com/OarChat/OarChat/releases/latest/download/latest.json",
                "/OarChat/OarChat/releases/download/v1.0.3/latest.json",
            );
            assert_eq!(
                rel_gh.as_deref(),
                Some("https://github.com/OarChat/OarChat/releases/download/v1.0.3/latest.json")
            );
            assert!(is_trusted_updater_url(rel_gh.as_deref().unwrap(), false));

            // Relative redirect escaping trusted GitHub path must still be rejected by is_trusted_updater_url.
            let rel_gh_escape = resolve_updater_redirect_url(
                "https://github.com/OarChat/OarChat/releases/latest/download/latest.json",
                "/attacker/evil/releases/download/v1/latest.json",
            );
            assert!(!is_trusted_updater_url(
                rel_gh_escape.as_deref().unwrap(),
                false
            ));

            // Unsafe redirect locations must be rejected during resolution.
            for bad_loc in [
                "//evil.example/latest.json",
                "http://updates.oarchat.com/latest.json",
                "javascript:alert(1)",
                "/updates/..\\evil.json",
                "/updates/../secret.json",
                "../secret.json",
                "/%2e%2e/secret.json",
                "/updates/latest.json\r\nX-Injected: 1",
                "#frag",
            ] {
                assert_eq!(
                    resolve_updater_redirect_url(
                        "https://updates.oarchat.com/beta/latest.json",
                        bad_loc
                    ),
                    None,
                    "must reject unsafe redirect Location: {bad_loc:?}"
                );
            }
        }
        // Release notes size bounding truncates cleanly on a valid UTF-8 boundary.
        let oversized_utf8 = "\u{1F680}".repeat((MAX_NOTES_BYTES / 4) + 128);
        let bounded = bound_release_notes(Some(oversized_utf8)).expect("bounded notes");
        assert!(bounded.len() <= MAX_NOTES_BYTES);
        assert!(bounded.len() >= MAX_NOTES_BYTES - 4);
        assert_eq!(bound_release_notes(Some("   \n\t  ".to_string())), None);
        assert!(!is_trusted_github_release_url(
            "https://github.com/OarChat/OarChat/releases/../../../attacker/repo/releases/download/v1/x"
        ));
        assert!(!is_trusted_github_release_url(
            "https://github.com@evil.com/OarChat/OarChat/releases/tag/v1.0.3"
        ));
        assert!(!is_trusted_github_release_url(
            "https://github.com/OarChat/OarChat/releases/%2e%2e/evil"
        ));
        assert_eq!(
            resolve_manifest_relative_url(GITHUB_LATEST_MANIFEST_URL, "notes.zh-CN.md"),
            Some(
                "https://github.com/OarChat/OarChat/releases/latest/download/notes.zh-CN.md".into()
            )
        );
        assert_eq!(
            resolve_manifest_relative_url(GITHUB_LATEST_MANIFEST_URL, "../../evil/notes.md"),
            None
        );

        // 3. Primary action label matches install capability & blocked reason honestly.
        assert_eq!(
            primary_available_action_key(true, InstallBlockedReason::None),
            "updaterActionDownloadInstall"
        );
        assert_eq!(
            primary_available_action_key(false, InstallBlockedReason::MobileAppStore),
            "updaterActionOpenAppStore"
        );
        assert_eq!(
            primary_available_action_key(false, InstallBlockedReason::UnsignedOrDev),
            "updaterActionOpenWebsite"
        );
        #[cfg(target_os = "macos")]
        {
            assert_eq!(
                primary_available_action_key(false, InstallBlockedReason::ReadOnlyVolume),
                "updaterActionDownloadDmg"
            );
            assert_eq!(
                primary_available_action_key(false, InstallBlockedReason::AppSandboxed),
                "updaterActionDownloadDmg"
            );
            assert_eq!(
                blocked_banner_key(InstallBlockedReason::AppSandboxed),
                Some("updaterDialogSandboxBanner")
            );
            assert!(
                direct_installer_fallback_url("1.0.3", true, None).ends_with(".dmg"),
                "signed macOS fallback should point directly to the DMG asset"
            );
        }
        assert_eq!(
            direct_installer_fallback_url("1.0.3", false, None),
            OFFICIAL_DOWNLOAD_URL
        );

        // 4. Platform-aware release notes reordering puts current-OS & shared bullets ahead of other OSes.
        let parsed = oarchat_markdown::parse_message(
            "- Windows native .exe setup installer\n- Offline demo mode & SQLite hardening\n- macOS arm64 delta updater polish",
        );
        let mac_ordered =
            reorder_release_notes_for_platform(&parsed.blocks, nsh_core::platform::Os::MacOs);
        let MarkdownBlock::List { items, .. } = &mac_ordered[0] else {
            panic!("expected markdown list block");
        };
        assert_eq!(items.len(), 3);
        let first = block_plain_text(&items[0].blocks[0]);
        let second = block_plain_text(&items[1].blocks[0]);
        let third = block_plain_text(&items[2].blocks[0]);
        assert!(first.contains("macOS"), "macOS bullet first, got {first}");
        assert!(
            second.contains("Offline demo"),
            "shared bullet second, got {second}"
        );
        assert!(
            third.contains("Windows"),
            "Windows bullet last on macOS, got {third}"
        );
    }

    #[test]
    fn mobile_updater_pins_official_public_key_android_permission_and_apk_header_validation() {
        // 1. Pinned Ed25519 release public key matches apps/oarchat/nsh.json byte-for-byte,
        //    and Android declares REQUEST_INSTALL_PACKAGES for in-app APK installation.
        let nsh_json_path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../oarchat/nsh.json");
        let raw = std::fs::read_to_string(&nsh_json_path).expect("read apps/oarchat/nsh.json");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse nsh.json");
        assert_eq!(
            parsed["updater"]["publicKey"].as_str(),
            Some(OFFICIAL_UPDATER_PUBLIC_KEY),
            "OFFICIAL_UPDATER_PUBLIC_KEY must match apps/oarchat/nsh.json updater.publicKey"
        );
        let perms = parsed["android"]["permissions"]
            .as_array()
            .expect("android.permissions array in nsh.json");
        assert!(
            perms
                .iter()
                .any(|p| p.as_str() == Some("android.permission.REQUEST_INSTALL_PACKAGES")),
            "Android manifest must declare REQUEST_INSTALL_PACKAGES for direct APK updates"
        );

        // 2. Signature verification fails closed on invalid or tampered signatures.
        assert!(
            nsh_updater::verify(
                OFFICIAL_UPDATER_PUBLIC_KEY,
                br#"{"version":"9.9.9"}"#,
                b"not-a-valid-ed25519-signature"
            )
            .is_err()
        );

        // 3. APK header & minimum size validation rejects HTML/truncated payloads and accepts valid APK ZIPs.
        let dir = std::env::temp_dir().join(format!(
            "oarchat-apk-validate-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let bad_html = dir.join("error.apk");
        std::fs::write(&bad_html, vec![b'<'; 128 * 1024]).unwrap();
        assert!(mobile_engine::validate_apk_header_and_size(&bad_html).is_err());

        let too_small = dir.join("tiny.apk");
        std::fs::write(&too_small, b"PK\x03\x04tiny").unwrap();
        assert!(mobile_engine::validate_apk_header_and_size(&too_small).is_err());

        // Truncated ZIP (valid header & > 64 KiB, but missing EOCD PK\x05\x06) must be rejected.
        let truncated_apk = dir.join("truncated.apk");
        let mut trunc_bytes = vec![0u8; 80 * 1024];
        trunc_bytes[..4].copy_from_slice(&[b'P', b'K', 0x03, 0x04]);
        std::fs::write(&truncated_apk, &trunc_bytes).unwrap();
        assert!(mobile_engine::validate_apk_header_and_size(&truncated_apk).is_err());

        let valid_apk = dir.join("valid.apk");
        let mut bytes = vec![0u8; 80 * 1024];
        bytes[..4].copy_from_slice(&[b'P', b'K', 0x03, 0x04]);
        let eocd_pos = bytes.len() - 22;
        bytes[eocd_pos..eocd_pos + 4].copy_from_slice(&[b'P', b'K', 0x05, 0x06]);
        std::fs::write(&valid_apk, &bytes).unwrap();
        assert_eq!(
            mobile_engine::validate_apk_header_and_size(&valid_apk).unwrap(),
            80 * 1024
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn android_manifest_abi_resolution_prefers_arch_specific_and_falls_back_to_universal() {
        let base =
            "https://github.com/OarChat/OarChat/releases/download/v1.2.0/android-latest.json";
        let sha_arm64 = "a".repeat(64);
        let sha_arm = "b".repeat(64);
        let sha_uni = "c".repeat(64);
        let manifest = serde_json::json!({
            "version": "1.2.0",
            "platforms": {
                "android-aarch64": {
                    "url": "https://github.com/OarChat/OarChat/releases/download/v1.2.0/OarChat-v1.2.0-android-aarch64.apk",
                    "sha256": sha_arm64,
                    "size": 24_000_000u64,
                },
                "android-arm": {
                    "url": "https://github.com/OarChat/OarChat/releases/download/v1.2.0/OarChat-v1.2.0-android-arm.apk",
                    "sha256": sha_arm,
                    "size": 21_000_000u64,
                },
                "android": {
                    "url": "https://github.com/OarChat/OarChat/releases/download/v1.2.0/OarChat-v1.2.0-android.apk",
                    "sha256": sha_uni,
                    "size": 32_000_000u64,
                },
            }
        });

        let (u64, h64, sz64) =
            mobile_engine::parse_android_platform_entry_for_arch(&manifest, base, "aarch64")
                .expect("aarch64 resolves android-aarch64");
        assert!(u64.ends_with("-android-aarch64.apk"));
        assert_eq!(h64, sha_arm64);
        assert_eq!(sz64, Some(24_000_000));

        let (u32, h32, sz32) =
            mobile_engine::parse_android_platform_entry_for_arch(&manifest, base, "arm")
                .expect("arm resolves android-arm");
        assert!(u32.ends_with("-android-arm.apk"));
        assert_eq!(h32, sha_arm);
        assert_eq!(sz32, Some(21_000_000));

        let (ux, hx, szx) =
            mobile_engine::parse_android_platform_entry_for_arch(&manifest, base, "x86_64")
                .expect("x86_64 falls back to universal android entry");
        assert!(ux.ends_with("-android.apk"));
        assert_eq!(hx, sha_uni);
        assert_eq!(szx, Some(32_000_000));

        // Missing or invalid sha256 fails closed.
        let unsigned = serde_json::json!({
            "version": "1.2.0",
            "platforms": {
                "android": {
                    "url": "https://github.com/OarChat/OarChat/releases/download/v1.2.0/OarChat-v1.2.0-android.apk",
                    "sha256": "short"
                }
            }
        });
        assert!(
            mobile_engine::parse_android_platform_entry_for_arch(&unsigned, base, "aarch64")
                .is_none(),
            "malformed sha256 must fail closed"
        );
    }

    #[test]
    fn updates_dir_capture_never_panics_on_blocking_thread_and_failed_ui_uses_official_website() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn UpdatesDirAndWebsiteFallbackFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.desktop_app_version.set("1.0.7".into());
            let dir_status = signal("pending".to_string());

            // Regression for the "更新操作已取消" crash: capturing the base dir on the
            // Engine thread and resolving the updates dir inside `blocking(...)` MUST
            // succeed cleanly without panicking (previously `data_dir()` panicked off the
            // Engine thread and mapped `JoinError` to `updaterErrorCancelled`).
            let desktop_base = capture_updates_base_dir(false);
            let mobile_base = capture_updates_base_dir(true);
            engine::spawn_updater_task(async move {
                let desk_res = blocking(move || resolve_private_updates_dir(desktop_base))
                    .await
                    .expect("blocking task for desktop updates dir must not panic");
                let mob_res = blocking(move || resolve_private_updates_dir(mobile_base))
                    .await
                    .expect("blocking task for mobile updates dir must not panic");
                let temp_res = blocking(|| resolve_private_updates_dir(None))
                    .await
                    .expect("blocking task for fallback temp updates dir must not panic");
                assert!(desk_res.is_ok(), "desktop updates dir failed: {desk_res:?}");
                assert!(mob_res.is_ok(), "mobile updates dir failed: {mob_res:?}");
                if let Ok(ref tmp_dir) = temp_res {
                    assert!(tmp_dir.is_dir(), "fallback temp dir should be created");
                    let _ = std::fs::remove_dir_all(tmp_dir);
                } else {
                    panic!("fallback temp updates dir failed: {temp_res:?}");
                }
                dir_status.set("dirs-ok".to_string());
            });

            // Mount Failed dialog + Settings card in zh-CN to verify "前往官网下载" copy
            // and Checking state transition inside open dialog.
            let sample_info = DesktopUpdateInfo {
                version: "1.0.8".into(),
                current_version: "1.0.7".into(),
                notes: Some("## OarChat v1.0.8\n- 更新测试".into()),
                parsed_notes: None,
                url: OFFICIAL_DOWNLOAD_URL.into(),
                can_install: true,
                blocked_reason: InstallBlockedReason::None,
                is_signed: true,
                is_delta: true,
                download_size: Some(9_400_000),
                platform_label: "macOS arm64".into(),
            };
            store.desktop_update_state.set(DesktopUpdateState::Failed {
                info: Some(sample_info),
                message: "模拟网络中断".into(),
                fallback_url: OFFICIAL_DOWNLOAD_URL.into(),
            });
            store.overlay.set(Some(Ov::DesktopUpdateDialog));

            let set_checking = ui_pressable("test-set-checking", move || {
                store.desktop_update_state.set(DesktopUpdateState::Checking);
            })
            .absolute()
            .top(px(4.0))
            .left(px(4.0))
            .child(text("set-checking"));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(text(move || dir_status.get()))
                .child(desktop_updater_settings_card(store, false, false))
                .child(desktop_updater_dialog_view(store))
                .child(set_checking)
        }

        let mut cfg = EngineConfig::new(windowed_root::<UpdatesDirAndWebsiteFallbackFixture>());
        cfg.environment.os = nsh_core::platform::Os::MacOs;
        cfg.viewport = Size::new(Points(960.0), Points(720.0));
        let mut app = Headless::start(cfg).expect("start UpdatesDirAndWebsiteFallbackFixture");
        app.wait_for("text:dirs-ok")
            .expect("updates dir resolution on blocking thread must succeed without panic");
        app.wait_for("id:about-update-website-btn")
            .expect("official website button rendered in Settings card");
        app.wait_for("id:desktop-update-secondary-btn")
            .expect("official website button rendered in Failed dialog");
        let texts = app.screen().texts();
        assert!(
            texts.iter().any(|t| t.contains("前往官网下载")),
            "Failed UI must show 前往官网下载, got: {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("GitHub")),
            "Failed UI must not display GitHub download copy, got: {texts:?}"
        );

        // Transitioning to Checking while dialog is open must show checking state cleanly
        // without flashing a bogus "v1.0.7 → v1.0.7" diff.
        app.press("id:test-set-checking")
            .expect("switch open dialog to Checking");
        app.wait_for("id:desktop-update-dialog-checking")
            .expect("Checking banner rendered inside open dialog");
        let checking_texts = app.screen().texts();
        assert!(
            !checking_texts.iter().any(|t| t.contains("v1.0.7 → v1.0.7")),
            "Checking dialog must not flash v1.0.7 → v1.0.7, got: {checking_texts:?}"
        );
    }

    #[test]
    fn mobile_updater_failed_state_shows_official_website_on_android_and_hides_it_on_ios() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn MobileFailedCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.desktop_app_version.set("1.0.7".into());
            let win = window();
            store.viewport.set(ViewportProfile {
                width: if win.width.0 > 0.0 {
                    win.width.0
                } else {
                    320.0
                },
                is_touch: true,
                text_scale: nsh_core::prelude::font_scale(),
                reduce_motion: true,
                chrome: Default::default(),
            });
            // Manifest check failed (`info: None`): Android must still expose "前往官网下载"
            // directly on the Settings card, while iOS must never show an external download link.
            store.desktop_update_state.set(DesktopUpdateState::Failed {
                info: None,
                message: "连接超时".into(),
                fallback_url: OFFICIAL_DOWNLOAD_URL.into(),
            });
            let open_failed_dlg = ui_pressable("test-open-failed-dlg", move || {
                store.desktop_update_state.set(DesktopUpdateState::Failed {
                    info: Some(DesktopUpdateInfo {
                        version: "1.0.8".into(),
                        current_version: "1.0.7".into(),
                        notes: Some("- Android 修复".into()),
                        parsed_notes: None,
                        url: OFFICIAL_DOWNLOAD_URL.into(),
                        can_install: true,
                        blocked_reason: InstallBlockedReason::None,
                        is_signed: true,
                        is_delta: false,
                        download_size: Some(28_400_000),
                        platform_label: "Android".into(),
                    }),
                    message: "下载中断".into(),
                    fallback_url: OFFICIAL_DOWNLOAD_URL.into(),
                });
                store.overlay.set(Some(Ov::DesktopUpdateDialog));
            })
            .h(px(24.0))
            .child(text("open-dlg"));

            view()
                .size_full()
                .relative()
                .flex_col()
                .child(mobile_updater_settings_card(store, true))
                .child(open_failed_dlg)
                .child(when(
                    move || store.overlay.get() == Some(Ov::DesktopUpdateDialog),
                    move || desktop_updater_dialog_view(store),
                ))
        }

        // 1. Android at 320px @ 130% text scale: shows both Retry and "前往官网下载" (>= 44pt, zero overflow).
        let mut and_cfg = EngineConfig::new(windowed_root::<MobileFailedCardFixture>());
        and_cfg.environment.os = nsh_core::platform::Os::Android;
        and_cfg.environment.reduce_motion = true;
        and_cfg.environment.font_scale = 1.3;
        and_cfg.viewport = Size::new(Points(320.0), Points(568.0));
        let mut and_app = Headless::start(and_cfg).expect("start Android Failed fixture");
        and_app
            .wait_for("id:mobile-update-primary-btn")
            .expect("Android Failed card renders Retry");
        and_app
            .wait_for("id:mobile-update-website-btn")
            .expect("Android Failed card renders 前往官网下载 even when info is None");
        let web_box = and_app
            .screen()
            .layout("id:mobile-update-website-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(
            web_box.size.height.0 >= 44.0 - 0.5,
            "Android website CTA must be >= 44pt, got {}",
            web_box.size.height.0
        );
        assert!(
            web_box.origin.x.0 + web_box.size.width.0 <= 320.5,
            "Android website CTA must not overflow 320px width: {web_box:?}"
        );
        let and_texts = and_app.screen().texts();
        assert!(
            and_texts.iter().any(|t| t.contains("前往官网下载")),
            "Android Failed card must show 前往官网下载, got: {and_texts:?}"
        );
        assert!(
            !and_texts.iter().any(|t| t.contains("GitHub")),
            "Android Failed card must not mention GitHub, got: {and_texts:?}"
        );

        // Open compact Android Failed dialog and confirm "前往官网下载" + >= 44pt target.
        and_app
            .press("id:test-open-failed-dlg")
            .expect("open Android Failed dialog");
        and_app
            .wait_for("id:dialog-desktop-update")
            .expect("Android Failed dialog opened");
        and_app
            .wait_for("id:desktop-update-secondary-btn")
            .expect("Android Failed dialog renders website CTA");
        let dlg_web = and_app
            .screen()
            .layout("id:desktop-update-secondary-btn")
            .unwrap()
            .unwrap()
            .bounds;
        assert!(dlg_web.size.height.0 >= 44.0 - 0.5);

        // 2. iOS: App Store policy compliance — never show external website download button.
        let mut ios_cfg = EngineConfig::new(windowed_root::<MobileFailedCardFixture>());
        ios_cfg.environment.os = nsh_core::platform::Os::Ios;
        ios_cfg.environment.reduce_motion = true;
        ios_cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut ios_app = Headless::start(ios_cfg).expect("start iOS Failed fixture");
        ios_app
            .wait_for("id:mobile-update-primary-btn")
            .expect("iOS Failed card renders Retry");
        assert!(
            ios_app
                .screen()
                .layout("id:mobile-update-website-btn")
                .unwrap()
                .is_none(),
            "iOS Failed card must never render external website download CTA"
        );
        let ios_texts = ios_app.screen().texts();
        assert!(
            !ios_texts
                .iter()
                .any(|t| t.contains("官网下载") || t.contains("GitHub")),
            "iOS Failed card must not display external download copy, got: {ios_texts:?}"
        );
    }

    #[test]
    fn s5c2_updater_host_hardening_rejects_obfuscated_ips_and_internal_tlds() {
        for bad in [
            "0x7f000001",
            "2130706433",
            "0177.0.0.1",
            "127.1",
            "0x7f.0.0.1",
            "metadata.internal",
            "router.home.arpa",
            "intranet.corp",
            "printer.lan",
            "169.254.169.254",
            "localhost",
        ] {
            assert!(
                !is_public_https_host(bad),
                "S5C-2: is_public_https_host must reject {bad}"
            );
        }
        for good in ["oarchat.com", "releases.oarchat.com", "github.com"] {
            assert!(
                is_public_https_host(good),
                "S5C-2: is_public_https_host must allow public host {good}"
            );
        }
    }
}
