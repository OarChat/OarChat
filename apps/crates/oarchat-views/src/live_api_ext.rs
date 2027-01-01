//! Extended strongly-typed live REST endpoints covering `/v1/*` routes.
use crate::live_api::{
    ApiClientError, MeEnvelopeResponse, UserEnvelopeResponse, api_request, api_request_raw_ref,
    api_request_typed, api_request_typed_with_headers_ref, channel_from_dto, fetch_active_sessions,
    hydrate_active_workspace, join2, message_from_dto_at, refresh_workspace_channels_only,
    resolve_file_media_url, spawn_app, start_live_websocket, url_encode,
};
#[cfg(target_arch = "wasm32")]
use crate::live_api::{api_request_typed_with_headers, bytes_to_blob_object_url};
use crate::local_cache::current_session_generation;
use crate::state::{
    ActiveOverlay, AttachmentItem, AuthStage, ChannelCategoryItem, ChannelItem, ClientStore,
    DraftMention, ExportConsentSummary, ExportJobItem, ImportChannelPreviewItem, ImportJobItem,
    ImportMemberPreviewItem, ImportPreviewState, ImportReportState, ImportSkippedItem,
    ImportTeamPreviewItem, LinkPreviewItem, LocalePreference, MediaVariant, MessageDensity,
    MobileTab, OAuthProviderItem, SiemTokenItem, ThemePreference, WebhookItem, WorkspaceInviteItem,
    WorkspaceItem, retain_vec_if, update_vec_item,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{Duration as ChronoDuration, Utc};
use nsh_core::platform::{HttpBody, HttpCache, HttpRequest};
use nsh_core::prelude::{SharedString, batch, fetch, open_url, timer};
use oarchat_core::StoredCredentials;
use oarchat_i18n::Locale;
use oarchat_i18n::formatters::format_local_date;
use oarchat_protocol::billing::{
    BillingPortalResponse, CreateBillingCheckoutRequest, CreateBillingCheckoutResponse,
};
use oarchat_protocol::exports::{
    CreateChannelExportRequest, CreatePersonalExportRequest, CreateSiemTokenRequest,
    CreateWorkspaceExportRequest, CreatedSiemTokenDto, ExportConsentRemindResponse,
    ExportDownloadUrlResponse, ExportJobDto, PersonalExportsResponse, SiemTokenDto,
    WorkspaceExportsResponse,
};
use oarchat_protocol::imports::{
    ImportChannelOverride, ImportJobDto, ImportMemberOverride, ImportPreviewResponse,
    ImportReportResponse, PreviewImportRequest, StartImportRequest, WorkspaceImportsResponse,
};
#[cfg(not(target_arch = "wasm32"))]
use oarchat_protocol::models::RefreshTokenRequest;
#[cfg(target_arch = "wasm32")]
use oarchat_protocol::models::WebRefreshResponse;
use oarchat_protocol::models::{
    AcceptInviteDto, AssignCategoryChannelsRequest, AuthProvidersResponse, AuthResponse,
    ChangePasswordRequest, ChannelCategoryDto, ChannelDirectoryItemDto, ChannelDto,
    ChannelNotificationPreferenceDto, ClientConfigResponse, CompleteFileUploadRequest,
    CompleteFileUploadResponse, CreateChannelCategoryRequest, CreateDirectChannelRequest,
    CreateWebhookRequest, CreateWorkspaceRequest, CreatedWebhookDto, CreatedWorkspaceInviteDto,
    DraftRequest, EmailVerifyRequest, FileDownloadUrlResponse, MarkAllThreadsReadRequest,
    MessageDto, OAuthAuthorizeResponse, OAuthExchangeRequest, PasswordChangeCodeResponse,
    PasswordResetRequest, PasswordResetSendRequest, PatchChannelRequest, PatchMeRequest,
    PinnedMessageDto, PresignFileRequest, PresignFileResponse, ReadRequest, RefreshTokenResponse,
    RenameChannelCategoryRequest, ReorderChannelCategoriesRequest, SendEmailInvitesRequest,
    SendEmailInvitesResponseDto, SendMessageRequest, UploadFileThumbnailResponse,
    UserPreferencesResponse, WebhookDto, WorkspaceDto, WorkspaceRoleRequest,
};
use oarchat_theme::OpsToastTone;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;
use uuid::Uuid;

type SyncedFcmRegistration = (Uuid, String, String, String, i32, bool);
type SyncedApnsRegistration = (Uuid, String, String, String, String, i32, bool);

static LAST_SYNCED_FCM_REGISTRATION: std::sync::Mutex<Option<SyncedFcmRegistration>> =
    std::sync::Mutex::new(None);
static LAST_SYNCED_APNS_REGISTRATION: std::sync::Mutex<Option<SyncedApnsRegistration>> =
    std::sync::Mutex::new(None);
static FCM_SYNC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static APNS_SYNC_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

macro_rules! compact_items {
    ($($item:item)*) => { $($item)* };
}

compact_items! {
    #[inline]
    pub(crate) fn to_val<T: Serialize>(v: &T) -> Option<Value> { serde_json::to_value(v).ok() }
    #[inline]
    pub(crate) fn toast_err(store: ClientStore, err: &ApiClientError) {
        store.show_toast(err.localized(store.locale.get_untracked()), OpsToastTone::Error);
    }
    pub(crate) fn parse_scheme_host_port(raw: &str) -> Option<(String, String, u16)> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return None;
        }
        let (scheme_raw, rest) = trimmed.split_once("://")?;
        let scheme = scheme_raw.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let default_port = if scheme == "https" { 443 } else { 80 };
        let (host_raw, port) = if let Some(rest_v6) = authority.strip_prefix('[') {
            let (addr, tail) = rest_v6.split_once(']')?;
            // Reject zone IDs (`%`) or malformed IPv6 brackets.
            if addr.is_empty() || addr.contains('%') || addr.parse::<std::net::Ipv6Addr>().is_err() {
                return None;
            }
            let p = if tail.is_empty() {
                default_port
            } else {
                tail.strip_prefix(':')?.parse::<u16>().ok().filter(|&n| n > 0)?
            };
            (format!("[{}]", addr.to_ascii_lowercase()), p)
        } else if let Some((h, p_str)) = authority.rsplit_once(':') {
            let p = p_str.parse::<u16>().ok().filter(|&n| n > 0)?;
            (h.to_ascii_lowercase(), p)
        } else {
            (authority.to_ascii_lowercase(), default_port)
        };
        if host_raw.is_empty() || !host_raw.is_ascii() {
            return None;
        }
        Some((scheme, host_raw, port))
    }
    pub(crate) fn is_same_api_origin(base_url: &str, url: &str) -> bool {
        match (parse_scheme_host_port(base_url), parse_scheme_host_port(url)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }
    fn parse_whatwg_ipv4_number(part: &str) -> Option<u64> {
        if part.is_empty() {
            return None;
        }
        if let Some(hex) = part.strip_prefix("0x").or_else(|| part.strip_prefix("0X")) {
            if hex.is_empty() {
                return Some(0);
            }
            return u64::from_str_radix(hex, 16).ok();
        }
        if part.len() > 1 && part.starts_with('0') {
            if part.bytes().all(|b| matches!(b, b'0'..=b'7')) {
                return u64::from_str_radix(part, 8).ok();
            }
            return None;
        }
        if part.bytes().all(|b| b.is_ascii_digit()) {
            return part.parse::<u64>().ok();
        }
        None
    }
    fn parse_whatwg_ipv4(host: &str) -> Option<std::net::Ipv4Addr> {
        let mut parts: Vec<&str> = host.split('.').collect();
        if parts.last() == Some(&"") && parts.len() > 1 {
            parts.pop();
        }
        if parts.is_empty() || parts.len() > 4 {
            return None;
        }
        let mut nums = Vec::with_capacity(parts.len());
        for p in &parts {
            nums.push(parse_whatwg_ipv4_number(p)?);
        }
        let last_idx = nums.len() - 1;
        for &n in &nums[..last_idx] {
            if n > 255 {
                return None;
            }
        }
        let last = nums[last_idx];
        let max_last = 1u64 << (8 * (5 - nums.len()));
        if last >= max_last {
            return None;
        }
        let mut ipv4 = last;
        for (idx, &n) in nums[..last_idx].iter().enumerate() {
            ipv4 += n << (8 * (3 - idx));
        }
        u32::try_from(ipv4).ok().map(std::net::Ipv4Addr::from)
    }
    fn is_non_public_v4(v4: std::net::Ipv4Addr) -> bool {
        let o = v4.octets();
        v4.is_loopback()
            || v4.is_private()
            || v4.is_link_local()
            || v4.is_unspecified()
            || v4.is_broadcast()
            || v4.is_multicast()
            || o[0] == 0
            || (o[0] == 100 && (64..=127).contains(&o[1]))
            || (o[0] == 192 && o[1] == 0 && o[2] == 0)
            || (o[0] == 192 && o[1] == 0 && o[2] == 2)
            || (o[0] == 198 && matches!(o[1], 18 | 19))
            || (o[0] == 198 && o[1] == 51 && o[2] == 100)
            || (o[0] == 203 && o[1] == 0 && o[2] == 113)
            || o[0] >= 240
    }
    pub(crate) fn is_private_or_loopback_host(host: &str) -> bool {
        let h_raw = host
            .trim()
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_ascii_lowercase();
        let h = h_raw.trim_end_matches('.');
        if h.is_empty()
            || !h.is_ascii()
            || h.contains('%')
            || h == "localhost"
            || h.ends_with(".localhost")
            || h.ends_with(".local")
            || h.ends_with(".internal")
        {
            return true;
        }
        if let Ok(v6) = h.parse::<std::net::Ipv6Addr>() {
            let segs = v6.segments();
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_non_public_v4(v4);
            }
            // IPv4-compatible `::/96` (e.g. `[::7f00:1]`, `[::127.0.0.1]`), IPv4-translated
            // `::ffff:0:0:0/96`, NAT64 `64:ff9b::/96` & `64:ff9b:1::/48`, 6to4 `2002::/16`,
            // Teredo `2001::/32`, discard `100::/64`, documentation `2001:db8::/32` (F-add22cf793).
            if segs[0..6] == [0, 0, 0, 0, 0, 0] {
                return true;
            }
            if segs[0..6] == [0, 0, 0, 0, 0xffff, 0] {
                let v4 = std::net::Ipv4Addr::from(
                    ((segs[6] as u32) << 16) | (segs[7] as u32),
                );
                return is_non_public_v4(v4);
            }
            if segs[0] == 0x0064 && segs[1] == 0xff9b {
                if segs[2] == 0x0001 {
                    return true;
                }
                if segs[2..6] == [0, 0, 0, 0] {
                    let v4 = std::net::Ipv4Addr::from(
                        ((segs[6] as u32) << 16) | (segs[7] as u32),
                    );
                    return is_non_public_v4(v4);
                }
            }
            if segs[0] == 0x2002 {
                let v4 = std::net::Ipv4Addr::from(
                    ((segs[1] as u32) << 16) | (segs[2] as u32),
                );
                return is_non_public_v4(v4);
            }
            if (segs[0] == 0x2001 && segs[1] == 0x0000)
                || (segs[0] == 0x2001 && segs[1] == 0x0db8)
                || (segs[0] == 0x0100 && segs[1] == 0 && segs[2] == 0 && segs[3] == 0)
            {
                return true;
            }
            let seg0 = segs[0];
            return v6.is_loopback()
                || v6.is_unspecified()
                || v6.is_multicast()
                || (seg0 & 0xfe00) == 0xfc00
                || (seg0 & 0xffc0) == 0xfe80
                || (seg0 & 0xffc0) == 0xfec0;
        }
        // Normalize non-canonical WHATWG IPv4 literals (octal `0177.0.0.1`, shorthand `127.1`,
        // hex `0x7f.0.0.1` / `0x7f000001`, decimal `2130706433`) and reject any non-canonical
        // numeric IPv4 form or private/loopback IPv4 address (F-add22cf793).
        if let Some(v4) = parse_whatwg_ipv4(h) {
            return is_non_public_v4(v4) || v4.to_string() != h;
        }
        // Per WHATWG URL spec, a host whose final label is purely numeric/hex-numeric cannot be
        // a valid public DNS TLD and is treated as an invalid/non-public IPv4 host.
        if let Some(last_label) = h.rsplit('.').next()
            && !last_label.is_empty()
            && (last_label.bytes().all(|b| b.is_ascii_digit())
                || last_label
                    .strip_prefix("0x")
                    .is_some_and(|hex| !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit())))
        {
            return true;
        }
        false
    }
    pub(crate) fn is_allowed_external_url(url: &str, api_base_url: &str) -> bool {
        let trimmed = url.trim();
        if trimmed.is_empty() || !oarchat_markdown::is_safe_link_url(trimmed) {
            return false;
        }
        if is_same_api_origin(api_base_url, trimmed) {
            return true;
        }
        let Some((scheme, host, _)) = parse_scheme_host_port(trimmed) else {
            return false;
        };
        scheme == "https" && !is_private_or_loopback_host(&host)
    }
    pub(crate) fn is_allowed_oauth_authorize_url(provider: &str, url: &str, api_base_url: &str) -> bool {
        let trimmed = url.trim();
        if !is_allowed_external_url(trimmed, api_base_url) {
            return false;
        }
        if is_same_api_origin(api_base_url, trimmed) {
            return true;
        }
        let Some((scheme, host, _)) = parse_scheme_host_port(trimmed) else {
            return false;
        };
        if scheme != "https" {
            return false;
        }
        match provider.to_ascii_lowercase().as_str() {
            "google" => host == "accounts.google.com",
            "apple" => host == "appleid.apple.com",
            "github" => host == "github.com",
            _ => false,
        }
    }
    fn detect_safe_raster_image_mime(bytes: &[u8]) -> Option<&'static str> {
        oarchat_ui::detect_safe_raster_image_mime(bytes)
    }
    pub(crate) fn is_safe_raster_data_uri(raw: &str) -> bool {
        oarchat_ui::is_safe_raster_data_uri(raw)
    }
    pub(crate) fn resolve_backend_url(base_url: &str, url_or_path: String) -> String {
        if url_or_path.starts_with('/') && !url_or_path.starts_with("//") {
            format!("{}{}", base_url.trim_end_matches('/'), url_or_path)
        } else {
            url_or_path
        }
    }
    pub(crate) async fn fetch_authed_bytes_bounded_with_status(
        base_url: &str,
        url: String,
        bearer: Option<String>,
        cache: HttpCache,
        max_bytes: usize,
        allow_partial_truncation: bool,
    ) -> Result<Vec<u8>, u16> {
        let url = url.trim().to_string();
        let mut base_headers = Vec::new();
        let has_bearer = bearer.as_deref().is_some_and(|t| !t.is_empty());
        if has_bearer {
            // Never send Bearer tokens cross-origin or follow redirects (M4).
            if !is_same_api_origin(base_url, &url) {
                return Err(400);
            }
            if let Some(t) = bearer {
                base_headers.push(("Authorization".into(), format!("Bearer {t}")));
            }
        } else if !is_allowed_external_url(&url, base_url) {
            return Err(400);
        }
        let mut get_headers = base_headers.clone();
        if max_bytes > 0 {
            // Request `bytes=0..=max_bytes` (or `0..(max_bytes - 1)` when partial truncation is
            // allowed) in a single round trip without a redundant HEAD preflight. Any Range-capable
            // server (backend `/v1/files/*`, `/thumbnail`, S3/R2/COS presigned URLs) returns at
            // most `max_bytes + 1` bytes plus `Content-Range: bytes 0-N/TOTAL`, rejecting oversized
            // payloads before buffering hundreds of megabytes (L1, L2).
            let range_end = if allow_partial_truncation {
                max_bytes.saturating_sub(1)
            } else {
                max_bytes
            };
            get_headers.push(("Range".into(), format!("bytes=0-{range_end}")));
        }
        // Always disable redirects on direct/external fetches as well as authenticated fetches (M4, L32).
        let mut sent_range = max_bytes > 0;
        let mut r = match fetch(HttpRequest {
            method: "GET".into(),
            url: url.clone(),
            headers: get_headers,
            body: HttpBody::Empty,
            follow_redirects: false,
            cache,
        })
        .await
        {
            Ok(resp) => resp,
            Err(_) => {
                // Retry once without `Range` when a direct CDN/S3/COS/R2 endpoint rejects
                // `Range` (e.g., CORS preflight on Web or strict proxy/CDN on mobile/desktop),
                // while still strictly enforcing `max_bytes` on the returned body.
                if !has_bearer && max_bytes > 0 {
                    sent_range = false;
                    fetch(HttpRequest {
                        method: "GET".into(),
                        url: url.clone(),
                        headers: Vec::new(),
                        body: HttpBody::Empty,
                        follow_redirects: false,
                        cache,
                    })
                    .await
                    .map_err(|_| 0u16)?
                } else {
                    return Err(0u16);
                }
            }
        };
        let range_rejected = sent_range
            && (matches!(r.status(), 400 | 501)
                || (r.status() == 416
                    && !r
                        .header("content-range")
                        .is_some_and(|cr| cr.trim().ends_with("/0"))));
        if range_rejected
            && let Ok(plain) = fetch(HttpRequest {
                method: "GET".into(),
                url,
                headers: base_headers,
                body: HttpBody::Empty,
                follow_redirects: false,
                cache,
            })
            .await
        {
            r = plain;
        }
        if r.status() == 416
            && r.header("content-range")
                .is_some_and(|cr| cr.trim().ends_with("/0"))
        {
            return Ok(Vec::new());
        }
        if !allow_partial_truncation
            && let Some(total) = r
                .header("content-range")
                .and_then(|cr| cr.rsplit('/').next())
                .and_then(|s| s.trim().parse::<u64>().ok())
            && total > max_bytes as u64
        {
            return Err(413);
        }
        if !(200..300).contains(&r.status()) {
            return Err(r.status());
        }
        if r.body.len() > max_bytes {
            return Err(413);
        }
        Ok(r.body)
    }
    /// Exposes single-flight 401 refresh for binary uploads outside `live_api_ext`.
    pub(crate) async fn refresh_auth_token_on_401(
        store: ClientStore,
        sgen: u64,
        base_url: &str,
        sent_token: &Option<String>,
    ) -> Option<String> {
        let expected_origin = crate::state::normalize_api_origin(base_url);
        let fresh = resolve_401_token(store, sgen, &expected_origin, sent_token).await?;
        if current_session_generation() != sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            return None;
        }
        Some(fresh)
    }
    /// Bounded authenticated binary fetch with single-flight 401 token refresh & retry
    /// so rotating access tokens never fail or poison image/avatar loads.
    pub(crate) async fn fetch_authed_bytes_bounded_with_refresh(
        store: ClientStore,
        base_url: &str,
        url: String,
        cache: HttpCache,
        max_bytes: usize,
    ) -> Result<Vec<u8>, u16> {
        fetch_authed_bytes_bounded_with_refresh_inner(store, base_url, url, cache, max_bytes, false)
            .await
    }
    /// Fetches a bounded leading byte prefix (`allow_partial_truncation = true`) with
    /// single-flight 401 refresh for magic-byte sniffing of oversized (>16 MiB) images.
    pub(crate) async fn fetch_authed_bytes_prefix_with_refresh(
        store: ClientStore,
        base_url: &str,
        url: String,
        cache: HttpCache,
        max_bytes: usize,
    ) -> Result<Vec<u8>, u16> {
        fetch_authed_bytes_bounded_with_refresh_inner(store, base_url, url, cache, max_bytes, true)
            .await
    }
    async fn fetch_authed_bytes_bounded_with_refresh_inner(
        store: ClientStore,
        base_url: &str,
        url: String,
        cache: HttpCache,
        max_bytes: usize,
        allow_partial_truncation: bool,
    ) -> Result<Vec<u8>, u16> {
        let sgen = current_session_generation();
        let expected_origin = crate::state::normalize_api_origin(base_url);
        let sent = store.access_token.get_untracked();
        let res = fetch_authed_bytes_bounded_with_status(
            base_url,
            url.clone(),
            sent.clone(),
            cache,
            max_bytes,
            allow_partial_truncation,
        )
        .await;
        if res != Err(401) {
            return res;
        }
        let Some(fresh) = resolve_401_token(store, sgen, &expected_origin, &sent).await else {
            return Err(401);
        };
        if current_session_generation() != sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            return Err(401);
        }
        fetch_authed_bytes_bounded_with_status(
            base_url,
            url,
            Some(fresh),
            cache,
            max_bytes,
            allow_partial_truncation,
        )
        .await
    }
    pub(crate) fn spawn_authed_quiet(store: ClientStore, method: &'static str, path: String, body: Option<Value>) {
        spawn_app(async move { let _ = authed_request(store, method, &path, body).await; });
    }
    pub(crate) fn spawn_authed_ok(store: ClientStore, method: &'static str, path: String, body: Option<Value>, on_ok: impl FnOnce(Value) + 'static) {
        let sgen = current_session_generation();
        spawn_app(async move {
            match authed_request(store, method, &path, body).await {
                Ok(v) if current_session_generation() == sgen => on_ok(v),
                Err(e) if current_session_generation() == sgen => toast_err(store, &e),
                _ => {}
            }
        });
    }
    pub(crate) fn spawn_authed_typed_ok<R: DeserializeOwned + Send + 'static>(
        store: ClientStore, method: &'static str, path: String, body: Option<Value>, on_ok: impl FnOnce(R) + 'static,
    ) {
        let sgen = current_session_generation();
        spawn_app(async move {
            match authed_request_typed::<R>(store, method, &path, body).await {
                Ok(v) if current_session_generation() == sgen => on_ok(v),
                Err(e) if current_session_generation() == sgen => toast_err(store, &e),
                _ => {}
            }
        });
    }
    pub(crate) fn spawn_ws_get<R: DeserializeOwned + Send + 'static>(store: ClientStore, ws_id: Uuid, path: String, on_ok: impl FnOnce(R) + 'static) {
        if ws_id.is_nil() { return; }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        spawn_app(async move {
            if let Ok(resp) = authed_request_typed::<R>(store, "GET", &path, None).await
                && current_session_generation() == sgen
                && store.current_user_id.get_untracked() == me_id
                && store.active_workspace_id.get_untracked() == ws_id
            {
                on_ok(resp);
            }
        });
    }
    pub(crate) fn spawn_ch_get<R: DeserializeOwned + Send + 'static>(store: ClientStore, channel_id: Uuid, path: String, on_ok: impl FnOnce(R) + 'static) {
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        spawn_app(async move {
            if let Ok(resp) = authed_request_typed::<R>(store, "GET", &path, None).await
                && current_session_generation() == sgen
                && store.current_user_id.get_untracked() == me_id
                && store.active_channel_id.get_untracked() == channel_id
            {
                on_ok(resp);
            }
        });
    }
    pub(crate) fn created_invite_to_item(c: CreatedWorkspaceInviteDto, locale: Locale) -> WorkspaceInviteItem {
        let mut item = WorkspaceInviteItem::from_dto(c.invite, locale);
        if !c.code.trim().is_empty() {
            item.code = c.code;
        }
        if !c.invite_url.trim().is_empty() {
            item.invite_url = c.invite_url;
        }
        item
    }
    pub(crate) fn make_offline_invite(role: String, ttl_days: i64, max_uses: i64, locale: Locale) -> WorkspaceInviteItem {
        let code = format!("{:08X}", Uuid::new_v4().as_u128() as u32);
        let url = format!("https://oarchat.com/invite/#code={code}");
        WorkspaceInviteItem::from_parts(
            Uuid::new_v4().to_string(), code, role, url, 0,
            (max_uses > 0).then_some(max_uses as u32),
            Utc::now() + ChronoDuration::days(ttl_days.max(1)), true, locale,
        )
    }

    struct RefreshFlight {
        in_flight: bool,
        last_sgen: u64,
        last_origin: String,
        waiters: Vec<Waker>,
        last_result: Option<Result<String, (u16, String)>>,
    }
    thread_local! {
        static REFRESH_FLIGHT: RefCell<RefreshFlight> = const {
            RefCell::new(RefreshFlight {
                in_flight: false,
                last_sgen: 0,
                last_origin: String::new(),
                waiters: Vec::new(),
                last_result: None,
            })
        };
    }
    struct WaitRefreshDone;
    impl Future for WaitRefreshDone {
        type Output = (u64, String, Result<String, (u16, String)>);
        fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
            REFRESH_FLIGHT.with(|cell| {
                let mut st = cell.borrow_mut();
                if !st.in_flight {
                    Poll::Ready((
                        st.last_sgen,
                        st.last_origin.clone(),
                        st.last_result
                            .clone()
                            .unwrap_or_else(|| Err((0, "refresh_aborted".into()))),
                    ))
                } else {
                    st.waiters.push(cx.waker().clone());
                    Poll::Pending
                }
            })
        }
    }

    pub async fn refresh_session_single_flight(store: ClientStore) -> Result<String, (u16, String)> {
        let (my_sgen, my_base) = (
            current_session_generation(),
            store.api_base_url.get_untracked(),
        );
        let my_origin = crate::state::normalize_api_origin(&my_base);
        loop {
            let should_drive = REFRESH_FLIGHT.with(|cell| {
                let mut st = cell.borrow_mut();
                if st.in_flight {
                    false
                } else {
                    st.in_flight = true;
                    st.last_sgen = my_sgen;
                    st.last_origin = my_origin.clone();
                    st.last_result = None;
                    true
                }
            });
            if !should_drive {
                let (done_sgen, done_origin, res) = WaitRefreshDone.await;
                if current_session_generation() != my_sgen
                    || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        != my_origin
                {
                    return Err((0, "session_origin_or_generation_changed".into()));
                }
                if done_sgen == my_sgen && done_origin == my_origin {
                    return res;
                }
                continue;
            }
            let matches_current = || {
                current_session_generation() == my_sgen
                    && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        == my_origin
            };
            #[cfg(target_arch = "wasm32")]
            let outcome: Result<String, (u16, String)> = {
                let mut res = api_request_typed_with_headers::<WebRefreshResponse>(
                    &my_base, "POST", "/v1/auth/web-refresh", None, &[("X-OarChat-Web", "1")], None,
                ).await;
                // If another browser tab just rotated the shared HttpOnly refresh cookie within
                // the grace window (409 refresh_recently_rotated), wait briefly for the browser
                // cookie jar to reflect Set-Cookie and retry once.
                if matches!(&res, Err(e) if e.status == 409 && e.code == "refresh_recently_rotated")
                    && matches_current()
                {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(450)).await;
                    if matches_current() {
                        res = api_request_typed_with_headers::<WebRefreshResponse>(
                            &my_base, "POST", "/v1/auth/web-refresh", None, &[("X-OarChat-Web", "1")], None,
                        ).await;
                    }
                }
                match res {
                    Ok(resp) if matches_current() => {
                        store.access_token.set(Some(resp.token.clone()));
                        store
                            .session_token_origin
                            .replace((!my_origin.is_empty()).then_some(my_origin.clone()));
                        Ok(resp.token)
                    }
                    Ok(_) => Err((0, "session_origin_or_generation_changed".into())),
                    Err(e) => Err((e.status, e.code)),
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            let outcome: Result<String, (u16, String)> = if let Some(refresh) = store.refresh_token.get_untracked().filter(|s| !s.is_empty()) {
                // Persist `(sha256(refresh), attempt_id)` BEFORE sending `/v1/auth/refresh` so
                // any dropped response, network timeout, or OS kill/update mid-refresh replays
                // the exact same `attempt_id` against the backend's 24h idempotency cache.
                let attempt_id = crate::local_cache::get_or_create_refresh_attempt_id(&refresh);
                let req = RefreshTokenRequest {
                    refresh_token: refresh.clone(),
                    attempt_id: Some(attempt_id.clone()),
                    device_name: None,
                    platform: None,
                };
                let mut res = api_request_typed::<RefreshTokenResponse>(&my_base, "POST", "/v1/auth/refresh", None, to_val(&req)).await;
                if matches!(&res, Err(e) if e.status == 409 && e.code == "refresh_recently_rotated")
                    && matches_current()
                {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(500)).await;
                    if matches_current() {
                        let retry_rt = store
                            .refresh_token
                            .get_untracked()
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| refresh.clone());
                        let retry_att = crate::local_cache::get_or_create_refresh_attempt_id(&retry_rt);
                        let retry_req = RefreshTokenRequest {
                            refresh_token: retry_rt,
                            attempt_id: Some(retry_att),
                            device_name: None,
                            platform: None,
                        };
                        res = api_request_typed::<RefreshTokenResponse>(&my_base, "POST", "/v1/auth/refresh", None, to_val(&retry_req)).await;
                    }
                }
                match res {
                    Ok(resp) if matches_current() => {
                        store.access_token.set(Some(resp.token.clone()));
                        store.refresh_token.set(Some(resp.refresh_token.clone()));
                        store
                            .session_token_origin
                            .replace((!my_origin.is_empty()).then_some(my_origin.clone()));
                        // Await durable OS Keychain/KeyStore persistence BEFORE releasing the
                        // single-flight lock or clearing `pending_refresh_attempt`, so an
                        // immediate OS background kill or app update cannot lose `resp.refresh_token`.
                        let _ = crate::local_cache::save_credentials_and_wait(
                            my_sgen,
                            StoredCredentials {
                                refresh_token: resp.refresh_token,
                                api_base_url: my_base.clone(),
                                user_id: store.current_user_id.get_untracked(),
                            },
                        )
                        .await;
                        Ok(resp.token)
                    }
                    Ok(_) => Err((0, "session_origin_or_generation_changed".into())),
                    Err(e) => Err((e.status, e.code)),
                }
            } else { Err((401, "missing_refresh_token".into())) };

            REFRESH_FLIGHT.with(|cell| {
                let mut st = cell.borrow_mut();
                st.in_flight = false;
                st.last_sgen = my_sgen;
                st.last_origin = my_origin;
                st.last_result = Some(outcome.clone());
                for w in st.waiters.drain(..) { w.wake(); }
            });
            return outcome;
        }
    }

    async fn resolve_401_token(
        store: ClientStore,
        sgen: u64,
        expected_origin: &str,
        sent_token: &Option<String>,
    ) -> Option<String> {
        let still_same = || {
            current_session_generation() == sgen
                && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    == expected_origin
        };
        if !still_same() { return None; }
        let cur = store.access_token.get_untracked();
        if cur.is_some() && &cur != sent_token { return cur; }
        match refresh_session_single_flight(store).await {
            Ok(tok) if still_same() => Some(tok),
            Err((401, _)) if still_same() => {
                crate::live_api::handle_auth_refresh_401(store);
                None
            }
            _ => None,
        }
    }
    pub async fn authed_request(store: ClientStore, method: &str, path: &str, body: Option<Value>) -> Result<Value, ApiClientError> {
        let (sgen, base, sent) = (current_session_generation(), store.api_base_url.get_untracked(), store.access_token.get_untracked());
        let expected_origin = crate::state::normalize_api_origin(&base);
        match api_request_raw_ref(&base, method, path, sent.as_deref(), &[], body.as_ref()).await {
            Err(err) if err.status == 401 => match resolve_401_token(store, sgen, &expected_origin, &sent).await {
                Some(tok) => api_request_raw_ref(&base, method, path, Some(&tok), &[], body.as_ref()).await,
                None => Err(err),
            },
            other => other,
        }
    }
    pub async fn authed_request_typed<Resp: DeserializeOwned + Send + 'static>(
        store: ClientStore, method: &str, path: &str, body: Option<Value>,
    ) -> Result<Resp, ApiClientError> {
        let (sgen, base, sent) = (current_session_generation(), store.api_base_url.get_untracked(), store.access_token.get_untracked());
        let expected_origin = crate::state::normalize_api_origin(&base);
        match api_request_typed_with_headers_ref(&base, method, path, sent.as_deref(), &[], body.as_ref()).await {
            Err(err) if err.status == 401 => match resolve_401_token(store, sgen, &expected_origin, &sent).await {
                Some(tok) => api_request_typed_with_headers_ref(&base, method, path, Some(&tok), &[], body.as_ref()).await,
                None => Err(err),
            },
            other => other,
        }
    }
    pub(crate) async fn put_authed_bytes_with_refresh(
        store: ClientStore,
        path: &str,
        content_type: &str,
        bytes: Vec<u8>,
    ) -> Result<(), ApiClientError> {
        let (sgen, base, sent) = (
            current_session_generation(),
            store.api_base_url.get_untracked(),
            store.access_token.get_untracked(),
        );
        let expected_origin = crate::state::normalize_api_origin(&base);
        let url = format!("{}{}", base.trim_end_matches('/'), path);
        if !is_same_api_origin(&expected_origin, &url) {
            return Err(ApiClientError {
                status: 0,
                code: "untrusted_origin".into(),
                message: String::new(),
            });
        }
        let parse_err = |status: u16, body: &[u8]| -> ApiClientError {
            let text = String::from_utf8_lossy(body);
            let parsed = serde_json::from_str::<Value>(&text).ok();
            let default_code = match status {
                401 => "unauthorized",
                403 => "forbidden",
                404 => "not_found",
                409 => "conflict",
                413 => "payload_too_large",
                429 => "rate_limited",
                _ => "upload_failed",
            };
            let code = parsed
                .as_ref()
                .and_then(|v| {
                    v.get("code")
                        .or_else(|| v.get("error"))
                        .and_then(Value::as_str)
                })
                .unwrap_or(default_code)
                .to_string();
            let message = parsed
                .as_ref()
                .and_then(|v| v.get("message").and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            ApiClientError {
                status,
                code,
                message,
            }
        };
        // Keep a retry copy up to the full 50 MiB encrypted blob limit so large
        // notebook image uploads also recover cleanly from 401 token refresh.
        let retry_copy = (sent.is_some() && bytes.len() <= 52 * 1024 * 1024).then(|| bytes.clone());
        let mut headers = vec![("Content-Type".into(), content_type.to_string())];
        if let Some(ref t) = sent {
            headers.push(("Authorization".into(), format!("Bearer {t}")));
        }
        let r = fetch(HttpRequest {
            method: "PUT".into(),
            url: url.clone(),
            headers,
            body: HttpBody::Bytes(bytes),
            follow_redirects: false,
            cache: HttpCache::NoStore,
        })
        .await
        .map_err(|_| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: String::new(),
        })?;
        if r.status() == 401 {
            let Some(fresh) = resolve_401_token(store, sgen, &expected_origin, &sent).await else {
                return Err(parse_err(401, &r.body));
            };
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
            {
                return Err(parse_err(401, &r.body));
            }
            let Some(retry_bytes) = retry_copy else {
                return Err(parse_err(401, &r.body));
            };
            let r2 = fetch(HttpRequest {
                method: "PUT".into(),
                url,
                headers: vec![
                    ("Content-Type".into(), content_type.to_string()),
                    ("Authorization".into(), format!("Bearer {fresh}")),
                ],
                body: HttpBody::Bytes(retry_bytes),
                follow_redirects: false,
                cache: HttpCache::NoStore,
            })
            .await
            .map_err(|_| ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: String::new(),
            })?;
            return if (200..300).contains(&r2.status()) {
                Ok(())
            } else {
                Err(parse_err(r2.status(), &r2.body))
            };
        }
        if (200..300).contains(&r.status()) {
            Ok(())
        } else {
            Err(parse_err(r.status(), &r.body))
        }
    }

    pub fn fetch_auth_providers(store: ClientStore) {
        let base_url = store.api_base_url.get_untracked();
        spawn_app(async move {
            let (prov_res, cfg_res) = join2(
                api_request_typed::<AuthProvidersResponse>(&base_url, "GET", "/v1/auth/providers", None, None),
                api_request_typed::<ClientConfigResponse>(&base_url, "GET", "/v1/client-config", None, None),
            ).await;
            if store.api_base_url.get_untracked() != base_url { return; }
            batch(|| {
                if let Ok(resp) = prov_res {
                    let base = base_url.trim_end_matches('/');
                    store.oauth_providers.set(resp.providers.into_iter().filter(|id| id.eq_ignore_ascii_case("google")).map(|id| OAuthProviderItem {
                        id: "google".into(), label: "Google".into(),
                        authorize_url: format!("{base}/v1/auth/oauth/{}/authorize", url_encode(&id)),
                    }).collect());
                }
                if let Ok(cfg) = cfg_res {
                    store.apply_client_config(&cfg);
                }
            });
        });
    }
    pub fn fetch_client_config(store: ClientStore) {
        let base_url = store.api_base_url.get_untracked();
        spawn_app(async move {
            let Ok(cfg) = api_request_typed::<ClientConfigResponse>(
                &base_url,
                "GET",
                "/v1/client-config",
                None,
                None,
            )
            .await
            else {
                return;
            };
            if store.api_base_url.get_untracked() != base_url {
                return;
            }
            store.apply_client_config(&cfg);
        });
    }
    pub fn resync_workspace(store: ClientStore) {
        let sgen = current_session_generation();
        if store.advanced_resyncing.get_untracked() == Some(sgen) {
            return;
        }
        store.advanced_resyncing.set(Some(sgen));
        let clear_resyncing = move || {
            if store.advanced_resyncing.get_untracked() == Some(sgen) {
                store.advanced_resyncing.set(None);
            }
        };
        if !store.live_mode.get_untracked() {
            clear_resyncing();
            store.toast_ok("settingsAdvancedResyncDone");
            return;
        }
        if !store.is_live_connected_untracked() {
            clear_resyncing();
            store.toast_err("settingsAdvancedResyncFailed");
            return;
        }
        let (me_id, base_url, prev_ws, req_seq) = (
            store.current_user_id.get_untracked(),
            store.api_base_url.get_untracked(),
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_app(async move {
            let (cfg_res, ws_res) = join2(
                api_request_typed::<ClientConfigResponse>(
                    &base_url,
                    "GET",
                    "/v1/client-config",
                    None,
                    None,
                ),
                authed_request_typed::<Vec<WorkspaceDto>>(store, "GET", "/v1/workspaces", None),
            )
            .await;
            if current_session_generation() != sgen || store.current_user_id.get_untracked() != me_id {
                clear_resyncing();
                return;
            }
            if let Ok(cfg) = cfg_res
                && store.api_base_url.get_untracked() == base_url
            {
                store.apply_client_config(&cfg);
            }
            match ws_res {
                Ok(ws_dtos) => {
                    let preferred = (!prev_ws.is_nil()).then_some(prev_ws);
                    crate::live_api::reconcile_workspaces_list_with_mode(
                        store,
                        ws_dtos,
                        preferred,
                        req_seq,
                        true,
                    );
                    if !store.ws_connected.get_untracked() {
                        crate::live_api::start_live_websocket(store);
                    }
                    clear_resyncing();
                    store.toast_ok("settingsAdvancedResyncDone");
                }
                Err(_) => {
                    clear_resyncing();
                    store.toast_err("settingsAdvancedResyncFailed");
                }
            }
        });
    }
    fn oauth_client_kind() -> &'static str {
        #[cfg(target_arch = "wasm32")]
        {
            "web"
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            "mobile"
        }
        #[cfg(not(any(target_arch = "wasm32", target_os = "ios", target_os = "android")))]
        {
            "native"
        }
    }

    pub(crate) fn apply_oauth_exchange_error(store: ClientStore, err: &ApiClientError) {
        let locale = store.locale.get_untracked();
        let msg = if err.code == "email_taken" {
            store.tr("errOAuthEmailLinkRequiresPassword")
        } else {
            err.localized(locale)
        };
        batch(|| {
            store.pending_oauth_pkce.set(None);
            store.auth_loading.set(false);
            store.auth_status_banner.set(Some(msg.clone()));
            store.auth_status_banner_is_error.set(true);
            store.auth_status_banner_go_signin.set(false);
            if matches!(
                store.auth_stage.get_untracked(),
                AuthStage::Register | AuthStage::Restoring
            ) {
                store.auth_register_step.set(1);
                store.auth_register_code.set(String::new());
                store.auth_stage.set(AuthStage::SignIn);
            }
        });
        clear_session_oauth_pkce();
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            store.show_toast(msg, OpsToastTone::Error);
        }
    }

    pub fn handle_oauth_error(store: ClientStore, error_code: String, state_opt: Option<String>) {
        let should_clear = state_opt.as_deref().map(str::trim).is_none_or(|incoming| {
            incoming.is_empty()
                || store
                    .pending_oauth_pkce
                    .with_untracked(|p| p.as_ref().is_none_or(|(_, s, _)| s == incoming))
        });
        let code = error_code.trim().to_ascii_lowercase();
        let is_cancel = matches!(code.as_str(), "access_denied" | "cancelled" | "canceled");
        let err_msg = (!is_cancel).then(|| {
            let localized = oarchat_i18n::api_error_text::api_error_text(
                store.locale.get_untracked(),
                &code,
                None,
            );
            if localized.trim().is_empty() || localized == code {
                store.tr("toastOAuthFailed")
            } else {
                localized
            }
        });
        batch(|| {
            if should_clear {
                store.pending_oauth_pkce.set(None);
            }
            store.auth_loading.set(false);
            if matches!(
                store.auth_stage.get_untracked(),
                AuthStage::Register | AuthStage::Restoring
            ) {
                store.auth_register_step.set(1);
                store.auth_register_code.set(String::new());
                store.auth_stage.set(AuthStage::SignIn);
            }
            if let Some(ref msg) = err_msg {
                store.auth_status_banner.set(Some(msg.clone()));
                store.auth_status_banner_is_error.set(true);
                store.auth_status_banner_go_signin.set(false);
            }
        });
        if should_clear {
            clear_session_oauth_pkce();
        }
        if let Some(msg) = err_msg {
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                store.show_toast(msg, OpsToastTone::Error);
            }
        } else {
            store.toast_info("toastOAuthCancelled");
        }
    }

    pub fn handle_sso_error(store: ClientStore, error_code: String, _state_opt: Option<String>) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            store.pending_sso_verifier.set(None);
            clear_session_sso_verifier();
            return;
        }
        let locale = store.locale.get_untracked();
        let code = error_code.trim().to_ascii_lowercase();
        let generic_fallback = oarchat_i18n::api_error_text::api_error_text(locale, "", None);
        let msg = if code.is_empty() {
            store.tr("toastSsoFailed")
        } else {
            let localized = oarchat_i18n::api_error_text::api_error_text(locale, &code, None);
            if localized.trim().is_empty()
                || localized.eq_ignore_ascii_case(&code)
                || localized == generic_fallback
            {
                store.tr("toastSsoFailed")
            } else {
                localized
            }
        };
        batch(|| {
            store.pending_sso_verifier.set(None);
            store.auth_loading.set(false);
            if matches!(
                store.auth_stage.get_untracked(),
                AuthStage::Register | AuthStage::Restoring
            ) {
                store.auth_register_step.set(1);
                store.auth_register_code.set(String::new());
                store.auth_stage.set(AuthStage::SignIn);
            }
            store.auth_status_banner.set(Some(msg));
            store.auth_status_banner_is_error.set(true);
            store.auth_status_banner_go_signin.set(false);
        });
        clear_session_sso_verifier();
    }

    #[cfg(target_arch = "wasm32")]
    fn current_web_return_origin() -> Option<String> {
        web_sys::window()
            .and_then(|w| w.location().origin().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && s != "null")
    }

    pub fn start_oauth_login(store: ClientStore, provider: String) {
        if store.auth_loading.get_untracked()
            || store.auth_stage.get_untracked() == AuthStage::Authenticated
        {
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let kind = oauth_client_kind();
        let invite_code = {
            let raw = store.join_invite_code_input.get();
            let t = raw.trim();
            (!t.is_empty()).then(|| match oarchat_core::parse_oarchat_link(t) {
                Some(oarchat_core::ParsedOarChatLink::Invite { code, .. }) => code,
                _ => t.to_string(),
            })
        };
        batch(|| {
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
            store.auth_loading.set(true);
        });
        spawn_app(async move {
            let mut path = format!("/v1/auth/oauth/{}/authorize?handoff_challenge={challenge}&client_kind={kind}", url_encode(&provider));
            if let Some(c) = invite_code { path.push_str(&format!("&invite_code={}", url_encode(&c))); }
            #[cfg(target_arch = "wasm32")]
            if let Some(ret_origin) = current_web_return_origin() {
                path.push_str(&format!("&return_origin={}", url_encode(&ret_origin)));
            }
            let res = api_request_typed::<OAuthAuthorizeResponse>(&base_url, "GET", &path, None, None).await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                return;
            }
            match res {
                Ok(resp) => {
                    if !is_allowed_oauth_authorize_url(&provider, &resp.authorize_url, &base_url) {
                        let msg = store.tr("toastOAuthFailed");
                        batch(|| {
                            store.pending_oauth_pkce.set(None);
                            store.auth_loading.set(false);
                            store.auth_status_banner.set(Some(msg));
                            store.auth_status_banner_is_error.set(true);
                            store.auth_status_banner_go_signin.set(false);
                        });
                        clear_session_oauth_pkce();
                        return;
                    }
                    store.pending_oauth_pkce.set(Some((provider.clone(), resp.state.to_string(), verifier.clone())));
                    persist_session_oauth_pkce(&base_url, &provider, &resp.state.to_string(), &verifier);
                    launch_external_auth_session(store, resp.authorize_url.trim().to_string(), false, sgen, base_url).await;
                }
                Err(e) => {
                    apply_oauth_exchange_error(store, &e);
                }
            }
        });
    }
    pub fn complete_oauth_callback(store: ClientStore, code: String, state_str: String) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            store.pending_oauth_pkce.set(None);
            clear_session_oauth_pkce();
            return;
        }
        if store.auth_loading.get_untracked() {
            return;
        }
        let trimmed_state = state_str.trim();
        let cur_base_url = store.api_base_url.get_untracked();
        let pkce_slot = store
            .pending_oauth_pkce
            .get_untracked()
            .or_else(|| load_session_oauth_pkce_for_origin(&cur_base_url));
        let (Ok(state_uuid), Some((provider, verifier))) = (
            Uuid::parse_str(trimmed_state),
            pkce_slot.and_then(|(p, s, v)| (s == trimmed_state).then_some((p, v))),
        ) else {
            let msg = store.tr("toastOAuthFailed");
            batch(|| {
                store.pending_oauth_pkce.set(None);
                store.auth_loading.set(false);
                store.auth_status_banner.set(Some(msg));
                store.auth_status_banner_is_error.set(true);
                store.auth_status_banner_go_signin.set(false);
                if matches!(
                    store.auth_stage.get_untracked(),
                    AuthStage::Register | AuthStage::Restoring
                ) {
                    store.auth_register_step.set(1);
                    store.auth_stage.set(AuthStage::SignIn);
                }
            });
            clear_session_oauth_pkce();
            return;
        };
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        batch(|| {
            store.pending_oauth_pkce.set(None);
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
            store.auth_loading.set(true);
        });
        clear_session_oauth_pkce();
        store.toast_info("toastOAuthCompleting");
        spawn_app(async move {
            let req = OAuthExchangeRequest {
                code, state: state_uuid, verifier,
                device_name: Some(client_device_name()),
                platform: Some(client_platform_tag().into()),
            };
            let path = format!("/v1/auth/oauth/{}/exchange", url_encode(&provider));
            let res = api_request_typed::<AuthResponse>(&base_url, "POST", &path, None, to_val(&req)).await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                return;
            }
            match res {
                Ok(auth) => {
                    store.pending_oauth_pkce.set(None);
                    clear_session_oauth_pkce();
                    store.apply_auth_response(auth);
                    store.auth_loading.set(false);
                    hydrate_active_workspace(store);
                    start_live_websocket(store);
                }
                Err(e) => {
                    apply_oauth_exchange_error(store, &e);
                }
            }
        });
    }
    fn start_countdown(secs_sig: nsh_core::prelude::Signal<u32>, gen_sig: nsh_core::prelude::Signal<u64>, seconds: u32) {
        let initial = seconds.clamp(1, 300);
        let my_gen = gen_sig.get_untracked().wrapping_add(1);
        batch(|| {
            gen_sig.set(my_gen);
            secs_sig.set(initial);
        });
        spawn_app(async move {
            let mut rem = initial;
            while rem > 0 {
                timer(Duration::from_secs(1)).await;
                if gen_sig.get_untracked() != my_gen { return; }
                rem = rem.saturating_sub(1);
                secs_sig.set(rem);
            }
        });
    }
    pub fn normalize_email_action_token(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() { return String::new(); }
        if let Some(
            oarchat_core::ParsedOarChatLink::VerifyEmail { token, .. }
            | oarchat_core::ParsedOarChatLink::ResetPassword { token, .. },
        ) = oarchat_core::parse_oarchat_link(trimmed)
        {
            return token;
        }
        // Fallback for pasted query/fragment strings containing token=...
        for sep in ['#', '?'] {
            if let Some((_, rest)) = trimmed.split_once(sep) {
                for pair in rest.split('&') {
                    if let Some((k, v)) = pair.split_once('=')
                        && k.trim() == "token"
                        && !v.trim().is_empty()
                    {
                        return v.trim().to_string();
                    }
                }
            }
        }
        trimmed.to_string()
    }
    fn client_platform_tag() -> &'static str {
        #[cfg(target_arch = "wasm32")]
        { "web" }
        #[cfg(target_os = "macos")]
        { "macos" }
        #[cfg(target_os = "windows")]
        { "windows" }
        #[cfg(target_os = "linux")]
        { "linux" }
        #[cfg(target_os = "ios")]
        { "ios" }
        #[cfg(target_os = "android")]
        { "android" }
        #[cfg(not(any(target_arch = "wasm32", target_os = "macos", target_os = "windows", target_os = "linux", target_os = "ios", target_os = "android")))]
        { "desktop" }
    }
    fn client_device_name() -> String {
        match client_platform_tag() {
            "web" => "OarChat Web".into(),
            "ios" => "OarChat iOS".into(),
            "android" => "OarChat Android".into(),
            "macos" => "OarChat macOS".into(),
            "windows" => "OarChat Windows".into(),
            "linux" => "OarChat Linux".into(),
            _ => "OarChat Pure Rust".into(),
        }
    }
    fn finish_email_verified_transition(store: ClientStore, submitted_code: Option<&str>) {
        let reopen_pw = store.reopen_change_password_after_verify.get_untracked();
        batch(|| {
            store.email_verify_req_seq.set(
                store.email_verify_req_seq.get_untracked().wrapping_add(1),
            );
            store.current_user_email_verified.set(true);
            store.pending_email_verify_refresh.set(false);
            store.email_verify_busy.set(false);
            store.email_verify_feedback.set(None);
            store.reopen_change_password_after_verify.set(false);
            if let Some(sub) = submitted_code
                && store.verify_code_input.get_untracked() == sub
            {
                store.verify_code_input.set(String::new());
            }
            if reopen_pw {
                store.open_change_password_dialog();
            } else {
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::VerifyEmail));
            }
        });
        store.toast_ok("emailVerified");
    }
    pub fn send_email_verify_code(store: ClientStore) {
        if store.email_verify_busy.get_untracked() || store.email_verify_cooldown_secs.get_untracked() > 0 {
            return;
        }
        if !store.live_mode.get_untracked() {
            store.email_verify_feedback.set(Some((store.tr("emailVerificationSent"), false)));
            start_countdown(store.email_verify_cooldown_secs, store.email_verify_cooldown_gen, 60);
            return;
        }
        if !store.is_live_connected_untracked() {
            store.email_verify_feedback.set(Some((store.tr("nshVerifySignInRequired"), true)));
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let req_seq = store.email_verify_req_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.email_verify_req_seq.set(req_seq);
            store.email_verify_busy.set(true);
            store.email_verify_feedback.set(None);
        });
        spawn_app(async move {
            match authed_request(store, "POST", "/v1/auth/email/verify/send", Some(json!({}))).await {
                Ok(val)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    let already = val.get("already_verified").and_then(Value::as_bool).unwrap_or(false);
                    if already {
                        if let Ok(me) = authed_request_typed::<MeEnvelopeResponse>(store, "GET", "/v1/me", None).await
                            && store.email_verify_req_seq.get_untracked() == req_seq
                            && current_session_generation() == sgen
                        {
                            store.apply_user_dto(&me.user);
                        }
                        if store.email_verify_req_seq.get_untracked() == req_seq {
                            finish_email_verified_transition(store, None);
                            crate::live_api::refresh_workspaces_and_hydrate(store, None);
                        }
                    } else {
                        batch(|| {
                            store.email_verify_busy.set(false);
                            store.email_verify_feedback.set(Some((store.tr("emailVerificationSent"), false)));
                        });
                        start_countdown(store.email_verify_cooldown_secs, store.email_verify_cooldown_gen, 60);
                    }
                }
                Err(e)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    batch(|| {
                        store.email_verify_busy.set(false);
                        store.email_verify_feedback.set(Some((e.localized(store.locale.get_untracked()), true)));
                    });
                }
                _ => {}
            }
        });
    }
    pub(crate) fn apply_confirmed_email_verify(store: ClientStore, submitted_code: &str) {
        finish_email_verified_transition(store, Some(submitted_code));
        if store.is_live_connected() { crate::live_api::refresh_workspaces_and_hydrate(store, None); }
    }
    pub fn confirm_email_verify(store: ClientStore, code: String) {
        if store.email_verify_busy.get_untracked() { return; }
        let token = normalize_email_action_token(&code);
        let is_legacy_link = crate::auth::is_long_recovery_link_token(&token);
        let clean_otp: String = token.chars().filter(char::is_ascii_digit).collect();
        if !is_legacy_link && clean_otp.len() != 6 {
            store.email_verify_feedback.set(Some((store.tr("nshAuthNeedCode"), true)));
            return;
        }
        let wire_token = if is_legacy_link { token } else { clean_otp };
        let submitted_code = code;
        if !store.live_mode.get_untracked() {
            apply_confirmed_email_verify(store, &submitted_code);
            return;
        }
        if !store.is_live_connected_untracked() {
            if !is_legacy_link {
                store.email_verify_feedback.set(Some((store.tr("nshVerifySignInRequired"), true)));
                return;
            }
            let sgen = current_session_generation();
            let base_url = store.api_base_url.get_untracked();
            let req_seq = store.email_verify_req_seq.get_untracked().wrapping_add(1);
            batch(|| {
                store.email_verify_req_seq.set(req_seq);
                store.email_verify_busy.set(true);
                store.email_verify_feedback.set(None);
            });
            spawn_app(async move {
                let res = api_request(
                    &base_url,
                    "POST",
                    "/v1/auth/email/verify",
                    None,
                    to_val(&EmailVerifyRequest { token: wire_token }),
                )
                .await;
                if store.email_verify_req_seq.get_untracked() != req_seq {
                    return;
                }
                if current_session_generation() != sgen || store.api_base_url.get_untracked() != base_url {
                    store.email_verify_busy.set(false);
                    return;
                }
                match res {
                    Ok(_) => {
                        batch(|| {
                            store.email_verify_busy.set(false);
                            store.pending_email_verify_refresh.set(false);
                            store.reopen_change_password_after_verify.set(false);
                            store.email_verify_feedback.set(None);
                            if store.verify_code_input.get_untracked() == submitted_code {
                                store.verify_code_input.set(String::new());
                            }
                        });
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::VerifyEmail));
                        store.toast_ok("toastEmailVerified");
                    }
                    Err(e) => {
                        batch(|| {
                            store.email_verify_busy.set(false);
                            store.pending_email_verify_refresh.set(false);
                            store.email_verify_feedback.set(Some((e.localized(store.locale.get_untracked()), true)));
                        });
                    }
                }
            });
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let req_seq = store.email_verify_req_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.email_verify_req_seq.set(req_seq);
            store.email_verify_busy.set(true);
            store.email_verify_feedback.set(None);
        });
        spawn_app(async move {
            match authed_request(
                store,
                "POST",
                "/v1/auth/email/verify",
                to_val(&EmailVerifyRequest { token: wire_token }),
            )
            .await
            {
                Ok(_)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    match authed_request_typed::<MeEnvelopeResponse>(store, "GET", "/v1/me", None).await {
                        Ok(me)
                            if store.email_verify_req_seq.get_untracked() == req_seq
                                && current_session_generation() == sgen
                                && store.current_user_id.get_untracked() == me_id =>
                        {
                            store.apply_user_dto(&me.user);
                            if me.user.email_verified {
                                apply_confirmed_email_verify(store, &submitted_code);
                            } else {
                                batch(|| {
                                    store.email_verify_busy.set(false);
                                    store.pending_email_verify_refresh.set(false);
                                    store.email_verify_feedback.set(Some((store.tr("errTokenInvalid"), true)));
                                });
                            }
                        }
                        Err(_)
                            if store.email_verify_req_seq.get_untracked() == req_seq
                                && current_session_generation() == sgen
                                && store.current_user_id.get_untracked() == me_id =>
                        {
                            batch(|| {
                                store.email_verify_busy.set(false);
                                store.pending_email_verify_refresh.set(true);
                                store.email_verify_feedback.set(Some((store.tr("emailVerifyRefreshPending"), true)));
                            });
                        }
                        _ => {}
                    }
                }
                Err(e)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    batch(|| {
                        store.email_verify_busy.set(false);
                        store.pending_email_verify_refresh.set(false);
                        store.email_verify_feedback.set(Some((e.localized(store.locale.get_untracked()), true)));
                    });
                }
                _ => {}
            }
        });
    }
    pub fn refresh_current_user_email_status(store: ClientStore) {
        if store.email_verify_busy.get_untracked() { return; }
        if !store.live_mode.get_untracked() {
            finish_email_verified_transition(store, None);
            return;
        }
        if !store.is_live_connected_untracked() {
            store.email_verify_feedback.set(Some((store.tr("nshVerifySignInRequired"), true)));
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let req_seq = store.email_verify_req_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.email_verify_req_seq.set(req_seq);
            store.email_verify_busy.set(true);
        });
        spawn_app(async move {
            match authed_request_typed::<MeEnvelopeResponse>(store, "GET", "/v1/me", None).await {
                Ok(me)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    store.apply_user_dto(&me.user);
                    if me.user.email_verified {
                        finish_email_verified_transition(store, None);
                        crate::live_api::refresh_workspaces_and_hydrate(store, None);
                    } else {
                        batch(|| {
                            store.email_verify_busy.set(false);
                            store.pending_email_verify_refresh.set(false);
                            store.email_verify_feedback.set(Some((store.tr("errTokenInvalid"), true)));
                        });
                    }
                }
                Err(e)
                    if store.email_verify_req_seq.get_untracked() == req_seq
                        && current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.email_verify_busy.set(false);
                        store.pending_email_verify_refresh.set(true);
                        store.email_verify_feedback.set(Some((store.tr("emailVerifyRefreshPending"), true)));
                    });
                    if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::VerifyEmail))) {
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
                _ => {}
            }
        });
    }
    pub fn send_password_reset_code(store: ClientStore, email: String) {
        let trimmed = email.trim().to_string();
        let trimmed_lower = trimmed.to_ascii_lowercase();
        let cd_em = store.forgot_reset_cooldown_email.get_untracked();
        let cd_blocks = store.forgot_reset_cooldown_secs.get_untracked() > 0
            && (cd_em.is_empty() || cd_em == trimmed_lower);
        if store.forgot_reset_sending.get_untracked()
            || store.forgot_reset_busy.get_untracked()
            || cd_blocks
        {
            return;
        }
        if trimmed.is_empty() {
            let msg = store.tr("nshAuthNeedEmail");
            batch(|| {
                store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                store.forgot_reset_go_register.set(false);
            });
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Warning);
            }
            return;
        }
        if !crate::live_api::is_valid_lookup_email(&trimmed) {
            let msg = store.tr("nshAuthNeedValidEmail");
            batch(|| {
                store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                store.forgot_reset_go_register.set(false);
            });
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Warning);
            }
            return;
        }
        if !store.live_mode.get_untracked() {
            let msg = store.tr("nshAuthResetOfflineHint");
            batch(|| {
                store.auth_reset_token.set(String::new());
                store.forgot_reset_cooldown_email.set(trimmed_lower);
                store.forgot_reset_feedback.set(Some((msg.clone(), false)));
                store.forgot_reset_go_register.set(false);
                store.forgot_reset_step.set(2);
            });
            start_countdown(store.forgot_reset_cooldown_secs, store.forgot_reset_cooldown_gen, 60);
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Info);
            }
            return;
        }
        let sgen = current_session_generation();
        let req_seq = store.forgot_reset_req_seq.get_untracked().wrapping_add(1);
        let (base_url, req) = (store.api_base_url.get_untracked(), PasswordResetSendRequest { email: trimmed });
        batch(|| {
            store.forgot_reset_req_seq.set(req_seq);
            store.forgot_reset_sending.set(true);
            store.forgot_reset_feedback.set(None);
            store.forgot_reset_go_register.set(false);
        });
        spawn_app(async move {
            let res = api_request(&base_url, "POST", "/v1/auth/password/reset/send", None, to_val(&req)).await;
            if store.forgot_reset_req_seq.get_untracked() != req_seq {
                return;
            }
            if current_session_generation() != sgen
                || store.api_base_url.get_untracked() != base_url
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                store.forgot_reset_sending.set(false);
                return;
            }
            match res {
                Ok(_) => {
                    let msg = store.tr("toastPasswordResetCodeSent");
                    batch(|| {
                        store.forgot_reset_sending.set(false);
                        store.auth_reset_token.set(String::new());
                        store.forgot_reset_cooldown_email.set(trimmed_lower);
                        store.forgot_reset_feedback.set(Some((msg.clone(), false)));
                        store.forgot_reset_go_register.set(false);
                        store.forgot_reset_step.set(2);
                    });
                    start_countdown(store.forgot_reset_cooldown_secs, store.forgot_reset_cooldown_gen, 60);
                    if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                        store.show_toast(msg, OpsToastTone::Success);
                    }
                }
                Err(e) => {
                    let not_registered = e.code == "email_not_registered";
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.forgot_reset_sending.set(false);
                        store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                        store.forgot_reset_go_register.set(not_registered);
                    });
                    if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
            }
        });
    }
    pub(crate) fn apply_confirmed_password_reset(
        store: ClientStore,
        submitted_token: &str,
        submitted_new_password: &str,
    ) {
        batch(|| {
            store.forgot_reset_req_seq.set(
                store.forgot_reset_req_seq.get_untracked().wrapping_add(1),
            );
            store.forgot_reset_sending.set(false);
            store.forgot_reset_busy.set(false);
            store.forgot_reset_feedback.set(None);
            store.forgot_reset_go_register.set(false);
            store.forgot_reset_step.set(1);
            store.forgot_reset_cooldown_gen.set(
                store.forgot_reset_cooldown_gen.get_untracked().wrapping_add(1),
            );
            store.forgot_reset_cooldown_secs.set(0);
            store.forgot_reset_cooldown_email.set(String::new());
            store.forgot_reset_confirm_pw.set(String::new());
            store.forgot_reset_show_pw.set(false);
            store.forgot_reset_show_confirm.set(false);
            if store.auth_reset_token.get_untracked() == submitted_token {
                store.auth_reset_token.set(String::new());
            }
            if store.password_new_input.get_untracked() == submitted_new_password
                && !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ChangePassword)))
            {
                store.password_new_input.set(String::new());
            }
        });
        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::ForgotPassword));
        store.auth_stage.set(AuthStage::SignIn);
        store.toast_ok("toastPasswordResetSuccess");
    }
    pub fn confirm_password_reset(
        store: ClientStore,
        token: String,
        new_password: String,
        confirm_password: String,
    ) {
        if store.forgot_reset_busy.get_untracked() || store.forgot_reset_sending.get_untracked() {
            return;
        }
        let normalized_token = normalize_email_action_token(&token);
        let is_recovery_link = crate::auth::is_long_recovery_link_token(&normalized_token);
        let email_for_otp = if is_recovery_link {
            None
        } else {
            let em = store.auth_email.get_untracked().trim().to_string();
            let digits: String = normalized_token.chars().filter(char::is_ascii_digit).collect();
            if digits.len() != 6 {
                let msg = store.tr("nshAuthNeedCode");
                batch(|| {
                    store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                    store.forgot_reset_go_register.set(false);
                });
                if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                    store.show_toast(msg, OpsToastTone::Warning);
                }
                return;
            }
            if em.is_empty() || !crate::live_api::is_valid_lookup_email(&em) {
                let msg = store.tr("nshAuthNeedValidEmail");
                batch(|| {
                    store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                    store.forgot_reset_go_register.set(false);
                });
                if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                    store.show_toast(msg, OpsToastTone::Warning);
                }
                return;
            }
            Some((em, digits))
        };
        if new_password.chars().count() < 8 {
            let msg = store.tr("nshAuthPasswordTooShort");
            batch(|| {
                store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                store.forgot_reset_go_register.set(false);
            });
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Warning);
            }
            return;
        }
        if confirm_password.is_empty() {
            let msg = store.tr("nshAuthNeedConfirmPassword");
            batch(|| {
                store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                store.forgot_reset_go_register.set(false);
            });
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Warning);
            }
            return;
        }
        if new_password != confirm_password {
            let msg = store.tr("nshAuthPwdMatchMismatch");
            batch(|| {
                store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                store.forgot_reset_go_register.set(false);
            });
            if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                store.show_toast(msg, OpsToastTone::Warning);
            }
            return;
        }
        if !store.live_mode.get_untracked() {
            apply_confirmed_password_reset(store, &token, &new_password);
            return;
        }
        let sgen = current_session_generation();
        let req_seq = store.forgot_reset_req_seq.get_untracked().wrapping_add(1);
        let submitted_token = token;
        let submitted_new_password = new_password.clone();
        let (wire_token, wire_email) = match email_for_otp {
            Some((em, digits)) => (digits, Some(em)),
            None => (normalized_token, None),
        };
        let (base_url, req) = (
            store.api_base_url.get_untracked(),
            PasswordResetRequest {
                token: wire_token,
                password: new_password,
                email: wire_email,
            },
        );
        batch(|| {
            store.forgot_reset_req_seq.set(req_seq);
            store.forgot_reset_busy.set(true);
            store.forgot_reset_feedback.set(None);
            store.forgot_reset_go_register.set(false);
        });
        spawn_app(async move {
            let res = api_request(&base_url, "POST", "/v1/auth/password/reset", None, to_val(&req)).await;
            if store.forgot_reset_req_seq.get_untracked() != req_seq {
                return;
            }
            if current_session_generation() != sgen
                || store.api_base_url.get_untracked() != base_url
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                store.forgot_reset_busy.set(false);
                return;
            }
            match res {
                Ok(_) => apply_confirmed_password_reset(store, &submitted_token, &submitted_new_password),
                Err(e) => {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.forgot_reset_busy.set(false);
                        store.forgot_reset_feedback.set(Some((msg.clone(), true)));
                        store.forgot_reset_go_register.set(false);
                    });
                    if !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword))) {
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
            }
        });
    }
    pub fn send_password_change_code(store: ClientStore) {
        if store.password_sending_code.get_untracked()
            || store.password_busy.get_untracked()
            || store.password_cooldown_secs.get_untracked() > 0
        {
            return;
        }
        let fallback_email = store.current_user_email.get_untracked();
        if !store.is_live_connected_untracked() {
            let msg = store.tr_args(
                "settingsAccountVerificationCodeSent",
                &[("email", &fallback_email), ("minutes", "10")],
            );
            batch(|| {
                store.password_error.set(None);
                store.password_info.set(Some(msg));
            });
            start_countdown(store.password_cooldown_secs, store.password_cooldown_gen, 60);
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        batch(|| {
            store.password_sending_code.set(true);
            store.password_error.set(None);
        });
        spawn_app(async move {
            match authed_request_typed::<PasswordChangeCodeResponse>(store, "POST", "/v1/me/password/code", Some(json!({}))).await {
                Ok(res) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    let target = if res.email.is_empty() { fallback_email } else { res.email };
                    let mins = ((res.expires_in_seconds + 59) / 60).clamp(1, 1440).to_string();
                    let msg = store.tr_args(
                        "settingsAccountVerificationCodeSent",
                        &[("email", &target), ("minutes", &mins)],
                    );
                    batch(|| {
                        store.password_sending_code.set(false);
                        store.password_error.set(None);
                        store.password_info.set(Some(msg));
                    });
                    start_countdown(
                        store.password_cooldown_secs,
                        store.password_cooldown_gen,
                        res.cooldown_seconds.clamp(1, 300) as u32,
                    );
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.password_sending_code.set(false);
                        store.password_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    pub(crate) fn apply_confirmed_password_change(
        store: ClientStore,
        base_url: String,
        resp: RefreshTokenResponse,
        submitted_current: &str,
        submitted_new: &str,
        submitted_code: &str,
    ) {
        if !resp.token.is_empty() { store.access_token.set(Some(resp.token)); }
        if !resp.refresh_token.is_empty() {
            store.refresh_token.set(Some(resp.refresh_token.clone()));
            crate::local_cache::save_credentials_async(StoredCredentials {
                refresh_token: resp.refresh_token.clone(), api_base_url: base_url, user_id: store.current_user_id.get(),
            });
            #[cfg(target_arch = "wasm32")]
            crate::live_api::establish_web_session_cookie(store, resp.refresh_token);
        }
        batch(|| {
            store.password_busy.set(false);
            store.password_error.set(None);
            store.password_info.set(None);
            if store.password_current_input.get_untracked() == submitted_current {
                store.password_current_input.set(String::new());
            }
            if store.password_new_input.get_untracked() == submitted_new
                && !store.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::ForgotPassword)))
            {
                store.password_new_input.set(String::new());
            }
            store.password_confirm_input.set(String::new());
            if store.password_code_input.get_untracked() == submitted_code {
                store.password_code_input.set(String::new());
            }
            store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::ChangePassword));
        });
        store.toast_ok("settingsAccountPasswordChanged");
        if store.is_live_connected_untracked() {
            start_live_websocket(store);
            fetch_active_sessions(store);
        }
    }
    pub fn confirm_password_change(
        store: ClientStore,
        current_password: String,
        new_password: String,
        confirm_password: String,
        code: String,
    ) {
        if store.password_busy.get_untracked() { return; }
        if current_password.is_empty() {
            store.password_error.set(Some(store.tr("errCurrentPasswordRequired")));
            return;
        }
        if new_password.chars().count() < 8 {
            store.password_error.set(Some(store.tr("errPasswordTooShort")));
            return;
        }
        if new_password.len() > 256 {
            store.password_error.set(Some(store.tr("errPasswordTooLong")));
            return;
        }
        if new_password == current_password {
            store.password_error.set(Some(store.tr("errPasswordUnchanged")));
            return;
        }
        if new_password != confirm_password {
            store.password_error.set(Some(store.tr("passwordsDoNotMatch")));
            return;
        }
        let normalized_code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        if normalized_code.is_empty() {
            store.password_error.set(Some(store.tr("errVerificationCodeRequired")));
            return;
        }
        if normalized_code.len() != 6 || !normalized_code.bytes().all(|b| b.is_ascii_digit()) {
            store.password_error.set(Some(store.tr("errVerificationCodeInvalid")));
            return;
        }
        if !store.is_live_connected_untracked() {
            apply_confirmed_password_change(
                store,
                store.api_base_url.get_untracked(),
                RefreshTokenResponse {
                    token: String::new(),
                    refresh_token: String::new(),
                    session_id: Uuid::nil(),
                    expires_at: Utc::now(),
                    refresh_expires_at: Utc::now(),
                },
                &current_password,
                &new_password,
                &code,
            );
            return;
        }
        let (sgen, base_url) = (current_session_generation(), store.api_base_url.get());
        batch(|| {
            store.password_busy.set(true);
            store.password_error.set(None);
        });
        store.ws_generation.set(store.ws_generation.get().wrapping_add(1));
        crate::live_api::clear_ws_outbound_tx();
        let (submitted_current, submitted_new, submitted_code) = (
            current_password.clone(),
            new_password.clone(),
            code.clone(),
        );
        let req = ChangePasswordRequest {
            current_password,
            new_password,
            verification_code: normalized_code,
            device_name: Some(client_device_name()),
            platform: Some(client_platform_tag().into()),
        };
        spawn_app(async move {
            match authed_request_typed::<RefreshTokenResponse>(store, "POST", "/v1/me/password", to_val(&req)).await {
                Ok(resp) if current_session_generation() == sgen => {
                    apply_confirmed_password_change(
                        store,
                        base_url,
                        resp,
                        &submitted_current,
                        &submitted_new,
                        &submitted_code,
                    );
                }
                Err(e) if current_session_generation() == sgen => {
                    batch(|| {
                        store.password_busy.set(false);
                        store.password_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                    if store.is_live_connected() { start_live_websocket(store); }
                }
                _ => {}
            }
        });
    }

    /// Strictly read-only OS notification permission check (never triggers a system prompt).
    pub fn check_os_notification_permission(store: ClientStore) {
        spawn_app(async move {
            use nsh_core::notifications::NotificationPermission as Perm;
            match nsh_core::prelude::notification_permission().await {
                Perm::Denied => {
                    store.notification_permission_denied.set(true);
                }
                Perm::Granted => {
                    store.notification_permission_denied.set(false);
                }
                _ => {}
            }
        });
    }
    pub fn ensure_os_notification_permission(store: ClientStore) {
        if !store.desktop_notifications_enabled.get_untracked() {
            return;
        }
        // On Web (`wasm32`), browsers block or penalize non-user-gesture `Notification.requestPermission()`
        // calls on startup/login; only perform a passive read-only status sync there.
        #[cfg(target_arch = "wasm32")]
        {
            check_os_notification_permission(store);
        }
        #[cfg(not(target_arch = "wasm32"))]
        spawn_app(async move {
            use nsh_core::notifications::NotificationPermission as Perm;
            let mut perm = nsh_core::prelude::notification_permission().await;
            if perm == Perm::Default && store.desktop_notifications_enabled.get_untracked() {
                perm = nsh_core::prelude::request_notification_permission().await;
            }
            match perm {
                Perm::Denied => {
                    store.notification_permission_denied.set(true);
                }
                Perm::Granted => {
                    store.notification_permission_denied.set(false);
                }
                _ => {}
            }
        });
    }
    pub fn request_os_notification_permission(store: ClientStore) {
        spawn_app(async move {
            let perm = nsh_core::prelude::request_notification_permission().await;
            if !store.desktop_notifications_enabled.get_untracked() {
                return;
            }
            match perm {
                nsh_core::notifications::NotificationPermission::Denied => {
                    store.notification_permission_denied.set(true);
                }
                nsh_core::notifications::NotificationPermission::Granted => {
                    store.notification_permission_denied.set(false);
                }
                _ => {}
            }
        });
    }
    pub fn open_os_notification_settings() {
        #[cfg(target_os = "macos")]
        {
            let _ = oarchat_nshm::open_system_notification_settings();
        }
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(
                    oarchat_nshm::open_system_notification_settings,
                )
                .await;
            });
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            spawn_app(async move {
                let _ = nsh_core::prelude::open_app_settings().await;
            });
        }
    }
    pub fn clear_synced_fcm_registration_cache() {
        FCM_SYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        LAST_SYNCED_FCM_REGISTRATION
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    pub fn clear_synced_apns_registration_cache() {
        APNS_SYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        LAST_SYNCED_APNS_REGISTRATION
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn has_synced_apns_registration_cache() -> bool {
        LAST_SYNCED_APNS_REGISTRATION
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .is_some()
    }
    pub fn retry_mobile_push_device_sync_if_needed(store: ClientStore) {
        if store.is_live_connected_untracked()
            && store.auth_stage.get_untracked() == AuthStage::Authenticated
            && store.desktop_notifications_enabled.get_untracked()
            && store.access_token.get_untracked().is_some()
        {
            #[cfg(target_os = "android")]
            if let Some(reg) = oarchat_nshm::current_android_fcm_registration() {
                sync_android_fcm_device(store, reg);
            }
            #[cfg(target_os = "ios")]
            if let Some(reg) = oarchat_nshm::current_ios_apns_registration() {
                sync_ios_apns_device(store, reg);
            }
        }
    }
    pub fn sync_android_fcm_device(store: ClientStore, reg: oarchat_nshm::FcmDeviceRegistration) {
        if !store.is_live_connected_untracked()
            || store.auth_stage.get_untracked() != AuthStage::Authenticated
            || !store.desktop_notifications_enabled.get_untracked()
            || store.access_token.get_untracked().is_none()
        {
            return;
        }
        let Some(me_id) = store.current_user_id.get_untracked() else {
            return;
        };
        let token = reg.token.trim().to_string();
        if token.len() < 16 {
            return;
        }
        let base_url = store.api_base_url.get_untracked();
        let locale = store.locale.get_untracked().code().to_string();
        let tz_offset_minutes =
            (chrono::Local::now().offset().local_minus_utc() / 60).clamp(-720, 840);
        let refresh_token = store.refresh_token.get_untracked();
        let refresh_bound = refresh_token
            .as_deref()
            .is_some_and(|rt| !rt.trim().is_empty());
        let key = (
            me_id,
            base_url,
            token.clone(),
            locale.clone(),
            tz_offset_minutes,
            refresh_bound,
        );
        {
            let guard = LAST_SYNCED_FCM_REGISTRATION
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.as_ref() == Some(&key) {
                return;
            }
        }
        let req = oarchat_protocol::models::RegisterPushDeviceRequest {
            platform: reg.platform.to_string(),
            provider: reg.provider.to_string(),
            token,
            environment: "production".into(),
            bundle_id: reg.bundle_id,
            locale,
            timezone_offset_minutes: tz_offset_minutes,
            device_name: reg.device_name,
            app_version: env!("CARGO_PKG_VERSION").into(),
            refresh_token,
            endpoint: None,
            p256dh: None,
            auth_secret: None,
        };
        let sgen = current_session_generation();
        let sync_gen = FCM_SYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::PushDeviceDto>(
                store,
                "PUT",
                "/v1/me/push_devices",
                to_val(&req),
            )
            .await;
            if res.is_ok()
                && current_session_generation() == sgen
                && FCM_SYNC_GEN.load(std::sync::atomic::Ordering::Acquire) == sync_gen
                && store.desktop_notifications_enabled.get_untracked()
            {
                *LAST_SYNCED_FCM_REGISTRATION
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(key);
            }
        });
    }
    pub fn unregister_android_fcm_device_with_token(store: ClientStore, raw_token: String) {
        clear_synced_fcm_registration_cache();
        if !store.is_live_connected_untracked()
            || store.auth_stage.get_untracked() != AuthStage::Authenticated
            || store.access_token.get_untracked().is_none()
        {
            return;
        }
        let token = raw_token.trim().to_string();
        if token.len() < 16 {
            return;
        }
        let req = oarchat_protocol::models::UnregisterPushDeviceRequest {
            provider: "fcm".into(),
            token,
        };
        spawn_app(async move {
            let _ = authed_request_typed::<Value>(
                store,
                "POST",
                "/v1/me/push_devices/unregister",
                to_val(&req),
            )
            .await;
        });
    }
    pub fn unregister_android_fcm_device(store: ClientStore) {
        clear_synced_fcm_registration_cache();
        if !store.is_live_connected_untracked()
            || store.auth_stage.get_untracked() != AuthStage::Authenticated
            || store.access_token.get_untracked().is_none()
        {
            return;
        }
        let Some(reg) = oarchat_nshm::current_android_fcm_registration() else {
            return;
        };
        unregister_android_fcm_device_with_token(store, reg.token);
    }
    pub fn sync_ios_apns_device(store: ClientStore, reg: oarchat_nshm::ApnsDeviceRegistration) {
        if !store.is_live_connected_untracked()
            || store.auth_stage.get_untracked() != AuthStage::Authenticated
            || !store.desktop_notifications_enabled.get_untracked()
            || store.access_token.get_untracked().is_none()
        {
            return;
        }
        let Some(me_id) = store.current_user_id.get_untracked() else {
            return;
        };
        let token = reg.token.trim().to_ascii_lowercase();
        if !(32..=512).contains(&token.len())
            || !token.len().is_multiple_of(2)
            || !token.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return;
        }
        let environment = if reg.environment.eq_ignore_ascii_case("sandbox")
            || reg.environment.eq_ignore_ascii_case("development")
        {
            "sandbox".to_string()
        } else {
            "production".to_string()
        };
        let base_url = store.api_base_url.get_untracked();
        let locale = store.locale.get_untracked().code().to_string();
        let tz_offset_minutes =
            (chrono::Local::now().offset().local_minus_utc() / 60).clamp(-720, 840);
        let refresh_token = store.refresh_token.get_untracked();
        let refresh_bound = refresh_token
            .as_deref()
            .is_some_and(|rt| !rt.trim().is_empty());
        let key = (
            me_id,
            base_url,
            token.clone(),
            environment.clone(),
            locale.clone(),
            tz_offset_minutes,
            refresh_bound,
        );
        {
            let guard = LAST_SYNCED_APNS_REGISTRATION
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if guard.as_ref() == Some(&key) {
                return;
            }
        }
        let req = oarchat_protocol::models::RegisterPushDeviceRequest {
            platform: reg.platform.to_string(),
            provider: reg.provider.to_string(),
            token,
            environment,
            bundle_id: reg.bundle_id,
            locale,
            timezone_offset_minutes: tz_offset_minutes,
            device_name: reg.device_name,
            app_version: env!("CARGO_PKG_VERSION").into(),
            refresh_token,
            endpoint: None,
            p256dh: None,
            auth_secret: None,
        };
        let sgen = current_session_generation();
        let sync_gen = APNS_SYNC_GEN.fetch_add(1, std::sync::atomic::Ordering::AcqRel) + 1;
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::PushDeviceDto>(
                store,
                "PUT",
                "/v1/me/push_devices",
                to_val(&req),
            )
            .await;
            if res.is_ok()
                && current_session_generation() == sgen
                && APNS_SYNC_GEN.load(std::sync::atomic::Ordering::Acquire) == sync_gen
                && store.desktop_notifications_enabled.get_untracked()
            {
                *LAST_SYNCED_APNS_REGISTRATION
                    .lock()
                    .unwrap_or_else(|e| e.into_inner()) = Some(key);
            }
        });
    }
    pub fn unregister_ios_apns_device(store: ClientStore) {
        clear_synced_apns_registration_cache();
        if !store.is_live_connected_untracked()
            || store.auth_stage.get_untracked() != AuthStage::Authenticated
            || store.access_token.get_untracked().is_none()
        {
            return;
        }
        let Some(reg) = oarchat_nshm::current_ios_apns_registration() else {
            return;
        };
        let token = reg.token.trim().to_ascii_lowercase();
        if token.len() < 32 {
            return;
        }
        let req = oarchat_protocol::models::UnregisterPushDeviceRequest {
            provider: "apns".into(),
            token,
        };
        spawn_app(async move {
            let _ = authed_request_typed::<Value>(
                store,
                "POST",
                "/v1/me/push_devices/unregister",
                to_val(&req),
            )
            .await;
        });
    }
    pub fn fetch_community_push_state(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.vapid_push_enabled.set(true);
            return;
        }
        let base_url = store.api_base_url.get_untracked();
        spawn_app(async move {
            let (vapid_res, dev_res) = join2(
                api_request_typed::<oarchat_protocol::models::VapidPublicKeyResponse>(
                    &base_url,
                    "GET",
                    "/v1/push/vapid-public-key",
                    None,
                    None,
                ),
                authed_request_typed::<Vec<oarchat_protocol::models::PushDeviceDto>>(
                    store,
                    "GET",
                    "/v1/me/push_devices",
                    None,
                ),
            )
            .await;
            batch(|| {
                if let Ok(v) = vapid_res {
                    store.vapid_push_enabled.set(v.enabled);
                    store.vapid_public_key.set(v.public_key);
                }
                if let Ok(devs) = dev_res {
                    if let Some(up) = devs
                        .into_iter()
                        .find(|d| d.provider == "unifiedpush" && d.endpoint.is_some())
                    {
                        let ep = up.endpoint.unwrap_or_default();
                        store.unifiedpush_saved_endpoint.set(Some(ep.clone()));
                        if store
                            .unifiedpush_endpoint_input
                            .get_untracked()
                            .trim()
                            .is_empty()
                        {
                            store.unifiedpush_endpoint_input.set(ep);
                        }
                    } else {
                        let prev = store.unifiedpush_saved_endpoint.get_untracked();
                        store.unifiedpush_saved_endpoint.set(None);
                        if let Some(prev_ep) = prev
                            && store.unifiedpush_endpoint_input.get_untracked().trim()
                                == prev_ep.trim()
                        {
                            store.unifiedpush_endpoint_input.set(String::new());
                        }
                    }
                }
            });
        });
    }
    pub fn save_unifiedpush_endpoint(store: ClientStore, raw_endpoint: String) {
        let ep = raw_endpoint.trim().to_string();
        let valid_scheme = ep.starts_with("https://")
            || ep.starts_with("http://127.0.0.1")
            || ep.starts_with("http://localhost");
        if ep.is_empty() || !valid_scheme {
            store.show_toast(
                store.tr("settingsNotificationsUnifiedPushInvalidToast"),
                OpsToastTone::Warning,
            );
            return;
        }
        if !store.is_live_connected_untracked() {
            store.unifiedpush_saved_endpoint.set(Some(ep));
            store.toast_ok("settingsNotificationsUnifiedPushSavedToast");
            return;
        }
        if store.unifiedpush_busy.get_untracked() {
            return;
        }
        store.unifiedpush_busy.set(true);
        let tz_offset_minutes =
            (chrono::Local::now().offset().local_minus_utc() / 60).clamp(-720, 840);
        let req = oarchat_protocol::models::RegisterPushDeviceRequest {
            platform: "android".into(),
            provider: "unifiedpush".into(),
            token: String::new(),
            environment: "production".into(),
            bundle_id: oarchat_nshm::LegacyUpgradeIdentifiers::ANDROID_APPLICATION_ID.into(),
            locale: store.locale.get_untracked().code().into(),
            timezone_offset_minutes: tz_offset_minutes,
            device_name: "Android UnifiedPush".into(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            refresh_token: store.refresh_token.get_untracked(),
            endpoint: Some(ep.clone()),
            p256dh: None,
            auth_secret: None,
        };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::PushDeviceDto>(
                store,
                "PUT",
                "/v1/me/push_devices",
                to_val(&req),
            )
            .await;
            store.unifiedpush_busy.set(false);
            match res {
                Ok(dto) => {
                    let saved = dto.endpoint.unwrap_or(ep);
                    store.unifiedpush_saved_endpoint.set(Some(saved));
                    store.toast_ok("settingsNotificationsUnifiedPushSavedToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }
    pub fn test_unifiedpush_endpoint(store: ClientStore, raw_endpoint: String) {
        let ep = raw_endpoint.trim().to_string();
        let valid_scheme = ep.starts_with("https://")
            || ep.starts_with("http://127.0.0.1")
            || ep.starts_with("http://localhost");
        if ep.is_empty() || !valid_scheme {
            store.show_toast(
                store.tr("settingsNotificationsUnifiedPushInvalidToast"),
                OpsToastTone::Warning,
            );
            return;
        }
        if !store.is_live_connected_untracked() {
            store.toast_ok("settingsNotificationsUnifiedPushTestOkToast");
            return;
        }
        if store.unifiedpush_busy.get_untracked() {
            return;
        }
        store.unifiedpush_busy.set(true);
        let req = oarchat_protocol::models::TestPushDeviceRequest {
            provider: Some("unifiedpush".into()),
            token: None,
            endpoint: Some(ep),
        };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::TestPushDeviceResponse>(
                store,
                "POST",
                "/v1/me/push_devices/test",
                to_val(&req),
            )
            .await;
            store.unifiedpush_busy.set(false);
            match res {
                Ok(resp) if resp.ok => {
                    store.toast_ok("settingsNotificationsUnifiedPushTestOkToast");
                }
                Ok(resp) => {
                    let msg = store.tr_args(
                        "settingsNotificationsUnifiedPushTestFailToast",
                        &[("detail", &resp.detail)],
                    );
                    store.show_toast(msg, OpsToastTone::Error);
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }
    pub fn arm_focus_expiry_timer(store: ClientStore, until: Option<chrono::DateTime<Utc>>) {
        let timer_gen = store.focus_timer_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        let Some(target) = until else { return };
        spawn_app(async move {
            loop {
                let now = Utc::now();
                let rem = target.signed_duration_since(now);
                if rem <= chrono::Duration::zero() {
                    break;
                }
                let wait_ms = (rem.num_milliseconds() as u64).clamp(250, 60_000);
                timer(Duration::from_millis(wait_ms)).await;
                if store.focus_timer_gen.with(|g| *g != timer_gen) {
                    return;
                }
            }
            if store.focus_timer_gen.with(|g| *g == timer_gen) {
                store.clear_focus();
            }
        });
    }
    pub fn arm_status_expiry_timer(store: ClientStore, until: Option<chrono::DateTime<Utc>>) {
        let timer_gen = store.status_timer_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        let Some(target) = until else { return };
        spawn_app(async move {
            loop {
                let now = Utc::now();
                let rem = target.signed_duration_since(now);
                if rem <= chrono::Duration::zero() {
                    break;
                }
                let wait_ms = (rem.num_milliseconds() as u64).clamp(50, 60_000);
                timer(Duration::from_millis(wait_ms)).await;
                if store.status_timer_gen.with(|g| *g != timer_gen) {
                    return;
                }
            }
            if store.status_timer_gen.with(|g| *g == timer_gen) {
                store.expire_current_user_status();
            }
        });
    }

    fn parse_pref_bool(raw: Option<&Value>) -> Option<bool> {
        match raw {
            Some(Value::Bool(b)) => Some(*b),
            Some(Value::String(s)) if s.eq_ignore_ascii_case("true") => Some(true),
            Some(Value::String(s)) if s.eq_ignore_ascii_case("false") => Some(false),
            _ => None,
        }
    }

    fn parse_pref_schedule_minutes(raw: Option<&Value>) -> Option<u16> {
        match raw {
            Some(Value::Number(n)) => n.as_u64().filter(|&v| v < 1440).map(|v| v as u16),
            Some(Value::String(s)) => oarchat_core::QuietHours::parse_hm(s),
            _ => None,
        }
    }

    pub(crate) fn apply_fetched_prefs(store: ClientStore, d: &Value) {
        fn set_if_changed<T: PartialEq + Clone + 'static>(
            sig: nsh_core::prelude::Signal<T>,
            next: T,
        ) {
            if sig.with_untracked(|cur| *cur != next) {
                sig.set(next);
            }
        }
        let notify_scope = d
            .get("notify_level")
            .or_else(|| d.get("notification_level"))
            .and_then(Value::as_str)
            .filter(|s| matches!(*s, "mentions" | "all"))
            .unwrap_or("mentions");
        set_if_changed(store.notify_scope, notify_scope.to_string());
        set_if_changed(
            store.desktop_notifications_enabled,
            d.get("notifications_enabled")
                .or_else(|| d.get("desktop_notifications"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
        );
        set_if_changed(
            store.auto_follow_threads,
            d.get("thread_auto_follow")
                .or_else(|| d.get("auto_follow_threads"))
                .and_then(Value::as_bool)
                .unwrap_or(true),
        );
        if let Some(sk) = d.get("send_key").and_then(Value::as_str) {
            match sk {
                "enter" => set_if_changed(store.enter_to_send, true),
                "modEnter" => set_if_changed(store.enter_to_send, false),
                _ => {}
            }
        } else {
            set_if_changed(
                store.enter_to_send,
                parse_pref_bool(d.get("enter_to_send")).unwrap_or(true),
            );
        }
        set_if_changed(
            store.link_previews_enabled,
            parse_pref_bool(d.get("link_previews")).unwrap_or(true),
        );
        set_if_changed(
            store.markdown_source_mode,
            d.get("markdown_source_mode")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        );
        let p = d.get("privacy").and_then(Value::as_object);
        set_if_changed(
            store.privacy_show_online,
            p.and_then(|o| parse_pref_bool(o.get("show_online_status")))
                .unwrap_or(true),
        );
        set_if_changed(
            store.privacy_typing_indicators,
            p.and_then(|o| {
                parse_pref_bool(
                    o.get("show_typing_indicator")
                        .or_else(|| o.get("show_typing_indicators")),
                )
            })
            .unwrap_or(true),
        );
        if let Some(v) = p.and_then(|o| parse_pref_bool(o.get("export_dm_consent"))) {
            hydrate_server_dm_consent(store, v);
        }
        let qh_src = d
            .get("quiet_hours")
            .and_then(Value::as_object)
            .map(|o| (o, false))
            .or_else(|| d.get("dnd").and_then(Value::as_object).map(|o| (o, true)));
        let mut qh = oarchat_core::QuietHours::default();
        if let Some((obj, is_legacy_dnd)) = qh_src {
            if let Some(en) = obj.get("enabled").and_then(Value::as_bool) { qh.enabled = en; }
            if let Some(arr) = obj.get("days").and_then(Value::as_array) {
                qh.set_days(arr.iter().filter_map(Value::as_u64).filter_map(|v| u8::try_from(v).ok()));
            } else if is_legacy_dnd {
                qh.set_days(1..=7);
            }
            if let Some(m) = parse_pref_schedule_minutes(obj.get("start"))
                .or_else(|| parse_pref_schedule_minutes(obj.get("start_minute")))
                .or_else(|| obj.get("start_hour").and_then(Value::as_u64).filter(|&h| h < 24).map(|h| (h as u16) * 60))
            {
                qh.start_minute = m;
            }
            if let Some(m) = parse_pref_schedule_minutes(obj.get("end"))
                .or_else(|| parse_pref_schedule_minutes(obj.get("end_minute")))
                .or_else(|| obj.get("end_hour").and_then(Value::as_u64).filter(|&h| h < 24).map(|h| (h as u16) * 60))
            {
                qh.end_minute = m;
            }
        }
        set_if_changed(store.quiet_hours, qh);
        if let Some(fu) = d.get("focus_until") {
            match fu {
                Value::String(raw) => {
                    let parsed = chrono::DateTime::parse_from_rfc3339(raw)
                        .ok()
                        .map(|dt| dt.with_timezone(&Utc))
                        .filter(|dt| *dt > Utc::now());
                    store.set_focus_until(parsed, false);
                }
                Value::Null if store.focus_mode.with_untracked(|f| f.until.is_some()) => {
                    store.set_focus_until(None, false);
                }
                _ => {}
            }
        }
        match d.get("status") {
            Some(Value::Null) => {
                store.expire_current_user_status();
            }
            Some(raw_status) => match crate::state::parse_member_status_json(Some(raw_status)) {
                (Some(em), Some(tx), exp) => {
                    store.set_current_user_status_parts_local(em, tx, exp);
                }
                (Some(em), None, exp) => {
                    store.set_current_user_status_parts_local(em, String::new(), exp);
                }
                (None, Some(tx), exp) => {
                    store.set_current_user_status_parts_local(String::new(), tx, exp);
                }
                _ => {
                    store.expire_current_user_status();
                }
            },
            None => {
                let next_custom = d
                    .get("custom_status")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string();
                store.set_current_user_status_local(next_custom, None);
            }
        }
        if let Some(preset) = d.get("avatar_preset").and_then(Value::as_str).filter(|s| !s.is_empty())
            && oarchat_theme::preset_avatar_by_id(preset).is_some()
        {
            let cur_file_id = store
                .current_user_avatar_url
                .with_untracked(|u| u.as_deref().and_then(|s| s.strip_prefix("file:")).and_then(|s| Uuid::parse_str(s).ok()));
            set_if_changed(store.current_avatar_preset, Some(preset.to_string()));
            set_if_changed(store.current_avatar_preset_file_id, cur_file_id);
        } else {
            set_if_changed(store.current_avatar_preset, None);
            set_if_changed(store.current_avatar_preset_file_id, None);
            if store.current_user_avatar_url.with_untracked(|u| {
                u.as_deref().is_some_and(|s| s.starts_with("bundled:"))
            }) {
                store.current_user_avatar_url.set(None);
            }
        }
        if let Some(th) = d.get("theme").and_then(Value::as_str) {
            match th {
                "light" => store.apply_theme_preference_local(ThemePreference::Light),
                "dark" => store.apply_theme_preference_local(ThemePreference::Dark),
                "system" => store.apply_theme_preference_local(ThemePreference::System),
                _ => {}
            }
        }
        if let Some(raw_scale) = d.get("text_scale") {
            let parsed = raw_scale
                .as_i64()
                .filter(|&v| (90..=130).contains(&v))
                .map(|v| (v as f32) / 100.0)
                .or_else(|| {
                    raw_scale
                        .as_f64()
                        .filter(|&v| (0.9..=1.3).contains(&v))
                        .map(|v| v as f32)
                });
            if let Some(scale) = parsed {
                store.apply_text_scale_local(scale);
            }
        }
        let dens = d
            .get("message_density")
            .or_else(|| d.get("density"))
            .and_then(Value::as_str)
            .unwrap_or("cozy");
        store.apply_density_local(if dens == "compact" {
            MessageDensity::Compact
        } else {
            MessageDensity::Cozy
        });
        let locale_mode = d
            .get("locale_mode")
            .and_then(Value::as_str)
            .map(str::trim);
        if locale_mode
            .is_some_and(|m| m.eq_ignore_ascii_case("system") || m.eq_ignore_ascii_case("auto"))
        {
            store.apply_locale_preference_local(LocalePreference::System);
        } else if let Some(tag) = d
            .get("locale")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let pref = if locale_mode.is_some_and(|m| m.eq_ignore_ascii_case("manual")) {
                LocalePreference::from(Locale::from_tag(tag))
            } else {
                // Backward compatibility for legacy payloads without `locale_mode`
                // (including older explicit `"en"` / `"zh-CN"` or transitional `"system"`).
                LocalePreference::from_storage_tag(tag)
            };
            store.apply_locale_preference_local(pref);
        }
        let _ = store.merge_remote_emoji_memory(d.get("emoji_memory"));
        store.persist_boot_snapshot();
    }
    pub(crate) fn fetch_background_workspace_notify_prefs(store: ClientStore, workspace_ids: Vec<Uuid>) {
        let (me_id, sgen, req_seq) = (
            store.current_user_id.get_untracked(),
            current_session_generation(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_app(async move {
            for ws_id in workspace_ids {
                if current_session_generation() != sgen || store.current_user_id.get_untracked() != me_id {
                    return;
                }
                if store.is_workspace_revoked_since(ws_id, req_seq) {
                    continue;
                }
                if let Ok(prefs) = authed_request_typed::<Vec<ChannelNotificationPreferenceDto>>(
                    store,
                    "GET",
                    &format!("/v1/me/channel_notification_preferences?workspace_id={ws_id}"),
                    None,
                )
                .await
                {
                    if current_session_generation() != sgen
                        || store.current_user_id.get_untracked() != me_id
                        || store.is_workspace_revoked_since(ws_id, req_seq)
                    {
                        continue;
                    }
                    let mut notify_map = HashMap::new();
                    for p in prefs {
                        if store.channel_purge_seq.with(|m| m.get(&p.channel_id).copied().unwrap_or(0) <= req_seq) {
                            let is_dm = p.kind == "direct" || p.kind == "dm";
                            store.record_channel_notify_level(p.channel_id, p.notify_level.clone(), is_dm);
                            if p.notify_level != "inherit" && !store.is_channel_currently_purged(p.channel_id) {
                                notify_map.insert(p.channel_id, p.notify_level);
                            }
                        }
                    }
                    if let Some(uid) = me_id {
                        let base_url = store.api_base_url.get_untracked();
                        crate::state::save_workspace_notify_levels(uid, ws_id, &base_url, notify_map);
                    }
                }
            }
        });
    }
    pub fn fetch_preferences(store: ClientStore) {
        let (ws_id, me_id, sgen, req_seq) = (
            store.active_workspace_id.get_untracked(),
            store.current_user_id.get_untracked(),
            current_session_generation(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_app(async move {
            let ch_prefs_fut = async {
                if ws_id.is_nil() { None }
                else { authed_request_typed::<Vec<ChannelNotificationPreferenceDto>>(store, "GET", &format!("/v1/me/channel_notification_preferences?workspace_id={ws_id}"), None).await.ok() }
            };
            let (pref_res, ch_prefs_opt) = join2(
                authed_request_typed::<UserPreferencesResponse>(store, "GET", "/v1/me/preferences", None),
                ch_prefs_fut,
            ).await;
            if current_session_generation() != sgen || store.current_user_id.get_untracked() != me_id { return; }
            let mut backfill_emoji = false;
            batch(|| {
                if let Ok(resp) = pref_res {
                    store.preferences_authoritative.replace(true);
                    crate::local_cache::cache_user_preferences_json(resp.data.clone());
                    apply_fetched_prefs(store, &resp.data);
                    backfill_emoji =
                        store.merge_remote_emoji_memory(resp.data.get("emoji_memory"));
                }
                if let Some(prefs) = ch_prefs_opt
                    && store.active_workspace_id.get_untracked() == ws_id
                    && !store.is_workspace_revoked_since(ws_id, req_seq)
                    && store.workspaces.with_untracked(|ws| ws.iter().any(|w| w.id == ws_id))
                {
                    let mut map: HashMap<Uuid, String> = HashMap::new();
                    let in_flight: HashSet<Uuid> = store.channel_notify_sync.with(|m| m.keys().copied().collect());
                    for p in prefs {
                        if store.channel_purge_seq.with(|m| m.get(&p.channel_id).copied().unwrap_or(0) <= req_seq) {
                            let is_dm = p.kind == "direct" || p.kind == "dm";
                            if !in_flight.contains(&p.channel_id) {
                                store.record_channel_notify_level(p.channel_id, p.notify_level.clone(), is_dm);
                            }
                            map.insert(p.channel_id, p.notify_level);
                        }
                    }
                    if store.channels.with_untracked(|chs| {
                        chs.iter().any(|c| {
                            !in_flight.contains(&c.id)
                                && c.notify_level != map.get(&c.id).map_or("inherit", String::as_str)
                        })
                    }) {
                        store.channels.update(|chs| {
                            for c in chs {
                                if !in_flight.contains(&c.id) {
                                    c.notify_level = map.get(&c.id).cloned().unwrap_or_else(|| "inherit".to_string());
                                }
                            }
                        });
                    }
                    store.channels.with_untracked(|chs| store.record_channels_notify_levels(chs));
                    if let Some(uid) = me_id {
                        let notify_map: HashMap<Uuid, String> = map
                            .into_iter()
                            .filter(|(cid, lv)| lv != "inherit" && !store.is_channel_currently_purged(*cid))
                            .collect();
                        let base_url = store.api_base_url.get_untracked();
                        crate::state::save_workspace_sidebar_snapshot(uid, ws_id, &base_url, None, None, Some(notify_map));
                    }
                }
            });
            if backfill_emoji {
                sync_emoji_memory(store);
            }
        });
    }
    pub(crate) fn build_preferences_payload(store: ClientStore) -> Value {
        let qh = store.quiet_hours.get_untracked();
        let focus = store.focus_mode.get_untracked();
        let focus_until = focus
            .active
            .then_some(focus.until)
            .flatten()
            .filter(|dt| *dt > Utc::now())
            .map(|dt| dt.to_rfc3339());
        let (raw_status, status) = match store.active_user_status_untracked() {
            Some((emoji, text, exp)) => {
                let combined = match (emoji.is_empty(), text.is_empty()) {
                    (true, true) => String::new(),
                    (false, true) => emoji.clone(),
                    (true, false) => text.clone(),
                    (false, false) => format!("{emoji} {text}"),
                };
                (
                    combined,
                    json!({
                        "emoji": emoji,
                        "text": text,
                        "expires_at": exp.map(|dt| dt.to_rfc3339()),
                    }),
                )
            }
            None => (String::new(), Value::Null),
        };
        let notif_on = store.desktop_notifications_enabled.get_untracked();
        let auto_follow = store.auto_follow_threads.get_untracked();
        let theme_tag = match store.theme.get_untracked() {
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
            ThemePreference::System => "system",
        };
        let text_scale_pct =
            ((store.viewport.get_untracked().text_scale * 100.0).round() as i32).clamp(90, 130);
        let density_tag = match store.density.get_untracked() {
            MessageDensity::Compact => "compact",
            MessageDensity::Cozy => "cozy",
        };
        let enter_to_send = store.enter_to_send.get_untracked();
        let send_key_tag = if enter_to_send { "enter" } else { "modEnter" };
        let locale_mode_tag = store.locale_preference.get_untracked().sync_mode_tag();
        let mut payload = json!({
            "notifications_enabled": notif_on,
            "desktop_notifications": notif_on,
            "notify_level": store.notify_scope.get_untracked(),
            "thread_auto_follow": auto_follow,
            "auto_follow_threads": auto_follow,
            "focus_until": focus_until,
            "theme": theme_tag,
            "text_scale": text_scale_pct,
            "message_density": density_tag,
            "density": density_tag,
            "send_key": send_key_tag,
            "enter_to_send": enter_to_send,
            "link_previews": store.link_previews_enabled.get_untracked(),
            "markdown_source_mode": store.markdown_source_mode.get_untracked(),
            "custom_status": raw_status, "status": status,
            "avatar_preset": store.current_avatar_preset.get_untracked(),
            // Keep `locale` strictly `"en"` or `"zh-CN"` so older clients on the same
            // account never misparse `"system"` as Chinese, and persist follow mode separately.
            "locale": store.locale.get_untracked().code(),
            "locale_mode": locale_mode_tag,
            "privacy": {
                "show_online_status": store.privacy_show_online.get_untracked(),
                "show_typing_indicator": store.privacy_typing_indicators.get_untracked(),
            },
            "quiet_hours": {
                "enabled": qh.enabled,
                "days": qh.days,
                "start": oarchat_core::QuietHours::format_minutes(qh.start_minute),
                "end": oarchat_core::QuietHours::format_minutes(qh.end_minute),
            },
            "dnd": {
                "enabled": qh.enabled,
                "days": qh.days,
                "start_minute": qh.start_minute,
                "end_minute": qh.end_minute,
            },
        });
        if let Some(emoji_mem) = store.snapshot_persisted_emoji_memory()
            && let Ok(val) = serde_json::to_value(&emoji_mem)
            && let Some(obj) = payload.as_object_mut()
        {
            obj.insert("emoji_memory".to_string(), val);
        }
        payload
    }
    pub fn save_custom_status(
        store: ClientStore,
        emoji: String,
        text: String,
        expires_at: Option<chrono::DateTime<Utc>>,
    ) {
        if store.status_editor_busy.get_untracked() { return; }
        let em = emoji.trim().to_string();
        let tx = text.trim().to_string();
        if tx.chars().count() > 60 {
            store.status_editor_error.set(Some(store.tr("settingsAccountStatusTooLong")));
            return;
        }
        let cleared = em.is_empty() && tx.is_empty();
        let combined = match (em.is_empty(), tx.is_empty()) {
            (true, true) => String::new(),
            (false, true) => em.clone(),
            (true, false) => tx.clone(),
            (false, false) => format!("{em} {tx}"),
        };
        let eff_exp = if cleared { None } else { expires_at };
        let toast_key = if cleared { "settingsAccountStatusCleared" } else { "settingsAccountStatusSaved" };
        if !store.is_live_connected_untracked() {
            batch(|| {
                store.set_current_user_status_parts_local(em, tx, eff_exp);
                store.status_editor_busy.set(false);
                store.status_editor_error.set(None);
                store.status_draft_expiry_key.set(String::new());
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::CustomStatusSheet));
            });
            store.toast_ok(toast_key);
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let status_json = if cleared {
            Value::Null
        } else {
            json!({
                "emoji": em,
                "text": tx,
                "expires_at": eff_exp.map(|dt| dt.to_rfc3339()),
            })
        };
        let payload = json!({
            "custom_status": combined,
            "status": status_json,
        });
        batch(|| {
            store.status_editor_busy.set(true);
            store.status_editor_error.set(None);
        });
        spawn_app(async move {
            match authed_request(store, "PATCH", "/v1/me/preferences", Some(payload)).await {
                Ok(_) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    store.preferences_authoritative.replace(true);
                    batch(|| {
                        store.set_current_user_status_parts_local(em, tx, eff_exp);
                        store.status_editor_busy.set(false);
                        store.status_editor_error.set(None);
                        store.status_draft_expiry_key.set(String::new());
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::CustomStatusSheet));
                    });
                    crate::local_cache::cache_user_preferences_json(build_preferences_payload(store));
                    store.toast_ok(toast_key);
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.status_editor_busy.set(false);
                        store.status_editor_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }

    /// Record a server-confirmed `export_dm_consent` value without clobbering an in-flight user toggle.
    pub(crate) fn hydrate_server_dm_consent(store: ClientStore, server_val: bool) {
        store.dm_consent_confirmed.replace(Some(server_val));
        let busy = store.dm_consent_inflight.with(|f| *f)
            || store.dm_consent_desired.with(|v| v.is_some());
        if !busy {
            store.privacy_export_dm_consent.set(server_val);
        }
    }

    fn adjust_consent_counter(store: ClientStore, from: bool, to: bool) {
        if from == to {
            return;
        }
        store.export_consent.update(|c| {
            if to {
                c.consented_members = (c.consented_members + 1).min(c.total_active_members.max(1));
            } else {
                c.consented_members = c.consented_members.saturating_sub(1);
            }
        });
    }

    /// Pure serialized state-machine transition invoked when a DM consent PATCH completes.
    /// Returns `Some((next_val, next_gen))` if a newer toggle must be sent next, or `None` when settled.
    pub(crate) fn finish_dm_consent_flight(
        store: ClientStore,
        sent_val: bool,
        sent_gen: u64,
        ok: bool,
    ) -> Option<(bool, u64)> {
        if ok {
            store.dm_consent_confirmed.replace(Some(sent_val));
        }
        let latest_gen = store.dm_consent_gen.with(|g| *g);
        let queued = store.dm_consent_desired.with(Option::take);
        if let Some(next_val) = queued
            && (latest_gen > sent_gen || (!ok && next_val != sent_val))
            && (next_val != sent_val || !ok)
        {
            return Some((next_val, latest_gen));
        }
        store.dm_consent_inflight.replace(false);
        store.dm_consent_inflight_sgen.replace(None);
        if !ok {
            let confirmed = store.dm_consent_confirmed.with(|c| c.unwrap_or(!sent_val));
            let cur_ui = store.privacy_export_dm_consent.get_untracked();
            batch(|| {
                store.privacy_export_dm_consent.set(confirmed);
                adjust_consent_counter(store, cur_ui, confirmed);
            });
        }
        None
    }

    fn spawn_dm_consent_patch(store: ClientStore, first_val: bool, my_gen: u64) {
        let sgen = current_session_generation();
        if store.dm_consent_inflight.with(|f| *f)
            && store.dm_consent_inflight_sgen.with(|g| *g == Some(sgen))
        {
            return;
        }
        store.dm_consent_inflight.replace(true);
        store.dm_consent_inflight_sgen.replace(Some(sgen));
        let me_id = store.current_user_id.get_untracked();
        spawn_app(async move {
            let mut cur_val = first_val;
            let mut cur_gen = my_gen;
            loop {
                let res = authed_request(
                    store,
                    "PATCH",
                    "/v1/me/preferences",
                    Some(json!({ "privacy": { "export_dm_consent": cur_val } })),
                )
                .await;
                if current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != me_id
                {
                    if store.dm_consent_inflight_sgen.with(|g| *g == Some(sgen)) {
                        store.dm_consent_inflight.replace(false);
                        store.dm_consent_inflight_sgen.replace(None);
                    }
                    return;
                }
                let ok = res.is_ok();
                let next_step = finish_dm_consent_flight(store, cur_val, cur_gen, ok);
                if let Err(err) = res
                    && next_step.is_none()
                {
                    toast_err(store, &err);
                }
                match next_step {
                    Some((nv, ng)) => {
                        cur_val = nv;
                        cur_gen = ng;
                    }
                    None => break,
                }
            }
        });
    }

    /// Flushes any DM export consent change queued while the client was restoring
    /// a live session (before `/v1/me` verified identity) (F-9dca0be362).
    pub(crate) fn flush_pending_dm_consent(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let sgen = current_session_generation();
        if store.dm_consent_inflight.with(|f| *f)
            && store.dm_consent_inflight_sgen.with(|g| *g == Some(sgen))
        {
            return;
        }
        let Some(next_val) = store.dm_consent_desired.with(Option::take) else {
            return;
        };
        let cur_gen = store.dm_consent_gen.with(|g| *g);
        spawn_dm_consent_patch(store, next_val, cur_gen);
    }

    /// Dedicated Zero-Peek DM consent toggle: ONLY mutates `privacy.export_dm_consent`,
    /// serializes rapid toggles in-order (at most 1 PATCH in flight), and reconciles
    /// strictly against the latest user intent & server-confirmed value (#12, M4).
    pub fn set_export_dm_consent(store: ClientStore, next: bool) {
        store.preferences_authoritative.replace(true);
        let prev = store.privacy_export_dm_consent.get_untracked();
        if store.dm_consent_confirmed.with(|v| v.is_none()) {
            store.dm_consent_confirmed.replace(Some(prev));
        }
        batch(|| {
            store.privacy_export_dm_consent.set(next);
            adjust_consent_counter(store, prev, next);
        });
        let my_gen = store.dm_consent_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        store.dm_consent_desired.replace(Some(next));
        // Only treat the toggle as locally confirmed in offline demo/fixture mode.
        // In live mode during session restore (`session_identity_verified == false`),
        // retain `dm_consent_desired` so `flush_pending_dm_consent` sends the PATCH
        // as soon as `/v1/me` verification finishes (F-9dca0be362).
        if !store.live_mode.get_untracked() {
            store.dm_consent_confirmed.replace(Some(next));
            store.dm_consent_desired.replace(None);
            return;
        }
        if !store.is_live_connected_untracked() {
            return;
        }
        let sgen = current_session_generation();
        if store.dm_consent_inflight.with(|f| *f)
            && store.dm_consent_inflight_sgen.with(|g| *g == Some(sgen))
        {
            return;
        }
        let first_val = store.dm_consent_desired.with(Option::take).unwrap_or(next);
        spawn_dm_consent_patch(store, first_val, my_gen);
    }
    pub fn sync_preferences(store: ClientStore) {
        store.preferences_authoritative.replace(true);
        if !store.is_live_connected_untracked() { return; }
        if let Some(me_id) = store.current_user_id.get_untracked() {
            let (em, tx, exp) = match store.active_user_status_untracked() {
                Some((e, t, exp)) => ((!e.is_empty()).then_some(e), (!t.is_empty()).then_some(t), exp),
                None => (None, None, None),
            };
            if store.members.with_untracked(|mems| mems.iter().find(|m| m.id == me_id).is_some_and(|m| m.status_emoji != em || m.status_text != tx || m.status_expires_at != exp)) {
                update_vec_item(store.members, |m| m.id == me_id, |m| { m.status_emoji = em.clone(); m.status_text = tx.clone(); m.status_expires_at = exp; });
            }
        }
        crate::local_cache::cache_user_preferences_json(build_preferences_payload(store));
        let sgen = current_session_generation();
        let sync_gen = store.pref_sync_gen.with(|g| { *g = g.wrapping_add(1); *g });
        if store.pref_sync_inflight.with(|slot| *slot == Some(sgen)) {
            store.pref_sync_pending.replace(true);
            return;
        }
        spawn_app(async move {
            timer(Duration::from_millis(300)).await;
            if current_session_generation() != sgen || store.pref_sync_gen.with(|g| *g != sync_gen) { return; }
            let acquired = store.pref_sync_inflight.with(|slot| {
                if *slot == Some(sgen) {
                    store.pref_sync_pending.replace(true);
                    false
                } else {
                    *slot = Some(sgen);
                    true
                }
            });
            if !acquired { return; }
            loop {
                store.pref_sync_pending.replace(false);
                if current_session_generation() != sgen || !store.is_live_connected_untracked() { break; }
                let payload = build_preferences_payload(store);
                crate::local_cache::cache_user_preferences_json(payload.clone());
                let _ = authed_request(store, "PATCH", "/v1/me/preferences", Some(payload)).await;
                if current_session_generation() != sgen || !store.pref_sync_pending.with(|p| *p) { break; }
                timer(Duration::from_millis(250)).await;
            }
            store.pref_sync_inflight.with(|slot| {
                if *slot == Some(sgen) {
                    *slot = None;
                }
            });
        });
    }

    /// Targeted, debounced sync of `emoji_memory` (`PATCH /v1/me/preferences` with only
    /// `{ "emoji_memory": ... }`) so recent emoji history & skin tone survive app updates,
    /// reinstalls, and multi-device usage without touching unrelated preferences or flipping
    /// `preferences_authoritative`.
    pub fn sync_emoji_memory(store: ClientStore) {
        if !store.is_live_connected_untracked() || store.current_user_id.get_untracked().is_none() {
            return;
        }
        let sgen = current_session_generation();
        let sync_gen = store.emoji_sync_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        if store.emoji_sync_inflight.with(|slot| *slot == Some(sgen)) {
            store.emoji_sync_pending.replace(true);
            return;
        }
        spawn_app(async move {
            timer(Duration::from_millis(800)).await;
            if current_session_generation() != sgen
                || store.emoji_sync_gen.with(|g| *g != sync_gen)
            {
                return;
            }
            let acquired = store.emoji_sync_inflight.with(|slot| {
                if *slot == Some(sgen) {
                    store.emoji_sync_pending.replace(true);
                    false
                } else {
                    *slot = Some(sgen);
                    true
                }
            });
            if !acquired {
                return;
            }
            loop {
                store.emoji_sync_pending.replace(false);
                if current_session_generation() != sgen || !store.is_live_connected_untracked() {
                    break;
                }
                let Some(emoji_mem) = store.snapshot_persisted_emoji_memory() else {
                    break;
                };
                let sent_sync_gen = store.emoji_sync_gen.with(|g| *g);
                if let Ok(val) = serde_json::to_value(&emoji_mem)
                    && let Ok(resp) = authed_request_typed::<UserPreferencesResponse>(
                        store,
                        "PATCH",
                        "/v1/me/preferences",
                        Some(json!({ "emoji_memory": val })),
                    )
                    .await
                    && current_session_generation() == sgen
                {
                    crate::local_cache::cache_user_preferences_json(resp.data);
                    if store.emoji_sync_gen.with(|g| *g) == sent_sync_gen {
                        store.emoji_skin_tone_dirty.replace(false);
                    }
                }
                if current_session_generation() != sgen
                    || !store.emoji_sync_pending.with(|p| *p)
                {
                    break;
                }
                timer(Duration::from_millis(400)).await;
            }
            store.emoji_sync_inflight.with(|slot| {
                if *slot == Some(sgen) {
                    *slot = None;
                }
            });
        });
    }

    pub fn revoke_session(store: ClientStore, session_id: String) {
        if !store.is_live_connected_untracked() {
            retain_vec_if(store.active_sessions, |s| s.id != session_id);
            store.toast_ok("settingsAccountSessionRevoked");
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let path = format!("/v1/me/sessions/{}", url_encode(&session_id));
        let sid_track = session_id.clone();
        batch(|| {
            store.sessions_error.set(None);
            store.sessions_revoking_ids.update(|set| { set.insert(sid_track); });
        });
        spawn_app(async move {
            match authed_request(store, "DELETE", &path, None).await {
                Ok(_) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.sessions_revoking_ids.update(|set| { set.remove(&session_id); });
                        retain_vec_if(store.active_sessions, |s| s.id != session_id);
                    });
                    store.toast_ok("settingsAccountSessionRevoked");
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.sessions_revoking_ids.update(|set| { set.remove(&session_id); });
                        store.sessions_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    pub fn revoke_other_sessions(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            let revoked = store.active_sessions.with_untracked(|list| list.iter().filter(|s| !s.current).count());
            retain_vec_if(store.active_sessions, |s| s.current);
            let msg = store.tr_args("settingsAccountSessionsRevokedOthers", &[("count", &revoked.to_string())]);
            store.show_toast(msg, OpsToastTone::Success);
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        batch(|| {
            store.sessions_revoking_others.set(true);
            store.sessions_error.set(None);
        });
        spawn_app(async move {
            match authed_request(store, "POST", "/v1/me/sessions/revoke-others", Some(json!({}))).await {
                Ok(val) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    let count = val.get("revoked_count").and_then(Value::as_u64).unwrap_or(0);
                    batch(|| {
                        store.sessions_revoking_others.set(false);
                        retain_vec_if(store.active_sessions, |s| s.current);
                    });
                    let msg = store.tr_args("settingsAccountSessionsRevokedOthers", &[("count", &count.to_string())]);
                    store.show_toast(msg, OpsToastTone::Success);
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.sessions_revoking_others.set(false);
                        store.sessions_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    fn focus_dm_channel(store: ClientStore, cid: Uuid) {
        batch(|| {
            store.close_overlay_if(|ov| matches!(
                ov,
                ActiveOverlay::StartDirectMessage
                    | ActiveOverlay::MemberProfile(_)
                    | ActiveOverlay::MemberActionSheet(_)
            ));
            store.close_settings();
            store.mobile_tab.set(MobileTab::Home);
            store.select_channel_auto(cid);
            store.mobile_chat_open.set(true);
        });
    }
    pub(crate) fn apply_started_direct_message(
        store: ClientStore,
        expected_ws_id: Uuid,
        expected_wgen: u64,
        dto: ChannelDto,
        me_id: Option<Uuid>,
        target_name: String,
        req_seq: u64,
    ) -> bool {
        if dto.workspace_id != expected_ws_id
            || store.workspace_revoke_seq.with(|m| m.get(&expected_ws_id).copied().unwrap_or(0) > req_seq)
            || store.channel_purge_seq.with(|m| m.get(&dto.id).copied().unwrap_or(0) > req_seq)
            || store.active_workspace_id.get_untracked() != expected_ws_id
            || store.workspace_generation.with(|g| *g) != expected_wgen
        {
            return false;
        }
        let is_latest_nav = store.claim_latest_channel_nav_intent(req_seq);
        let seq = crate::local_cache::next_cache_op_seq();
        store.mark_workspace_channels_sync(expected_ws_id, seq);
        let mut ch = channel_from_dto(&dto, me_id);
        if ch.name.is_empty() || (ch.kind == "dm" && ch.name == dto.name) { ch.name = target_name; }
        let cid = ch.id;
        store.mark_channel_rejoined(cid, seq);
        store.record_known_workspace_channel(expected_ws_id, cid);
        if !store.channels.with_untracked(|l| l.iter().any(|c| c.id == cid)) { store.channels.update(|l| l.push(ch)); }
        if is_latest_nav {
            focus_dm_channel(store, cid);
        }
        true
    }
    pub fn start_direct_message(store: ClientStore, target_user_id: Uuid, target_name: String) {
        let req_seq = crate::local_cache::next_cache_op_seq();
        store.mark_latest_channel_nav_req(req_seq);
        if !store.is_live_connected() {
            let cid = Uuid::new_v4();
            store.channels.update(|l| l.push(ChannelItem::new_basic(cid, target_name, "Direct message", "dm")));
            return focus_dm_channel(store, cid);
        }
        let (ws_id, wgen, me_id) = (
            store.active_workspace_id.get_untracked(),
            store.workspace_generation.with(|g| *g),
            store.current_user_id.get_untracked(),
        );
        if ws_id.is_nil() { return; }
        let req = CreateDirectChannelRequest { workspace_id: ws_id, user_ids: vec![target_user_id] };
        spawn_authed_typed_ok::<ChannelDto>(store, "POST", "/v1/channels/direct".into(), to_val(&req), move |dto| {
            apply_started_direct_message(store, ws_id, wgen, dto, me_id, target_name, req_seq);
        });
    }
    pub fn fetch_channel_directory(store: ClientStore) {
        let ws_id = store.active_workspace_id.get();
        spawn_ws_get::<Vec<ChannelDirectoryItemDto>>(store, ws_id, format!("/v1/workspaces/{ws_id}/channels/directory"), move |dtos| {
            store.channel_directory.set(dtos.into_iter().filter(|c| !c.joined).map(|c| ChannelItem::new_basic(c.id, c.name, c.topic, "public")).collect());
        });
    }
    pub(crate) fn apply_joined_live_channel(
        store: ClientStore,
        expected_ws_id: Uuid,
        expected_wgen: u64,
        channel_id: Uuid,
        req_seq: u64,
    ) -> bool {
        if expected_ws_id.is_nil()
            || store.workspace_revoke_seq.with(|m| m.get(&expected_ws_id).copied().unwrap_or(0) > req_seq)
            || store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
            || store.active_workspace_id.get_untracked() != expected_ws_id
            || store.workspace_generation.with(|g| *g) != expected_wgen
        {
            return false;
        }
        let is_latest_nav = store.claim_latest_channel_nav_intent(req_seq);
        let seq = crate::local_cache::next_cache_op_seq();
        store.mark_channel_rejoined(channel_id, seq);
        store.record_known_workspace_channel(expected_ws_id, channel_id);
        store.mark_workspace_channels_sync(expected_ws_id, seq);
        retain_vec_if(store.channel_directory, |c| c.id != channel_id);
        refresh_workspace_channels_only(store);
        if is_latest_nav {
            store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::ChannelDirectory));
            store.select_channel_auto(channel_id);
            store.mobile_chat_open.set(true);
        }
        store.toast_ok("toastJoinedChannel");
        true
    }
    pub fn join_live_channel(store: ClientStore, channel_id: Uuid) {
        let req_seq = crate::local_cache::next_cache_op_seq();
        store.mark_latest_channel_nav_req(req_seq);
        if !store.is_live_connected() {
            let mut joined = None;
            store.channel_directory.update(|dir| { if let Some(pos) = dir.iter().position(|c| c.id == channel_id) { joined = Some(dir.remove(pos)); } });
            if let Some(ch) = joined {
                if !store.channels.with_untracked(|chs| chs.iter().any(|c| c.id == ch.id)) { store.channels.update(|chs| chs.push(ch)); }
                store.select_channel_auto(channel_id);
                store.mobile_chat_open.set(true);
            }
            store.overlay.set(None);
            return store.toast_ok("toastJoinedChannel");
        }
        let (ws_id, wgen) = (
            store.active_workspace_id.get_untracked(),
            store.workspace_generation.with(|g| *g),
        );
        if ws_id.is_nil() { return; }
        spawn_authed_ok(store, "POST", format!("/v1/channels/{channel_id}/join"), Some(json!({})), move |_| {
            apply_joined_live_channel(store, ws_id, wgen, channel_id, req_seq);
        });
    }
    fn finish_channel_exit(store: ClientStore, channel_id: Uuid, toast_key: &'static str) {
        store.purge_channel_state(channel_id);
        store.toast_info(toast_key);
    }
    pub(crate) fn finish_channel_exit_if_fresh(
        store: ClientStore,
        expected_ws_id: Uuid,
        _expected_wgen: u64,
        channel_id: Uuid,
        req_seq: u64,
        toast_key: &'static str,
    ) -> bool {
        if store.channel_rejoin_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq) {
            return false;
        }
        let same_ws = expected_ws_id.is_nil()
            || store.active_workspace_id.get_untracked() == expected_ws_id;
        if store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq) {
            if same_ws {
                store.toast_info(toast_key);
            }
            return false;
        }
        store.purge_channel_state(channel_id);
        if same_ws {
            store.toast_info(toast_key);
        }
        true
    }
    fn finish_direct_exit_if_fresh(
        store: ClientStore,
        expected_ws_id: Uuid,
        channel_id: Uuid,
        req_seq: u64,
        toast_key: &'static str,
    ) -> bool {
        if store.channel_rejoin_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq) {
            return false;
        }
        let same_ws = expected_ws_id.is_nil()
            || store.active_workspace_id.get_untracked() == expected_ws_id;
        if store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq) {
            if same_ws {
                store.toast_info(toast_key);
            }
            return false;
        }
        store.exit_direct_channel_local(channel_id);
        if same_ws {
            store.toast_info(toast_key);
        }
        true
    }
    fn finish_direct_hide_if_fresh(
        store: ClientStore,
        expected_ws_id: Uuid,
        channel_id: Uuid,
        req_seq: u64,
        toast_key: &'static str,
    ) -> bool {
        store.pending_hide_direct_channels.with(|s| {
            s.remove(&channel_id);
        });
        if store.channel_rejoin_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq) {
            return false;
        }
        let same_ws = expected_ws_id.is_nil()
            || store.active_workspace_id.get_untracked() == expected_ws_id;
        store.hide_direct_channel_local(channel_id);
        if same_ws {
            store.toast_info(toast_key);
        }
        true
    }
    pub fn hide_direct_channel_live(store: ClientStore, channel_id: Uuid) {
        if !store.live_mode.get_untracked() {
            store.hide_direct_channel_local(channel_id);
            store.toast_info("dmHiddenToast");
            return;
        }
        if !store.is_live_connected_untracked() {
            if store.is_live_restoring_untracked() {
                store.toast_restoring_or_offline();
            } else {
                store.toast_warn("errNetwork");
            }
            return;
        }
        let (ws_id, req_seq, sgen) = (
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
            current_session_generation(),
        );
        store.pending_hide_direct_channels.with(|s| {
            s.insert(channel_id);
        });
        spawn_app(async move {
            match authed_request(
                store,
                "POST",
                &format!("/v1/channels/{channel_id}/hide"),
                Some(json!({})),
            )
            .await
            {
                Ok(_) if current_session_generation() == sgen => {
                    finish_direct_hide_if_fresh(store, ws_id, channel_id, req_seq, "dmHiddenToast");
                }
                Ok(_) => {}
                Err(e) if current_session_generation() == sgen => {
                    store.pending_hide_direct_channels.with(|s| {
                        s.remove(&channel_id);
                    });
                    toast_err(store, &e);
                }
                Err(_) => {}
            }
        });
    }
    pub fn leave_group_dm_live(store: ClientStore, channel_id: Uuid) {
        if !store.live_mode.get_untracked() {
            store.exit_direct_channel_local(channel_id);
            store.toast_info("dmLeftGroupToast");
            return;
        }
        if !store.is_live_connected_untracked() {
            if store.is_live_restoring_untracked() {
                store.toast_restoring_or_offline();
            } else {
                store.toast_warn("errNetwork");
            }
            return;
        }
        let (ws_id, req_seq) = (
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        store.record_known_workspace_channel(ws_id, channel_id);
        spawn_authed_ok(store, "POST", format!("/v1/channels/{channel_id}/leave"), Some(json!({})), move |_| {
            finish_direct_exit_if_fresh(store, ws_id, channel_id, req_seq, "dmLeftGroupToast");
        });
    }
    pub fn clear_dm_history_live(store: ClientStore, channel_id: Uuid) {
        if !store.live_mode.get_untracked() {
            let max_seq = store.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == channel_id)
                    .map_or(0, |c| c.last_seq)
            });
            let msg_max = store.messages.with_untracked(|ms| {
                ms.iter()
                    .filter(|m| m.channel_id == channel_id && !m.pending_outbox)
                    .map(|m| m.seq)
                    .max()
                    .unwrap_or(0)
            });
            let floor = max_seq.max(msg_max);
            store.clear_channel_history_local(channel_id, floor, floor);
            store.toast_ok("dmClearedHistoryToast");
            return;
        }
        if !store.is_live_connected_untracked() {
            if store.is_live_restoring_untracked() {
                store.toast_restoring_or_offline();
            } else {
                store.toast_warn("errNetwork");
            }
            return;
        }
        let (ws_id, req_seq) = (
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_authed_typed_ok::<oarchat_protocol::ClearChannelHistoryResponse>(
            store,
            "POST",
            format!("/v1/channels/{channel_id}/clear-history"),
            Some(json!({})),
            move |resp| {
                if store.is_workspace_revoked_since(ws_id, req_seq)
                    || !store.is_channel_live_and_unpurged(channel_id, req_seq)
                {
                    return;
                }
                store.clear_channel_history_local(
                    channel_id,
                    resp.cleared_before_seq,
                    resp.last_read_seq,
                );
                if store.active_workspace_id.get_untracked() == ws_id {
                    store.toast_ok("dmClearedHistoryToast");
                }
            },
        );
    }
    pub fn leave_live_channel(store: ClientStore, channel_id: Uuid) {
        if !store.is_live_connected() { return finish_channel_exit(store, channel_id, "toastLeftChannel"); }
        let (ws_id, wgen, req_seq) = (
            store.active_workspace_id.get_untracked(),
            store.workspace_generation.with(|g| *g),
            crate::local_cache::next_cache_op_seq(),
        );
        store.record_known_workspace_channel(ws_id, channel_id);
        spawn_authed_ok(store, "POST", format!("/v1/channels/{channel_id}/leave"), Some(json!({})), move |_| {
            finish_channel_exit_if_fresh(store, ws_id, wgen, channel_id, req_seq, "toastLeftChannel");
        });
    }
    pub fn delete_live_channel(store: ClientStore, channel_id: Uuid) {
        if !store.is_live_connected() { return finish_channel_exit(store, channel_id, "toastChannelDeleted"); }
        let (ws_id, wgen, req_seq) = (
            store.active_workspace_id.get_untracked(),
            store.workspace_generation.with(|g| *g),
            crate::local_cache::next_cache_op_seq(),
        );
        store.record_known_workspace_channel(ws_id, channel_id);
        spawn_authed_ok(store, "DELETE", format!("/v1/channels/{channel_id}"), None, move |_| {
            finish_channel_exit_if_fresh(store, ws_id, wgen, channel_id, req_seq, "toastChannelDeleted");
        });
    }
    fn apply_channel_patch_local(store: ClientStore, channel_id: Uuid, name: Option<String>, topic: Option<String>, kind: Option<String>) {
        let mut was_group_dm = false;
        update_vec_item(store.channels, |c| c.id == channel_id, |c| {
            if c.kind == "dm" {
                was_group_dm = true;
                if let Some(ref n) = name {
                    c.name = n.clone();
                    c.topic = n.clone();
                } else if let Some(ref t) = topic {
                    c.topic = t.clone();
                    if !t.trim().is_empty() {
                        c.name = t.clone();
                    }
                }
            } else {
                if !c.is_default {
                    if let Some(ref n) = name { c.name = n.clone(); }
                    if let Some(ref k) = kind { c.kind = k.clone(); }
                }
                if let Some(ref t) = topic { c.topic = t.clone(); }
            }
        });
        store.toast_ok(if was_group_dm {
            "dmGroupNameSavedToast"
        } else {
            "channelSettingsSavedToast"
        });
    }
    pub fn update_live_channel(store: ClientStore, channel_id: Uuid, name: Option<String>, topic: Option<String>, kind: Option<String>) {
        let name = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let topic = topic.map(|s| s.trim().to_string());
        if name.is_none() && topic.is_none() && kind.is_none() { return; }
        if !store.is_live_connected() { return apply_channel_patch_local(store, channel_id, name, topic, kind); }
        let req = PatchChannelRequest { name: name.clone(), topic: topic.clone(), kind: kind.clone() };
        spawn_authed_ok(store, "PATCH", format!("/v1/channels/{channel_id}"), to_val(&req), move |_| apply_channel_patch_local(store, channel_id, name, topic, kind));
    }
    const PINNED_LIST_SERVER_LIMIT: usize = 100;
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn apply_pinned_dtos(
        store: ClientStore,
        channel_id: Uuid,
        dtos: Vec<PinnedMessageDto>,
        locale: Locale,
        now: chrono::DateTime<Utc>,
    ) {
        apply_pinned_dtos_at(
            store,
            channel_id,
            dtos,
            locale,
            now,
            crate::local_cache::next_cache_op_seq(),
        );
    }
    pub(crate) fn apply_pinned_dtos_at(
        store: ClientStore,
        channel_id: Uuid,
        dtos: Vec<PinnedMessageDto>,
        locale: Locale,
        now: chrono::DateTime<Utc>,
        req_seq: u64,
    ) {
        let is_truncated = dtos.len() >= PINNED_LIST_SERVER_LIMIT;
        let mut pinned_list = Vec::with_capacity(dtos.len());
        let mut pinned_ids = HashSet::with_capacity(dtos.len());
        let mut meta = HashMap::with_capacity(dtos.len());
        let newer_ws_unpinned: HashSet<Uuid> = store.ws_pin_state_seq.with(|map| {
            map.iter()
                .filter_map(|(&mid, &(cid, ws_seq, pinned))| {
                    (cid == channel_id && ws_seq > req_seq && !pinned).then_some(mid)
                })
                .collect()
        });
        let newer_ws_pinned: Vec<Uuid> = store.ws_pin_state_seq.with(|map| {
            let mut entries: Vec<(u64, Uuid)> = map
                .iter()
                .filter_map(|(&mid, &(cid, ws_seq, pinned))| {
                    (cid == channel_id && ws_seq > req_seq && pinned).then_some((ws_seq, mid))
                })
                .collect();
            entries.sort_by_key(|a| std::cmp::Reverse(a.0));
            entries.into_iter().map(|(_, mid)| mid).collect()
        });
        let is_deleted = |id: Uuid, client_id: Uuid| {
            store.recently_deleted_message_ids.with(|d| {
                d.contains(&id) || (!client_id.is_nil() && d.contains(&client_id))
            })
        };
        let cleared_before = store.channels.with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map_or(0, |c| c.cleared_before_seq)
        });
        for item in dtos {
            if item.message.channel_id != channel_id
                || is_deleted(item.message.id, item.message.client_msg_id)
                || (cleared_before > 0 && item.message.seq <= cleared_before)
                || newer_ws_unpinned.contains(&item.message.id)
            {
                continue;
            }
            let mut msg = message_from_dto_at(&item.message, locale, now);
            msg.pinned = true;
            if pinned_ids.insert(msg.id) {
                meta.insert(
                    msg.id,
                    crate::state::PinnedMeta {
                        channel_name: item.channel_name,
                        pinned_at: item.pinned_at,
                    },
                );
                pinned_list.push(msg);
            }
        }
        // Preserve messages pinned via WS after this fetch began so a stale fetch
        // cannot erase newer WS pins or regress channel pinned_count.
        if !newer_ws_pinned.is_empty() {
            let ch_name = store
                .channels
                .with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == channel_id)
                        .map(|c| c.name.clone())
                })
                .unwrap_or_default();
            let mut prepend = Vec::new();
            for mid in newer_ws_pinned {
                if pinned_ids.contains(&mid) || is_deleted(mid, Uuid::nil()) {
                    continue;
                }
                let local_msg = store
                    .pinned_items
                    .with_untracked(|items| items.iter().find(|m| m.id == mid).cloned())
                    .or_else(|| {
                        store
                            .messages
                            .with_untracked(|all| all.iter().find(|m| m.id == mid).cloned())
                    });
                if let Some(mut msg) = local_msg
                    && msg.channel_id == channel_id
                {
                    msg.pinned = true;
                    let existing_meta = store
                        .pinned_meta
                        .with_untracked(|m| m.get(&mid).cloned())
                        .unwrap_or_else(|| crate::state::PinnedMeta {
                            channel_name: ch_name.clone(),
                            pinned_at: now,
                        });
                    pinned_ids.insert(mid);
                    meta.insert(mid, existing_meta);
                    prepend.push(msg);
                }
            }
            if !prepend.is_empty() {
                prepend.extend(pinned_list);
                pinned_list = prepend;
            }
        }
        let inflight_pin_ids: HashSet<Uuid> = store.pin_sync.with(|map| {
            map.iter()
                .filter_map(|(&mid, e)| (e.channel_id == channel_id && e.in_flight).then_some(mid))
                .collect()
        });
        let list_count = pinned_list.len() as u32;
        let msgs_upd = store.messages.with_untracked(|all| {
            all.iter().any(|m| {
                if m.channel_id != channel_id || inflight_pin_ids.contains(&m.id) {
                    return false;
                }
                let in_list = pinned_ids.contains(&m.id);
                if is_truncated {
                    in_list && !m.pinned
                } else {
                    m.pinned != in_list
                }
            })
        });
        let next_ch_count = store.channels.with_untracked(|chs| {
            chs.iter().find(|c| c.id == channel_id).and_then(|c| {
                let target = if is_truncated {
                    c.pinned_count.max(list_count)
                } else if !inflight_pin_ids.is_empty() {
                    c.pinned_count
                } else {
                    list_count
                };
                (c.pinned_count != target).then_some(target)
            })
        });
        let list_upd = store.pinned_items.with_untracked(|cur| *cur != pinned_list);
        let meta_upd = store.pinned_meta.with_untracked(|cur| *cur != meta);
        if list_upd {
            crate::live_api::prefetch_messages_media(store, &pinned_list);
        }
        batch(|| {
            if list_upd {
                store.pinned_items.set(pinned_list.clone());
            }
            if meta_upd {
                store.pinned_meta.set(meta.clone());
            }
            if msgs_upd {
                store.messages.update(|all| {
                    for m in all.iter_mut().filter(|m| {
                        m.channel_id == channel_id && !inflight_pin_ids.contains(&m.id)
                    }) {
                        let in_list = pinned_ids.contains(&m.id);
                        if is_truncated {
                            if in_list {
                                m.pinned = true;
                            }
                        } else {
                            m.pinned = in_list;
                        }
                    }
                });
            }
            if let Some(count) = next_ch_count {
                update_vec_item(store.channels, |c| c.id == channel_id, |ch| {
                    ch.pinned_count = count;
                });
            }
        });
        store.pin_sync.with(|map| {
            for (&mid, entry) in map.iter_mut() {
                if entry.channel_id != channel_id {
                    continue;
                }
                let superseded_by_ws = store.ws_pin_state_seq.with(|ws| {
                    ws.get(&mid)
                        .is_some_and(|&(cid, ws_seq, _)| cid == channel_id && ws_seq > req_seq)
                });
                if superseded_by_ws {
                    continue;
                }
                let is_pinned = pinned_ids.contains(&mid);
                if is_pinned {
                    entry.server_observed = Some(true);
                    entry.baseline_pinned = true;
                    entry.baseline_item = pinned_list.iter().find(|m| m.id == mid).cloned();
                    entry.baseline_meta = meta.get(&mid).cloned();
                } else if !is_truncated {
                    // Only a non-truncated (< 100) server list proves absence means unpinned.
                    entry.server_observed = Some(false);
                    entry.baseline_pinned = false;
                    entry.baseline_item = None;
                    entry.baseline_meta = None;
                }
            }
        });
    }
    pub fn fetch_channel_pinned(store: ClientStore, channel_id: Uuid) {
        if !store.is_live_connected_untracked() || channel_id.is_nil() {
            store.pinned_loading.set(false);
            return;
        }
        let seq = store.pinned_fetch_seq.get_untracked().wrapping_add(1);
        store.pinned_fetch_seq.set(seq);
        let (ws_id, me_id, sgen, req_seq) = (
            store.active_workspace_id.get_untracked(),
            store.current_user_id.get_untracked(),
            current_session_generation(),
            crate::local_cache::next_cache_op_seq(),
        );
        crate::local_cache::hydrate_cached_channel_pinned(store, channel_id);
        let has_local = store
            .pinned_items
            .with_untracked(|items| items.iter().any(|m| m.channel_id == channel_id))
            || store
                .messages
                .with_untracked(|ms| ms.iter().any(|m| m.channel_id == channel_id && m.pinned));
        if !has_local {
            store.pinned_loading.set(true);
        }
        let path = format!("/v1/channels/{channel_id}/pinned");
        spawn_app(async move {
            let res = authed_request_typed::<Vec<PinnedMessageDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || store.active_channel_id.get_untracked() != channel_id
                || store.pinned_fetch_seq.get_untracked() != seq
                || store.is_workspace_revoked_since(ws_id, req_seq)
                || !store.is_channel_live_and_unpurged(channel_id, req_seq)
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    crate::local_cache::cache_channel_pinned(channel_id, dtos.clone());
                    let (locale, now) = (store.locale.get_untracked(), Utc::now());
                    batch(|| {
                        apply_pinned_dtos_at(store, channel_id, dtos, locale, now, req_seq);
                        store.pinned_loading.set(false);
                    });
                }
                Err(_) => {
                    store.pinned_loading.set(false);
                }
            }
        });
    }
    pub fn save_live_draft(store: ClientStore, channel_id: Uuid, text: String, mentions: Vec<DraftMention>) {
        if !store.is_live_connected() { return; }
        let path = format!("/v1/channels/{channel_id}/draft");
        if text.trim().is_empty() {
            spawn_authed_quiet(store, "DELETE", path, None);
        } else {
            let req = DraftRequest { text, thread_id: None, mentions: Some(crate::state::draft_mentions_to_dtos(&mentions)) };
            spawn_authed_quiet(store, "PUT", path, to_val(&req));
        }
    }
    pub fn fetch_channel_webhooks(store: ClientStore, channel_id: Uuid) {
        if !store.is_live_connected() { return; }
        spawn_ch_get::<Vec<WebhookDto>>(store, channel_id, format!("/v1/channels/{channel_id}/webhooks"), move |dtos| {
            let locale = store.locale.get_untracked();
            store.channel_webhooks.set(dtos.into_iter().map(|w| WebhookItem {
                id: w.id, channel_id: w.channel_id, name: w.name,
                url: format!("hooks/{}\u{2026}", w.token_prefix),
                created_at: format_local_date(locale, w.created_at),
            }).collect());
        });
    }
    pub(crate) fn apply_created_channel_webhook(
        store: ClientStore,
        expected_channel_id: Uuid,
        submitted_name: &str,
        created: CreatedWebhookDto,
    ) -> bool {
        if store.active_channel_id.get_untracked() != expected_channel_id {
            store.toast_ok("toastWebhookCreated");
            return false;
        }
        if store.new_webhook_name_input.get_untracked() == submitted_name {
            store.new_webhook_name_input.set(String::new());
        }
        let created_at = format_local_date(store.locale.get_untracked(), created.webhook.created_at);
        store.channel_webhooks.update(|l| l.insert(0, WebhookItem {
            id: created.webhook.id, channel_id: created.webhook.channel_id, name: created.webhook.name, url: created.url, created_at,
        }));
        store.toast_ok("toastWebhookCreated");
        true
    }
    pub fn create_channel_webhook(store: ClientStore, channel_id: Uuid, name: String) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() { return; }
        let submitted_name = name;
        if !store.is_live_connected() {
            if store.new_webhook_name_input.get_untracked() == submitted_name {
                store.new_webhook_name_input.set(String::new());
            }
            let id = Uuid::new_v4();
            let prefix = id.simple().to_string();
            let created_at = format_local_date(store.locale.get_untracked(), Utc::now());
            store.channel_webhooks.update(|l| l.insert(0, WebhookItem {
                id, channel_id, name: trimmed, url: format!("https://api.oarchat.com/v1/hooks/{}", &prefix[..12]), created_at,
            }));
            return store.toast_ok("toastWebhookCreated");
        }
        spawn_authed_typed_ok::<CreatedWebhookDto>(store, "POST", format!("/v1/channels/{channel_id}/webhooks"), to_val(&CreateWebhookRequest { name: trimmed, provider: None, signing_secret: None }), move |created| {
            apply_created_channel_webhook(store, channel_id, &submitted_name, created);
        });
    }
    pub fn delete_channel_webhook(store: ClientStore, webhook_id: Uuid) {
        let finish = move || {
            retain_vec_if(store.channel_webhooks, |w| w.id != webhook_id);
            store.toast_info("toastWebhookRevoked");
        };
        if !store.is_live_connected() { return finish(); }
        spawn_authed_ok(store, "DELETE", format!("/v1/webhooks/{webhook_id}"), None, move |_| finish());
    }

    pub fn fetch_channel_categories(store: ClientStore) {
        let ws_id = store.active_workspace_id.get();
        let req_seq = crate::local_cache::next_cache_op_seq();
        spawn_ws_get::<Vec<ChannelCategoryDto>>(store, ws_id, format!("/v1/channel_categories?workspace_id={ws_id}"), move |dtos| {
            if store.is_workspace_revoked_since(ws_id, req_seq)
                || store.workspace_channels_sync_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) > req_seq)
            {
                return;
            }
            let filtered = store.filter_unpurged_categories_at(dtos, req_seq, None);
            store.apply_channel_categories_local(filtered);
            store.persist_categories_cache_at(Some(req_seq));
        });
    }
    pub fn toggle_category_collapsed(store: ClientStore, category_id: Uuid) {
        let mut cats = store.materialize_channel_categories();
        let target_kind = cats.iter().find(|c| c.id == category_id).map(|c| c.kind.clone());
        let mut set = store.collapsed_category_ids.get();
        let now_collapsed = cats.iter().find(|c| c.id == category_id).map_or_else(|| !set.contains(&category_id), |c| !c.collapsed);
        if now_collapsed { set.insert(category_id); } else { set.remove(&category_id); }
        crate::state::persist_collapsed_categories(&set);
        if let Some(c) = cats.iter_mut().find(|c| c.id == category_id) { c.collapsed = now_collapsed; }
        nsh_core::prelude::batch(|| {
            store.collapsed_category_ids.set(set);
            if target_kind.as_deref() == Some("channels") || category_id == crate::state::LOCAL_DEFAULT_CHANNELS_CATEGORY_ID {
                store.channels_expanded.set(!now_collapsed);
            } else if target_kind.as_deref() == Some("direct") || category_id == crate::state::LOCAL_DEFAULT_DIRECT_CATEGORY_ID {
                store.dms_expanded.set(!now_collapsed);
            }
            store.channel_categories.set(cats);
        });
    }
    fn expand_category_if_collapsed(store: ClientStore, cats: &mut [ChannelCategoryItem], category_id: Uuid) {
        let mut set = store.collapsed_category_ids.get();
        let removed = set.remove(&category_id);
        if removed {
            crate::state::persist_collapsed_categories(&set);
        }
        nsh_core::prelude::batch(|| {
            if removed {
                store.collapsed_category_ids.set(set);
            }
            if let Some(c) = cats.iter_mut().find(|c| c.id == category_id) {
                c.collapsed = false;
                if c.kind == "channels" { store.channels_expanded.set(true); } else if c.kind == "direct" { store.dms_expanded.set(true); }
            }
        });
    }

    #[derive(Clone, Copy)]
    pub enum CategorySelectTarget {
        Signal(nsh_core::prelude::Signal<Option<Uuid>>),
        Linked(nsh_core::element::LinkedSignal<Option<Uuid>>),
    }
    impl CategorySelectTarget {
        fn set(self, val: Option<Uuid>) { match self { Self::Signal(s) => s.set(val), Self::Linked(l) => l.set(val) } }
    }
    pub fn create_channel_category(store: ClientStore, name: String) -> bool { create_channel_category_with_select(store, name, None) }
    pub fn create_channel_category_with_select(store: ClientStore, name: String, select_target: Option<nsh_core::prelude::Signal<Option<Uuid>>>) -> bool {
        create_channel_category_with_select_and_assign(store, name, select_target.map(CategorySelectTarget::Signal), None)
    }
    pub fn create_channel_category_with_select_and_assign(
        store: ClientStore, name: String, select_target: Option<CategorySelectTarget>, auto_assign_channel: Option<Uuid>,
    ) -> bool {
        let trimmed = name.trim().to_string();
        if !(1..=80).contains(&trimmed.chars().count()) { store.toast_warn("errCategoryNameLength"); return false; }
        let ws_id = store.active_workspace_id.get();
        if !store.is_live_connected() {
            let mut cats = store.materialize_channel_categories();
            let pos = cats.iter().position(|c| c.kind == "direct").unwrap_or(cats.len());
            let new_id = Uuid::new_v4();
            cats.insert(pos, ChannelCategoryItem { id: new_id, name: trimmed, kind: "custom".into(), name_is_default: false, channel_ids: Vec::new(), collapsed: false });
            store.channel_categories.set(cats);
            if let Some(t) = select_target { t.set(Some(new_id)); }
            if let Some(cid) = auto_assign_channel { assign_channel_to_category(store, new_id, cid); }
            store.toast_ok("toastCategoryCreated");
            return true;
        }
        let req = CreateChannelCategoryRequest { workspace_id: ws_id, name: trimmed };
        spawn_authed_typed_ok::<ChannelCategoryDto>(store, "POST", "/v1/channel_categories".into(), to_val(&req), move |dto| {
            let new_id = dto.id;
            if !store.channel_categories.with_untracked(|cats| cats.iter().any(|c| c.id == new_id)) {
                store.channel_categories.update(|cats| {
                    let pos = cats.iter().position(|c| c.kind == "direct").unwrap_or(cats.len());
                    cats.insert(pos, ChannelCategoryItem { id: dto.id, name: dto.name, kind: dto.kind, name_is_default: dto.name_is_default, channel_ids: dto.channel_ids, collapsed: false });
                });
                store.persist_categories_cache();
            }
            if let Some(t) = select_target { t.set(Some(new_id)); }
            if let Some(cid) = auto_assign_channel { assign_channel_to_category(store, new_id, cid); } else { fetch_channel_categories(store); }
            store.toast_ok("toastCategoryCreated");
        });
        true
    }
    pub fn move_channel_to_category_at(store: ClientStore, channel_id: Uuid, target_category_id: Uuid, insert_index: Option<usize>) {
        move_channel_to_category_with_cats(store, store.materialize_channel_categories(), channel_id, target_category_id, insert_index);
    }
    fn move_channel_to_category_with_cats(store: ClientStore, mut cats: Vec<ChannelCategoryItem>, channel_id: Uuid, target_category_id: Uuid, insert_index: Option<usize>) {
        let Some(is_dm) = store.channels.with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).map(|c| c.kind == "dm")) else { return };
        let Some(t_idx) = cats.iter().position(|c| c.id == target_category_id) else { return };
        if is_dm != (cats[t_idx].kind == "direct") { return store.toast_warn("errCategoryChannelKindMismatch"); }
        let before: Vec<(Uuid, Vec<Uuid>)> = cats.iter().map(|c| (c.id, c.channel_ids.clone())).collect();
        let old_pos = cats[t_idx].channel_ids.iter().position(|id| *id == channel_id);
        for c in &mut cats { c.channel_ids.retain(|id| *id != channel_id); }
        let dest = &mut cats[t_idx].channel_ids;
        let final_idx = insert_index.map_or(dest.len(), |raw| raw.saturating_sub(usize::from(old_pos.is_some_and(|o| o < raw))).min(dest.len()));
        dest.insert(final_idx, channel_id);
        let next_ids = dest.clone();
        let after: Vec<(Uuid, Vec<Uuid>)> = cats.iter().map(|c| (c.id, c.channel_ids.clone())).collect();
        let was_collapsed = cats[t_idx].collapsed;
        expand_category_if_collapsed(store, &mut cats, target_category_id);
        if before == after {
            if was_collapsed { store.channel_categories.set(cats); }
            return;
        }
        store.channel_categories.set(cats);
        store.persist_categories_cache();
        if !store.is_live_connected() { return; }
        if crate::state::is_local_placeholder_category_id(target_category_id) { return fetch_channel_categories(store); }
        let req = AssignCategoryChannelsRequest { channel_ids: next_ids };
        spawn_app(async move {
            if let Err(e) = authed_request(store, "PUT", &format!("/v1/channel_categories/{target_category_id}/channels"), to_val(&req)).await {
                toast_err(store, &e);
                fetch_channel_categories(store);
            }
        });
    }
    pub fn assign_channel_to_category(store: ClientStore, category_id: Uuid, channel_id: Uuid) {
        move_channel_to_category_at(store, channel_id, category_id, None);
    }
    pub fn step_channel_in_category(store: ClientStore, channel_id: Uuid, move_up: bool) {
        let cats = store.materialize_channel_categories();
        let target = cats.iter().find_map(|cat| {
            let idx = cat.channel_ids.iter().position(|id| *id == channel_id)?;
            if move_up { (idx > 0).then_some((cat.id, idx - 1)) } else { (idx + 1 < cat.channel_ids.len()).then_some((cat.id, idx + 2)) }
        });
        if let Some((cat_id, idx)) = target { move_channel_to_category_with_cats(store, cats, channel_id, cat_id, Some(idx)); }
    }
    pub fn rename_channel_category(store: ClientStore, category_id: Uuid, new_name: String) -> bool {
        let trimmed = new_name.trim().to_string();
        if !(1..=80).contains(&trimmed.chars().count()) { store.toast_warn("errCategoryNameLength"); return false; }
        let mut cats = store.materialize_channel_categories();
        if let Some(c) = cats.iter_mut().find(|c| c.id == category_id) { c.name = trimmed.clone(); c.name_is_default = false; }
        store.channel_categories.set(cats);
        store.persist_categories_cache();
        store.overlay.set(None);
        if !store.is_live_connected() { store.toast_ok("toastCategoryRenamed"); return true; }
        if crate::state::is_local_placeholder_category_id(category_id) { fetch_channel_categories(store); return true; }
        let req = RenameChannelCategoryRequest { name: Some(trimmed) };
        spawn_app(async move {
            match authed_request(store, "PUT", &format!("/v1/channel_categories/{category_id}"), to_val(&req)).await {
                Ok(_) => store.toast_ok("toastCategoryRenamed"),
                Err(e) => { toast_err(store, &e); fetch_channel_categories(store); }
            }
        });
        true
    }
    pub fn delete_channel_category(store: ClientStore, category_id: Uuid) {
        let mut cats = store.materialize_channel_categories();
        let Some(pos) = cats.iter().position(|c| c.id == category_id) else { store.overlay.set(None); return };
        if cats[pos].kind != "custom" { store.toast_warn("errDefaultCategory"); store.overlay.set(None); return; }
        let removed = cats.remove(pos);
        if let Some(def_ch) = cats.iter_mut().find(|c| c.kind == "channels") {
            for cid in removed.channel_ids { if !def_ch.channel_ids.contains(&cid) { def_ch.channel_ids.push(cid); } }
        }
        let mut collapsed = store.collapsed_category_ids.get();
        if collapsed.remove(&category_id) { crate::state::persist_collapsed_categories(&collapsed); store.collapsed_category_ids.set(collapsed); }
        store.channel_categories.set(cats);
        store.persist_categories_cache();
        store.overlay.set(None);
        if !store.is_live_connected() { return store.toast_info("toastCategoryDeleted"); }
        spawn_app(async move {
            match authed_request(store, "DELETE", &format!("/v1/channel_categories/{category_id}"), None).await {
                Ok(_) => { fetch_channel_categories(store); store.toast_info("toastCategoryDeleted"); }
                Err(e) => { toast_err(store, &e); fetch_channel_categories(store); }
            }
        });
    }
    pub fn move_category_to_position(store: ClientStore, dragged_category_id: Uuid, target_category_id: Uuid, insert_after: bool) {
        if dragged_category_id != target_category_id {
            move_category_to_position_with_cats(store, store.materialize_channel_categories(), dragged_category_id, target_category_id, insert_after);
        }
    }
    fn move_category_to_position_with_cats(store: ClientStore, cats: Vec<ChannelCategoryItem>, dragged_id: Uuid, target_id: Uuid, insert_after: bool) {
        let (mut non_direct, direct): (Vec<_>, Vec<_>) = cats.into_iter().partition(|c| c.kind != "direct");
        let before: Vec<Uuid> = non_direct.iter().map(|c| c.id).collect();
        let Some(from_idx) = non_direct.iter().position(|c| c.id == dragged_id) else { return };
        if !non_direct.iter().any(|c| c.id == target_id) { return; }
        let dragged = non_direct.remove(from_idx);
        let Some(t_idx) = non_direct.iter().position(|c| c.id == target_id) else { return };
        non_direct.insert((t_idx + usize::from(insert_after)).min(non_direct.len()), dragged);
        let ordered: Vec<Uuid> = non_direct.iter().map(|c| c.id).collect();
        if ordered == before { return; }
        let has_ph = ordered.iter().copied().any(crate::state::is_local_placeholder_category_id);
        non_direct.extend(direct);
        store.channel_categories.set(non_direct);
        store.persist_categories_cache();
        if !store.is_live_connected() { return; }
        if has_ph { return fetch_channel_categories(store); }
        let req = ReorderChannelCategoriesRequest { workspace_id: store.active_workspace_id.get(), category_ids: ordered };
        spawn_app(async move {
            if let Err(e) = authed_request(store, "PUT", "/v1/channel_categories/reorder", to_val(&req)).await {
                toast_err(store, &e);
                fetch_channel_categories(store);
            }
        });
    }
    pub fn reorder_channel_categories(store: ClientStore, category_id: Uuid, move_up: bool) {
        let cats = store.materialize_channel_categories();
        let ids: Vec<Uuid> = cats.iter().filter(|c| c.kind != "direct").map(|c| c.id).collect();
        let Some(idx) = ids.iter().position(|id| *id == category_id) else { return };
        if move_up && idx > 0 { move_category_to_position_with_cats(store, cats, category_id, ids[idx - 1], false); }
        else if !move_up && idx + 1 < ids.len() { move_category_to_position_with_cats(store, cats, category_id, ids[idx + 1], true); }
    }

    pub fn set_thread_follow(store: ClientStore, root_id: Uuid, follow: bool) {
        let prev = store.is_thread_followed_untracked(root_id);
        batch(|| {
            if store.active_thread_root_id.get_untracked() == Some(root_id) {
                store.thread_following.set(follow);
            }
            store.followed_thread_ids.update(|set| {
                if follow { set.insert(root_id); } else { set.remove(&root_id); }
            });
            if store.threads_meta.with_untracked(|m| m.contains_key(&root_id)) {
                store.threads_meta.update(|m| {
                    if let Some(entry) = m.get_mut(&root_id) {
                        entry.following = follow;
                    }
                });
            }
        });
        if !store.is_live_connected_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let method = if follow { "PUT" } else { "DELETE" };
        let path = format!("/v1/messages/{root_id}/follow");
        spawn_app(async move {
            if let Err(e) = authed_request(store, method, &path, None).await {
                if current_session_generation() != sgen
                    || store.active_workspace_id.get_untracked() != ws_id
                {
                    return;
                }
                batch(|| {
                    if store.active_thread_root_id.get_untracked() == Some(root_id) {
                        store.thread_following.set(prev);
                    }
                    store.followed_thread_ids.update(|set| {
                        if prev { set.insert(root_id); } else { set.remove(&root_id); }
                    });
                    if store.threads_meta.with_untracked(|m| m.contains_key(&root_id)) {
                        store.threads_meta.update(|m| {
                            if let Some(entry) = m.get_mut(&root_id) {
                                entry.following = prev;
                            }
                        });
                    }
                });
                let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                    store.tr("errThreadFollowFailed")
                } else {
                    oarchat_i18n::api_error_text::api_error_text(
                        store.locale.get_untracked(),
                        &e.code,
                        (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                    )
                };
                store.show_toast(msg, OpsToastTone::Error);
            }
        });
    }
    pub fn mark_thread_read(store: ClientStore, root_id: Uuid) {
        mark_thread_read_up_to(store, root_id, None);
    }
    pub fn mark_thread_read_up_to(
        store: ClientStore,
        root_id: Uuid,
        target_seq: Option<i64>,
    ) {
        let meta_seq = store
            .threads_meta
            .with_untracked(|m| m.get(&root_id).map(|t| t.last_reply_seq))
            .filter(|&s| s > 0);
        let msg_seq = store.messages.with_untracked(|msgs| {
            msgs.iter()
                .filter(|m| m.id == root_id || m.parent_id == Some(root_id))
                .map(|m| m.seq)
                .max()
                .filter(|&s| s > 0)
        });
        let mention_seq = store.mentions_list.with_untracked(|list| {
            list.iter()
                .filter(|m| m.parent_id == Some(root_id))
                .map(|m| m.seq)
                .max()
                .filter(|&s| s > 0)
        });
        let latest_seq = meta_seq.max(msg_seq).max(mention_seq);
        let is_full = match target_seq {
            None => true,
            Some(ts) if ts <= 0 => return,
            Some(ts) => latest_seq.is_some_and(|ls| ts >= ls),
        };
        let had_local_unread = store
            .thread_unread_counts
            .with_untracked(|m| m.get(&root_id).copied().unwrap_or(0) > 0);
        if is_full {
            if store.thread_unread_counts.with_untracked(|m| m.contains_key(&root_id)) {
                store.thread_unread_counts.update(|m| { m.remove(&root_id); });
            }
            if store.active_thread_root_id.get_untracked() == Some(root_id)
                && store.thread_unread_below_count.get_untracked() != 0
            {
                store.thread_unread_below_count.set(0);
            }
        } else if let Some(ts) = target_seq
            && had_local_unread
        {
            let me_uid = store.current_user_id.get_untracked();
            let remaining_in_ram = store.messages.with_untracked(|msgs| {
                msgs.iter()
                    .filter(|m| {
                        m.parent_id == Some(root_id)
                            && m.seq > ts
                            && (m.is_webhook || me_uid.is_none_or(|me| m.sender_id != Some(me)))
                    })
                    .count() as u32
            });
            if remaining_in_ram > 0 {
                store.thread_unread_counts.update(|m| {
                    if let Some(cnt) = m.get_mut(&root_id) {
                        *cnt = (*cnt).min(remaining_in_ram);
                    }
                });
            }
        }
        // Clear matching local unread thread-reply @mentions under `root_id` (matching backend
        // `thread_reads` semantics for `unread_mention_count` and `list_mentions`).
        let had_thread_mentions =
            store.clear_thread_reply_mentions_up_to_local(Some(root_id), target_seq);
        if !store.is_live_connected_untracked() {
            return;
        }
        let known_seq = target_seq.or(latest_seq);
        let req_seq = known_seq.unwrap_or(i64::MAX);
        let should_send = store.thread_read_sync.with(|m| {
            let e = m.entry(root_id).or_default();
            if let Some(target) = known_seq {
                if e.inflight_seq >= target {
                    return false;
                }
                let needed = had_local_unread
                    || had_thread_mentions
                    || target > e.confirmed_seq
                    || e.failed_seq > e.confirmed_seq;
                if needed {
                    e.inflight_seq = e.inflight_seq.max(target);
                    if e.failed_seq <= target {
                        e.failed_seq = 0;
                    }
                }
                needed
            } else {
                if e.inflight_seq == i64::MAX {
                    return false;
                }
                e.inflight_seq = i64::MAX;
                true
            }
        });
        if !should_send {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let me_id = store.current_user_id.get_untracked();
        let sgen = current_session_generation();
        let path = format!("/v1/threads/{root_id}/read");
        let body = to_val(&ReadRequest { seq: req_seq });
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::ThreadReadReceiptDto>(
                store, "PUT", &path, body,
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.current_user_id.get_untracked() != me_id
            {
                return;
            }
            match res {
                Ok(receipt) => {
                    store.thread_read_sync.with(|m| {
                        let e = m.entry(root_id).or_default();
                        e.confirmed_seq = e.confirmed_seq.max(receipt.last_read_seq);
                        if e.inflight_seq <= e.confirmed_seq || e.inflight_seq == req_seq {
                            e.inflight_seq = 0;
                        }
                        if e.failed_seq <= e.confirmed_seq {
                            e.failed_seq = 0;
                        }
                    });
                    if had_thread_mentions
                        || store.channels.with_untracked(|chs| chs.iter().any(|c| c.mention_count > 0))
                    {
                        schedule_coalesced_channel_counts_refresh(store, ws_id);
                    }
                    if !is_full && had_local_unread {
                        crate::live_api::fetch_threads(store);
                    }
                }
                Err(_) => {
                    store.thread_read_sync.with(|m| {
                        let e = m.entry(root_id).or_default();
                        if e.inflight_seq == req_seq || e.inflight_seq <= known_seq.unwrap_or(0) {
                            e.inflight_seq = 0;
                        }
                        if let Some(target) = known_seq
                            && e.confirmed_seq < target
                        {
                            e.failed_seq = e.failed_seq.max(target);
                        }
                    });
                }
            }
        });
    }
    pub fn mark_all_threads_read(store: ClientStore) {
        if store.threads_marking_all_read.get_untracked() {
            return;
        }
        if !store.is_live_connected_untracked() {
            store.thread_unread_counts.set(HashMap::new());
            let _ = store.clear_thread_reply_mentions_up_to_local(None, None);
            store.show_toast(store.tr("threadsMarkedAllRead"), OpsToastTone::Info);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let all_roots = store.merged_threads();
        let hit_list_cap = all_roots.len() >= 100;
        let unread_roots: Vec<Uuid> = store
            .thread_unread_counts
            .with_untracked(|m| m.iter().filter(|(_, c)| **c > 0).map(|(id, _)| *id).collect());
        if unread_roots.is_empty() && !hit_list_cap {
            return;
        }
        let mut cursors = Vec::new();
        store.threads_meta.with_untracked(|meta| {
            for rid in &unread_roots {
                if let Some(m) = meta.get(rid)
                    && m.last_reply_seq > 0
                {
                    cursors.push(oarchat_protocol::ThreadReadCursorDto {
                        root_message_id: *rid,
                        last_read_seq: m.last_reply_seq,
                    });
                }
            }
        });
        let use_cursors = !unread_roots.is_empty() && cursors.len() == unread_roots.len();
        let unlisted_before = if use_cursors && hit_list_cap {
            store
                .threads_meta
                .with_untracked(|meta| meta.values().map(|m| m.last_reply_at).min())
        } else {
            None
        };
        let req = MarkAllThreadsReadRequest {
            workspace_id: (!ws_id.is_nil()).then_some(ws_id),
            root_message_ids: (!use_cursors && !unread_roots.is_empty()).then_some(unread_roots),
            cursors: use_cursors.then_some(cursors),
            include_unlisted: use_cursors && hit_list_cap,
            unlisted_before,
        };
        store.threads_marking_all_read.set(true);
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::MarkAllThreadsReadResponse>(
                store,
                "POST",
                "/v1/threads/read_all",
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.threads_marking_all_read.set(false);
            match res {
                Ok(resp) => {
                    let mut confirmed_by_root: HashMap<Uuid, i64> =
                        HashMap::with_capacity(resp.cursors.len());
                    for c in &resp.cursors {
                        if c.last_read_seq > 0 {
                            confirmed_by_root
                                .entry(c.root_message_id)
                                .and_modify(|v| *v = (*v).max(c.last_read_seq))
                                .or_insert(c.last_read_seq);
                        }
                    }
                    store.thread_read_sync.with(|sync| {
                        for (&rid, &seq) in &confirmed_by_root {
                            let e = sync.entry(rid).or_default();
                            e.confirmed_seq = e.confirmed_seq.max(seq);
                            if e.inflight_seq <= e.confirmed_seq {
                                e.inflight_seq = 0;
                            }
                            if e.failed_seq <= e.confirmed_seq {
                                e.failed_seq = 0;
                            }
                        }
                    });
                    // Clear unread counts and thread @mentions strictly up to the server-confirmed
                    // cursor per thread so replies that arrived while the request was in flight
                    // remain unread instead of being silently hidden.
                    let latest_by_root: HashMap<Uuid, i64> =
                        store.threads_meta.with_untracked(|meta| {
                            meta.iter()
                                .map(|(&rid, m)| (rid, m.last_reply_seq))
                                .collect()
                        });
                    if !confirmed_by_root.is_empty() {
                        store.thread_unread_counts.update(|counts| {
                            counts.retain(|rid, _| {
                                match confirmed_by_root.get(rid) {
                                    Some(&conf) => latest_by_root
                                        .get(rid)
                                        .is_some_and(|&latest| latest > conf),
                                    None => true,
                                }
                            });
                        });
                    } else if !use_cursors {
                        store.thread_unread_counts.set(HashMap::new());
                    }
                    let mut cleared_any_mentions = false;
                    if !confirmed_by_root.is_empty() {
                        for (&rid, &conf) in &confirmed_by_root {
                            if store.clear_thread_reply_mentions_up_to_local(Some(rid), Some(conf))
                            {
                                cleared_any_mentions = true;
                            }
                        }
                    } else if !use_cursors {
                        cleared_any_mentions =
                            store.clear_thread_reply_mentions_up_to_local(None, None);
                    }
                    if cleared_any_mentions
                        || store
                            .channels
                            .with_untracked(|chs| chs.iter().any(|c| c.mention_count > 0))
                    {
                        schedule_coalesced_channel_counts_refresh(store, ws_id);
                    }
                    store.show_toast(store.tr("threadsMarkedAllRead"), OpsToastTone::Info);
                }
                Err(_) => {
                    store.show_toast(store.tr("threadsMarkAllReadFailed"), OpsToastTone::Error);
                }
            }
        });
    }
    pub fn update_member_role(store: ClientStore, user_id: Uuid, new_role: String) {
        let ws_id = store.active_workspace_id.get_untracked();
        let mut prev_role = None;
        update_vec_item(store.members, |m| m.id == user_id, |m| prev_role = Some(std::mem::replace(&mut m.role, new_role.clone())));
        store.close_overlay_if(|ov| matches!(
            ov,
            ActiveOverlay::MemberActionSheet(uid)
                | ActiveOverlay::ConfirmPromoteAdmin { user_id: uid, .. }
            if *uid == user_id
        ));
        if !store.is_live_connected_untracked() {
            store.toast_ok("settingsMembersRoleChanged");
            return;
        }
        let sgen = current_session_generation();
        let req = WorkspaceRoleRequest { role: new_role };
        spawn_app(async move {
            match authed_request(store, "PATCH", &format!("/v1/workspaces/{ws_id}/members/{user_id}"), to_val(&req)).await {
                Ok(_) if current_session_generation() == sgen => store.toast_ok("settingsMembersRoleChanged"),
                Err(e) if current_session_generation() == sgen => {
                    if store.active_workspace_id.get_untracked() == ws_id
                        && let Some(prev) = prev_role
                    {
                        update_vec_item(store.members, |m| m.id == user_id, |m| m.role = prev.clone());
                    }
                    toast_err(store, &e);
                }
                _ => {}
            }
        });
    }
    pub fn set_member_deactivated(store: ClientStore, user_id: Uuid, deactivate: bool) {
        let finish = move || {
            update_vec_item(store.members, |m| m.id == user_id, |m| m.deactivated = deactivate);
            store.close_overlay_if(|ov| matches!(
                ov,
                ActiveOverlay::MemberActionSheet(uid)
                    | ActiveOverlay::MemberProfile(uid)
                    | ActiveOverlay::ConfirmPromoteAdmin { user_id: uid, .. }
                    | ActiveOverlay::ConfirmDeactivateMember { user_id: uid, .. }
                if *uid == user_id
            ));
            store.toast_ok(if deactivate { "settingsMembersDeactivatedToast" } else { "settingsMembersReactivatedToast" });
        };
        if !store.is_live_connected_untracked() { return finish(); }
        let (ws_id, act) = (store.active_workspace_id.get_untracked(), if deactivate { "deactivate" } else { "reactivate" });
        spawn_authed_ok(store, "POST", format!("/v1/workspaces/{ws_id}/members/{user_id}/{act}"), Some(json!({})), move |_| finish());
    }
    pub fn remove_member(store: ClientStore, user_id: Uuid) {
        let finish = move || {
            retain_vec_if(store.members, |m| m.id != user_id);
            store.close_overlay_if(|ov| matches!(
                ov,
                ActiveOverlay::MemberActionSheet(uid)
                    | ActiveOverlay::MemberProfile(uid)
                    | ActiveOverlay::ConfirmPromoteAdmin { user_id: uid, .. }
                    | ActiveOverlay::ConfirmRemoveMember { user_id: uid, .. }
                if *uid == user_id
            ));
            store.toast_ok("settingsMembersRemoved");
        };
        if !store.is_live_connected_untracked() { return finish(); }
        let ws_id = store.active_workspace_id.get_untracked();
        spawn_authed_ok(store, "DELETE", format!("/v1/workspaces/{ws_id}/members/{user_id}"), None, move |_| finish());
    }

    pub fn send_email_invite(store: ClientStore, email: String, role: String) {
        let emails: Vec<String> = email.split([',', ';', ' ', '\n', '\r', '\u{FF0C}', '\u{FF1B}', '\u{3001}'])
            .map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect();
        send_email_invite_with_options(store, emails, role, 7, None);
    }
    pub(crate) fn apply_sent_email_invites(
        store: ClientStore,
        expected_ws_id: Uuid,
        submitted_emails: &[String],
        submitted_input: &str,
        submitted_note: &str,
        resp: SendEmailInvitesResponseDto,
    ) {
        let same_ws = expected_ws_id.is_nil() || store.active_workspace_id.get_untracked() == expected_ws_id;
        if resp.failed.is_empty() {
            let cnt = resp.sent.len().max(submitted_emails.len());
            if same_ws {
                if !resp.sent.is_empty() {
                    let locale = store.locale.get_untracked();
                    let mapped: Vec<WorkspaceInviteItem> = resp.sent.into_iter().map(|d| WorkspaceInviteItem::from_dto(d, locale)).collect();
                    store.workspace_invites.update(|l| {
                        for it in mapped.into_iter().rev() {
                            l.retain(|existing| existing.id != it.id);
                            l.insert(0, it);
                        }
                    });
                }
                crate::live_api::fetch_workspace_invites(store);
                store.invite_email_chips.update(|chips| {
                    chips.retain(|c| !submitted_emails.iter().any(|s| s.eq_ignore_ascii_case(c)));
                });
                if store.invite_email_input.get_untracked() == submitted_input {
                    store.invite_email_input.set(String::new());
                }
                let form_empty = store.invite_email_chips.with_untracked(Vec::is_empty)
                    && store.invite_email_input.with_untracked(|s| s.trim().is_empty());
                if form_empty && store.invite_email_note_input.get_untracked() == submitted_note {
                    store.invite_email_note_input.set(String::new());
                }
                store.invite_email_banner.set(None);
            }
            store.show_toast(store.tr_args("inviteSentToast", &[("count", &cnt.to_string())]), OpsToastTone::Success);
            return;
        }
        let locale = store.locale.get_untracked();
        let summary = resp.failed.iter().map(|f| {
            format!("{}: {}", f.email, oarchat_i18n::api_error_text::api_error_text(locale, &f.code, Some(&f.message)))
        }).collect::<Vec<_>>().join("\n");
        let partial = !resp.sent.is_empty();
        if same_ws {
            if store.invite_email_input.get_untracked() == submitted_input {
                store.invite_email_input.set(String::new());
            }
            store.invite_email_chips.update(|chips| {
                chips.retain(|c| {
                    let was_submitted = submitted_emails.iter().any(|s| s.eq_ignore_ascii_case(c));
                    let is_failed = resp.failed.iter().any(|f| f.email.eq_ignore_ascii_case(c));
                    let is_sent = resp.sent.iter().any(|s| {
                        s.target_email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(c))
                    });
                    is_failed || (!was_submitted && !is_sent)
                });
                for f in &resp.failed {
                    if !chips.iter().any(|c| c.eq_ignore_ascii_case(&f.email)) {
                        chips.push(f.email.clone());
                    }
                }
            });
            store.invite_email_banner.set(Some((summary.clone(), partial)));
            if partial { crate::live_api::fetch_workspace_invites(store); }
        }
        if partial {
            store.show_toast(store.tr_args("invitePartialSentToast", &[("sent", &resp.sent.len().to_string()), ("failed", &resp.failed.len().to_string())]), OpsToastTone::Warning);
        } else {
            store.show_toast(summary, OpsToastTone::Error);
        }
    }
    pub fn send_email_invite_with_options(store: ClientStore, emails: Vec<String>, role: String, ttl_days: i64, note: Option<String>) {
        if emails.is_empty() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        let submitted_input = store.invite_email_input.get_untracked();
        let submitted_note = store.invite_email_note_input.get_untracked();
        let clean_note = note.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if !store.is_live_connected_untracked() {
            let now = Utc::now();
            let creator_id = store.current_user_id.get_untracked().unwrap_or_else(Uuid::nil);
            let creator_name = Some(store.current_user_name.get_untracked()).filter(|s| !s.trim().is_empty());
            let sent = emails.iter().map(|em| oarchat_protocol::models::WorkspaceInviteDto {
                id: Uuid::new_v4(),
                role: role.clone(),
                created_by: creator_id,
                creator_name: creator_name.clone(),
                created_at: now,
                expires_at: now + ChronoDuration::days(ttl_days.max(1)),
                max_uses: 1,
                used_count: 0,
                revoked_at: None,
                code: None,
                invite_url: None,
                target_email: Some(em.clone()),
                note: clean_note.clone(),
                last_sent_at: Some(now),
            }).collect();
            apply_sent_email_invites(
                store,
                ws_id,
                &emails,
                &submitted_input,
                &submitted_note,
                SendEmailInvitesResponseDto { sent, failed: Vec::new(), mail_ready: true },
            );
            return;
        }
        if ws_id.is_nil() { return; }
        let sgen = current_session_generation();
        store.invite_email_banner.set(None);
        let req = SendEmailInvitesRequest {
            emails: emails.clone(), role: Some(role), ttl_days: Some(ttl_days.max(1)),
            note: clean_note,
        };
        spawn_app(async move {
            match authed_request_typed::<SendEmailInvitesResponseDto>(store, "POST", &format!("/v1/workspaces/{ws_id}/invites/email"), to_val(&req)).await {
                Ok(resp) if current_session_generation() == sgen => {
                    apply_sent_email_invites(store, ws_id, &emails, &submitted_input, &submitted_note, resp);
                }
                Err(e) if current_session_generation() == sgen => {
                    let uncfg = e.code == "mail_not_configured";
                    let msg = e.localized(store.locale.get_untracked());
                    if store.active_workspace_id.get_untracked() == ws_id {
                        store.invite_email_banner.set(Some((msg.clone(), uncfg)));
                    }
                    store.show_toast(msg, if uncfg { OpsToastTone::Info } else { OpsToastTone::Error });
                }
                _ => {}
            }
        });
    }
    pub fn resend_email_invite(store: ClientStore, invite_id: String) {
        if store.invites_resending_id.with_untracked(Option::is_some) {
            return;
        }
        if !store.is_live_connected_untracked() {
            store.toast_ok("inviteResentToast");
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() { return; }
        let path = format!("/v1/workspaces/{ws_id}/invites/{}/resend", url_encode(&invite_id));
        let sgen = current_session_generation();
        batch(|| {
            store.invites_resending_id.set(Some(invite_id));
            store.invite_link_error.set(None);
        });
        spawn_app(async move {
            let res = authed_request(store, "POST", &path, Some(json!({}))).await;
            if current_session_generation() != sgen || store.active_workspace_id.get_untracked() != ws_id {
                return;
            }
            store.invites_resending_id.set(None);
            match res {
                Ok(_) => {
                    crate::live_api::fetch_workspace_invites(store);
                    store.toast_ok("inviteResentToast");
                }
                Err(e) => {
                    let msg = e.localized(store.locale.get_untracked());
                    store.invite_link_error.set(Some(msg.clone()));
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        });
    }
    pub fn revoke_invite(store: ClientStore, invite_id: String) {
        let encoded_id = url_encode(&invite_id);
        let finish = move || {
            update_vec_item(store.workspace_invites, |i| i.id == invite_id, |i| i.active = false);
            store.toast_ok("inviteRevokedToast");
        };
        if !store.is_live_connected_untracked() {
            finish();
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let path = format!("/v1/workspaces/{ws_id}/invites/{encoded_id}");
        let sgen = current_session_generation();
        spawn_app(async move {
            match authed_request(store, "DELETE", &path, None).await {
                Ok(_) if current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id => {
                    finish();
                    crate::live_api::fetch_workspace_invites(store);
                }
                Err(e) if current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id => {
                    let msg = e.localized(store.locale.get_untracked());
                    store.invite_link_error.set(Some(msg.clone()));
                    store.show_toast(msg, OpsToastTone::Error);
                }
                _ => {}
            }
        });
    }
    pub fn reset_invite(store: ClientStore, invite_id: String) {
        if !store.is_live_connected_untracked() {
            let mut item = make_offline_invite("member".into(), 7, 20, store.locale.get_untracked());
            let me_name = store.current_user_name.get_untracked();
            if !me_name.trim().is_empty() {
                item.creator_name = Some(me_name);
            }
            store.workspace_invites.update(|l| {
                for existing in l.iter_mut() {
                    if existing.id == invite_id {
                        existing.active = false;
                    }
                }
                l.insert(0, item);
            });
            return store.toast_ok("inviteResetDoneToast");
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let path = format!("/v1/workspaces/{ws_id}/invites/{}/reset", url_encode(&invite_id));
        let sgen = current_session_generation();
        spawn_app(async move {
            match authed_request_typed::<CreatedWorkspaceInviteDto>(store, "POST", &path, Some(json!({}))).await {
                Ok(created) if current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id => {
                    let item = created_invite_to_item(created, store.locale.get_untracked());
                    store.workspace_invites.update(|l| {
                        for existing in l.iter_mut() {
                            if existing.id == invite_id {
                                existing.active = false;
                            }
                        }
                        l.insert(0, item);
                    });
                    store.invite_link_error.set(None);
                    store.toast_ok("inviteResetDoneToast");
                }
                Err(e) if current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id => {
                    let msg = e.localized(store.locale.get_untracked());
                    store.invite_link_error.set(Some(msg.clone()));
                    store.show_toast(msg, OpsToastTone::Error);
                }
                _ => {}
            }
        });
    }
    pub(crate) fn apply_accepted_workspace_invite(
        store: ClientStore,
        acc: AcceptInviteDto,
        req_seq: u64,
    ) -> bool {
        let AcceptInviteDto { workspace: ws, joined } = acc;
        if store.workspace_revoke_seq.with(|m| m.get(&ws.id).copied().unwrap_or(0) > req_seq) {
            return false;
        }
        let is_latest_invite = store.claim_latest_invite_nav_intent(req_seq);
        if !joined {
            let currently_listed = store.workspaces.with_untracked(|l| l.iter().any(|w| w.id == ws.id));
            if !currently_listed {
                if is_latest_invite {
                    // Record explicit invite switch intent with a fresh confirmation barrier at
                    // invite-response time so only `/v1/workspaces` refreshes initiated strictly after
                    // this response can confirm or cancel the pending switch.
                    let confirm_after_seq = crate::local_cache::next_cache_op_seq();
                    store.pending_invite_switch.replace(Some((ws.id, confirm_after_seq)));
                }
                crate::live_api::refresh_workspaces_list_only(store, is_latest_invite.then_some(ws.id));
                return false;
            }
            if is_latest_invite {
                store.pending_invite_switch.replace(None);
            }
            update_vec_item(store.workspaces, |w| w.id == ws.id, |existing| {
                existing.name = ws.name.clone();
                existing.slug = ws.slug.clone();
            });
            if is_latest_invite {
                if store.active_workspace_id.get_untracked() != ws.id {
                    store.switch_workspace_auto(ws.id);
                } else {
                    store.sync_rename_workspace_input_if_idle(ws.name);
                }
            } else if store.active_workspace_id.get_untracked() == ws.id {
                store.sync_rename_workspace_input_if_idle(ws.name);
            }
            crate::live_api::refresh_workspaces_list_only(store, is_latest_invite.then_some(ws.id));
            if is_latest_invite {
                store.toast_ok("toastJoinedWorkspace");
            }
            return true;
        }
        if is_latest_invite {
            store.pending_invite_switch.replace(None);
        }
        // Advance local list sync version at commit completion so any in-flight
        // pre-commit `/v1/workspaces` refresh cannot overwrite this newly joined workspace,
        // then trigger a fresh authoritative workspace list sync without re-hydrating if unchanged.
        let commit_seq = crate::local_cache::next_cache_op_seq();
        store.mark_workspaces_list_sync(commit_seq);
        store.workspaces.update(|l| {
            if let Some(existing) = l.iter_mut().find(|w| w.id == ws.id) {
                existing.name = ws.name.clone();
                existing.slug = ws.slug.clone();
            } else {
                l.push(WorkspaceItem::new_member(ws.id, ws.name.clone(), ws.slug.clone()));
            }
        });
        if is_latest_invite {
            if store.active_workspace_id.get_untracked() != ws.id {
                store.switch_workspace_auto(ws.id);
            } else {
                store.sync_rename_workspace_input_if_idle(ws.name);
            }
        } else if store.active_workspace_id.get_untracked() == ws.id {
            store.sync_rename_workspace_input_if_idle(ws.name);
        }
        crate::live_api::refresh_workspaces_list_only(store, is_latest_invite.then_some(ws.id));
        store.toast_ok("toastJoinedWorkspace");
        true
    }
    pub fn accept_invite_code(store: ClientStore, code: String) {
        let raw = code.trim();
        if raw.is_empty() { return; }
        let extracted = match oarchat_core::parse_oarchat_link(raw) {
            Some(oarchat_core::ParsedOarChatLink::Invite { code: c, .. }) => c,
            _ => raw
                .split_whitespace()
                .find_map(|tok| match oarchat_core::parse_oarchat_link(tok) {
                    Some(oarchat_core::ParsedOarChatLink::Invite { code: c, .. })
                        if tok.contains("://") || tok.contains("/invite/") =>
                    {
                        Some(c)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| {
                    let stripped: String = raw
                        .chars()
                        .filter(|ch| {
                            !ch.is_whitespace() && !matches!(ch, '-' | '\u{2013}' | '\u{2014}')
                        })
                        .collect();
                    if stripped.len() == 8 && stripped.is_ascii() {
                        stripped.to_ascii_uppercase()
                    } else {
                        raw.to_string()
                    }
                }),
        };
        if store.join_invite_code_input.get_untracked() == code {
            store.join_invite_code_input.set(String::new());
        }
        let req_seq = crate::local_cache::next_cache_op_seq();
        store.mark_latest_invite_req(req_seq);
        spawn_authed_typed_ok::<AcceptInviteDto>(store, "POST", format!("/v1/invites/{}/accept", url_encode(&extracted)), Some(json!({})), move |acc| {
            apply_accepted_workspace_invite(store, acc, req_seq);
        });
    }
    pub fn billing_plan_code(plan: &str, yearly: bool) -> String {
        let tier = match plan.trim().to_ascii_lowercase().as_str() { "business" | "enterprise" => "business", _ => "team" };
        format!("{tier}_{}", if yearly { "yearly" } else { "monthly" })
    }
    pub fn open_billing_checkout_code(store: ClientStore, plan_code: String) {
        if store.is_mobile_store_billing_hidden_untracked() {
            return;
        }
        if store.billing_busy_action.with_untracked(Option::is_some) {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            store.toast_info("settingsBillingOpeningCheckout");
            return;
        }
        let lang = store
            .locale
            .get_untracked()
            .code()
            .split('-')
            .next()
            .unwrap_or("en");
        let is_dark = match store.theme.get_untracked() {
            ThemePreference::Dark => true,
            ThemePreference::Light => false,
            ThemePreference::System => nsh_core::prelude::dark(),
        };
        let req = CreateBillingCheckoutRequest {
            plan_code: plan_code.clone(),
            language: Some(lang.to_string()),
            dark_mode: Some(is_dark),
        };
        let sgen = current_session_generation();
        store.billing_busy_action.set(Some(plan_code));
        spawn_app(async move {
            let res = authed_request_typed::<CreateBillingCheckoutResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/billing/checkout"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(resp) => {
                    let base_url = store.api_base_url.get_untracked();
                    let url = resp.checkout_url.trim();
                    if url.is_empty() || !is_allowed_external_url(url, &base_url) {
                        store.billing_busy_action.set(None);
                        store.toast_err("settingsBillingOpenUrlFailed");
                        return;
                    }
                    let opened = open_url(url.to_string()).await;
                    if current_session_generation() == sgen
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        store.billing_busy_action.set(None);
                        if opened {
                            store.toast_info("settingsBillingOpeningCheckout");
                        } else {
                            store.toast_err("settingsBillingOpenUrlFailed");
                        }
                    }
                }
                Err(e) => {
                    store.billing_busy_action.set(None);
                    let cap = store
                        .workspace_billing
                        .with_untracked(|b| b.as_ref().map_or(0, |x| x.founding_lock_cap));
                    if e.code == "founding_lock_sold_out" && cap > 0 {
                        let cap_s = cap.to_string();
                        let msg = store.tr_args("errFoundingLockSoldOutWithCap", &[("cap", &cap_s)]);
                        store.show_toast(msg, OpsToastTone::Error);
                    } else {
                        toast_err(store, &e);
                    }
                }
            }
        });
    }
    pub fn open_billing_checkout(store: ClientStore, plan: String, yearly: bool) {
        if store.is_mobile_store_billing_hidden_untracked() {
            return;
        }
        open_billing_checkout_code(store, billing_plan_code(&plan, yearly));
    }
    pub fn open_billing_portal(store: ClientStore) {
        if store.is_mobile_store_billing_hidden_untracked() {
            return;
        }
        if store.billing_busy_action.with_untracked(Option::is_some) {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            store.toast_info("settingsBillingOpeningPortal");
            return;
        }
        let sgen = current_session_generation();
        store.billing_busy_action.set(Some("portal".into()));
        spawn_app(async move {
            let res = authed_request_typed::<BillingPortalResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/billing/portal"),
                Some(json!({})),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(resp) => {
                    let base_url = store.api_base_url.get_untracked();
                    let url = resp.portal_url.trim();
                    if url.is_empty() || !is_allowed_external_url(url, &base_url) {
                        store.billing_busy_action.set(None);
                        store.toast_err("settingsBillingOpenUrlFailed");
                        return;
                    }
                    let opened = open_url(url.to_string()).await;
                    if current_session_generation() == sgen
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        store.billing_busy_action.set(None);
                        if opened {
                            store.toast_info("settingsBillingOpeningPortal");
                        } else {
                            store.toast_err("settingsBillingOpenUrlFailed");
                        }
                    }
                }
                Err(e) => {
                    store.billing_busy_action.set(None);
                    toast_err(store, &e);
                }
            }
        });
    }

    const MAX_UNFURL_CONCURRENCY: usize = 6;
    const MAX_UNFURL_IMAGE_CONCURRENCY: usize = 4;
    const MAX_UNFURL_IMAGE_QUEUE: usize = 128;
    pub(crate) const UNFURL_EMPTY_TTL_SECS: i64 = 120;
    pub(crate) const UNFURL_TRANSIENT_ERR_TTL_SECS: i64 = 15;
    pub(crate) const UNFURL_IMAGE_RETRY_BACKOFF_SECS: i64 = 30;
    pub(crate) const UNFURL_DISABLED_TTL_SECS: i64 = 60;

    pub(crate) enum UnfurlImageFetchOutcome {
        Decoded(String, Option<(u32, u32)>, usize),
        PermanentMiss,
        TransientError,
    }

    fn build_empty_fallback_preview(raw_url: &str) -> LinkPreviewItem {
        let raw_host = crate::link_preview::extract_url_host(raw_url);
        let display_host = raw_host
            .strip_prefix("www.")
            .unwrap_or(&raw_host)
            .to_string();
        LinkPreviewItem {
            url: raw_url.to_string(),
            title: String::new(),
            description: String::new(),
            site_name: String::new(),
            host: display_host,
            provider: crate::link_preview::infer_link_provider(raw_url, "").to_string(),
            image_url: None,
            image_width: None,
            image_height: None,
            image_kind: None,
            avatar_url: None,
        }
    }

    pub fn unfurl_link(store: ClientStore, raw_url: String) {
        if !store.link_previews_enabled.get_untracked() || !store.is_live_connected_untracked() {
            return;
        }
        let now = Utc::now();
        let (sgen, wgen, cgen) = (
            current_session_generation(),
            store.workspace_generation.with(|g| *g),
            store.current_cache_generation(),
        );
        let pending_remote_img = store
            .link_preview_remote_images
            .with(|m| m.get(&raw_url).cloned());
        let pending_remote_av = store
            .link_preview_remote_avatars
            .with(|m| m.get(&raw_url).cloned());
        if let Some(existing) = store.link_previews.get_untracked(&raw_url) {
            if existing.avatar_url.is_none()
                && let Some(remote_av) = pending_remote_av
            {
                let base_url = store.api_base_url.get_untracked();
                spawn_unfurl_avatar_fetch(
                    store,
                    raw_url.clone(),
                    base_url,
                    remote_av,
                    sgen,
                    wgen,
                    cgen,
                );
            }
            if existing.image_url.is_none()
                && let Some(remote_img) = pending_remote_img
            {
                if !store
                    .unfurl_image_backoff
                    .with(|b| b.is_active(&raw_url, now))
                {
                    enqueue_unfurl_image(
                        store,
                        raw_url,
                        remote_img,
                        (*existing).clone(),
                        sgen,
                        wgen,
                        cgen,
                    );
                }
                return;
            }
            if !existing.is_empty_fallback() {
                return;
            }
            if store
                .unfurl_negative_cache
                .with(|c| c.is_active(&raw_url, now))
            {
                return;
            }
        } else if store
            .unfurl_negative_cache
            .with(|c| c.is_active(&raw_url, now))
        {
            return;
        }
        if store.unfurl_inflight.with_untracked(|s| s.contains(&raw_url)) {
            return;
        }
        store.unfurl_inflight.update(|s| {
            s.insert(raw_url.clone());
        });
        if !store
            .unfurl_active_count
            .with(|cnt| (*cnt < MAX_UNFURL_CONCURRENCY).then(|| *cnt += 1).is_some())
        {
            let evicted = store.unfurl_queue.with(|q| {
                let dropped = (q.len() >= crate::state::MAX_UNFURL_QUEUE)
                    .then(|| q.pop_front().map(|(u, _, _, _)| u))
                    .flatten();
                q.push_back((raw_url, sgen, wgen, cgen));
                dropped
            });
            if let Some(old) = evicted {
                store.unfurl_inflight.update(|s| {
                    s.remove(&old);
                });
            }
            return;
        }
        spawn_unfurl_worker(store, raw_url, sgen, wgen, cgen);
    }

    pub(crate) fn unfurl_img_cache_key(remote_path: &str) -> String {
        use sha2::{Digest as _, Sha256};
        let digest = Sha256::digest(remote_path.as_bytes());
        let mut hex = String::with_capacity(66);
        hex.push_str("u_");
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    }

    async fn fetch_and_decode_unfurl_image(
        store: ClientStore,
        base_url: &str,
        remote_path: &str,
        sgen: u64,
        wgen: u64,
        cgen: u64,
    ) -> UnfurlImageFetchOutcome {
        let valid = || {
            current_session_generation() == sgen
                && store.workspace_generation.with(|g| *g) == wgen
                && store.current_cache_generation() == cgen
        };
        if !remote_path.starts_with('/') || remote_path.starts_with("//") {
            return UnfurlImageFetchOutcome::PermanentMiss;
        }
        let cache_key = unfurl_img_cache_key(remote_path);
        let owner_uid = store.current_user_id.get_untracked();
        let norm_origin = crate::state::normalize_api_origin(base_url);
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(uid) = owner_uid
            && !norm_origin.is_empty()
        {
            let engine_data_dir = capture_engine_data_dir();
            let key_c = cache_key.clone();
            let orig_c = norm_origin.clone();
            if let Ok(Some((uri, img_bytes, probed))) = nsh_core::prelude::blocking(move || {
                read_img_media_cache_with_root(
                    engine_data_dir.as_deref(),
                    uid,
                    &orig_c,
                    &key_c,
                    "image/jpeg",
                    true,
                )
            })
            .await
            {
                if !valid() {
                    return UnfurlImageFetchOutcome::TransientError;
                }
                return UnfurlImageFetchOutcome::Decoded(uri, probed, img_bytes);
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(uid) = owner_uid
            && !norm_origin.is_empty()
            && let Some((bytes, cached_mime)) =
                web_media_cache_read(uid, &norm_origin, &cache_key).await
        {
            if !valid() {
                return UnfurlImageFetchOutcome::TransientError;
            }
            if !bytes.is_empty() && bytes.len() <= 2 * 1024 * 1024 {
                let eff_mime = detect_safe_raster_image_mime(&bytes)
                    .or_else(|| {
                        cached_mime
                            .as_deref()
                            .filter(|m| m.starts_with("image/"))
                            .and_then(|_| detect_safe_raster_image_mime(&bytes))
                    });
                if let Some(img_mime) = eff_mime {
                    let img_bytes = bytes.len();
                    let dims = crate::link_preview::probe_image_dimensions(&bytes);
                    let u = match bytes_to_blob_object_url(img_mime, &bytes) {
                        Some(blob) => Some(blob),
                        None => Some(
                            crate::media::bytes_to_data_uri_budgeted_wasm(img_mime, &bytes).await,
                        ),
                    };
                    if let Some(uri) = u {
                        if !valid() {
                            crate::state::revoke_blob_url_if_needed(&uri);
                            return UnfurlImageFetchOutcome::TransientError;
                        }
                        return UnfurlImageFetchOutcome::Decoded(uri, dims, img_bytes);
                    }
                }
            }
        }
        let Some(bearer) = store.access_token.get_untracked() else {
            return UnfurlImageFetchOutcome::TransientError;
        };
        let req_url = resolve_backend_url(base_url, remote_path.to_string());
        let bytes = match fetch_authed_bytes_bounded_with_status(
            base_url,
            req_url.clone(),
            Some(bearer),
            HttpCache::Default,
            2 * 1024 * 1024,
            false,
        )
        .await
        {
            Ok(b) => b,
            Err(401) if valid() && refresh_session_single_flight(store).await.is_ok() => {
                if !valid() {
                    return UnfurlImageFetchOutcome::TransientError;
                }
                let Some(fresh_bearer) = store.access_token.get_untracked() else {
                    return UnfurlImageFetchOutcome::TransientError;
                };
                match fetch_authed_bytes_bounded_with_status(
                    base_url,
                    req_url,
                    Some(fresh_bearer),
                    HttpCache::Default,
                    2 * 1024 * 1024,
                    false,
                )
                .await
                {
                    Ok(b) => b,
                    Err(status) => {
                        return if matches!(status, 400 | 404 | 410 | 413 | 415) {
                            UnfurlImageFetchOutcome::PermanentMiss
                        } else {
                            UnfurlImageFetchOutcome::TransientError
                        };
                    }
                }
            }
            Err(status) => {
                return if matches!(status, 400 | 404 | 410 | 413 | 415) {
                    UnfurlImageFetchOutcome::PermanentMiss
                } else {
                    UnfurlImageFetchOutcome::TransientError
                };
            }
        };
        if !valid() {
            return UnfurlImageFetchOutcome::TransientError;
        }
        if bytes.is_empty() || bytes.len() > 2 * 1024 * 1024 {
            return UnfurlImageFetchOutcome::PermanentMiss;
        }
        let Some(img_mime) = detect_safe_raster_image_mime(&bytes) else {
            return UnfurlImageFetchOutcome::PermanentMiss;
        };
        let img_bytes = bytes.len();
        #[cfg(not(target_arch = "wasm32"))]
        let (uri, probed) = {
            let engine_data_dir = capture_engine_data_dir();
            let key_c = cache_key.clone();
            let orig_c = norm_origin.clone();
            nsh_core::prelude::blocking(move || {
                if let Some(uid) = owner_uid
                    && !orig_c.is_empty()
                {
                    let _ = write_img_media_cache_with_root(
                        engine_data_dir.as_deref(),
                        uid,
                        &orig_c,
                        &key_c,
                        &bytes,
                    );
                }
                let dims = crate::link_preview::probe_image_dimensions(&bytes);
                let data_uri = crate::media::bytes_to_data_uri(img_mime, &bytes);
                (data_uri, dims)
            })
            .await
            .map_or((None, None), |(u, d)| (Some(u), d))
        };
        #[cfg(target_arch = "wasm32")]
        let (uri, probed) = {
            if let Some(uid) = owner_uid
                && !norm_origin.is_empty()
            {
                web_media_cache_write(uid, &norm_origin, &cache_key, img_mime, &bytes).await;
            }
            let dims = crate::link_preview::probe_image_dimensions(&bytes);
            let u = match bytes_to_blob_object_url(img_mime, &bytes) {
                Some(blob) => Some(blob),
                None => Some(
                    crate::media::bytes_to_data_uri_budgeted_wasm(img_mime, &bytes).await,
                ),
            };
            (u, dims)
        };
        let Some(uri) = uri else {
            return UnfurlImageFetchOutcome::PermanentMiss;
        };
        if !valid() {
            crate::state::revoke_blob_url_if_needed(&uri);
            return UnfurlImageFetchOutcome::TransientError;
        }
        UnfurlImageFetchOutcome::Decoded(uri, probed, img_bytes)
    }

    pub(crate) fn apply_unfurl_image_outcome(
        store: ClientStore,
        raw_url: &str,
        base_item: LinkPreviewItem,
        outcome: UnfurlImageFetchOutcome,
        now: chrono::DateTime<Utc>,
    ) {
        match outcome {
            UnfurlImageFetchOutcome::Decoded(uri, probed, img_bytes) => {
                store.link_preview_remote_images.with(|m| {
                    m.remove(raw_url);
                });
                store.unfurl_image_backoff.with(|b| {
                    b.remove(&raw_url.to_string());
                });
                let mut item = store
                    .link_previews
                    .get_untracked(&raw_url.to_string())
                    .map(|arc| (*arc).clone())
                    .unwrap_or(base_item);
                item.image_url = Some(uri);
                if item.image_width.is_none() || item.image_height.is_none() {
                    item.image_width = probed.map(|(w, _)| w);
                    item.image_height = probed.map(|(_, h)| h);
                }
                store.insert_link_preview_with_bytes(item, img_bytes);
            }
            UnfurlImageFetchOutcome::PermanentMiss => {
                store.link_preview_remote_images.with(|m| {
                    m.remove(raw_url);
                });
                store.unfurl_image_backoff.with(|b| {
                    b.remove(&raw_url.to_string());
                });
                if base_item.is_empty_fallback() {
                    store.unfurl_negative_cache.with(|c| {
                        c.insert_ttl(raw_url.to_string(), UNFURL_EMPTY_TTL_SECS, now);
                    });
                }
            }
            UnfurlImageFetchOutcome::TransientError => {
                // Keep `link_preview_remote_images` intact so the thumbnail retries cleanly
                // after the short backoff instead of permanently losing its cover image.
                store.unfurl_image_backoff.with(|b| {
                    b.insert_ttl(raw_url.to_string(), UNFURL_IMAGE_RETRY_BACKOFF_SECS, now);
                });
            }
        }
    }

    fn enqueue_unfurl_image(
        store: ClientStore,
        raw_url: String,
        remote_path: String,
        base_item: LinkPreviewItem,
        sgen: u64,
        wgen: u64,
        cgen: u64,
    ) {
        if !store
            .unfurl_image_inflight
            .with(|set| set.insert(raw_url.clone()))
        {
            return;
        }
        if !store
            .unfurl_image_active_count
            .with(|cnt| (*cnt < MAX_UNFURL_IMAGE_CONCURRENCY).then(|| *cnt += 1).is_some())
        {
            let evicted = store.unfurl_image_queue.with(|q| {
                let dropped = (q.len() >= MAX_UNFURL_IMAGE_QUEUE)
                    .then(|| q.pop_front().map(|(u, _, _, _, _, _)| u))
                    .flatten();
                q.push_back((raw_url, remote_path, base_item, sgen, wgen, cgen));
                dropped
            });
            if let Some(old) = evicted {
                store.unfurl_image_inflight.with(|set| {
                    set.remove(&old);
                });
            }
            return;
        }
        spawn_unfurl_image_worker(store, raw_url, remote_path, base_item, sgen, wgen, cgen);
    }

    fn spawn_unfurl_image_worker(
        store: ClientStore,
        init_url: String,
        init_path: String,
        init_item: LinkPreviewItem,
        init_sgen: u64,
        init_wgen: u64,
        init_cgen: u64,
    ) {
        spawn_app(async move {
            let mut job = Some((init_url, init_path, init_item, init_sgen, init_wgen, init_cgen));
            while let Some((raw_url, remote_path, base_item, sgen, wgen, cgen)) = job {
                let valid = || {
                    current_session_generation() == sgen
                        && store.workspace_generation.with(|g| *g) == wgen
                        && store.current_cache_generation() == cgen
                };
                if !valid() {
                    break;
                }
                let base_url = store.api_base_url.get_untracked();
                let outcome =
                    fetch_and_decode_unfurl_image(store, &base_url, &remote_path, sgen, wgen, cgen)
                        .await;
                if !valid() {
                    if let UnfurlImageFetchOutcome::Decoded(ref stale, _, _) = outcome {
                        crate::state::revoke_blob_url_if_needed(stale);
                    }
                    break;
                }
                apply_unfurl_image_outcome(store, &raw_url, base_item, outcome, Utc::now());
                store.unfurl_image_inflight.with(|set| {
                    set.remove(&raw_url);
                });
                job = store.unfurl_image_queue.with(VecDeque::pop_back);
            }
            if current_session_generation() == init_sgen
                && store.workspace_generation.with(|g| *g) == init_wgen
                && store.current_cache_generation() == init_cgen
            {
                store
                    .unfurl_image_active_count
                    .with(|cnt| *cnt = cnt.saturating_sub(1));
            }
        });
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn apply_unfurl_outcome_for_test(
        store: ClientStore,
        raw_url: &str,
        result: Result<&Value, u16>,
        now: chrono::DateTime<Utc>,
    ) {
        match result {
            Ok(val) => {
                if val.get("disabled").and_then(Value::as_bool) == Some(true) {
                    store
                        .unfurl_negative_cache
                        .with(|c| c.insert_ttl(raw_url.to_string(), UNFURL_DISABLED_TTL_SECS, now));
                    return;
                }
                let p = val.get("preview").unwrap_or(val);
                let gs = |k| p.get(k).and_then(Value::as_str).map(str::trim);
                let title = gs("title").filter(|s| !s.is_empty()).map(str::to_string);
                let desc = gs("description").unwrap_or("").to_string();
                let raw_img = gs("image_path")
                    .or_else(|| gs("image_url"))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if title.is_some() || !desc.is_empty() || raw_img.is_some() {
                    let external_img = raw_img
                        .as_deref()
                        .and_then(|ri| is_safe_raster_data_uri(ri).then(|| ri.to_string()));
                    let backing = external_img.as_ref().map_or(0, String::len);
                    let item = build_unfurl_item(raw_url, p, title, desc, external_img, None);
                    store.unfurl_negative_cache.with(|c| {
                        c.remove(&raw_url.to_string());
                    });
                    store.insert_link_preview_with_bytes(item, backing);
                } else {
                    store.insert_link_preview_with_bytes(build_empty_fallback_preview(raw_url), 0);
                    store
                        .unfurl_negative_cache
                        .with(|c| c.insert_ttl(raw_url.to_string(), UNFURL_EMPTY_TTL_SECS, now));
                }
            }
            Err(status) => {
                if status == 400 {
                    store.insert_link_preview_with_bytes(build_empty_fallback_preview(raw_url), 0);
                    store
                        .unfurl_negative_cache
                        .with(|c| c.insert_ttl(raw_url.to_string(), UNFURL_EMPTY_TTL_SECS, now));
                } else {
                    store.unfurl_negative_cache.with(|c| {
                        c.insert_ttl(raw_url.to_string(), UNFURL_TRANSIENT_ERR_TTL_SECS, now)
                    });
                }
            }
        }
    }

    fn spawn_unfurl_avatar_fetch(
        store: ClientStore,
        raw_url: String,
        base_url: String,
        av_path: String,
        sgen: u64,
        wgen: u64,
        cgen: u64,
    ) {
        if !store
            .unfurl_avatar_inflight
            .with(|set| set.insert(raw_url.clone()))
        {
            return;
        }
        spawn_app(async move {
            let valid_av = || {
                current_session_generation() == sgen
                    && store.workspace_generation.with(|g| *g) == wgen
                    && store.current_cache_generation() == cgen
            };
            let outcome =
                fetch_and_decode_unfurl_image(store, &base_url, &av_path, sgen, wgen, cgen).await;
            if valid_av() {
                store.unfurl_avatar_inflight.with(|set| {
                    set.remove(&raw_url);
                });
            }
            match outcome {
                UnfurlImageFetchOutcome::Decoded(uri, _, av_bytes) => {
                    if !valid_av() {
                        crate::state::revoke_blob_url_if_needed(&uri);
                        return;
                    }
                    store.link_preview_remote_avatars.with(|m| {
                        m.remove(&raw_url);
                    });
                    if let Some(cur) = store.link_previews.get_untracked(&raw_url) {
                        let mut updated = (*cur).clone();
                        updated.avatar_url = Some(uri);
                        store.insert_link_preview_with_bytes(updated, av_bytes);
                    } else {
                        crate::state::revoke_blob_url_if_needed(&uri);
                    }
                }
                UnfurlImageFetchOutcome::PermanentMiss if valid_av() => {
                    store.link_preview_remote_avatars.with(|m| {
                        m.remove(&raw_url);
                    });
                }
                UnfurlImageFetchOutcome::PermanentMiss | UnfurlImageFetchOutcome::TransientError => {}
            }
        });
    }

    async fn unfurl_one_url(store: ClientStore, raw_url: &str, sgen: u64, wgen: u64, cgen: u64) {
        let valid = || {
            current_session_generation() == sgen
                && store.workspace_generation.with(|g| *g) == wgen
                && store.current_cache_generation() == cgen
        };
        if !valid() {
            return;
        }
        let base_url = store.api_base_url.get_untracked();
        let path = format!("/v1/links/unfurl?url={}", url_encode(raw_url));
        match authed_request(store, "GET", &path, None).await {
            Ok(val) if valid() => {
                if val.get("disabled").and_then(Value::as_bool) == Some(true) {
                    store.unfurl_negative_cache.with(|c| {
                        c.insert_ttl(raw_url.to_string(), UNFURL_DISABLED_TTL_SECS, Utc::now());
                    });
                    return;
                }
                let p = val.get("preview").unwrap_or(&val);
                let gs = |k| p.get(k).and_then(Value::as_str).map(str::trim);
                let title = gs("title").filter(|s| !s.is_empty()).map(str::to_string);
                let desc = gs("description").unwrap_or("").to_string();
                let raw_img = gs("image_path")
                    .or_else(|| gs("image_url"))
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let raw_avatar = gs("avatar_path")
                    .filter(|s| s.starts_with('/') && !s.starts_with("//"))
                    .map(str::to_string);
                let img_dims: Option<(u32, u32)> = p
                    .get("image_width")
                    .and_then(Value::as_u64)
                    .zip(p.get("image_height").and_then(Value::as_u64))
                    .and_then(|(w, h)| {
                        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
                        (w > 0 && h > 0).then_some((w, h))
                    });
                let has_text = title.is_some() || !desc.is_empty();
                // Only allow backend-proxied relative image paths (validated raster magic bytes)
                // or strictly allowlisted bounded raster data URIs (L41). Never fetch arbitrary
                // third-party http(s):// URLs or SVG data URIs directly from the client.
                let is_relative_proxy = raw_img
                    .as_deref()
                    .is_some_and(|ri| ri.starts_with('/') && !ri.starts_with("//"));
                let direct_img = raw_img
                    .as_deref()
                    .and_then(|ri| is_safe_raster_data_uri(ri).then(|| ri.to_string()));
                if has_text || is_relative_proxy || direct_img.is_some() {
                    let base_item = build_unfurl_item(
                        raw_url,
                        p,
                        title,
                        desc,
                        direct_img.clone(),
                        img_dims,
                    );
                    let persist_rec = crate::local_cache::PersistedLinkPreviewRecord {
                        url: base_item.url.clone(),
                        host: base_item.host.clone(),
                        provider: base_item.provider.clone(),
                        site_name: base_item.site_name.clone(),
                        title: base_item.title.clone(),
                        description: base_item.description.clone(),
                        remote_image_path: raw_img
                            .clone()
                            .filter(|ri| ri.starts_with('/') && !ri.starts_with("//")),
                        image_kind: base_item.image_kind.clone(),
                        remote_avatar_path: raw_avatar.clone(),
                        cached_at_ts: Utc::now().timestamp(),
                    };
                    store.unfurl_negative_cache.with(|c| {
                        c.remove(&raw_url.to_string());
                    });

                    if has_text || direct_img.is_some() {
                        // Phase 1: Render text metadata immediately (0ms image-CDN stall).
                        let backing = direct_img.as_ref().map_or(0, String::len);
                        store.insert_link_preview_with_bytes(base_item.clone(), backing);
                        crate::local_cache::persist_link_preview_metadata(persist_rec);
                        // Phase 2: Progressively fetch & decode proxied thumbnail in background.
                        if is_relative_proxy
                            && let Some(ri) = raw_img
                        {
                            store.link_preview_remote_images.with(|m| {
                                m.insert(raw_url.to_string(), ri.clone());
                            });
                            enqueue_unfurl_image(
                                store,
                                raw_url.to_string(),
                                ri,
                                base_item.clone(),
                                sgen,
                                wgen,
                                cgen,
                            );
                        }
                        if let Some(av_path) = raw_avatar {
                            store.link_preview_remote_avatars.with(|m| {
                                m.insert(raw_url.to_string(), av_path.clone());
                            });
                            spawn_unfurl_avatar_fetch(
                                store,
                                raw_url.to_string(),
                                base_url.clone(),
                                av_path,
                                sgen,
                                wgen,
                                cgen,
                            );
                        }
                        return;
                    }

                    // Image-only preview (no title & no description, relative proxy path):
                    // keep skeleton until image arrives so we never render an empty card prematurely.
                    if is_relative_proxy
                        && let Some(ri) = raw_img
                    {
                        match fetch_and_decode_unfurl_image(store, &base_url, &ri, sgen, wgen, cgen)
                            .await
                        {
                            UnfurlImageFetchOutcome::Decoded(uri, probed, img_bytes) => {
                                let mut item = base_item;
                                item.image_url = Some(uri);
                                if item.image_width.is_none() || item.image_height.is_none() {
                                    item.image_width = probed.map(|(w, _)| w);
                                    item.image_height = probed.map(|(_, h)| h);
                                }
                                store.insert_link_preview_with_bytes(item, img_bytes);
                                crate::local_cache::persist_link_preview_metadata(persist_rec);
                                return;
                            }
                            UnfurlImageFetchOutcome::TransientError if valid() => {
                                store.link_preview_remote_images.with(|m| {
                                    m.insert(raw_url.to_string(), ri);
                                });
                                store.insert_link_preview_with_bytes(base_item, 0);
                                store.unfurl_image_backoff.with(|b| {
                                    b.insert_ttl(
                                        raw_url.to_string(),
                                        UNFURL_IMAGE_RETRY_BACKOFF_SECS,
                                        Utc::now(),
                                    );
                                });
                                crate::local_cache::persist_link_preview_metadata(persist_rec);
                                return;
                            }
                            UnfurlImageFetchOutcome::TransientError
                            | UnfurlImageFetchOutcome::PermanentMiss => {}
                        }
                    }
                    if !valid() {
                        return;
                    }
                }
                // Confirmed empty metadata (`200 { preview: null }`): store Flutter-parity
                // compact fallback item (hidden on standalone bare URLs, shown on prose + URL)
                // with 2-minute TTL so later retries remain possible.
                store.insert_link_preview_with_bytes(build_empty_fallback_preview(raw_url), 0);
                store.unfurl_negative_cache.with(|c| {
                    c.insert_ttl(raw_url.to_string(), UNFURL_EMPTY_TTL_SECS, Utc::now());
                });
            }
            Ok(_) => {}
            Err(err) if valid() => {
                if err.status == 400 {
                    // Blocked/LAN URL (SSRF boundary): render clean compact fallback on prose+URL
                    // and avoid hammering `/v1/links/unfurl`.
                    store.insert_link_preview_with_bytes(build_empty_fallback_preview(raw_url), 0);
                    store.unfurl_negative_cache.with(|c| {
                        c.insert_ttl(raw_url.to_string(), UNFURL_EMPTY_TTL_SECS, Utc::now());
                    });
                } else {
                    // Transient network/429/5xx error: short backoff only, NEVER permanently blacklist!
                    store.unfurl_negative_cache.with(|c| {
                        c.insert_ttl(
                            raw_url.to_string(),
                            UNFURL_TRANSIENT_ERR_TTL_SECS,
                            Utc::now(),
                        );
                    });
                }
            }
            Err(_) => {}
        }
    }

    fn spawn_unfurl_worker(
        store: ClientStore,
        init_url: String,
        init_sgen: u64,
        init_wgen: u64,
        init_cgen: u64,
    ) {
        spawn_app(async move {
            let mut job = Some((init_url, init_sgen, init_wgen, init_cgen));
            while let Some((raw_url, sgen, wgen, cgen)) = job {
                if current_session_generation() != init_sgen
                    || store.workspace_generation.with(|g| *g) != init_wgen
                    || store.current_cache_generation() != init_cgen
                {
                    break;
                }
                unfurl_one_url(store, &raw_url, sgen, wgen, cgen).await;
                if current_session_generation() != init_sgen
                    || store.workspace_generation.with(|g| *g) != init_wgen
                    || store.current_cache_generation() != init_cgen
                {
                    break;
                }
                store.unfurl_inflight.update(|s| {
                    s.remove(&raw_url);
                });
                // LIFO newest/most-recently-mounted first so newly sent or scrolled-to
                // links unfurl immediately instead of waiting behind 60 older links.
                job = store.unfurl_queue.with(VecDeque::pop_back);
            }
            if current_session_generation() == init_sgen
                && store.workspace_generation.with(|g| *g) == init_wgen
                && store.current_cache_generation() == init_cgen
            {
                store
                    .unfurl_active_count
                    .with(|cnt| *cnt = cnt.saturating_sub(1));
            }
        });
    }

    fn build_unfurl_item(
        raw_url: &str,
        p: &Value,
        title: Option<String>,
        description: String,
        image_url: Option<String>,
        image_dims: Option<(u32, u32)>,
    ) -> LinkPreviewItem {
        let sf = |k| p.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let mut host = sf("host");
        if host.trim().is_empty() {
            let raw_h = crate::link_preview::extract_url_host(raw_url);
            host = raw_h.strip_prefix("www.").unwrap_or(&raw_h).to_string();
        }
        let image_kind = p
            .get("image_kind")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        LinkPreviewItem {
            url: raw_url.to_string(),
            title: title.unwrap_or_default(),
            description,
            site_name: sf("site_name"),
            host,
            provider: sf("provider"),
            image_url,
            image_width: image_dims.map(|(w, _)| w),
            image_height: image_dims.map(|(_, h)| h),
            image_kind,
            avatar_url: None,
        }
    }

    pub(crate) struct LocalUploadMediaPreview {
        pub uri: SharedString,
        pub accounted_len: usize,
        pub variant: MediaVariant,
        pub video_poster: Option<crate::media::VideoPosterResult>,
    }

    async fn local_media_preview_for_upload(
        filename: &str,
        mime: &str,
        bytes: std::sync::Arc<Vec<u8>>,
    ) -> Option<LocalUploadMediaPreview> {
        if crate::attachments::is_raster_image_attachment(filename, mime) {
            return local_image_preview_uri(mime, &bytes).await.map(|(uri, len, variant)| {
                LocalUploadMediaPreview {
                    uri,
                    accounted_len: len,
                    variant,
                    video_poster: None,
                }
            });
        }
        if crate::attachments::is_video_attachment(filename, mime) && !bytes.is_empty() {
            let poster = crate::media::extract_video_poster_from_bytes_async(
                bytes,
                filename.to_string(),
                mime.to_string(),
                crate::media::RETINA_PREVIEW_MAX_DIM,
            )
            .await?;
            let poster_mime = poster.mime;
            let poster_len = poster.bytes.len();
            #[cfg(target_arch = "wasm32")]
            let uri_str = match bytes_to_blob_object_url(poster_mime, &poster.bytes) {
                Some(blob) => blob,
                None => {
                    crate::media::bytes_to_data_uri_budgeted_wasm(poster_mime, &poster.bytes).await
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            let uri_str = {
                let b_cl = poster.bytes.clone();
                nsh_core::prelude::blocking(move || crate::media::bytes_to_data_uri(poster_mime, &b_cl))
                    .await
                    .ok()?
            };
            let accounted = uri_str.len().max(poster_len);
            return Some(LocalUploadMediaPreview {
                uri: SharedString::from(uri_str),
                accounted_len: accounted,
                variant: MediaVariant::Thumbnail,
                video_poster: Some(poster),
            });
        }
        None
    }

    /// Uploads a validated video cover image to `PUT /v1/files/{file_id}/thumbnail` so
    /// all workspace recipients receive the WebP poster + ThumbHash + dimensions from server.
    pub(crate) async fn upload_video_thumbnail_to_server(
        store: ClientStore,
        file_id: Uuid,
        mut poster_bytes: Vec<u8>,
        poster_mime: &str,
    ) -> Option<UploadFileThumbnailResponse> {
        if poster_bytes.is_empty()
            || poster_bytes.len() > 4 * 1024 * 1024
            || !store.is_live_connected_untracked()
        {
            return None;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let url = resolve_backend_url(&base_url, format!("/v1/files/{file_id}/thumbnail"));
        if !is_same_api_origin(&base_url, &url) {
            return None;
        }
        let mut active_tok = store.access_token.get_untracked()?;
        let mut attempt = 0u8;
        loop {
            let headers = vec![
                ("Content-Type".into(), poster_mime.to_string()),
                ("Authorization".into(), format!("Bearer {active_tok}")),
            ];
            let body_bytes = if attempt == 0 {
                poster_bytes.clone()
            } else {
                std::mem::take(&mut poster_bytes)
            };
            let resp = fetch(HttpRequest {
                method: "PUT".into(),
                url: url.clone(),
                headers,
                body: HttpBody::Bytes(body_bytes),
                follow_redirects: false,
                cache: HttpCache::NoStore,
            })
            .await
            .ok()?;
            if resp.status() == 401 && attempt == 0 && current_session_generation() == sgen {
                attempt = 1;
                active_tok =
                    resolve_401_token(store, sgen, &expected_origin, &Some(active_tok)).await?;
                continue;
            }
            if !(200..300).contains(&resp.status()) {
                return None;
            }
            return serde_json::from_slice::<UploadFileThumbnailResponse>(&resp.body).ok();
        }
    }

    async fn local_image_preview_uri(mime: &str, bytes: &[u8]) -> Option<(SharedString, usize, MediaVariant)> {
        if !crate::attachments::is_raster_image_attachment("", mime) || bytes.is_empty() {
            return None;
        }
        // F-e882f04236: Verify actual raster magic bytes BEFORE constructing any local `blob:`
        // or `data:` preview URI, never trusting caller-supplied MIME metadata.
        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(bytes)?;
        #[cfg(target_arch = "wasm32")]
        {
            (bytes.len() <= 16 * 1024 * 1024)
                .then(|| {
                    bytes_to_blob_object_url(safe_mime, bytes)
                        .map(|u| (SharedString::from(u), bytes.len(), MediaVariant::Original))
                })
                .flatten()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if bytes.len() > 32 * 1024 * 1024 {
                return None;
            }
            let is_passthrough = bytes.len() <= 1_536 * 1024;
            let variant = if is_passthrough {
                MediaVariant::Original
            } else {
                MediaVariant::Thumbnail
            };
            let (b, m) = (bytes.to_vec(), safe_mime.to_string());
            nsh_core::prelude::blocking(move || {
                crate::media::make_thumbnail_data_uri(&m, &b, crate::media::RETINA_PREVIEW_MAX_DIM)
            })
            .await
            .ok()
            .flatten()
            .map(|u| {
                let len = u.len();
                (SharedString::from(u), len, variant)
            })
        }
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct AttachmentUploadTarget {
        pub session_gen: u64,
        pub user_id: Uuid,
        pub workspace_id: Uuid,
        pub channel_id: Uuid,
        pub scope: crate::state::ComposerScope,
        pub thread_root_id: Option<Uuid>,
    }
    impl AttachmentUploadTarget {
        pub fn capture(store: ClientStore) -> Option<Self> {
            Self::capture_for_scope(store, crate::state::ComposerScope::Main)
        }
        pub fn capture_for_scope(store: ClientStore, scope: crate::state::ComposerScope) -> Option<Self> {
            if !store.is_live_connected_untracked() {
                return None;
            }
            let user_id = store.current_user_id.get_untracked()?;
            let workspace_id = store.active_workspace_id.get_untracked();
            let thread_root_id = match scope {
                crate::state::ComposerScope::Main => None,
                crate::state::ComposerScope::Thread => Some(store.active_thread_root_id.get_untracked()?),
            };
            let channel_id = match thread_root_id {
                Some(rid) => store
                    .messages
                    .with_untracked(|all| all.iter().find(|m| m.id == rid).map(|m| m.channel_id))
                    .or_else(|| {
                        store
                            .threads_list
                            .with_untracked(|tl| tl.iter().find(|m| m.id == rid).map(|m| m.channel_id))
                    })
                    .or_else(|| {
                        store
                            .thread_attachment_drafts
                            .with_untracked(|m| m.get(&rid).map(|d| d.channel_id))
                    })
                    .unwrap_or_else(|| store.active_channel_id.get_untracked()),
                None => store.active_channel_id.get_untracked(),
            };
            if workspace_id.is_nil() || (scope == crate::state::ComposerScope::Main && channel_id.is_nil()) {
                return None;
            }
            Some(Self {
                session_gen: current_session_generation(),
                user_id,
                workspace_id,
                channel_id,
                scope,
                thread_root_id,
            })
        }
        pub fn matches_store(self, store: ClientStore) -> bool {
            if !self.matches_workspace_session(store) {
                return false;
            }
            match self.scope {
                crate::state::ComposerScope::Main => store.active_channel_id.get_untracked() == self.channel_id,
                crate::state::ComposerScope::Thread => store.active_thread_root_id.get_untracked() == self.thread_root_id,
            }
        }
        /// Returns `true` while the upload still belongs to the active user/session/workspace
        /// and its target channel has not been purged, allowing in-flight uploads to continue
        /// smoothly in the background when the user switches channels or threads.
        pub fn matches_workspace_session(self, store: ClientStore) -> bool {
            store.is_live_connected_untracked()
                && current_session_generation() == self.session_gen
                && store.current_user_id.get_untracked() == Some(self.user_id)
                && store.active_workspace_id.get_untracked() == self.workspace_id
                && !store.is_channel_currently_purged(self.channel_id)
        }
    }

    /// Maps upload lifecycle phase + real transferred bytes into a monotonic 0..=96% value
    /// (`0%` queued, `4%` local hash/prepare, `5%..=92%` real wire stream, `96%` server finalize).
    pub(crate) fn compute_upload_progress_pct(
        phase: crate::state::ComposerUploadPhase,
        uploaded_bytes: u64,
        total_bytes: u64,
    ) -> Option<u8> {
        use crate::state::ComposerUploadPhase as Phase;
        match phase {
            Phase::Queued => Some(0),
            Phase::Preparing => Some(4),
            Phase::Uploading => {
                if total_bytes == 0 {
                    Some(5)
                } else {
                    let clamped = uploaded_bytes.min(total_bytes);
                    let wire = ((clamped as u128 * 87) / total_bytes as u128) as u8;
                    Some(5u8.saturating_add(wire).min(92))
                }
            }
            Phase::Finalizing => Some(96),
            Phase::Failed => None,
        }
    }

    #[cfg(target_arch = "wasm32")]
    enum WebActiveUploadHandle {
        Xhr(web_sys::XmlHttpRequest),
        FetchAbort(web_sys::AbortController),
    }

    #[cfg(target_arch = "wasm32")]
    impl WebActiveUploadHandle {
        fn abort(&self) {
            match self {
                Self::Xhr(xhr) => {
                    let _ = xhr.abort();
                }
                Self::FetchAbort(ctrl) => {
                    ctrl.abort();
                }
            }
        }
        fn same_xhr(&self, other: &web_sys::XmlHttpRequest) -> bool {
            matches!(self, Self::Xhr(cur) if cur == other)
        }
        fn same_abort(&self, other: &web_sys::AbortController) -> bool {
            matches!(self, Self::FetchAbort(cur) if cur == other)
        }
    }

    #[cfg(target_arch = "wasm32")]
    thread_local! {
        static WEB_ACTIVE_UPLOAD_XHRS: std::cell::RefCell<HashMap<Uuid, WebActiveUploadHandle>> =
            std::cell::RefCell::new(HashMap::new());
    }

    pub(crate) fn abort_web_upload_if_active(upload_id: Uuid) {
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(handle) = WEB_ACTIVE_UPLOAD_XHRS.with(|m| m.borrow_mut().remove(&upload_id)) {
                handle.abort();
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = upload_id;
    }

    pub(crate) fn clear_web_upload_handle(upload_id: Uuid) {
        #[cfg(target_arch = "wasm32")]
        {
            WEB_ACTIVE_UPLOAD_XHRS.with(|m| {
                m.borrow_mut().remove(&upload_id);
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = upload_id;
    }

    pub(crate) fn abort_all_web_uploads() {
        #[cfg(target_arch = "wasm32")]
        {
            let handles: Vec<_> = WEB_ACTIVE_UPLOAD_XHRS
                .with(|m| m.borrow_mut().drain().map(|(_, h)| h).collect());
            for handle in handles {
                handle.abort();
            }
        }
    }
    struct UploadCompletedMeta {
        file_id: Uuid,
        thumbhash: Option<String>,
        dims: Option<(i32, i32)>,
        instant_reused: bool,
        has_thumbnail: bool,
        checksum: String,
    }
    enum UploadStepOutcome {
        Completed(UploadCompletedMeta),
        AbortedStale,
        Failed(ApiClientError),
    }

    pub fn format_upload_limit_label(bytes: u64) -> String {
        const GB: u64 = 1024 * 1024 * 1024;
        const MB: u64 = 1024 * 1024;
        if bytes >= GB && bytes.is_multiple_of(GB) {
            format!("{}\u{00A0}GB", bytes / GB)
        } else {
            let mb = ((bytes as f64 / MB as f64).round() as u64).clamp(1, 100_000);
            format!("{mb}\u{00A0}MB")
        }
    }

    #[derive(Debug, Clone)]
    pub enum PendingUploadCandidate {
        Valid { name: String, mime: String, bytes: Vec<u8> },
        Empty { name: String },
        TooLarge { name: String, size_bytes: Option<u64>, limit_bytes: u64 },
        StorageQuotaExceeded { name: String, size_bytes: Option<u64> },
        DirectoryUnsupported { name: String },
    }

    pub(crate) const MAX_ORPHAN_DELETE_ATTEMPTS: u32 = 4;

    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum OrphanDeleteDisposition {
        Removed,
        RetryAfterMs(u64),
        FailedTerminal,
    }

    pub(crate) fn classify_orphan_delete_result(
        res: Result<(), &ApiClientError>,
        attempts: u32,
        max_attempts: u32,
    ) -> OrphanDeleteDisposition {
        match res {
            Ok(()) => OrphanDeleteDisposition::Removed,
            Err(e) if matches!(e.status, 403 | 404 | 409) => OrphanDeleteDisposition::Removed,
            Err(e) if e.is_retryable() && attempts < max_attempts => {
                let delay_ms = match attempts {
                    0 | 1 => 500,
                    2 => 1_500,
                    _ => 4_000,
                };
                OrphanDeleteDisposition::RetryAfterMs(delay_ms)
            }
            Err(_) => OrphanDeleteDisposition::FailedTerminal,
        }
    }

    pub(crate) fn schedule_orphan_file_delete(store: ClientStore, file_id: Uuid, session_gen: u64) {
        use crate::state::{OrphanFileDeleteRecord, OrphanFileDeleteStatus};
        if current_session_generation() != session_gen {
            return;
        }
        let offline = !store.is_live_connected_untracked();
        let should_enqueue = store.orphan_file_deletes.with(|map| {
            if let Some(rec) = map.get_mut(&file_id) {
                if rec.status == OrphanFileDeleteStatus::Failed {
                    rec.session_gen = session_gen;
                    rec.attempts = 0;
                    rec.status = if offline {
                        OrphanFileDeleteStatus::Failed
                    } else {
                        OrphanFileDeleteStatus::Pending
                    };
                    rec.last_error = offline.then(|| "offline".to_string());
                    !offline
                } else {
                    false
                }
            } else {
                map.insert(
                    file_id,
                    OrphanFileDeleteRecord {
                        file_id,
                        session_gen,
                        attempts: 0,
                        status: if offline {
                            OrphanFileDeleteStatus::Failed
                        } else {
                            OrphanFileDeleteStatus::Pending
                        },
                        last_error: offline.then(|| "offline".to_string()),
                    },
                );
                !offline
            }
        });
        if should_enqueue {
            store.orphan_file_delete_queue.with(|q| {
                if !q.contains(&file_id) {
                    q.push_back(file_id);
                }
            });
            drain_orphan_file_deletes(store);
        }
    }

    pub(crate) fn retry_failed_orphan_file_deletes(store: ClientStore) {
        use crate::state::OrphanFileDeleteStatus;
        if !store.is_live_connected_untracked() {
            return;
        }
        let cur_sgen = current_session_generation();
        let mut to_retry = Vec::new();
        store.orphan_file_deletes.with(|map| {
            map.retain(|_, rec| rec.session_gen == cur_sgen);
            for (fid, rec) in map.iter_mut() {
                if rec.status == OrphanFileDeleteStatus::Failed {
                    rec.attempts = 0;
                    rec.status = OrphanFileDeleteStatus::Pending;
                    to_retry.push(*fid);
                }
            }
        });
        if to_retry.is_empty() {
            return;
        }
        store.orphan_file_delete_queue.with(|q| {
            for fid in to_retry {
                if !q.contains(&fid) {
                    q.push_back(fid);
                }
            }
        });
        drain_orphan_file_deletes(store);
    }

    fn drain_orphan_file_deletes(store: ClientStore) {
        use crate::state::OrphanFileDeleteStatus;
        let claimed = store.orphan_file_delete_draining.with(|flag| {
            if *flag {
                false
            } else {
                *flag = true;
                true
            }
        });
        if !claimed {
            return;
        }
        spawn_app(async move {
            loop {
                let next_fid = store.orphan_file_delete_queue.with(|q| q.pop_front());
                let Some(file_id) = next_fid else {
                    store.orphan_file_delete_draining.replace(false);
                    let more = store.orphan_file_delete_queue.with(|q| !q.is_empty());
                    if more
                        && store.orphan_file_delete_draining.with(|flag| {
                            if *flag { false } else { *flag = true; true }
                        })
                    {
                        continue;
                    }
                    break;
                };
                let rec_opt = store.orphan_file_deletes.with(|map| map.get(&file_id).cloned());
                let Some(rec) = rec_opt else { continue };
                if current_session_generation() != rec.session_gen {
                    store.orphan_file_deletes.with(|map| { map.remove(&file_id); });
                    continue;
                }
                if !store.is_live_connected_untracked() {
                    store.orphan_file_deletes.with(|map| {
                        if let Some(slot) = map.get_mut(&file_id) {
                            slot.status = OrphanFileDeleteStatus::Failed;
                            slot.last_error = Some("offline".to_string());
                        }
                    });
                    continue;
                }
                let attempt_num = rec.attempts.saturating_add(1);
                store.orphan_file_deletes.with(|map| {
                    if let Some(slot) = map.get_mut(&file_id) {
                        slot.attempts = attempt_num;
                    }
                });
                let res = authed_request(store, "DELETE", &format!("/v1/files/{file_id}"), None).await;
                if current_session_generation() != rec.session_gen {
                    store.orphan_file_deletes.with(|map| { map.remove(&file_id); });
                    continue;
                }
                let disp = classify_orphan_delete_result(
                    res.as_ref().map(|_| ()),
                    attempt_num,
                    MAX_ORPHAN_DELETE_ATTEMPTS,
                );
                let err_summary = res.as_ref().err().map(ToString::to_string);
                match disp {
                    OrphanDeleteDisposition::Removed => {
                        store.orphan_file_deletes.with(|map| { map.remove(&file_id); });
                    }
                    OrphanDeleteDisposition::RetryAfterMs(delay_ms) => {
                        store.orphan_file_deletes.with(|map| {
                            if let Some(slot) = map.get_mut(&file_id) {
                                slot.status = OrphanFileDeleteStatus::Retrying;
                                slot.last_error = err_summary;
                            }
                        });
                        let sgen = rec.session_gen;
                        spawn_app(async move {
                            timer(Duration::from_millis(delay_ms)).await;
                            if current_session_generation() != sgen {
                                return;
                            }
                            let still_retrying = store.orphan_file_deletes.with(|map| {
                                map.get(&file_id)
                                    .is_some_and(|r| r.session_gen == sgen && r.status == OrphanFileDeleteStatus::Retrying)
                            });
                            if still_retrying {
                                store.orphan_file_delete_queue.with(|q| {
                                    if !q.contains(&file_id) {
                                        q.push_back(file_id);
                                    }
                                });
                                drain_orphan_file_deletes(store);
                            }
                        });
                    }
                    OrphanDeleteDisposition::FailedTerminal => {
                        store.orphan_file_deletes.with(|map| {
                            if let Some(slot) = map.get_mut(&file_id) {
                                slot.status = OrphanFileDeleteStatus::Failed;
                                slot.last_error = err_summary;
                            }
                        });
                    }
                }
            }
        });
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum DirectUploadOriginStatus {
        Unknown,
        Verified,
        Failed(chrono::DateTime<Utc>),
    }

    const DIRECT_UPLOAD_FAILURE_TTL_SECS: i64 = 600;
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    const WASM_DIRECT_PROBE_MAX_BYTES: usize = 32 * 1024 * 1024;

    thread_local! {
        static DIRECT_UPLOAD_ORIGIN_CACHE: RefCell<HashMap<(String, String, u16), DirectUploadOriginStatus>> =
            RefCell::new(HashMap::new());
    }

    pub(crate) fn direct_upload_origin_key(url: &str) -> Option<(String, String, u16)> {
        parse_scheme_host_port(url)
    }

    pub(crate) fn direct_upload_origin_status(
        url: &str,
        now: chrono::DateTime<Utc>,
    ) -> DirectUploadOriginStatus {
        let Some(key) = direct_upload_origin_key(url) else {
            return DirectUploadOriginStatus::Unknown;
        };
        DIRECT_UPLOAD_ORIGIN_CACHE.with(|cache| match cache.borrow().get(&key).copied() {
            Some(DirectUploadOriginStatus::Failed(at))
                if (now - at).num_seconds() >= DIRECT_UPLOAD_FAILURE_TTL_SECS =>
            {
                DirectUploadOriginStatus::Unknown
            }
            Some(st) => st,
            None => DirectUploadOriginStatus::Unknown,
        })
    }

    fn note_direct_upload_origin(url: &str, status: DirectUploadOriginStatus) {
        if let Some(key) = direct_upload_origin_key(url) {
            DIRECT_UPLOAD_ORIGIN_CACHE.with(|cache| {
                cache.borrow_mut().insert(key, status);
            });
        }
    }

    /// Decides whether to attempt direct-to-object-storage PUT for a presigned upload.
    ///
    /// - On `wasm32`, cross-origin S3/R2/COS PUT triggers a CORS preflight for custom
    ///   `x-amz-checksum-sha256` headers. If a bucket has not configured CORS (default on
    ///   self-hosted R2/COS/MinIO), probing a small/medium file (`<= 32 MiB`) seamlessly falls
    ///   back to `/v1/files/{id}/content` and caches `Failed` for the session; large `> 32 MiB`
    ///   files on unverified cross-origin buckets skip straight to same-origin fallback to avoid
    ///   duplicating huge buffers in WASM linear memory.
    /// - On native platforms (`ureq` streaming from `Arc<Vec<u8>>`), zero-copy fallback works
    ///   for any file size up to 500 MiB, so direct PUT is attempted unless recently marked
    ///   `Failed` for that storage origin.
    pub(crate) fn should_attempt_direct_upload(
        is_wasm: bool,
        is_same_origin: bool,
        status: DirectUploadOriginStatus,
        byte_len: usize,
    ) -> bool {
        if matches!(status, DirectUploadOriginStatus::Failed(_)) {
            return false;
        }
        if !is_wasm || is_same_origin {
            return true;
        }
        match status {
            DirectUploadOriginStatus::Verified => true,
            DirectUploadOriginStatus::Unknown => byte_len <= WASM_DIRECT_PROBE_MAX_BYTES,
            DirectUploadOriginStatus::Failed(_) => false,
        }
    }

    pub(crate) fn should_fallback_after_direct_complete_error(err: &ApiClientError) -> bool {
        err.status == 0
            || err.status >= 500
            || matches!(
                err.code.as_str(),
                "upload_incomplete" | "invalid_upload_metadata" | "network_error"
            )
    }

    pub(crate) fn parse_upload_error_response(status: u16, body_text: &str) -> ApiClientError {
        let parsed = serde_json::from_str::<Value>(body_text).ok();
        let default_code = match status {
            401 => "unauthorized",
            403 => "forbidden",
            404 => "not_found",
            409 => "conflict",
            413 => "file_too_large",
            429 => "rate_limited",
            503 => "upload_spool_full",
            _ => "upload_incomplete",
        };
        let code = parsed
            .as_ref()
            .and_then(|v| v.get("code").or_else(|| v.get("error")).and_then(Value::as_str))
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(default_code)
            .to_string();
        let message = parsed
            .as_ref()
            .and_then(|v| v.get("message").and_then(Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| {
                if parsed.is_some() {
                    String::new()
                } else {
                    body_text.trim().chars().take(240).collect()
                }
            });
        ApiClientError { status, code, message }
    }

    #[cfg(not(target_arch = "wasm32"))]
    struct ArcUploadReader {
        data: std::sync::Arc<Vec<u8>>,
        pos: usize,
        expected_sgen: u64,
        bytes_sent: std::sync::Arc<std::sync::atomic::AtomicU64>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl std::io::Read for ArcUploadReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            use std::sync::atomic::Ordering;
            if self.cancelled.load(Ordering::Relaxed) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "upload_cancelled",
                ));
            }
            if current_session_generation() != self.expected_sgen {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "session_changed",
                ));
            }
            if self.pos >= self.data.len() {
                return Ok(0);
            }
            let remaining = self.data.len() - self.pos;
            let n = remaining.min(buf.len()).min(64 * 1024);
            buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            self.bytes_sent.store(self.pos as u64, Ordering::Relaxed);
            Ok(n)
        }
    }

    /// Streams a PUT upload directly from native Rust memory (`Arc<Vec<u8>>`) in 64 KiB chunks
    /// via `ureq`, eliminating Android Java-heap OOM on large videos, macOS/iOS 60s `NSURLSession`
    /// request timeouts, and duplicate memory copies when falling back from direct object storage
    /// to `/v1/files/{id}/content`.
    #[cfg(all(not(target_arch = "wasm32"), test))]
    pub(crate) fn upload_bytes_streaming_native(
        url: &str,
        headers: &[(String, String)],
        data: std::sync::Arc<Vec<u8>>,
        allow_redirects: bool,
        base_url: &str,
        expected_sgen: u64,
    ) -> Result<(u16, String), ApiClientError> {
        upload_bytes_streaming_native_with_progress(
            url,
            headers,
            data,
            allow_redirects,
            base_url,
            expected_sgen,
            std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn upload_bytes_streaming_native_with_progress(
        url: &str,
        headers: &[(String, String)],
        data: std::sync::Arc<Vec<u8>>,
        allow_redirects: bool,
        base_url: &str,
        expected_sgen: u64,
        bytes_sent: std::sync::Arc<std::sync::atomic::AtomicU64>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(u16, String), ApiClientError> {
        use std::sync::atomic::Ordering;
        let total_len = data.len() as u64;
        // Backend `/content` spools and forwards to S3 before replying 200; scale response wait
        // proportionally with payload size so large 100-500 MB videos never time out prematurely.
        let recv_wait_secs = 120u64.saturating_add(total_len / (128 * 1024)).clamp(120, 1800);
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .timeout_resolve(Some(Duration::from_secs(15)))
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_send_request(Some(Duration::from_secs(20)))
            .timeout_per_write(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(recv_wait_secs)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();

        let mut cur_url = url.to_string();
        for _ in 0..=5 {
            if cancelled.load(Ordering::Relaxed) {
                return Err(ApiClientError {
                    status: 0,
                    code: "upload_cancelled".into(),
                    message: String::new(),
                });
            }
            if current_session_generation() != expected_sgen {
                return Err(ApiClientError {
                    status: 0,
                    code: "session_changed".into(),
                    message: String::new(),
                });
            }
            bytes_sent.store(0, Ordering::Relaxed);
            let mut req = agent.put(&cur_url);
            let mut has_cl = false;
            for (k, v) in headers {
                if k.eq_ignore_ascii_case("content-length") {
                    has_cl = true;
                }
                req = req.header(k.as_str(), v.as_str());
            }
            if !has_cl {
                req = req.header("Content-Length", &total_len.to_string());
            }
            let reader = ArcUploadReader {
                data: data.clone(),
                pos: 0,
                expected_sgen,
                bytes_sent: std::sync::Arc::clone(&bytes_sent),
                cancelled: std::sync::Arc::clone(&cancelled),
            };
            let mut r = req
                .send(ureq::SendBody::from_owned_reader(reader))
                .map_err(|e| ApiClientError {
                    status: 0,
                    code: if cancelled.load(Ordering::Relaxed) {
                        "upload_cancelled".into()
                    } else if current_session_generation() != expected_sgen {
                        "session_changed".into()
                    } else {
                        "network_error".into()
                    },
                    message: e.to_string(),
                })?;
            let st = r.status().as_u16();
            if allow_redirects && matches!(st, 301 | 302 | 303 | 307 | 308) {
                let Some(loc) = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                else {
                    let txt = r.body_mut().read_to_string().unwrap_or_default();
                    return Ok((st, txt));
                };
                if !is_allowed_external_url(&loc, base_url) {
                    return Err(ApiClientError {
                        status: 0,
                        code: "untrusted_redirect".into(),
                        message: String::new(),
                    });
                }
                cur_url = loc;
                continue;
            }
            let txt = r.body_mut().read_to_string().unwrap_or_default();
            return Ok((st, txt));
        }
        Err(ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "too many upload redirects".into(),
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    async fn run_native_upload_with_progress(
        url: String,
        headers: Vec<(String, String)>,
        data: std::sync::Arc<Vec<u8>>,
        allow_redirects: bool,
        base_url: String,
        expected_sgen: u64,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
        on_progress: std::rc::Rc<dyn Fn(u64, u64)>,
    ) -> Result<(u16, String), ApiClientError> {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicU64, Ordering},
        };
        let total = data.len() as u64;
        let bytes_sent = Arc::new(AtomicU64::new(0));
        let done = Arc::new(AtomicBool::new(false));
        let poll_bytes = Arc::clone(&bytes_sent);
        let poll_done = Arc::clone(&done);
        let poll_cancelled = Arc::clone(&cancelled);
        let poll_cb = std::rc::Rc::clone(&on_progress);
        spawn_app(async move {
            let mut last_sent = 0u64;
            while !poll_done.load(Ordering::Acquire) && !poll_cancelled.load(Ordering::Relaxed) {
                timer(Duration::from_millis(80)).await;
                if poll_done.load(Ordering::Acquire) || poll_cancelled.load(Ordering::Relaxed) {
                    break;
                }
                let sent = poll_bytes.load(Ordering::Relaxed).min(total);
                if sent != last_sent {
                    last_sent = sent;
                    poll_cb(sent, total);
                }
            }
        });
        let worker_bytes = Arc::clone(&bytes_sent);
        let worker_cancelled = Arc::clone(&cancelled);
        let res = nsh_core::prelude::blocking(move || {
            upload_bytes_streaming_native_with_progress(
                &url,
                &headers,
                data,
                allow_redirects,
                &base_url,
                expected_sgen,
                worker_bytes,
                worker_cancelled,
            )
        })
        .await
        .unwrap_or_else(|_| {
            Err(ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: String::new(),
            })
        });
        done.store(true, Ordering::Release);
        if res.is_ok() && !cancelled.load(Ordering::Relaxed) {
            let final_sent = bytes_sent.load(Ordering::Relaxed).min(total);
            if final_sent > 0 {
                on_progress(final_sent, total);
            }
        }
        res
    }

    #[cfg(target_arch = "wasm32")]
    async fn build_upload_blob_web(
        mime: &str,
        bytes: &[u8],
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<web_sys::Blob, ApiClientError> {
        use std::sync::atomic::Ordering;
        // Copy into Blob in <= 2 MiB cooperative chunks (respecting <= 4ms frame budget on wasm32)
        // instead of duplicating the entire buffer in WASM linear memory or stalling the UI thread.
        let parts = js_sys::Array::new();
        let perf_blob = web_sys::window().and_then(|w| w.performance());
        let mut t_slice = perf_blob.as_ref().map_or(0.0, |p| p.now());
        for chunk in bytes.chunks(2 * 1024 * 1024) {
            if cancelled.load(Ordering::Relaxed) {
                return Err(ApiClientError {
                    status: 0,
                    code: "upload_cancelled".into(),
                    message: String::new(),
                });
            }
            let arr = js_sys::Uint8Array::from(chunk);
            parts.push(&arr);
            if let Some(ref p) = perf_blob
                && p.now() - t_slice >= 3.5
            {
                nsh_core::prelude::next_frame().await;
                if cancelled.load(Ordering::Relaxed) {
                    return Err(ApiClientError {
                        status: 0,
                        code: "upload_cancelled".into(),
                        message: String::new(),
                    });
                }
                t_slice = p.now();
            }
        }
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type(mime);
        web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag).map_err(|_| {
            ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: "blob_create_failed".into(),
            }
        })
    }

    #[cfg(target_arch = "wasm32")]
    async fn upload_bytes_fetch_direct_web(
        url: &str,
        headers: &[(String, String)],
        mime: &str,
        bytes: &[u8],
        upload_id: Option<Uuid>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<u16, ApiClientError> {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::sync::atomic::Ordering;
        use wasm_bindgen::JsCast as _;

        if cancelled.load(Ordering::Relaxed) {
            return Err(ApiClientError {
                status: 0,
                code: "upload_cancelled".into(),
                message: String::new(),
            });
        }
        let total_bytes = bytes.len() as u64;
        let blob = build_upload_blob_web(mime, bytes, &cancelled).await?;
        let win = web_sys::window().ok_or_else(|| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "window_unavailable".into(),
        })?;
        let abort_ctrl = web_sys::AbortController::new().map_err(|_| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "abort_controller_unavailable".into(),
        })?;
        let init = web_sys::RequestInit::new();
        init.set_method("PUT");
        init.set_redirect(web_sys::RequestRedirect::Manual);
        init.set_cache(web_sys::RequestCache::NoStore);
        init.set_signal(Some(&abort_ctrl.signal()));
        let js_headers = web_sys::Headers::new().map_err(|_| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "headers_unavailable".into(),
        })?;
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("host") {
                continue;
            }
            let _ = js_headers.append(k, v);
        }
        init.set_headers(&js_headers);
        init.set_body(&blob.into());

        let done = Rc::new(Cell::new(false));
        let timed_out = Rc::new(Cell::new(false));
        struct FetchUploadCleanup {
            ctrl: web_sys::AbortController,
            done: Rc<Cell<bool>>,
            upload_id: Option<Uuid>,
        }
        impl Drop for FetchUploadCleanup {
            fn drop(&mut self) {
                if !self.done.get() {
                    self.done.set(true);
                    self.ctrl.abort();
                }
                if let Some(uid) = self.upload_id {
                    WEB_ACTIVE_UPLOAD_XHRS.with(|m| {
                        let mut map = m.borrow_mut();
                        if map.get(&uid).is_some_and(|cur| cur.same_abort(&self.ctrl)) {
                            map.remove(&uid);
                        }
                    });
                }
            }
        }
        if let Some(uid) = upload_id {
            WEB_ACTIVE_UPLOAD_XHRS.with(|m| {
                m.borrow_mut()
                    .insert(uid, WebActiveUploadHandle::FetchAbort(abort_ctrl.clone()));
            });
        }
        let _cleanup = FetchUploadCleanup {
            ctrl: abort_ctrl.clone(),
            done: Rc::clone(&done),
            upload_id,
        };
        let timeout_secs = 120u64
            .saturating_add(total_bytes / (128 * 1024))
            .clamp(120, 1800);
        {
            let ctrl_t = abort_ctrl.clone();
            let done_t = Rc::clone(&done);
            let timed_out_t = Rc::clone(&timed_out);
            spawn_app(async move {
                timer(Duration::from_secs(timeout_secs)).await;
                if !done_t.get() {
                    timed_out_t.set(true);
                    ctrl_t.abort();
                }
            });
        }
        let res = crate::media::await_js_promise(win.fetch_with_str_and_init(url, &init)).await;
        done.set(true);
        match res {
            Ok(resp_val) => {
                let resp: web_sys::Response = resp_val.dyn_into().map_err(|_| ApiClientError {
                    status: 0,
                    code: "network_error".into(),
                    message: "invalid_fetch_response".into(),
                })?;
                Ok(resp.status())
            }
            Err(e) => {
                if timed_out.get() {
                    Err(ApiClientError {
                        status: 0,
                        code: "upload_timeout".into(),
                        message: "fetch_timeout".into(),
                    })
                } else if cancelled.load(Ordering::Relaxed) || abort_ctrl.signal().aborted() {
                    Err(ApiClientError {
                        status: 0,
                        code: "upload_cancelled".into(),
                        message: String::new(),
                    })
                } else {
                    Err(ApiClientError {
                        status: 0,
                        code: "network_error".into(),
                        message: format!("{e:?}"),
                    })
                }
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    async fn upload_bytes_xhr_web(
        url: &str,
        headers: &[(String, String)],
        mime: &str,
        bytes: &[u8],
        upload_id: Option<Uuid>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
        on_progress: std::rc::Rc<dyn Fn(u64, u64)>,
    ) -> Result<(u16, String), ApiClientError> {
        use std::cell::RefCell;
        use std::future::Future;
        use std::pin::Pin;
        use std::rc::Rc;
        use std::sync::atomic::Ordering;
        use std::task::{Context, Poll, Waker};
        use wasm_bindgen::JsCast;
        use wasm_bindgen::closure::Closure;

        if cancelled.load(Ordering::Relaxed) {
            return Err(ApiClientError {
                status: 0,
                code: "upload_cancelled".into(),
                message: String::new(),
            });
        }

        let total_bytes = bytes.len() as u64;
        let xhr = web_sys::XmlHttpRequest::new().map_err(|_| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "xhr_init_failed".into(),
        })?;
        xhr.open_with_async("PUT", url, true).map_err(|_| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: "xhr_open_failed".into(),
        })?;
        // Scale timeout with file size (matching native 120s..1800s) so large videos do not abort prematurely.
        let timeout_secs = 120u64.saturating_add(total_bytes / (128 * 1024)).clamp(120, 1800);
        xhr.set_timeout((timeout_secs * 1000) as u32);
        for (k, v) in headers {
            if k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("host") {
                continue;
            }
            let _ = xhr.set_request_header(k, v);
        }

        let blob = build_upload_blob_web(mime, bytes, &cancelled).await?;

        struct XhrState {
            result: Option<Result<(u16, String), ApiClientError>>,
            pending_progress: Option<(u64, u64)>,
            waker: Option<Waker>,
        }
        struct XhrFuture {
            state: Rc<RefCell<XhrState>>,
            on_progress: std::rc::Rc<dyn Fn(u64, u64)>,
        }
        impl Future for XhrFuture {
            type Output = Result<(u16, String), ApiClientError>;
            fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                // Drain queued progress INSIDE `poll()` (which runs inside `Runtime::enter()`),
                // so NSH Signal reads/writes never run directly in raw browser DOM callbacks.
                let pending_prog = self.state.borrow_mut().pending_progress.take();
                if let Some((sent, total)) = pending_prog {
                    (self.on_progress)(sent, total);
                }
                let mut st = self.state.borrow_mut();
                if let Some(res) = st.result.take() {
                    Poll::Ready(res)
                } else {
                    st.waker = Some(cx.waker().clone());
                    Poll::Pending
                }
            }
        }
        struct XhrCleanup {
            xhr: web_sys::XmlHttpRequest,
            state: Rc<RefCell<XhrState>>,
            upload_id: Option<Uuid>,
            _on_progress: Option<Closure<dyn FnMut(web_sys::ProgressEvent)>>,
            _on_load: Closure<dyn FnMut()>,
            _on_error: Closure<dyn FnMut()>,
            _on_abort: Closure<dyn FnMut()>,
            _on_timeout: Closure<dyn FnMut()>,
        }
        impl Drop for XhrCleanup {
            fn drop(&mut self) {
                self.xhr.set_onload(None);
                self.xhr.set_onerror(None);
                self.xhr.set_onabort(None);
                self.xhr.set_ontimeout(None);
                if let Ok(up) = self.xhr.upload() {
                    up.set_onprogress(None);
                }
                if self.state.borrow().result.is_none() && self.xhr.ready_state() != 4 {
                    let _ = self.xhr.abort();
                }
                if let Some(uid) = self.upload_id {
                    WEB_ACTIVE_UPLOAD_XHRS.with(|m| {
                        let mut map = m.borrow_mut();
                        if map.get(&uid).is_some_and(|cur| cur.same_xhr(&self.xhr)) {
                            map.remove(&uid);
                        }
                    });
                }
            }
        }

        let state = Rc::new(RefCell::new(XhrState {
            result: None,
            pending_progress: None,
            waker: None,
        }));
        let finish = |st_rc: &Rc<RefCell<XhrState>>, res: Result<(u16, String), ApiClientError>| {
            let mut st = st_rc.borrow_mut();
            if st.result.is_none() {
                st.result = Some(res);
                if let Some(w) = st.waker.take() {
                    w.wake();
                }
            }
        };

        let on_progress_closure = xhr.upload().ok().map(|up| {
            let perf = web_sys::window().and_then(|w| w.performance());
            let mut last_ts = -1000.0_f64;
            let mut last_loaded = 0u64;
            let xhr_p = xhr.clone();
            let cancel_p = std::sync::Arc::clone(&cancelled);
            let st_p = Rc::clone(&state);
            let cl = Closure::<dyn FnMut(web_sys::ProgressEvent)>::new(move |ev: web_sys::ProgressEvent| {
                if cancel_p.load(Ordering::Relaxed) {
                    let _ = xhr_p.abort();
                    return;
                }
                let loaded = ev.loaded().max(0.0) as u64;
                let total = if ev.length_computable() && ev.total() > 0.0 {
                    ev.total() as u64
                } else {
                    total_bytes
                };
                let now_ms = perf.as_ref().map_or(last_ts + 100.0, |p| p.now());
                if loaded >= total || now_ms - last_ts >= 60.0 || loaded.saturating_sub(last_loaded) >= 128 * 1024 {
                    last_ts = now_ms;
                    last_loaded = loaded;
                    let mut st = st_p.borrow_mut();
                    st.pending_progress = Some((loaded.min(total), total));
                    if let Some(w) = st.waker.take() {
                        w.wake();
                    }
                }
            });
            up.set_onprogress(Some(cl.as_ref().unchecked_ref()));
            cl
        });

        let st_load = Rc::clone(&state);
        let xhr_load = xhr.clone();
        let on_load = Closure::<dyn FnMut()>::new(move || {
            let status = xhr_load.status().unwrap_or(0);
            let text = xhr_load.response_text().ok().flatten().unwrap_or_default();
            finish(&st_load, Ok((status, text)));
        });
        xhr.set_onload(Some(on_load.as_ref().unchecked_ref()));

        let st_err = Rc::clone(&state);
        let cancel_err = std::sync::Arc::clone(&cancelled);
        let on_error = Closure::<dyn FnMut()>::new(move || {
            let code = if cancel_err.load(Ordering::Relaxed) {
                "upload_cancelled"
            } else {
                "network_error"
            };
            finish(
                &st_err,
                Err(ApiClientError {
                    status: 0,
                    code: code.into(),
                    message: String::new(),
                }),
            );
        });
        xhr.set_onerror(Some(on_error.as_ref().unchecked_ref()));

        let st_abort = Rc::clone(&state);
        let on_abort = Closure::<dyn FnMut()>::new(move || {
            finish(
                &st_abort,
                Err(ApiClientError {
                    status: 0,
                    code: "upload_cancelled".into(),
                    message: String::new(),
                }),
            );
        });
        xhr.set_onabort(Some(on_abort.as_ref().unchecked_ref()));

        let st_timeout = Rc::clone(&state);
        let on_timeout = Closure::<dyn FnMut()>::new(move || {
            finish(
                &st_timeout,
                Err(ApiClientError {
                    status: 0,
                    code: "upload_timeout".into(),
                    message: "xhr_timeout".into(),
                }),
            );
        });
        xhr.set_ontimeout(Some(on_timeout.as_ref().unchecked_ref()));

        if let Some(uid) = upload_id {
            WEB_ACTIVE_UPLOAD_XHRS.with(|m| {
                m.borrow_mut()
                    .insert(uid, WebActiveUploadHandle::Xhr(xhr.clone()));
            });
        }
        let _cleanup = XhrCleanup {
            xhr: xhr.clone(),
            state: Rc::clone(&state),
            upload_id,
            _on_progress: on_progress_closure,
            _on_load: on_load,
            _on_error: on_error,
            _on_abort: on_abort,
            _on_timeout: on_timeout,
        };

        if xhr.send_with_opt_blob(Some(&blob)).is_err() {
            return Err(ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: "xhr_send_failed".into(),
            });
        }
        XhrFuture { state, on_progress }.await
    }

    async fn execute_3step_file_upload(
        store: ClientStore,
        filename: String,
        mime: String,
        bytes: Vec<u8>,
        workspace_id: Option<Uuid>,
        purpose: Option<String>,
        still_valid: impl Fn() -> bool,
    ) -> UploadStepOutcome {
        execute_3step_file_upload_with_phase(
            store,
            filename,
            mime,
            std::sync::Arc::new(bytes),
            workspace_id,
            purpose,
            None,
            None,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            still_valid,
            |_| {},
            std::rc::Rc::new(|_, _| {}),
            |_| {},
        )
        .await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_3step_file_upload_with_phase(
        store: ClientStore,
        filename: String,
        mime: String,
        bytes: std::sync::Arc<Vec<u8>>,
        workspace_id: Option<Uuid>,
        purpose: Option<String>,
        upload_id: Option<Uuid>,
        hint_dims: Option<(i32, i32)>,
        cancelled: std::sync::Arc<std::sync::atomic::AtomicBool>,
        still_valid: impl Fn() -> bool,
        on_phase: impl Fn(crate::state::ComposerUploadPhase),
        on_progress: std::rc::Rc<dyn Fn(u64, u64)>,
        on_presigned: impl Fn(Uuid),
    ) -> UploadStepOutcome {
        use crate::state::ComposerUploadPhase as Phase;
        use std::sync::atomic::Ordering;
        let is_alive = || !cancelled.load(Ordering::Relaxed) && still_valid();
        if !is_alive() { return UploadStepOutcome::AbortedStale; }
        let sgen = current_session_generation();
        let total_u64 = bytes.len() as u64;
        on_phase(Phase::Preparing);
        let (size, base_url) = (bytes.len() as i64, store.api_base_url.get_untracked());
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        #[cfg(not(target_arch = "wasm32"))]
        let (bytes, checksum, dims) = match nsh_core::prelude::blocking(move || {
            let sum = crate::media::sha256_hex(&bytes);
            let d = crate::media::probe_image_dimensions(&bytes).or(hint_dims);
            (bytes, sum, d)
        }).await {
            Ok(v) => v,
            Err(_) => return UploadStepOutcome::Failed(ApiClientError { status: 0, code: "upload_hash_failed".into(), message: String::new() }),
        };
        #[cfg(target_arch = "wasm32")]
        let (bytes, checksum, dims) = {
            let dims = crate::media::probe_image_dimensions(&bytes).or(hint_dims);
            let mut hasher = Sha256::new();
            let perf = web_sys::window().and_then(|w| w.performance());
            let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
            for chunk in bytes.chunks(256 * 1024) {
                hasher.update(chunk);
                if let Some(ref p) = perf && p.now() - t0 >= 3.5 {
                    nsh_core::prelude::next_frame().await;
                    if !is_alive() { return UploadStepOutcome::AbortedStale; }
                    t0 = p.now();
                }
            }
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut hex = String::with_capacity(64);
            for b in hasher.finalize() { hex.push(HEX[(b >> 4) as usize] as char); hex.push(HEX[(b & 0x0F) as usize] as char); }
            (bytes, hex, dims)
        };
        if !is_alive() { return UploadStepOutcome::AbortedStale; }
        let checksum_hex = checksum.clone();
        let allow_instant_reuse = !checksum.is_empty();
        let presign = match authed_request_typed::<PresignFileResponse>(store, "POST", "/v1/files/presign", to_val(&PresignFileRequest {
            name: filename, mime: mime.clone(), size, workspace_id,
            checksum: (!checksum.is_empty()).then_some(checksum), purpose, allow_instant_reuse,
        })).await {
            Ok(p) => p,
            Err(e) => return if is_alive() { UploadStepOutcome::Failed(e) } else { UploadStepOutcome::AbortedStale },
        };
        if !is_alive() {
            if current_session_generation() == sgen {
                schedule_orphan_file_delete(store, presign.file_id, sgen);
            }
            return UploadStepOutcome::AbortedStale;
        }
        let fid = presign.file_id;
        on_presigned(fid);
        if presign.instant_reused {
            on_progress(total_u64, total_u64);
            on_phase(Phase::Finalizing);
            let resolved_dims = presign
                .width
                .zip(presign.height)
                .filter(|&(w, h)| w > 0 && h > 0)
                .or(dims);
            return UploadStepOutcome::Completed(UploadCompletedMeta {
                file_id: fid,
                thumbhash: presign.thumbhash.filter(|s| !s.is_empty()),
                dims: resolved_dims,
                instant_reused: true,
                has_thumbnail: presign.has_thumbnail,
                checksum: checksum_hex,
            });
        }
        on_phase(Phase::Uploading);
        on_progress(0, total_u64);
        let fallback_url = resolve_backend_url(&base_url, presign.upload_url);
        let allowed_direct_url = presign
            .direct_upload_url
            .filter(|_| presign.direct_upload_lease.is_some())
            .map(|u| u.trim().to_string())
            .filter(|u| is_allowed_external_url(u, &base_url));
        let now = Utc::now();
        let direct_candidate = allowed_direct_url.filter(|u| {
            let same_origin = is_same_api_origin(&base_url, u);
            let status = direct_upload_origin_status(u, now);
            should_attempt_direct_upload(cfg!(target_arch = "wasm32"), same_origin, status, bytes.len())
        });

        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = upload_id;
            if let (Some(direct_url), Some(lease)) = (direct_candidate, presign.direct_upload_lease) {
                let mut headers: Vec<(String, String)> = presign
                    .direct_upload_headers
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                    headers.push(("Content-Type".into(), mime.clone()));
                }
                let direct_res = run_native_upload_with_progress(
                    direct_url.clone(),
                    headers,
                    bytes.clone(),
                    true,
                    base_url.clone(),
                    sgen,
                    std::sync::Arc::clone(&cancelled),
                    std::rc::Rc::clone(&on_progress),
                )
                .await;
                if !is_alive() {
                    if current_session_generation() == sgen {
                        schedule_orphan_file_delete(store, fid, sgen);
                    }
                    return UploadStepOutcome::AbortedStale;
                }
                match direct_res {
                    Ok((st, _)) if (200..300).contains(&st) => {
                        on_progress(total_u64, total_u64);
                        on_phase(Phase::Finalizing);
                        let req = CompleteFileUploadRequest { lease, width: dims.map(|(w, _)| w), height: dims.map(|(_, h)| h) };
                        match authed_request_typed::<CompleteFileUploadResponse>(store, "POST", &format!("/v1/files/{fid}/complete"), to_val(&req)).await {
                            Ok(done) if is_alive() => {
                                note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Verified);
                                return UploadStepOutcome::Completed(UploadCompletedMeta {
                                    file_id: fid,
                                    thumbhash: done.thumbhash,
                                    dims,
                                    instant_reused: false,
                                    has_thumbnail: false,
                                    checksum: checksum_hex,
                                });
                            }
                            Ok(_) => {
                                schedule_orphan_file_delete(store, fid, sgen);
                                return UploadStepOutcome::AbortedStale;
                            }
                            Err(e) if !is_alive() => {
                                if e.is_retryable() {
                                    schedule_orphan_file_delete(store, fid, sgen);
                                }
                                return UploadStepOutcome::AbortedStale;
                            }
                            Err(e) if should_fallback_after_direct_complete_error(&e) => {
                                note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Failed(Utc::now()));
                                on_phase(Phase::Uploading);
                                on_progress(0, total_u64);
                            }
                            Err(e) => return UploadStepOutcome::Failed(e),
                        }
                    }
                    _ => {
                        // Direct S3/R2/COS PUT failed (network, TLS, CORS/proxy, or provider checksum
                        // incompatibility): cache failure for this origin and seamlessly fall back
                        // to same-origin `/v1/files/{id}/content` using the same `Arc<Vec<u8>>`.
                        note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Failed(Utc::now()));
                        on_progress(0, total_u64);
                    }
                }
            }

            if !is_same_api_origin(&base_url, &fallback_url) {
                return UploadStepOutcome::Failed(ApiClientError { status: 0, code: "untrusted_origin".into(), message: String::new() });
            }
            let Some(mut active_tok) = store.access_token.get_untracked() else { return UploadStepOutcome::AbortedStale; };
            let mut attempt = 0u8;
            let (put_status, put_text) = loop {
                let headers = vec![
                    ("Content-Type".into(), mime.clone()),
                    ("Authorization".into(), format!("Bearer {active_tok}")),
                ];
                let res = run_native_upload_with_progress(
                    fallback_url.clone(),
                    headers,
                    bytes.clone(),
                    false,
                    base_url.clone(),
                    sgen,
                    std::sync::Arc::clone(&cancelled),
                    std::rc::Rc::clone(&on_progress),
                )
                .await;
                match res {
                    Ok((401, _)) if attempt == 0 && is_alive() => {
                        attempt = 1;
                        let Some(fresh) = resolve_401_token(store, sgen, &expected_origin, &Some(active_tok)).await else {
                            return if is_alive() {
                                UploadStepOutcome::Failed(ApiClientError { status: 401, code: "unauthorized".into(), message: String::new() })
                            } else {
                                UploadStepOutcome::AbortedStale
                            };
                        };
                        if !is_alive() {
                            return UploadStepOutcome::AbortedStale;
                        }
                        active_tok = fresh;
                        on_progress(0, total_u64);
                    }
                    Ok(v) => break v,
                    Err(e) => {
                        if !is_alive() {
                            schedule_orphan_file_delete(store, fid, sgen);
                            return UploadStepOutcome::AbortedStale;
                        }
                        return UploadStepOutcome::Failed(e);
                    }
                }
            };
            if !(200..300).contains(&put_status) {
                return if is_alive() {
                    UploadStepOutcome::Failed(parse_upload_error_response(put_status, &put_text))
                } else {
                    UploadStepOutcome::AbortedStale
                };
            }
            if !is_alive() {
                schedule_orphan_file_delete(store, fid, sgen);
                return UploadStepOutcome::AbortedStale;
            }
            on_progress(total_u64, total_u64);
            on_phase(Phase::Finalizing);
            let thumbhash = if put_text.is_empty() { None } else {
                nsh_core::prelude::blocking(move || serde_json::from_str::<CompleteFileUploadResponse>(&put_text).ok().and_then(|c| c.thumbhash)).await.ok().flatten()
            };
            if !is_alive() {
                schedule_orphan_file_delete(store, fid, sgen);
                return UploadStepOutcome::AbortedStale;
            }
            UploadStepOutcome::Completed(UploadCompletedMeta {
                file_id: fid,
                thumbhash,
                dims,
                instant_reused: false,
                has_thumbnail: false,
                checksum: checksum_hex,
            })
        }

        #[cfg(target_arch = "wasm32")]
        {
            if let (Some(direct_url), Some(lease)) = (direct_candidate, presign.direct_upload_lease) {
                let mut headers: Vec<(String, String)> = presign
                    .direct_upload_headers
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) {
                    headers.push(("Content-Type".into(), mime.clone()));
                }
                // Use `web_sys::Window::fetch_with_str_and_init` with `RequestRedirect::Manual`,
                // an abort controller registered in `WEB_ACTIVE_UPLOAD_XHRS`, and cooperative
                // 2 MiB Blob chunking so direct object-storage PUTs block unvalidated 3xx
                // redirects, support cancel/sign-out/timeout abort, and avoid duplicating large
                // buffers in WASM linear memory (F-dd51e156c1).
                let direct_res = upload_bytes_fetch_direct_web(
                    &direct_url,
                    &headers,
                    &mime,
                    &bytes,
                    upload_id,
                    std::sync::Arc::clone(&cancelled),
                )
                .await;
                if !is_alive() {
                    if current_session_generation() == sgen {
                        schedule_orphan_file_delete(store, fid, sgen);
                    }
                    return UploadStepOutcome::AbortedStale;
                }
                match direct_res {
                    Ok(st) if (200..300).contains(&st) => {
                        on_progress(total_u64, total_u64);
                        on_phase(Phase::Finalizing);
                        let req = CompleteFileUploadRequest { lease, width: dims.map(|(w, _)| w), height: dims.map(|(_, h)| h) };
                        match authed_request_typed::<CompleteFileUploadResponse>(store, "POST", &format!("/v1/files/{fid}/complete"), to_val(&req)).await {
                            Ok(done) if is_alive() => {
                                note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Verified);
                                return UploadStepOutcome::Completed(UploadCompletedMeta {
                                    file_id: fid,
                                    thumbhash: done.thumbhash,
                                    dims,
                                    instant_reused: false,
                                    has_thumbnail: false,
                                    checksum: checksum_hex,
                                });
                            }
                            Ok(_) => {
                                schedule_orphan_file_delete(store, fid, sgen);
                                return UploadStepOutcome::AbortedStale;
                            }
                            Err(e) if !is_alive() => {
                                if e.is_retryable() {
                                    schedule_orphan_file_delete(store, fid, sgen);
                                }
                                return UploadStepOutcome::AbortedStale;
                            }
                            Err(e) if should_fallback_after_direct_complete_error(&e) => {
                                note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Failed(Utc::now()));
                                on_phase(Phase::Uploading);
                                on_progress(0, total_u64);
                            }
                            Err(e) => return UploadStepOutcome::Failed(e),
                        }
                    }
                    Ok(_) | Err(_) => {
                        note_direct_upload_origin(&direct_url, DirectUploadOriginStatus::Failed(Utc::now()));
                        on_progress(0, total_u64);
                    }
                }
            }

            if !is_same_api_origin(&base_url, &fallback_url) {
                return UploadStepOutcome::Failed(ApiClientError { status: 0, code: "untrusted_origin".into(), message: String::new() });
            }
            let Some(mut active_tok) = store.access_token.get_untracked() else { return UploadStepOutcome::AbortedStale; };
            let mut attempt = 0u8;
            let (put_status, put_text) = loop {
                let headers = vec![
                    ("Content-Type".into(), mime.clone()),
                    ("Authorization".into(), format!("Bearer {active_tok}")),
                ];
                match upload_bytes_xhr_web(
                    &fallback_url,
                    &headers,
                    &mime,
                    &bytes,
                    upload_id,
                    std::sync::Arc::clone(&cancelled),
                    std::rc::Rc::clone(&on_progress),
                )
                .await
                {
                    Ok((401, _)) if attempt == 0 && is_alive() => {
                        attempt = 1;
                        let Some(fresh) = resolve_401_token(store, sgen, &expected_origin, &Some(active_tok)).await else {
                            return if is_alive() {
                                UploadStepOutcome::Failed(ApiClientError { status: 401, code: "unauthorized".into(), message: String::new() })
                            } else {
                                UploadStepOutcome::AbortedStale
                            };
                        };
                        if !is_alive() {
                            return UploadStepOutcome::AbortedStale;
                        }
                        active_tok = fresh;
                        on_progress(0, total_u64);
                    }
                    Ok(v) => break v,
                    Err(e) => {
                        if !is_alive() {
                            schedule_orphan_file_delete(store, fid, sgen);
                            return UploadStepOutcome::AbortedStale;
                        }
                        return UploadStepOutcome::Failed(e);
                    }
                }
            };
            if !(200..300).contains(&put_status) {
                return if is_alive() {
                    UploadStepOutcome::Failed(parse_upload_error_response(put_status, &put_text))
                } else {
                    UploadStepOutcome::AbortedStale
                };
            }
            if !is_alive() {
                schedule_orphan_file_delete(store, fid, sgen);
                return UploadStepOutcome::AbortedStale;
            }
            on_progress(total_u64, total_u64);
            on_phase(Phase::Finalizing);
            let thumbhash = serde_json::from_str::<CompleteFileUploadResponse>(&put_text).ok().and_then(|c| c.thumbhash);
            if !is_alive() {
                schedule_orphan_file_delete(store, fid, sgen);
                return UploadStepOutcome::AbortedStale;
            }
            UploadStepOutcome::Completed(UploadCompletedMeta {
                file_id: fid,
                thumbhash,
                dims,
                instant_reused: false,
                has_thumbnail: false,
                checksum: checksum_hex,
            })
        }
    }

    fn normalize_upload_filename_and_mime(raw_name: String, raw_mime: String, bytes: &[u8]) -> (String, String) {
        let mut name = raw_name.trim().to_string();
        if name.is_empty() {
            name = "attachment".to_string();
        }
        let mime = crate::media::normalize_upload_mime(&raw_mime, &name, bytes);
        if crate::attachments::file_extension_lower(&name).is_empty()
            && let Some(ext) = crate::media::extension_for_mime(&mime)
        {
            name = format!("{name}.{ext}");
        }
        (name, mime)
    }

    fn spawn_composer_upload_task(
        store: ClientStore,
        target: AttachmentUploadTarget,
        upload_id: Uuid,
        filename: String,
        mime: String,
        bytes: std::sync::Arc<Vec<u8>>,
        existing_preview: Option<SharedString>,
    ) {
        use crate::state::{ComposerScope, ComposerUploadPhase as Phase};
        use std::sync::atomic::Ordering;
        let scope = target.scope;
        let size = bytes.len() as u64;
        let retry_buf: Option<std::sync::Arc<Vec<u8>>> =
            (bytes.len() <= 64 * 1024 * 1024).then(|| std::sync::Arc::clone(&bytes));
        let cancel_flag = store.register_upload_cancel_flag(upload_id);
        let cancel_chk = std::sync::Arc::clone(&cancel_flag);
        let is_still_active = move || {
            !cancel_chk.load(Ordering::Relaxed)
                && target.matches_workspace_session(store)
                && store.has_active_upload_for_target(
                    scope,
                    target.channel_id,
                    target.thread_root_id,
                    upload_id,
                )
        };
        let progress_cb: std::rc::Rc<dyn Fn(u64, u64)> = {
            let chk = is_still_active.clone();
            std::rc::Rc::new(move |sent: u64, total: u64| {
                if !chk() {
                    return;
                }
                let effective_total = if total > 0 { total } else { size };
                let clamped_sent = sent.min(effective_total);
                let next_pct = compute_upload_progress_pct(Phase::Uploading, clamped_sent, effective_total);
                store.update_upload_item_for_target(
                    scope,
                    target.channel_id,
                    target.thread_root_id,
                    upload_id,
                    |item| {
                        if item.phase != Phase::Uploading {
                            return;
                        }
                        let pct_changed = item.progress_pct != next_pct;
                        let bytes_step = clamped_sent < item.uploaded_bytes
                            || clamped_sent.saturating_sub(item.uploaded_bytes) >= 128 * 1024
                            || clamped_sent >= effective_total;
                        if pct_changed || bytes_step {
                            item.uploaded_bytes = clamped_sent;
                            item.progress_pct = next_pct;
                        }
                    },
                );
            })
        };
        spawn_app(async move {
            let is_video_file = crate::attachments::is_video_attachment(&filename, &mime);
            let preview_info = if let Some(prev) = existing_preview {
                let len = prev.len();
                let variant = if is_video_file || size > 1_536 * 1024 {
                    MediaVariant::Thumbnail
                } else {
                    MediaVariant::Original
                };
                // On retry of a video upload, re-extract poster bytes so the backend still
                // receives the cover upload when retry completes.
                let video_poster = if is_video_file && is_still_active() {
                    crate::media::extract_video_poster_from_bytes_async(
                        std::sync::Arc::clone(&bytes),
                        filename.clone(),
                        mime.clone(),
                        crate::media::RETINA_PREVIEW_MAX_DIM,
                    )
                    .await
                } else {
                    None
                };
                Some(LocalUploadMediaPreview {
                    uri: prev,
                    accounted_len: len,
                    variant,
                    video_poster,
                })
            } else if is_still_active() {
                local_media_preview_for_upload(&filename, &mime, std::sync::Arc::clone(&bytes)).await
            } else {
                None
            };
            let hint_dims = preview_info
                .as_ref()
                .and_then(|p| p.video_poster.as_ref())
                .and_then(|vp| {
                    Some((i32::try_from(vp.width).ok()?, i32::try_from(vp.height).ok()?))
                });
            if let Some(ref info) = preview_info && is_still_active() {
                store.update_upload_item_for_target(
                    scope,
                    target.channel_id,
                    target.thread_root_id,
                    upload_id,
                    |item| {
                        item.preview_uri = Some(info.uri.clone());
                    },
                );
            }
            let outcome = if is_still_active() {
                let phase_chk = is_still_active.clone();
                execute_3step_file_upload_with_phase(
                    store,
                    filename.clone(),
                    mime.clone(),
                    bytes,
                    Some(target.workspace_id),
                    None,
                    Some(upload_id),
                    hint_dims,
                    std::sync::Arc::clone(&cancel_flag),
                    is_still_active.clone(),
                    move |phase| {
                        if phase_chk() {
                            store.update_upload_item_for_target(
                                scope,
                                target.channel_id,
                                target.thread_root_id,
                                upload_id,
                                |item| {
                                    item.phase = phase;
                                    match phase {
                                        Phase::Queued | Phase::Preparing => {
                                            item.uploaded_bytes = 0;
                                        }
                                        Phase::Uploading => {
                                            if item.uploaded_bytes > size {
                                                item.uploaded_bytes = 0;
                                            }
                                        }
                                        Phase::Finalizing => {
                                            item.uploaded_bytes = size;
                                        }
                                        Phase::Failed => {
                                            item.uploaded_bytes = 0;
                                        }
                                    }
                                    item.progress_pct = compute_upload_progress_pct(
                                        phase,
                                        item.uploaded_bytes,
                                        size,
                                    );
                                },
                            );
                        }
                    },
                    progress_cb,
                    move |fid| {
                        let replaced = store.active_upload_remote_files.with(|m| {
                            m.insert(upload_id, (fid, target.session_gen))
                        });
                        if let Some((prev_fid, prev_sgen)) = replaced
                            && prev_fid != fid
                        {
                            schedule_orphan_file_delete(store, prev_fid, prev_sgen);
                        }
                    },
                ).await
            } else {
                UploadStepOutcome::AbortedStale
            };
            store.clear_upload_cancel_flag(upload_id);
            if scope == ComposerScope::Main && current_session_generation() == target.session_gen {
                store.remove_legacy_uploading_file_for_target(target.channel_id, upload_id);
            }
            match outcome {
                UploadStepOutcome::Completed(meta) => {
                    let fid = meta.file_id;
                    let mut thumbhash = meta.thumbhash;
                    let mut dims = meta.dims;
                    store.active_upload_remote_files.with(|m| { m.remove(&upload_id); });
                    if !is_still_active() {
                        schedule_orphan_file_delete(store, fid, target.session_gen);
                        if let Some(ref info) = preview_info { crate::state::revoke_blob_url_if_needed(info.uri.as_str()); }
                        return;
                    }
                    if !meta.checksum.is_empty() {
                        store.remember_workspace_file_hash(target.workspace_id, &meta.checksum, size);
                    }
                    let mut preview_info = preview_info;
                    let video_poster = preview_info.as_mut().and_then(|i| i.video_poster.take());
                    if let Some(poster) = video_poster {
                        if dims.is_none() && poster.width > 0 && poster.height > 0 {
                            dims = Some((poster.width as i32, poster.height as i32));
                        }
                        store.insert_media_dimensions(fid, poster.width, poster.height);
                        seed_uploaded_thumbnail_cache_async(
                            store,
                            fid,
                            poster.mime,
                            poster.bytes.clone(),
                        );
                        // When instant reuse hit an object that already has a server thumbnail,
                        // skip the redundant thumbnail upload while keeping local caches primed.
                        if !meta.has_thumbnail
                            && let Some(resp) = upload_video_thumbnail_to_server(
                                store,
                                fid,
                                poster.bytes,
                                poster.mime,
                            )
                            .await
                        {
                            if let (Some(w), Some(h)) = (resp.width, resp.height)
                                && w > 0
                                && h > 0
                            {
                                dims = Some((w, h));
                                store.insert_media_dimensions(fid, w as u32, h as u32);
                            }
                            if resp.thumbhash.as_deref().is_some_and(|s| !s.is_empty()) {
                                thumbhash = resp.thumbhash;
                            }
                        }
                        if !is_still_active() {
                            schedule_orphan_file_delete(store, fid, target.session_gen);
                            if let Some(ref info) = preview_info { crate::state::revoke_blob_url_if_needed(info.uri.as_str()); }
                            return;
                        }
                    }
                    let (width, height) = dims
                        .and_then(|(w, h)| (w > 0 && h > 0).then_some((Some(w as u32), Some(h as u32))))
                        .unwrap_or((None, None));
                    if meta.instant_reused {
                        store.mark_instant_reused_file(fid);
                    }
                    let completed = store.complete_upload_for_target(
                        scope,
                        target.channel_id,
                        target.thread_root_id,
                        upload_id,
                        AttachmentItem {
                            id: fid,
                            name: filename.clone(),
                            mime: mime.clone(),
                            size_bytes: size,
                            thumbhash: thumbhash.clone(),
                            width,
                            height,
                        },
                    );
                    if !completed {
                        if meta.instant_reused {
                            store.unmark_instant_reused_file(fid);
                        }
                        schedule_orphan_file_delete(store, fid, target.session_gen);
                        if let Some(ref info) = preview_info { crate::state::revoke_blob_url_if_needed(info.uri.as_str()); }
                        return;
                    }
                    if !meta.instant_reused && let Ok(delta) = i64::try_from(size) {
                        store.adjust_local_storage_used_bytes(delta);
                    }
                    if scope == ComposerScope::Main {
                        store.composer_auto_convert_undo.update(|u| {
                            if let Some((uid, _)) = u.as_mut()
                                && *uid == upload_id
                            {
                                *uid = fid;
                            }
                        });
                    }
                    if let Some(ref th) = thumbhash { crate::live_api::decode_thumbhash_async(store, fid, th.clone()); }
                    if let Some(ref uploaded_bytes) = retry_buf {
                        if matches!(
                            crate::file_preview::classify_preview_format(&filename, &mime),
                            crate::file_preview::PreviewFormat::DelimitedTable
                                | crate::file_preview::PreviewFormat::StructuredData
                                | crate::file_preview::PreviewFormat::UnifiedDiff
                                | crate::file_preview::PreviewFormat::Markdown
                                | crate::file_preview::PreviewFormat::CodeOrText
                        ) {
                            let head_end = uploaded_bytes.len().min(4096);
                            let head_text = crate::file_preview::parsers::decode_text_smart(
                                &uploaded_bytes[..head_end],
                            );
                            store.cache_inline_snippet_preview(fid, &head_text);
                            if uploaded_bytes.len() <= crate::file_preview::MAX_TEXT_PREVIEW_BYTES {
                                let full_text = crate::file_preview::parsers::decode_text_smart(
                                    uploaded_bytes,
                                );
                                store.cache_local_snippet_body(fid, full_text);
                            }
                        }
                        seed_uploaded_media_cache_async(
                            store,
                            fid,
                            mime.clone(),
                            std::sync::Arc::clone(uploaded_bytes),
                        );
                    }
                    if let Some(info) = preview_info {
                        store.clear_video_poster_settled(fid);
                        store.insert_resolved_file_url_with_bytes(
                            fid,
                            info.variant,
                            info.uri,
                            info.accounted_len,
                        );
                    } else if crate::attachments::is_raster_image_attachment(&filename, &mime)
                        || is_video_file
                    {
                        resolve_file_media_url(store, fid, "thumbnail", &mime);
                    }
                    crate::media_staging::maybe_auto_send_after_upload_settled(
                        store,
                        scope,
                        target.channel_id,
                        target.thread_root_id,
                    );
                }
                UploadStepOutcome::AbortedStale => {
                    store.active_upload_remote_files.with(|m| { m.remove(&upload_id); });
                    if let Some(ref info) = preview_info { crate::state::revoke_blob_url_if_needed(info.uri.as_str()); }
                }
                UploadStepOutcome::Failed(e) => {
                    crate::media_staging::cancel_pending_media_auto_send(store, scope);
                    let is_quota_rejection = matches!(
                        e.code.as_str(),
                        "file_too_large"
                            | "payload_too_large"
                            | "storage_quota_exceeded"
                            | "workspace_read_only_frozen"
                            | "workspace_frozen"
                    );
                    if is_quota_rejection && is_still_active() {
                        // Never keep an unrecoverable oversized/over-quota card or pin huge
                        // `retry_bytes` in RAM — dismiss the item cleanly (even if stashed in a
                        // background channel/thread draft), refresh billing limits from server,
                        // and show the Quiet Precision quota dialog.
                        if let Some((fid, sgen)) =
                            store.active_upload_remote_files.with(|m| m.remove(&upload_id))
                        {
                            schedule_orphan_file_delete(store, fid, sgen);
                        }
                        store.remove_upload_item_for_target(
                            scope,
                            target.channel_id,
                            target.thread_root_id,
                            upload_id,
                        );
                        if let Some(ref info) = preview_info {
                            crate::state::revoke_blob_url_if_needed(info.uri.as_str());
                        }
                        let reason = match e.code.as_str() {
                            "storage_quota_exceeded" => {
                                crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
                            }
                            "workspace_read_only_frozen" | "workspace_frozen" => {
                                crate::state::UploadQuotaBlockReason::WorkspaceFrozen
                            }
                            _ => crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                        };
                        let limit_bytes = store.effective_max_upload_bytes_untracked();
                        store.present_upload_quota_blocked(
                            crate::state::UploadQuotaSource::ChatAttachment,
                            reason,
                            vec![crate::state::RejectedUploadFile {
                                name: filename.clone(),
                                size_bytes: Some(size),
                                reason,
                            }],
                            0,
                            limit_bytes,
                            Some(size),
                        );
                        crate::live_api::fetch_workspace_billing(store);
                        return;
                    }
                    let err_msg = oarchat_i18n::api_error_text::api_error_text(
                        store.locale.get_untracked(),
                        &e.code,
                        (!e.message.is_empty()).then_some(e.message.as_str()),
                    );
                    if is_still_active()
                        && store.fail_upload_for_target(
                            scope,
                            target.channel_id,
                            target.thread_root_id,
                            upload_id,
                            err_msg.clone(),
                            retry_buf,
                        )
                    {
                        store.show_toast(err_msg, oarchat_theme::OpsToastTone::Error);
                    } else {
                        if let Some((fid, sgen)) = store.active_upload_remote_files.with(|m| m.remove(&upload_id)) {
                            schedule_orphan_file_delete(store, fid, sgen);
                        }
                        if let Some(ref info) = preview_info {
                            crate::state::revoke_blob_url_if_needed(info.uri.as_str());
                        }
                    }
                }
            }
        });
    }

    #[derive(Clone, Copy, Debug, Default)]
    pub struct IngestUploadSummary {
        pub accepted_count: usize,
        pub rejected_or_truncated: bool,
    }

    pub fn ingest_composer_upload_candidates(
        store: ClientStore,
        target: AttachmentUploadTarget,
        candidates: Vec<PendingUploadCandidate>,
    ) {
        let _ = ingest_composer_upload_candidates_detailed(store, target, candidates);
    }

    pub fn ingest_composer_upload_candidates_detailed(
        store: ClientStore,
        target: AttachmentUploadTarget,
        candidates: Vec<PendingUploadCandidate>,
    ) -> IngestUploadSummary {
        use crate::state::{
            RejectedUploadFile, UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
        };
        if !target.matches_store(store) || candidates.is_empty() {
            return IngestUploadSummary::default();
        }
        let effective_max = store.effective_max_upload_bytes_untracked();
        let quota_snap = store.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            let rejected: Vec<RejectedUploadFile> = candidates
                .into_iter()
                .filter_map(|c| match c {
                    PendingUploadCandidate::Valid { name, bytes, .. } => Some(RejectedUploadFile {
                        name,
                        size_bytes: Some(bytes.len() as u64),
                        reason: QReason::WorkspaceFrozen,
                    }),
                    PendingUploadCandidate::TooLarge { name, size_bytes, .. }
                    | PendingUploadCandidate::StorageQuotaExceeded { name, size_bytes } => {
                        Some(RejectedUploadFile {
                            name,
                            size_bytes,
                            reason: QReason::WorkspaceFrozen,
                        })
                    }
                    _ => None,
                })
                .collect();
            store.present_upload_quota_blocked(
                QSource::ChatAttachment,
                QReason::WorkspaceFrozen,
                rejected,
                0,
                effective_max,
                None,
            );
            return IngestUploadSummary {
                accepted_count: 0,
                rejected_or_truncated: true,
            };
        }
        let max_str = crate::state::MAX_ATTACHMENTS_PER_MSG.to_string();
        let mut remaining = store.remaining_attachment_slots_untracked(target.scope);
        let mut remaining_storage = quota_snap
            .as_ref()
            .filter(|q| q.quota_bytes > 0)
            .map(|q| q.remaining_bytes);
        let mut truncated = false;
        let mut accepted_count = 0usize;
        let mut quota_rejected: Vec<RejectedUploadFile> = Vec::new();
        let mut reported_limit_bytes = effective_max;
        let mut storage_required_bytes = 0u64;
        let mut had_non_quota_error = false;
        for cand in candidates {
            match cand {
                PendingUploadCandidate::Empty { name } => {
                    had_non_quota_error = true;
                    let nm = name.trim();
                    let msg = if nm.is_empty() {
                        store.tr("uploadIssueEmpty")
                    } else {
                        store.tr_args("uploadIssueEmptyNamed", &[("name", nm)])
                    };
                    store.show_toast(msg, oarchat_theme::OpsToastTone::Error);
                }
                PendingUploadCandidate::TooLarge {
                    name,
                    size_bytes,
                    limit_bytes,
                } => {
                    if limit_bytes > 0 {
                        reported_limit_bytes = reported_limit_bytes.min(limit_bytes);
                    }
                    quota_rejected.push(RejectedUploadFile {
                        name,
                        size_bytes,
                        reason: QReason::SingleFileLimitExceeded,
                    });
                }
                PendingUploadCandidate::StorageQuotaExceeded { name, size_bytes } => {
                    storage_required_bytes =
                        storage_required_bytes.saturating_add(size_bytes.unwrap_or(0));
                    quota_rejected.push(RejectedUploadFile {
                        name,
                        size_bytes,
                        reason: QReason::WorkspaceStorageExceeded,
                    });
                }
                PendingUploadCandidate::DirectoryUnsupported { name } => {
                    had_non_quota_error = true;
                    let nm = name.trim();
                    let msg = if nm.is_empty() {
                        store.tr("uploadIssueDirectoryUnsupported")
                    } else {
                        store.tr_args("uploadIssueDirectoryUnsupportedNamed", &[("name", nm)])
                    };
                    store.show_toast(msg, oarchat_theme::OpsToastTone::Error);
                }
                PendingUploadCandidate::Valid { name, mime, bytes } => {
                    if bytes.is_empty() {
                        had_non_quota_error = true;
                        let nm = name.trim();
                        let msg = if nm.is_empty() {
                            store.tr("uploadIssueEmpty")
                        } else {
                            store.tr_args("uploadIssueEmptyNamed", &[("name", nm)])
                        };
                        store.show_toast(msg, oarchat_theme::OpsToastTone::Error);
                        continue;
                    }
                    let sz = bytes.len() as u64;
                    if sz > effective_max {
                        quota_rejected.push(RejectedUploadFile {
                            name,
                            size_bytes: Some(sz),
                            reason: QReason::SingleFileLimitExceeded,
                        });
                        continue;
                    }
                    if let Some(ref mut rem_bytes) = remaining_storage {
                        if sz <= *rem_bytes {
                            *rem_bytes = rem_bytes.saturating_sub(sz);
                        } else {
                            // Only probe instant-reuse when remaining storage is insufficient.
                            // For large files (> 2 MiB) that match a known workspace file size,
                            // avoid blocking the Engine/UI thread with synchronous SHA-256 and let
                            // the async background upload pipeline + server presign resolve reuse.
                            const SYNC_HASH_MAX_BYTES: u64 = 2 * 1024 * 1024;
                            let allow_instant_reuse = if !store
                                .has_known_workspace_file_size(target.workspace_id, sz)
                            {
                                false
                            } else if sz <= SYNC_HASH_MAX_BYTES {
                                store.is_known_workspace_file_bytes(target.workspace_id, &bytes)
                            } else {
                                true
                            };
                            if !allow_instant_reuse {
                                storage_required_bytes =
                                    storage_required_bytes.saturating_add(sz);
                                quota_rejected.push(RejectedUploadFile {
                                    name,
                                    size_bytes: Some(sz),
                                    reason: QReason::WorkspaceStorageExceeded,
                                });
                                continue;
                            }
                        }
                    }
                    if remaining == 0 {
                        truncated = true;
                        continue;
                    }
                    remaining -= 1;
                    accepted_count += 1;
                    upload_file_and_attach_to_target(store, target, name, mime, bytes);
                }
            }
        }
        let had_quota_rejected = !quota_rejected.is_empty();
        if had_quota_rejected {
            let has_storage_err = quota_rejected
                .iter()
                .any(|f| f.reason == QReason::WorkspaceStorageExceeded);
            let has_single_err = quota_rejected
                .iter()
                .any(|f| f.reason == QReason::SingleFileLimitExceeded);
            let primary_reason = if has_storage_err && !has_single_err {
                QReason::WorkspaceStorageExceeded
            } else {
                QReason::SingleFileLimitExceeded
            };
            store.present_upload_quota_blocked(
                QSource::ChatAttachment,
                primary_reason,
                quota_rejected,
                accepted_count,
                reported_limit_bytes,
                (storage_required_bytes > 0).then_some(storage_required_bytes),
            );
        }
        if truncated {
            store.show_toast(
                store.tr_args("composerMaxAttachmentsError", &[("count", &max_str)]),
                oarchat_theme::OpsToastTone::Error,
            );
        }
        IngestUploadSummary {
            accepted_count,
            rejected_or_truncated: had_quota_rejected || truncated || had_non_quota_error,
        }
    }

    pub fn upload_file_and_attach_to_target(
        store: ClientStore,
        target: AttachmentUploadTarget,
        filename: String,
        mime: String,
        bytes: Vec<u8>,
    ) {
        let _ = upload_file_and_attach_to_target_returning_id(store, target, filename, mime, bytes);
    }

    pub fn upload_file_and_attach_to_target_returning_id(
        store: ClientStore,
        target: AttachmentUploadTarget,
        filename: String,
        mime: String,
        bytes: Vec<u8>,
    ) -> Option<Uuid> {
        use crate::state::{ComposerScope, ComposerUploadItem, ComposerUploadPhase};
        if !target.matches_store(store) { return None; }
        let (filename, mime) = normalize_upload_filename_and_mime(filename, mime, &bytes);
        let (size, upload_id) = (bytes.len() as u64, Uuid::new_v4());
        let items_sig = store.upload_items_signal(target.scope);
        batch(|| {
            if target.scope == ComposerScope::Main {
                store.uploading_files.update(|u| u.push((upload_id, filename.clone())));
            }
            items_sig.update(|list| {
                list.push(ComposerUploadItem {
                    id: upload_id,
                    name: filename.clone(),
                    mime: mime.clone(),
                    size_bytes: size,
                    uploaded_bytes: 0,
                    phase: ComposerUploadPhase::Queued,
                    progress_pct: Some(0),
                    preview_uri: None,
                    error_text: None,
                    retry_bytes: None,
                });
            });
        });
        spawn_composer_upload_task(
            store,
            target,
            upload_id,
            filename,
            mime,
            std::sync::Arc::new(bytes),
            None,
        );
        Some(upload_id)
    }

    pub fn cancel_composer_upload_item(store: ClientStore, scope: crate::state::ComposerScope, upload_id: Uuid) {
        crate::media_staging::cancel_pending_media_auto_send(store, scope);
        store.trigger_upload_cancel(upload_id);
        let items_sig = store.upload_items_signal(scope);
        let preview = items_sig.with_untracked(|list| {
            list.iter().find(|u| u.id == upload_id).and_then(|u| u.preview_uri.clone())
        });
        let orphan_fid = store.active_upload_remote_files.with(|m| m.remove(&upload_id));
        batch(|| {
            retain_vec_if(items_sig, |u| u.id != upload_id);
            if scope == crate::state::ComposerScope::Main {
                retain_vec_if(store.uploading_files, |(id, _)| *id != upload_id);
            }
        });
        if let Some((fid, sgen)) = orphan_fid {
            schedule_orphan_file_delete(store, fid, sgen);
        }
        if let Some(uri) = preview {
            crate::state::revoke_blob_url_if_needed(uri.as_str());
        }
    }

    pub fn retry_composer_upload_item(store: ClientStore, scope: crate::state::ComposerScope, upload_id: Uuid) {
        use crate::state::{ComposerScope, ComposerUploadPhase};
        if !store.is_live_connected_untracked() {
            return store.toast_warn("toastCannotUploadOffline");
        }
        let Some(target) = AttachmentUploadTarget::capture_for_scope(store, scope) else { return };
        let items_sig = store.upload_items_signal(scope);
        let entry = items_sig.with_untracked(|list| {
            list.iter()
                .find(|u| u.id == upload_id && u.phase == ComposerUploadPhase::Failed)
                .map(|u| (u.name.clone(), u.mime.clone(), u.preview_uri.clone(), u.retry_bytes.clone()))
        });
        let Some((name, mime, preview, maybe_bytes)) = entry else { return };
        let Some(arc_bytes) = maybe_bytes else {
            store.toast_err("uploadSelectFailed");
            return;
        };
        let sz = arc_bytes.len() as u64;
        let effective_max = store.effective_max_upload_bytes_untracked();
        let quota_snap = store.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::ChatAttachment,
                crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                vec![crate::state::RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                }],
                0,
                effective_max,
                Some(sz),
            );
            return;
        }
        if sz > effective_max {
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::ChatAttachment,
                crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                vec![crate::state::RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                }],
                0,
                effective_max,
                Some(sz),
            );
            return;
        }
        if let Some(q) = quota_snap
            && q.quota_bytes > 0
            && sz > q.remaining_bytes
        {
            const SYNC_HASH_MAX_BYTES: u64 = 2 * 1024 * 1024;
            let allow_instant_reuse =
                if !store.has_known_workspace_file_size(target.workspace_id, sz) {
                    false
                } else if sz <= SYNC_HASH_MAX_BYTES {
                    store.is_known_workspace_file_bytes(target.workspace_id, arc_bytes.as_slice())
                } else {
                    true
                };
            if !allow_instant_reuse {
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::ChatAttachment,
                    crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                    vec![crate::state::RejectedUploadFile {
                        name,
                        size_bytes: Some(sz),
                        reason: crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                    }],
                    0,
                    effective_max,
                    Some(sz),
                );
                return;
            }
        }
        if store.remaining_attachment_slots_untracked(scope) == 0 {
            let max_str = crate::state::MAX_ATTACHMENTS_PER_MSG.to_string();
            store.show_toast(
                store.tr_args("composerMaxAttachmentsError", &[("count", &max_str)]),
                oarchat_theme::OpsToastTone::Error,
            );
            return;
        }
        let prev_remote = store.active_upload_remote_files.with(|m| m.remove(&upload_id));
        if let Some((old_fid, old_sgen)) = prev_remote {
            schedule_orphan_file_delete(store, old_fid, old_sgen);
        }
        batch(|| {
            if scope == ComposerScope::Main {
                store.uploading_files.update(|u| {
                    if !u.iter().any(|(id, _)| *id == upload_id) {
                        u.push((upload_id, name.clone()));
                    }
                });
            }
            items_sig.update(|list| {
                if let Some(item) = list.iter_mut().find(|u| u.id == upload_id) {
                    item.phase = ComposerUploadPhase::Queued;
                    item.uploaded_bytes = 0;
                    item.progress_pct = Some(0);
                    item.error_text = None;
                    item.retry_bytes = None;
                }
            });
        });
        spawn_composer_upload_task(store, target, upload_id, name, mime, arc_bytes, preview);
    }

    pub fn retry_all_failed_uploads(store: ClientStore, scope: crate::state::ComposerScope) {
        let failed_ids: Vec<Uuid> = store.upload_items_signal(scope).with_untracked(|list| {
            list.iter()
                .filter(|u| u.phase == crate::state::ComposerUploadPhase::Failed && u.retry_bytes.is_some())
                .map(|u| u.id)
                .collect()
        });
        for uid in failed_ids {
            if store.remaining_attachment_slots_untracked(scope) == 0 {
                break;
            }
            retry_composer_upload_item(store, scope, uid);
        }
    }

    pub fn discard_staged_attachment(store: ClientStore, scope: crate::state::ComposerScope, file_id: Uuid) {
        let sig = store.pending_attachments_signal(scope);
        let removed = sig.with_untracked(|list| list.iter().any(|a| a.id == file_id));
        if !removed {
            return;
        }
        store.unmark_instant_reused_file(file_id);
        sig.update(|list| list.retain(|a| a.id != file_id));
        if store.is_live_connected_untracked() {
            schedule_orphan_file_delete(store, file_id, current_session_generation());
        }
    }

    pub fn upload_file_and_attach(store: ClientStore, filename: String, mime: String, bytes: Vec<u8>) {
        if !store.is_live_connected_untracked() { return store.toast_warn("toastCannotUploadOffline"); }
        let Some(target) = AttachmentUploadTarget::capture(store) else { return };
        upload_file_and_attach_to_target(store, target, filename, mime, bytes);
    }
    pub fn clear_live_avatar(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            let me_id = store.current_user_id.get_untracked();
            let me_name = store.current_user_name.get_untracked();
            batch(|| {
                store.current_avatar_preset.set(None);
                store.current_user_avatar_url.set(None);
                update_vec_item(
                    store.members,
                    |m| me_id.map_or(m.display_name == me_name, |id| m.id == id),
                    |m| m.avatar_url = None,
                );
                store.avatar_picker_busy.set(false);
                store.avatar_crop_busy.set(false);
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::ConfirmRemoveAvatar | ActiveOverlay::AvatarCrop | ActiveOverlay::AvatarActionSheet));
            });
            store.toast_ok("avatarRemovedToast");
            return;
        }
        let Some(me_id) = store.current_user_id.get_untracked() else { return };
        let sgen = current_session_generation();
        batch(|| {
            store.avatar_picker_busy.set(true);
            store.avatar_picker_error.set(None);
        });
        let patch = PatchMeRequest { display_name: None, avatar_file_id: Some(None), title: None };
        spawn_app(async move {
            match authed_request_typed::<UserEnvelopeResponse>(store, "PATCH", "/v1/me", to_val(&patch)).await {
                Ok(resp) if current_session_generation() == sgen && store.current_user_id.get_untracked() == Some(me_id) => {
                    batch(|| {
                        store.current_avatar_preset.set(None);
                        store.current_avatar_preset_file_id.set(None);
                        store.apply_user_dto(&resp.user);
                        store.avatar_picker_busy.set(false);
                        store.avatar_crop_busy.set(false);
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::ConfirmRemoveAvatar | ActiveOverlay::AvatarCrop | ActiveOverlay::AvatarActionSheet));
                    });
                    sync_preferences(store);
                    store.toast_ok("avatarRemovedToast");
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == Some(me_id) => {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.avatar_picker_busy.set(false);
                        store.avatar_picker_error.set(Some(msg.clone()));
                    });
                    store.show_toast(msg, OpsToastTone::Error);
                }
                _ => {}
            }
        });
    }
    async fn persist_uploaded_avatar_bytes(
        store: ClientStore,
        file_id: Uuid,
        mime: &str,
        bytes: Vec<u8>,
    ) {
        let Some(owner_uid) = store.current_user_id.get_untracked() else {
            return;
        };
        let norm_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        if norm_origin.is_empty() || bytes.is_empty() {
            return;
        }
        let cache_key = file_img_cache_key(file_id, "thumbnail");
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = mime;
            let engine_data_dir = capture_engine_data_dir();
            let _ = nsh_core::prelude::blocking(move || {
                let _ = write_img_media_cache_with_root(
                    engine_data_dir.as_deref(),
                    owner_uid,
                    &norm_origin,
                    &cache_key,
                    &bytes,
                );
            })
            .await;
        }
        #[cfg(target_arch = "wasm32")]
        {
            web_media_cache_write(owner_uid, &norm_origin, &cache_key, mime, &bytes).await;
        }
    }
    pub fn apply_preset_avatar(store: ClientStore, preset_id: String) {
        let Some(preset) = oarchat_theme::preset_avatar_by_id(&preset_id) else { return };
        if store.avatar_picker_busy.get_untracked() { return; }
        if !store.is_live_connected_untracked() {
            let key = format!("preset:{}", preset.id);
            let me_id = store.current_user_id.get_untracked();
            let me_name = store.current_user_name.get_untracked();
            batch(|| {
                store.current_avatar_preset.set(Some(preset.id.to_string()));
                store.current_user_avatar_url.set(Some(key.clone()));
                update_vec_item(
                    store.members,
                    |m| me_id.map_or(m.display_name == me_name, |id| m.id == id),
                    |m| m.avatar_url = Some(key.clone()),
                );
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::AvatarCrop));
            });
            store.toast_ok("avatarUpdatedToast");
            return;
        }
        let Some(me_id) = store.current_user_id.get_untracked() else { return };
        let (sgen, ws_id) = (current_session_generation(), store.active_workspace_id.get_untracked());
        let target_ws_id = (!ws_id.is_nil()).then_some(ws_id);
        let avatar_valid = move || {
            store.is_live_connected_untracked()
                && current_session_generation() == sgen
                && store.current_user_id.get_untracked() == Some(me_id)
        };
        batch(|| {
            store.avatar_picker_busy.set(true);
            store.avatar_picker_error.set(None);
        });
        let svg_str = preset.svg_markup();
        let file_name = preset.file_name.to_string();
        spawn_app(async move {
            let png_opt = crate::media::rasterize_svg_to_png_async(svg_str, 512).await;
            if !avatar_valid() { return; }
            let Some(png_bytes) = png_opt else {
                batch(|| {
                    store.avatar_picker_busy.set(false);
                    store.avatar_picker_error.set(Some(store.tr("errAvatarUploadFailed")));
                });
                return;
            };
            let preview = local_image_preview_uri("image/png", &png_bytes).await;
            if !avatar_valid() {
                if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                return;
            }
            let png_for_cache = png_bytes.clone();
            match execute_3step_file_upload(store, file_name, "image/png".into(), png_bytes, target_ws_id, Some("avatar".into()), avatar_valid).await {
                UploadStepOutcome::Completed(meta) => {
                    let fid = meta.file_id;
                    if let Some(ws_id) = target_ws_id && !meta.checksum.is_empty() {
                        store.remember_workspace_file_hash(ws_id, &meta.checksum, png_for_cache.len() as u64);
                    }
                    if !avatar_valid() {
                        schedule_orphan_file_delete(store, fid, sgen);
                        if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                        return;
                    }
                    if let Some((uri, len, variant)) = preview {
                        store.insert_resolved_avatar_url_with_bytes(fid, uri.clone(), len);
                        store.insert_resolved_file_url_with_bytes(fid, variant, uri, len);
                    }
                    persist_uploaded_avatar_bytes(store, fid, "image/png", png_for_cache).await;
                    let prev_preset = store.current_avatar_preset.get_untracked();
                    let prev_preset_fid = store.current_avatar_preset_file_id.get_untracked();
                    batch(|| {
                        store.current_avatar_preset.set(Some(preset.id.to_string()));
                        store.current_avatar_preset_file_id.set(Some(fid));
                    });
                    let patch = PatchMeRequest { display_name: None, avatar_file_id: Some(Some(fid)), title: None };
                    match authed_request_typed::<UserEnvelopeResponse>(store, "PATCH", "/v1/me", to_val(&patch)).await {
                        Ok(resp) if avatar_valid() => {
                            batch(|| {
                                store.current_avatar_preset.set(Some(preset.id.to_string()));
                                store.current_avatar_preset_file_id.set(Some(fid));
                                store.apply_user_dto(&resp.user);
                                store.avatar_picker_busy.set(false);
                                store.avatar_picker_error.set(None);
                                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::AvatarCrop));
                            });
                            sync_preferences(store);
                            store.toast_ok("avatarUpdatedToast");
                        }
                        Err(e) => {
                            schedule_orphan_file_delete(store, fid, sgen);
                            if avatar_valid() {
                                batch(|| {
                                    store.current_avatar_preset.set(prev_preset);
                                    store.current_avatar_preset_file_id.set(prev_preset_fid);
                                    store.avatar_picker_busy.set(false);
                                    store.avatar_picker_error.set(Some(e.localized(store.locale.get_untracked())));
                                });
                            }
                        }
                        _ => {}
                    }
                }
                UploadStepOutcome::AbortedStale => {
                    if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                }
                UploadStepOutcome::Failed(e) => {
                    if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                    if avatar_valid() {
                        batch(|| {
                            store.avatar_picker_busy.set(false);
                            store.avatar_picker_error.set(Some(e.localized(store.locale.get_untracked())));
                        });
                    }
                }
            }
        });
    }
    pub fn upload_avatar_image(store: ClientStore, filename: String, mime: String, bytes: Vec<u8>) {
        if !store.is_live_connected_untracked() { return store.toast_warn("toastCannotUploadOffline"); }
        if store.avatar_crop_busy.get_untracked() { return; }
        let Some(me_id) = store.current_user_id.get_untracked() else { return };
        let (sgen, ws_id) = (current_session_generation(), store.active_workspace_id.get_untracked());
        let target_ws_id = (!ws_id.is_nil()).then_some(ws_id);
        let avatar_valid = move || {
            store.is_live_connected_untracked()
                && current_session_generation() == sgen
                && store.current_user_id.get_untracked() == Some(me_id)
        };
        let (zoom, px, py, turns) = (
            store.avatar_crop_zoom.get_untracked(),
            store.avatar_crop_pan_x.get_untracked(),
            store.avatar_crop_pan_y.get_untracked(),
            store.avatar_crop_rotation_turns.get_untracked(),
        );
        let (orig_name, orig_mime, orig_len) = (filename.clone(), mime.clone(), bytes.len());
        batch(|| {
            store.avatar_crop_busy.set(true);
            store.avatar_crop_error.set(None);
        });
        spawn_app(async move {
            let cropped = crate::media::crop_avatar_to_png_async(bytes, zoom, px, py, turns, 512).await;
            if !avatar_valid() { return; }
            let Some(final_bytes) = cropped.filter(|b| !b.is_empty()) else {
                batch(|| {
                    store.avatar_crop_busy.set(false);
                    store.avatar_crop_error.set(Some(store.tr("avatarDecodeFailed")));
                });
                return;
            };
            let final_len = final_bytes.len() as u64;
            if final_len > crate::state::MAX_AVATAR_UPLOAD_BYTES {
                let lim = format_upload_limit_label(crate::state::MAX_AVATAR_UPLOAD_BYTES);
                batch(|| {
                    store.avatar_crop_busy.set(false);
                    store.avatar_crop_error.set(Some(store.tr_args("fileTooLarge", &[("limit", &lim)])));
                });
                return;
            }
            if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
                if q.is_frozen {
                    batch(|| {
                        store.avatar_crop_busy.set(false);
                        store.avatar_crop_error.set(Some(store.tr("uploadQuotaSubFrozen")));
                    });
                    return;
                }
                if q.quota_bytes > 0
                    && final_len > q.remaining_bytes
                    && !target_ws_id
                        .is_some_and(|ws| store.is_known_workspace_file_bytes(ws, &final_bytes))
                {
                    batch(|| {
                        store.avatar_crop_busy.set(false);
                        store.avatar_crop_error.set(Some(oarchat_i18n::api_error_text::api_error_text(
                            store.locale.get_untracked(),
                            "storage_quota_exceeded",
                            None,
                        )));
                    });
                    return;
                }
            }
            let final_mime = "image/png".to_string();
            let upload_name = match filename.rsplit_once('.') {
                Some((stem, _)) if !stem.trim().is_empty() => format!("{}.png", stem.trim()),
                _ => "avatar.png".to_string(),
            };
            let preview = local_image_preview_uri(&final_mime, &final_bytes).await;
            if !avatar_valid() {
                if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                return;
            }
            let bytes_for_cache = final_bytes.clone();
            match execute_3step_file_upload(store, upload_name, final_mime, final_bytes, target_ws_id, Some("avatar".into()), avatar_valid).await {
                UploadStepOutcome::Completed(meta) => {
                    let fid = meta.file_id;
                    if !avatar_valid() {
                        schedule_orphan_file_delete(store, fid, sgen);
                        if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                        return;
                    }
                    if let Some(ws_id) = target_ws_id && !meta.checksum.is_empty() {
                        store.remember_workspace_file_hash(ws_id, &meta.checksum, bytes_for_cache.len() as u64);
                    }
                    if let Some((uri, len, variant)) = preview {
                        store.insert_resolved_avatar_url_with_bytes(fid, uri.clone(), len);
                        store.insert_resolved_file_url_with_bytes(fid, variant, uri, len);
                    }
                    if !meta.instant_reused && let Ok(delta) = i64::try_from(bytes_for_cache.len()) {
                        store.adjust_local_storage_used_bytes(delta);
                    }
                    persist_uploaded_avatar_bytes(store, fid, "image/png", bytes_for_cache).await;
                    let patch = PatchMeRequest { display_name: None, avatar_file_id: Some(Some(fid)), title: None };
                    match authed_request_typed::<UserEnvelopeResponse>(store, "PATCH", "/v1/me", to_val(&patch)).await {
                        Ok(resp) if avatar_valid() => {
                            batch(|| {
                                store.current_avatar_preset.set(None);
                                store.current_avatar_preset_file_id.set(None);
                                store.apply_user_dto(&resp.user);
                                store.avatar_crop_busy.set(false);
                                store.avatar_crop_error.set(None);
                                let same_crop = store.avatar_crop_bytes.with_untracked(|cur| {
                                    cur.as_ref().is_none_or(|(n, m, b)| n == &orig_name && m == &orig_mime && b.len() == orig_len)
                                });
                                if same_crop {
                                    store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::AvatarCrop));
                                }
                            });
                            sync_preferences(store);
                            store.toast_ok("avatarUpdatedToast");
                        }
                        Err(e) => {
                            schedule_orphan_file_delete(store, fid, sgen);
                            if avatar_valid() {
                                batch(|| {
                                    store.avatar_crop_busy.set(false);
                                    store.avatar_crop_error.set(Some(e.localized(store.locale.get_untracked())));
                                });
                            }
                        }
                        _ => {}
                    }
                }
                UploadStepOutcome::AbortedStale => {
                    if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                }
                UploadStepOutcome::Failed(e) => {
                    if let Some((ref uri, _, _)) = preview { crate::state::revoke_blob_url_if_needed(uri.as_str()); }
                    if avatar_valid() {
                        batch(|| {
                            store.avatar_crop_busy.set(false);
                            store.avatar_crop_error.set(Some(e.localized(store.locale.get_untracked())));
                        });
                    }
                }
            }
        });
    }

    pub fn pick_and_upload_bot_avatar(store: ClientStore) {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum BotAvatarOrigin {
            CreateBot,
            EditBot(Uuid),
        }

        if store.bot_form_avatar_uploading.get_untracked() || store.bot_form_busy.get_untracked() {
            return;
        }
        let origin = match store.overlay.get_untracked() {
            Some(ActiveOverlay::CreateBot) => BotAvatarOrigin::CreateBot,
            Some(ActiveOverlay::EditBot { bot_id }) => BotAvatarOrigin::EditBot(bot_id),
            _ => return,
        };
        let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
            return;
        };
        nsh_core::prelude::dismiss_keyboard();
        let upload_seq = store.bump_bot_form_avatar_upload_seq();
        let sgen = current_session_generation();
        let ws_id = store.active_workspace_id.get_untracked();
        let target_ws_id = (!ws_id.is_nil()).then_some(ws_id);
        batch(|| {
            store.bot_form_avatar_uploading.set(true);
            store.bot_form_error.set(None);
            store.bot_emoji_picker_open.set(false);
        });
        let pick_handle = crate::media_staging::GuardedSingleImagePick::start(
            store,
            1024,
            crate::state::MAX_AVATAR_SOURCE_BYTES,
        );
        let is_current_seq = move || store.current_bot_form_avatar_upload_seq() == upload_seq;
        let clear_uploading_if_current = move || {
            if is_current_seq() {
                store.bot_form_avatar_uploading.set(false);
            }
        };
        let dialog_valid = move || {
            let overlay_matches = store.overlay.with_untracked(|ov| match (origin, ov) {
                (BotAvatarOrigin::CreateBot, Some(ActiveOverlay::CreateBot)) => true,
                (BotAvatarOrigin::EditBot(id), Some(ActiveOverlay::EditBot { bot_id })) => {
                    *bot_id == id
                }
                _ => false,
            });
            is_current_seq()
                && current_session_generation() == sgen
                && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
                && overlay_matches
        };
        spawn_app(async move {
            let picked = pick_handle.finish().await;
            drop(picker_guard);
            if !dialog_valid() {
                clear_uploading_if_current();
                return;
            }
            let (img_name, raw) = match picked {
                crate::media_staging::GuardedSingleImageOutcome::Cancelled => {
                    clear_uploading_if_current();
                    return;
                }
                crate::media_staging::GuardedSingleImageOutcome::TooLarge => {
                    let lim = format_upload_limit_label(crate::state::MAX_AVATAR_SOURCE_BYTES);
                    batch(|| {
                        clear_uploading_if_current();
                        store
                            .bot_form_error
                            .set(Some(store.tr_args("fileTooLarge", &[("limit", &lim)])));
                    });
                    return;
                }
                crate::media_staging::GuardedSingleImageOutcome::Picked { name, bytes, .. } => {
                    (name, bytes)
                }
            };
            if raw.len() as u64 > crate::state::MAX_AVATAR_SOURCE_BYTES {
                let lim = format_upload_limit_label(crate::state::MAX_AVATAR_SOURCE_BYTES);
                batch(|| {
                    clear_uploading_if_current();
                    store
                        .bot_form_error
                        .set(Some(store.tr_args("fileTooLarge", &[("limit", &lim)])));
                });
                return;
            }
            let cropped = crate::media::crop_avatar_to_png_async(raw, 1.0, 0.0, 0.0, 0, 256).await;
            if !dialog_valid() {
                clear_uploading_if_current();
                return;
            }
            let Some(final_bytes) = cropped.filter(|b| !b.is_empty()) else {
                batch(|| {
                    clear_uploading_if_current();
                    store.bot_form_error.set(Some(store.tr("avatarDecodeFailed")));
                });
                return;
            };
            let final_len = final_bytes.len() as u64;
            if final_len > crate::state::MAX_AVATAR_UPLOAD_BYTES {
                let lim = format_upload_limit_label(crate::state::MAX_AVATAR_UPLOAD_BYTES);
                batch(|| {
                    clear_uploading_if_current();
                    store
                        .bot_form_error
                        .set(Some(store.tr_args("fileTooLarge", &[("limit", &lim)])));
                });
                return;
            }
            let final_mime = "image/png".to_string();
            let preview = local_image_preview_uri(&final_mime, &final_bytes).await;
            if !dialog_valid() {
                if let Some((ref uri, _, _)) = preview {
                    crate::state::revoke_blob_url_if_needed(uri.as_str());
                }
                clear_uploading_if_current();
                return;
            }
            if !store.is_live_connected_untracked() {
                let fid = Uuid::new_v4();
                if let Some((uri, len, variant)) = preview {
                    store.insert_resolved_avatar_url_with_bytes(fid, uri.clone(), len);
                    store.insert_resolved_file_url_with_bytes(fid, variant, uri, len);
                }
                batch(|| {
                    store.bot_form_avatar_file_id.set(Some(fid));
                    store.bot_form_emoji.set(String::new());
                    clear_uploading_if_current();
                    store.bot_form_error.set(None);
                });
                store.toast_ok("devBotAvatarUpdatedToast");
                return;
            }
            if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
                if q.is_frozen {
                    if let Some((ref uri, _, _)) = preview {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                    batch(|| {
                        clear_uploading_if_current();
                        store
                            .bot_form_error
                            .set(Some(store.tr("uploadQuotaSubFrozen")));
                    });
                    return;
                }
                if q.quota_bytes > 0
                    && final_len > q.remaining_bytes
                    && !target_ws_id
                        .is_some_and(|ws| store.is_known_workspace_file_bytes(ws, &final_bytes))
                {
                    if let Some((ref uri, _, _)) = preview {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                    batch(|| {
                        clear_uploading_if_current();
                        store.bot_form_error.set(Some(
                            oarchat_i18n::api_error_text::api_error_text(
                                store.locale.get_untracked(),
                                "storage_quota_exceeded",
                                None,
                            ),
                        ));
                    });
                    return;
                }
            }
            let upload_name = match img_name.rsplit_once('.') {
                Some((stem, _)) if !stem.trim().is_empty() => format!("{}.png", stem.trim()),
                _ => "bot-avatar.png".to_string(),
            };
            let bytes_for_cache = final_bytes.clone();
            let live_valid = move || store.is_live_connected_untracked() && dialog_valid();
            match execute_3step_file_upload(
                store,
                upload_name,
                final_mime,
                final_bytes,
                target_ws_id,
                Some("avatar".into()),
                live_valid,
            )
            .await
            {
                UploadStepOutcome::Completed(meta) => {
                    let fid = meta.file_id;
                    if !live_valid() {
                        schedule_orphan_file_delete(store, fid, sgen);
                        if let Some((ref uri, _, _)) = preview {
                            crate::state::revoke_blob_url_if_needed(uri.as_str());
                        }
                        clear_uploading_if_current();
                        return;
                    }
                    let uploaded_len = bytes_for_cache.len();
                    persist_uploaded_avatar_bytes(store, fid, "image/png", bytes_for_cache).await;
                    if !live_valid() {
                        schedule_orphan_file_delete(store, fid, sgen);
                        if let Some((ref uri, _, _)) = preview {
                            crate::state::revoke_blob_url_if_needed(uri.as_str());
                        }
                        clear_uploading_if_current();
                        return;
                    }
                    if let Some(ws) = target_ws_id
                        && !meta.checksum.is_empty()
                    {
                        store.remember_workspace_file_hash(
                            ws,
                            &meta.checksum,
                            uploaded_len as u64,
                        );
                    }
                    if let Some((uri, len, variant)) = preview {
                        store.insert_resolved_avatar_url_with_bytes(fid, uri.clone(), len);
                        store.insert_resolved_file_url_with_bytes(fid, variant, uri, len);
                    }
                    if !meta.instant_reused
                        && let Ok(delta) = i64::try_from(uploaded_len)
                    {
                        store.adjust_local_storage_used_bytes(delta);
                    }
                    batch(|| {
                        store.bot_form_avatar_file_id.set(Some(fid));
                        store.bot_form_emoji.set(String::new());
                        clear_uploading_if_current();
                        store.bot_form_error.set(None);
                    });
                    store.toast_ok("devBotAvatarUpdatedToast");
                }
                UploadStepOutcome::AbortedStale => {
                    if let Some((ref uri, _, _)) = preview {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                    clear_uploading_if_current();
                }
                UploadStepOutcome::Failed(e) => {
                    if let Some((ref uri, _, _)) = preview {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                    if dialog_valid() {
                        batch(|| {
                            clear_uploading_if_current();
                            store
                                .bot_form_error
                                .set(Some(e.localized(store.locale.get_untracked())));
                        });
                    } else {
                        clear_uploading_if_current();
                    }
                }
            }
        });
    }

    pub fn fetch_file_text_preview(store: ClientStore, file_id: Uuid, name: String, mime: String) {
        fetch_file_preview(store, file_id, name, mime, 0);
    }

    /// Lazily fetches the first 4 KB of a text/code/log/markdown/json/diff attachment
    /// in live mode so the chat stream renders a Discord/Slack-style 5-line inline snippet card.
    pub fn fetch_inline_snippet_head(
        store: ClientStore,
        file_id: Uuid,
        name: String,
        mime: String,
    ) {
        if !store.is_live_connected_untracked() {
            return;
        }
        if store
            .inline_snippet_previews
            .with_untracked(|m| m.contains_key(&file_id))
        {
            return;
        }
        let inserted = store.inline_snippet_inflight.with(|set| {
            if set.contains(&file_id) || set.len() >= 128 {
                false
            } else {
                set.insert(file_id)
            }
        });
        if !inserted {
            return;
        }
        let fmt = crate::file_preview::classify_preview_format(&name, &mime);
        if !matches!(
            fmt,
            crate::file_preview::PreviewFormat::StructuredData
                | crate::file_preview::PreviewFormat::UnifiedDiff
                | crate::file_preview::PreviewFormat::Markdown
                | crate::file_preview::PreviewFormat::CodeOrText
        ) {
            return;
        }
        let (base_url, me_id, sgen, wgen, cgen) = (
            store.api_base_url.get_untracked(),
            store.current_user_id.get_untracked(),
            current_session_generation(),
            store.workspace_generation.with(|g| *g),
            store.current_cache_generation(),
        );
        let still_valid = move || {
            current_session_generation() == sgen
                && store.current_user_id.get_untracked() == me_id
                && store.workspace_generation.with(|g| *g == wgen)
                && store.current_cache_generation() == cgen
        };
        spawn_app(async move {
            let Ok(resp) = authed_request_typed::<FileDownloadUrlResponse>(
                store,
                "GET",
                &format!("/v1/files/{file_id}/download-url?variant=original"),
                None,
            )
            .await
            else {
                return;
            };
            if !still_valid() {
                return;
            }
            const MAX_SNIPPET_HEAD_BYTES: usize = 4096;
            let mut body_bytes = if let Some(trimmed) = resp
                .direct_url
                .map(|d| d.trim().to_string())
                .filter(|d| is_allowed_external_url(d, &base_url))
            {
                fetch_authed_bytes_bounded_with_status(
                    &base_url,
                    trimmed,
                    None,
                    HttpCache::NoStore,
                    MAX_SNIPPET_HEAD_BYTES,
                    true,
                )
                .await
                .ok()
            } else {
                None
            };
            if body_bytes.is_none() && still_valid() {
                let fb_url = resolve_backend_url(&base_url, resp.fallback_url);
                let sent_tok = store.access_token.get_untracked();
                match fetch_authed_bytes_bounded_with_status(
                    &base_url,
                    fb_url.clone(),
                    sent_tok.clone(),
                    HttpCache::NoStore,
                    MAX_SNIPPET_HEAD_BYTES,
                    true,
                )
                .await
                {
                    Ok(b) => body_bytes = Some(b),
                    Err(401) if still_valid() => {
                        let expected_origin = crate::state::normalize_api_origin(&base_url);
                        if let Some(fresh) =
                            resolve_401_token(store, sgen, &expected_origin, &sent_tok).await
                            && still_valid()
                        {
                            body_bytes = fetch_authed_bytes_bounded_with_status(
                                &base_url,
                                fb_url,
                                Some(fresh),
                                HttpCache::NoStore,
                                MAX_SNIPPET_HEAD_BYTES,
                                true,
                            )
                            .await
                            .ok();
                        }
                    }
                    Err(code) if code == 0 || code >= 500 => {
                        // Allow retry on transient network/5xx failure on next render.
                        store.inline_snippet_inflight.with(|set| {
                            set.remove(&file_id);
                        });
                    }
                    Err(_) => {}
                }
            }
            if !still_valid() {
                return;
            }
            if let Some(bytes) = body_bytes
                && !bytes.is_empty()
            {
                let text = crate::file_preview::parsers::decode_text_smart(&bytes);
                if !text.trim().is_empty() {
                    store.cache_inline_snippet_preview(file_id, &text);
                }
            }
        });
    }

    /// Copies the FULL body of an inline snippet card to clipboard, fetching the original
    /// attachment bytes on demand when `local_snippet_bodies` does not yet hold the full text
    /// (so receivers and reloaded sessions never copy a 5-line truncated preview).
    pub fn copy_full_snippet_attachment(
        store: ClientStore,
        file_id: Uuid,
        fallback_preview: String,
    ) {
        if let Some(full) = store.local_snippet_bodies.with(|m| m.get(&file_id).cloned()) {
            let write = nsh_core::prelude::set_clipboard_text(full);
            spawn_app(async move {
                if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                    store.show_toast(store.tr("toastCopyFailed"), oarchat_theme::OpsToastTone::Warning);
                } else {
                    store.show_toast(
                        store.tr("snippetCardCopiedToast"),
                        oarchat_theme::OpsToastTone::Success,
                    );
                }
            });
            return;
        }
        if let Some(full) = store.file_preview_content.get_untracked().and_then(|(k, b)| {
            (k == file_id && !store.file_preview_truncated.get_untracked()).then_some(b)
        }) {
            store.cache_local_snippet_body(file_id, full.clone());
            let write = nsh_core::prelude::set_clipboard_text(full);
            spawn_app(async move {
                if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                    store.show_toast(store.tr("toastCopyFailed"), oarchat_theme::OpsToastTone::Warning);
                } else {
                    store.show_toast(
                        store.tr("snippetCardCopiedToast"),
                        oarchat_theme::OpsToastTone::Success,
                    );
                }
            });
            return;
        }
        if !store.is_live_connected_untracked() {
            let write = nsh_core::prelude::set_clipboard_text(fallback_preview);
            spawn_app(async move {
                if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                    store.show_toast(store.tr("toastCopyFailed"), oarchat_theme::OpsToastTone::Warning);
                } else {
                    store.show_toast(
                        store.tr("snippetCardCopiedToast"),
                        oarchat_theme::OpsToastTone::Success,
                    );
                }
            });
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        spawn_app(async move {
            let still_valid = || {
                current_session_generation() == sgen && store.is_live_connected_untracked()
            };
            let max_bytes = crate::file_preview::MAX_TEXT_PREVIEW_BYTES;
            let fetched_full: Option<String> = async {
                let resp = authed_request_typed::<FileDownloadUrlResponse>(
                    store,
                    "GET",
                    &format!("/v1/files/{file_id}/download-url?variant=original"),
                    None,
                )
                .await
                .ok()?;
                if !still_valid() {
                    return None;
                }
                let mut body_bytes = if let Some(trimmed) = resp
                    .direct_url
                    .map(|d| d.trim().to_string())
                    .filter(|d| is_allowed_external_url(d, &base_url))
                {
                    fetch_authed_bytes_bounded_with_status(
                        &base_url,
                        trimmed,
                        None,
                        HttpCache::NoStore,
                        max_bytes,
                        false,
                    )
                    .await
                    .ok()
                } else {
                    None
                };
                if body_bytes.is_none() && still_valid() {
                    let fb_url = resolve_backend_url(&base_url, resp.fallback_url);
                    let sent_tok = store.access_token.get_untracked();
                    body_bytes = fetch_authed_bytes_bounded_with_status(
                        &base_url,
                        fb_url,
                        sent_tok,
                        HttpCache::NoStore,
                        max_bytes,
                        false,
                    )
                    .await
                    .ok();
                }
                let bytes = body_bytes?;
                if bytes.is_empty() {
                    return None;
                }
                #[cfg(not(target_arch = "wasm32"))]
                let text = nsh_core::prelude::blocking(move || {
                    crate::file_preview::parsers::decode_text_smart(&bytes)
                })
                .await
                .ok()?;
                #[cfg(target_arch = "wasm32")]
                let text = crate::file_preview::parsers::decode_text_smart(&bytes);
                (!text.is_empty()).then_some(text)
            }
            .await;

            let text_to_copy = match fetched_full {
                Some(full) => {
                    if still_valid() {
                        store.cache_local_snippet_body(file_id, full.clone());
                    }
                    full
                }
                None => fallback_preview,
            };
            let write = nsh_core::prelude::set_clipboard_text(text_to_copy);
            if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                store.show_toast(store.tr("toastCopyFailed"), oarchat_theme::OpsToastTone::Warning);
            } else {
                store.show_toast(
                    store.tr("snippetCardCopiedToast"),
                    oarchat_theme::OpsToastTone::Success,
                );
            }
        });
    }

    pub fn fetch_file_preview(
        store: ClientStore,
        file_id: Uuid,
        name: String,
        mime: String,
        size_bytes: u64,
    ) {
        let req_id = store.begin_file_preview_request();
        if !store.is_live_connected() {
            return;
        }
        let fmt = crate::file_preview::classify_preview_format(&name, &mime);
        if !fmt.is_supported() {
            return;
        }
        let max_bytes = fmt.max_download_bytes();
        if size_bytes > max_bytes as u64 {
            store.file_preview_error.set(Some((
                file_id,
                crate::file_preview::FilePreviewDecodeError::TooLarge {
                    max_bytes: max_bytes as u64,
                },
            )));
            return;
        }
        store.file_preview_loading_id.set(Some(file_id));
        let (base_url, me_id, sgen, wgen, cgen) = (
            store.api_base_url.get(),
            store.current_user_id.get(),
            current_session_generation(),
            store.workspace_generation.with(|g| *g),
            store.current_cache_generation(),
        );
        let still_valid = move || {
            current_session_generation() == sgen
                && store.current_user_id.get_untracked() == me_id
                && store.workspace_generation.with(|g| *g == wgen)
                && store.current_cache_generation() == cgen
                && store.file_preview_request_seq.get_untracked() == req_id
                && matches!(
                    store.overlay.get_untracked(),
                    Some(ActiveOverlay::FilePreview { file_id: Some(cur), .. }) if cur == file_id
                )
        };
        spawn_app(async move {
            let clear_loading = || {
                if store.file_preview_loading_id.get_untracked() == Some(file_id) {
                    store.file_preview_loading_id.set(None);
                }
            };
            let Ok(resp) = authed_request_typed::<FileDownloadUrlResponse>(
                store,
                "GET",
                &format!("/v1/files/{file_id}/download-url?variant=original"),
                None,
            )
            .await
            else {
                if still_valid() {
                    batch(|| {
                        clear_loading();
                        store.file_preview_parsed.set(None);
                        store.file_preview_error.set(Some((
                            file_id,
                            crate::file_preview::FilePreviewDecodeError::FetchFailed,
                        )));
                    });
                } else {
                    clear_loading();
                }
                return;
            };
            if !still_valid() {
                clear_loading();
                return;
            }
            let allow_partial = !fmt.is_binary_rich();
            let mut too_large = false;
            let mut body_bytes = if let Some(trimmed) = resp
                .direct_url
                .map(|d| d.trim().to_string())
                .filter(|d| is_allowed_external_url(d, &base_url))
            {
                match fetch_authed_bytes_bounded_with_status(
                    &base_url,
                    trimmed,
                    None,
                    HttpCache::NoStore,
                    max_bytes,
                    allow_partial,
                )
                .await
                {
                    Ok(b) => Some(b),
                    Err(413) => {
                        too_large = true;
                        None
                    }
                    Err(_) => None,
                }
            } else {
                None
            };
            if body_bytes.is_none() && !too_large && still_valid() {
                let fb_url = resolve_backend_url(&base_url, resp.fallback_url);
                let sent_tok = store.access_token.get_untracked();
                match fetch_authed_bytes_bounded_with_status(
                    &base_url,
                    fb_url.clone(),
                    sent_tok.clone(),
                    HttpCache::NoStore,
                    max_bytes,
                    allow_partial,
                )
                .await
                {
                    Ok(b) => body_bytes = Some(b),
                    Err(413) => too_large = true,
                    Err(401) if still_valid() => {
                        let expected_origin = crate::state::normalize_api_origin(&base_url);
                        if let Some(fresh) =
                            resolve_401_token(store, sgen, &expected_origin, &sent_tok).await
                            && still_valid()
                        {
                            match fetch_authed_bytes_bounded_with_status(
                                &base_url,
                                fb_url,
                                Some(fresh),
                                HttpCache::NoStore,
                                max_bytes,
                                allow_partial,
                            )
                            .await
                            {
                                Ok(b) => body_bytes = Some(b),
                                Err(413) => too_large = true,
                                Err(_) => {}
                            }
                        }
                    }
                    Err(_) => {}
                }
            }
            if too_large && still_valid() {
                batch(|| {
                    clear_loading();
                    store.file_preview_parsed.set(None);
                    store.file_preview_error.set(Some((
                        file_id,
                        crate::file_preview::FilePreviewDecodeError::TooLarge {
                            max_bytes: max_bytes as u64,
                        },
                    )));
                });
                return;
            }
            let Some(body_bytes) = body_bytes else {
                if still_valid() {
                    batch(|| {
                        clear_loading();
                        store.file_preview_parsed.set(None);
                        store.file_preview_error.set(Some((
                            file_id,
                            crate::file_preview::FilePreviewDecodeError::FetchFailed,
                        )));
                    });
                } else {
                    clear_loading();
                }
                return;
            };
            if !still_valid() {
                clear_loading();
                return;
            }
            if fmt.is_binary_rich() {
                let (n_bg, m_bg) = (name.clone(), mime.clone());
                #[cfg(not(target_arch = "wasm32"))]
                let decoded = nsh_core::prelude::blocking(move || {
                    crate::file_preview::decode_file_preview(&n_bg, &m_bg, body_bytes)
                })
                .await
                .unwrap_or(Err(crate::file_preview::FilePreviewDecodeError::Malformed));
                #[cfg(target_arch = "wasm32")]
                let decoded =
                    crate::file_preview::decode_file_preview(&n_bg, &m_bg, body_bytes);
                if still_valid() {
                    batch(|| {
                        clear_loading();
                        match decoded {
                            Ok(parsed) => {
                                store
                                    .file_preview_parsed
                                    .set(Some((file_id, std::sync::Arc::new(parsed))));
                                store.file_preview_error.set(None);
                            }
                            Err(err) => {
                                store.file_preview_parsed.set(None);
                                store.file_preview_error.set(Some((file_id, err)));
                            }
                        }
                    });
                }
                return;
            }
            const MAX_PREVIEW_BYTES: usize = 256 * 1024;
            let truncated = body_bytes.len() > MAX_PREVIEW_BYTES;
            let (n_bg, m_bg) = (name.clone(), mime.clone());
            #[cfg(not(target_arch = "wasm32"))]
            let (text, rich_opt) = nsh_core::prelude::blocking(move || {
                let raw_text = crate::file_preview::parsers::decode_text_smart(
                    &body_bytes[..body_bytes.len().min(MAX_PREVIEW_BYTES)],
                );
                let rich = if matches!(
                    fmt,
                    crate::file_preview::PreviewFormat::DelimitedTable
                        | crate::file_preview::PreviewFormat::VectorSvg
                        | crate::file_preview::PreviewFormat::StructuredData
                        | crate::file_preview::PreviewFormat::UnifiedDiff
                ) {
                    let full_str = crate::file_preview::parsers::decode_text_smart(&body_bytes);
                    crate::file_preview::decode_text_preview(&n_bg, &m_bg, &full_str)
                        .map(std::sync::Arc::new)
                } else {
                    None
                };
                (raw_text, rich)
            })
            .await
            .unwrap_or_else(|_| (String::new(), None));
            #[cfg(target_arch = "wasm32")]
            let (text, rich_opt) = {
                let raw_text = crate::file_preview::parsers::decode_text_smart(
                    &body_bytes[..body_bytes.len().min(MAX_PREVIEW_BYTES)],
                );
                let rich = if matches!(
                    fmt,
                    crate::file_preview::PreviewFormat::DelimitedTable
                        | crate::file_preview::PreviewFormat::VectorSvg
                        | crate::file_preview::PreviewFormat::StructuredData
                        | crate::file_preview::PreviewFormat::UnifiedDiff
                ) {
                    let full_str = crate::file_preview::parsers::decode_text_smart(&body_bytes);
                    crate::file_preview::decode_text_preview(&n_bg, &m_bg, &full_str)
                        .map(std::sync::Arc::new)
                } else {
                    None
                };
                (raw_text, rich)
            };
            if still_valid() {
                batch(|| {
                    clear_loading();
                    store.file_preview_content.set(Some((file_id, text)));
                    store.file_preview_truncated.set(truncated);
                    if let Some(parsed) = rich_opt {
                        store.file_preview_parsed.set(Some((file_id, parsed)));
                    }
                });
            }
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn path_to_file_url(path: &std::path::Path) -> String {
        let raw = path.to_string_lossy().replace('\\', "/");
        let mut out = String::with_capacity(raw.len() + 16);
        out.push_str("file://");
        if !raw.starts_with('/') {
            out.push('/');
        }
        for b in raw.as_bytes() {
            match *b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' | b':' => {
                    out.push(*b as char);
                }
                _ => {
                    use std::fmt::Write as _;
                    let _ = write!(out, "%{b:02X}");
                }
            }
        }
        out
    }
    fn infer_ext_from_mime(mime: &str) -> Option<&'static str> {
        let m = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        match m.as_str() {
            "image/png" => Some("png"),
            "image/jpeg" | "image/jpg" => Some("jpg"),
            "image/webp" => Some("webp"),
            "image/gif" => Some("gif"),
            "image/bmp" => Some("bmp"),
            "image/heic" => Some("heic"),
            "image/heif" => Some("heif"),
            "image/avif" => Some("avif"),
            "image/svg+xml" => Some("svg"),
            "video/mp4" => Some("mp4"),
            "video/quicktime" => Some("mov"),
            "video/webm" => Some("webm"),
            "video/x-matroska" => Some("mkv"),
            "audio/mpeg" | "audio/mp3" => Some("mp3"),
            "audio/mp4" | "audio/x-m4a" | "audio/aac" => Some("m4a"),
            "audio/wav" | "audio/x-wav" => Some("wav"),
            "audio/ogg" | "audio/opus" => Some("ogg"),
            "audio/flac" => Some("flac"),
            "application/pdf" => Some("pdf"),
            "application/json" => Some("json"),
            "text/markdown" => Some("md"),
            "text/plain" => Some("txt"),
            "text/csv" => Some("csv"),
            "application/zip" => Some("zip"),
            _ => None,
        }
    }
    fn ensure_filename_extension(raw_name: &str, fallback_id: Uuid, mime: &str, bytes: &[u8]) -> String {
        #[cfg(not(target_arch = "wasm32"))]
        let base = sanitize_download_filename(raw_name, fallback_id);
        #[cfg(target_arch = "wasm32")]
        let base = {
            let t = raw_name.trim();
            if t.is_empty() { format!("oarchat-{fallback_id}") } else { t.to_string() }
        };
        if !crate::attachments::file_extension_lower(&base).is_empty() {
            return base;
        }
        let sniffed = crate::media::detect_mime_from_magic_bytes(bytes).unwrap_or(mime);
        if let Some(ext) = infer_ext_from_mime(sniffed).or_else(|| infer_ext_from_mime(mime)) {
            format!("{base}.{ext}")
        } else {
            base
        }
    }
    /// Strict allowlist of passive, non-executable media and document formats that
    /// may safely be handed to the OS default viewer (`ShellExecuteW` / `open` /
    /// `xdg-open`). Executables, scripts, installers, shortcuts, HTML/SVG/XML,
    /// archives, disk images, and macro-enabled Office documents are explicitly
    /// rejected so "Open with system app" can never execute an untrusted attachment.
    pub(crate) fn is_safe_system_open_file(name: &str, mime: &str) -> bool {
        let ext = crate::attachments::file_extension_lower(name);
        if ext.is_empty() {
            return false;
        }
        let m = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let is_ooxml_office = matches!(
            m.as_str(),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
                | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
                | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        );
        let forbidden_mime = matches!(
            m.as_str(),
            "text/html"
                | "application/xhtml+xml"
                | "image/svg+xml"
                | "text/xml"
                | "application/xml"
                | "text/xsl"
                | "application/xslt+xml"
                | "text/javascript"
                | "application/javascript"
                | "application/x-javascript"
                | "text/ecmascript"
                | "application/ecmascript"
                | "application/x-sh"
                | "application/x-shellscript"
                | "application/x-msdownload"
                | "application/x-dosexec"
                | "application/x-executable"
                | "application/x-mach-binary"
                | "application/x-msi"
                | "application/x-ms-shortcut"
                | "application/java-archive"
                | "application/vnd.microsoft.portable-executable"
        ) || m.ends_with("+xml")
            || m.contains("xhtml")
            || m.contains("html")
            || (!is_ooxml_office && m.contains("xml"))
            || m.contains("svg")
            || m.contains("javascript")
            || m.contains("ecmascript")
            || m.contains("macroenabled");
        if forbidden_mime {
            return false;
        }
        let generic_mime = m.is_empty() || m == "application/octet-stream";
        match ext.as_str() {
            // Safe raster images (never SVG/XML)
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "heic" | "heif" | "avif"
            | "tif" | "tiff" => generic_mime || (m.starts_with("image/") && !m.contains("svg")),
            // Audio / video
            "mp4" | "m4v" | "mov" | "webm" | "mkv" | "mp3" | "m4a" | "aac" | "ogg" | "opus"
            | "wav" | "flac" => {
                generic_mime || m.starts_with("video/") || m.starts_with("audio/")
            }
            // PDF
            "pdf" => generic_mime || m == "application/pdf",
            // Passive plain-text / structured data
            "txt" | "md" | "markdown" | "csv" | "log" | "json" | "yaml" | "yml" | "toml" => {
                generic_mime
                    || m == "text/plain"
                    || m == "text/markdown"
                    || m == "text/csv"
                    || m == "application/json"
                    || m == "application/yaml"
                    || m == "application/toml"
            }
            // Non-macro Office / OpenDocument / RTF
            "docx" => {
                generic_mime
                    || m == "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            }
            "xlsx" => {
                generic_mime
                    || m == "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
            }
            "pptx" => {
                generic_mime
                    || m == "application/vnd.openxmlformats-officedocument.presentationml.presentation"
            }
            "odt" => generic_mime || m == "application/vnd.oasis.opendocument.text",
            "ods" => generic_mime || m == "application/vnd.oasis.opendocument.spreadsheet",
            "odp" => generic_mime || m == "application/vnd.oasis.opendocument.presentation",
            "rtf" => generic_mime || m == "application/rtf" || m == "text/rtf",
            _ => false,
        }
    }

    /// Subset of [`is_safe_system_open_file`] that modern browsers render cleanly in a new tab
    /// once verified against magic-byte binary signatures (S5C-1).
    pub(crate) fn is_web_tab_previewable(name: &str, mime: &str) -> bool {
        if !is_safe_system_open_file(name, mime) {
            return false;
        }
        let ext = crate::attachments::file_extension_lower(name);
        let m = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if m.ends_with("+xml")
            || m.contains("xhtml")
            || m.contains("html")
            || m.contains("xml")
            || m.contains("svg")
        {
            return false;
        }
        matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "mp4" | "m4v" | "webm" | "mp3" | "ogg"
                | "wav" | "pdf"
        ) || matches!(
            m.as_str(),
            "image/png"
                | "image/jpeg"
                | "image/gif"
                | "image/webp"
                | "video/mp4"
                | "video/webm"
                | "audio/mpeg"
                | "audio/ogg"
                | "audio/wav"
                | "application/pdf"
        )
    }

    /// Strictly sniffs binary magic bytes and returns ONLY a static, non-executable
    /// preview MIME safe for top-level same-origin `blob:` tab navigation on `wasm32`
    /// (S5C-1). Never trusts caller- or server-declared MIME metadata.
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn sniffed_safe_web_preview_mime(bytes: &[u8]) -> Option<&'static str> {
        match crate::media::detect_mime_from_magic_bytes(bytes)? {
            m @ ("image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "application/pdf"
            | "video/mp4"
            | "video/webm"
            | "audio/mpeg"
            | "audio/ogg"
            | "audio/wav") => Some(m),
            _ => None,
        }
    }

    /// Returns whether the currently active live session still matches the
    /// `(session_gen, user_id)` captured when an async media/file transfer started.
    fn is_same_live_session(
        store: ClientStore,
        expected_sgen: u64,
        expected_uid: Option<Uuid>,
    ) -> bool {
        current_session_generation() == expected_sgen
            && store.current_user_id.get_untracked() == expected_uid
            && store.is_live_connected_untracked()
    }

    #[cfg(not(target_arch = "wasm32"))]
    static LAST_ENGINE_DATA_DIR: std::sync::Mutex<Option<std::path::PathBuf>> =
        std::sync::Mutex::new(None);

    /// Reads `nsh_core::prelude::data_dir()` strictly on the NSH Engine thread and caches
    /// the path so background `blocking(...)` tasks never invoke `prelude::data_dir()` off
    /// the Engine thread (which panics in NSH 0.10.1).
    pub(crate) fn capture_engine_data_dir() -> Option<std::path::PathBuf> {
        #[cfg(target_arch = "wasm32")]
        {
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = nsh_core::prelude::data_dir();
            if let Some(ref p) = dir
                && let Ok(mut slot) = LAST_ENGINE_DATA_DIR.lock()
            {
                *slot = Some(p.clone());
            }
            dir.or_else(|| LAST_ENGINE_DATA_DIR.lock().ok().and_then(|g| g.clone()))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    const IMG_CACHE_MAX_BYTES: u64 = 256 * 1024 * 1024;
    #[cfg(not(target_arch = "wasm32"))]
    const IMG_CACHE_TRIM_TARGET_BYTES: u64 = 192 * 1024 * 1024;
    #[cfg(not(target_arch = "wasm32"))]
    const IMG_CACHE_MAX_FILES: usize = 2000;
    #[cfg(not(target_arch = "wasm32"))]
    const IMG_CACHE_MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;
    #[cfg(not(target_arch = "wasm32"))]
    const AV_CACHE_MAX_FILES: usize = 64;
    #[cfg(not(target_arch = "wasm32"))]
    const AV_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024;
    #[cfg(not(target_arch = "wasm32"))]
    const LRU_TOUCH_AFTER_SECS: u64 = 10 * 60;
    #[cfg(not(target_arch = "wasm32"))]
    static IMG_CACHE_WRITE_COUNT: std::sync::atomic::AtomicU64 =
        std::sync::atomic::AtomicU64::new(0);
    #[cfg(not(target_arch = "wasm32"))]
    static MEDIA_CACHE_OWNER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[cfg(not(target_arch = "wasm32"))]
    #[derive(serde::Serialize, serde::Deserialize, PartialEq, Eq)]
    struct MediaCacheOwnerRecord {
        user_id: Uuid,
        origin: String,
    }

    #[cfg(all(not(target_arch = "wasm32"), not(test)))]
    fn legacy_volatile_cache_roots() -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        if cfg!(any(target_os = "macos", target_os = "ios")) {
            if let Some(h) = std::env::var("HOME")
                .ok()
                .filter(|h| !h.trim().is_empty())
            {
                let bid = if cfg!(target_os = "macos") {
                    oarchat_nshm::LegacyUpgradeIdentifiers::MACOS_BUNDLE_ID
                } else {
                    oarchat_nshm::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID
                };
                out.push(
                    std::path::PathBuf::from(h)
                        .join("Library")
                        .join("Caches")
                        .join(bid),
                );
            }
        } else if cfg!(target_os = "windows") {
            if let Some(d) = oarchat_nshm::platform_app_data_dir() {
                out.push(d.join("cache"));
            }
        } else if !cfg!(target_os = "android") {
            if let Some(d) = std::env::var("XDG_CACHE_HOME")
                .ok()
                .filter(|d| !d.trim().is_empty())
            {
                out.push(std::path::PathBuf::from(d).join("oarchat"));
            }
            if let Some(h) = std::env::var("HOME")
                .ok()
                .filter(|h| !h.trim().is_empty())
            {
                let p = std::path::PathBuf::from(h).join(".cache").join("oarchat");
                if !out.contains(&p) {
                    out.push(p);
                }
            }
        }
        out
    }

    /// Resolves the persistent, OS-update-safe user-private media cache root inside
    /// `${dataDir}/media-cache` (with `platform_app_data_dir()/media-cache` fallback)
    /// and marks it excluded from Apple cloud/Time Machine backups so OS app updates
    /// never wipe cached avatars, photos, thumbnails, or audio/video files.
    #[cfg(not(target_arch = "wasm32"))]
    fn private_user_cache_root(
        engine_data_dir: Option<&std::path::Path>,
    ) -> Result<std::path::PathBuf, String> {
        let data_root = engine_data_dir
            .map(std::path::Path::to_path_buf)
            .or_else(|| LAST_ENGINE_DATA_DIR.lock().ok().and_then(|g| g.clone()))
            .or_else(oarchat_nshm::platform_app_data_dir)
            .ok_or_else(|| "missing persistent app data dir".to_string())?;
        let base = data_root.join("media-cache");
        ensure_private_dir(&base)?;
        oarchat_nshm::exclude_path_from_backup(&base);
        Ok(base)
    }

    pub(crate) fn file_img_cache_key(file_id: Uuid, variant: &str) -> String {
        let safe_var: String = variant
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .take(24)
            .collect();
        let var = if safe_var.is_empty() {
            "original"
        } else {
            safe_var.as_str()
        };
        format!("f_{file_id}_{var}")
    }

    #[cfg(target_arch = "wasm32")]
    const WEB_MEDIA_CACHE_NAME: &str = "oarchat-media-v1";
    #[cfg(target_arch = "wasm32")]
    const WEB_MEDIA_CACHE_MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;
    #[cfg(target_arch = "wasm32")]
    const WEB_MEDIA_CACHE_MAX_ENTRIES: usize = 256;
    #[cfg(target_arch = "wasm32")]
    const WEB_MEDIA_CACHE_MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

    #[cfg(target_arch = "wasm32")]
    fn web_media_cache_url(owner_uid: Uuid, origin: &str, cache_key: &str) -> Option<String> {
        use sha2::{Digest as _, Sha256};
        let norm_origin = crate::state::normalize_api_origin(origin);
        if owner_uid.is_nil() || norm_origin.is_empty() || cache_key.is_empty() {
            return None;
        }
        let digest = Sha256::digest(format!("{owner_uid}|{norm_origin}").as_bytes());
        let mut owner_hex = String::with_capacity(32);
        for b in &digest[..16] {
            use std::fmt::Write as _;
            let _ = write!(&mut owner_hex, "{b:02x}");
        }
        Some(format!("/__oarchat_media_cache__/{owner_hex}/{cache_key}"))
    }

    #[cfg(target_arch = "wasm32")]
    async fn web_open_media_cache() -> Option<web_sys::Cache> {
        use wasm_bindgen::JsCast as _;
        let win = web_sys::window()?;
        let caches = win.caches().ok()?;
        let val = crate::media::await_js_promise(caches.open(WEB_MEDIA_CACHE_NAME))
            .await
            .ok()?;
        val.dyn_into::<web_sys::Cache>().ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn web_media_cache_read(
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
    ) -> Option<(Vec<u8>, Option<String>)> {
        use wasm_bindgen::JsCast as _;
        let url = web_media_cache_url(owner_uid, origin, cache_key)?;
        let cache = web_open_media_cache().await?;
        let val = crate::media::await_js_promise(cache.match_with_str(&url))
            .await
            .ok()?;
        if val.is_undefined() || val.is_null() {
            return None;
        }
        let resp: web_sys::Response = val.dyn_into().ok()?;
        let mime = resp.headers().get("content-type").ok().flatten();
        let ab_promise = resp.array_buffer().ok()?;
        let ab = crate::media::await_js_promise(ab_promise).await.ok()?;
        let u8arr = js_sys::Uint8Array::new(&ab);
        let len = u8arr.byte_length() as usize;
        if len == 0 || len > WEB_MEDIA_CACHE_MAX_ENTRY_BYTES {
            return None;
        }
        let mut out = vec![0u8; len];
        u8arr.copy_to(&mut out);
        Some((out, mime))
    }

    #[cfg(target_arch = "wasm32")]
    async fn web_media_cache_response_len(resp: &web_sys::Response) -> u64 {
        use wasm_bindgen::JsCast as _;
        if let Some(len) = resp
            .headers()
            .get("content-length")
            .ok()
            .flatten()
            .and_then(|s| s.trim().parse::<u64>().ok())
        {
            return len;
        }
        if let Ok(blob_p) = resp.blob()
            && let Ok(blob_val) = crate::media::await_js_promise(blob_p).await
            && let Ok(blob) = blob_val.dyn_into::<web_sys::Blob>()
        {
            return blob.size().max(0.0) as u64;
        }
        0
    }

    #[cfg(target_arch = "wasm32")]
    async fn web_media_cache_prune(cache: &web_sys::Cache) {
        use wasm_bindgen::JsCast as _;
        let Ok(keys_val) = crate::media::await_js_promise(cache.keys()).await else {
            return;
        };
        let arr = js_sys::Array::from(&keys_val);
        let len = arr.length() as usize;
        if len <= 16 {
            return;
        }
        let perf = web_sys::window().and_then(|w| w.performance());
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let mut entries: Vec<(web_sys::Request, u64)> = Vec::with_capacity(len);
        let mut total_bytes: u64 = 0;
        for req_val in arr.iter() {
            let Ok(req) = req_val.dyn_into::<web_sys::Request>() else {
                continue;
            };
            let entry_len = if let Ok(resp_val) =
                crate::media::await_js_promise(cache.match_with_request(&req)).await
                && let Ok(resp) = resp_val.dyn_into::<web_sys::Response>()
            {
                web_media_cache_response_len(&resp).await
            } else {
                0
            };
            total_bytes = total_bytes.saturating_add(entry_len);
            entries.push((req, entry_len));
            if let Some(ref p) = perf
                && p.now() - t0 >= 3.5
            {
                nsh_core::prelude::next_frame().await;
                t0 = p.now();
            }
        }
        let mut remaining = entries.len();
        for (req, entry_len) in entries {
            if remaining <= WEB_MEDIA_CACHE_MAX_ENTRIES
                && total_bytes <= WEB_MEDIA_CACHE_MAX_TOTAL_BYTES
            {
                break;
            }
            let _ = crate::media::await_js_promise(cache.delete_with_request(&req)).await;
            remaining = remaining.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(entry_len);
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn web_media_cache_write(
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
        mime: &str,
        bytes: &[u8],
    ) {
        if bytes.is_empty() || bytes.len() > WEB_MEDIA_CACHE_MAX_ENTRY_BYTES {
            return;
        }
        let Some(url) = web_media_cache_url(owner_uid, origin, cache_key) else {
            return;
        };
        let Some(cache) = web_open_media_cache().await else {
            return;
        };
        let Ok(headers) = web_sys::Headers::new() else {
            return;
        };
        let _ = headers.set("Content-Type", mime);
        let _ = headers.set("Content-Length", &bytes.len().to_string());
        let _ = headers.set("Cache-Control", "private, max-age=2592000, immutable");
        let init = web_sys::ResponseInit::new();
        init.set_status(200);
        init.set_headers(&headers);
        let mut owned = bytes.to_vec();
        let Ok(resp) = web_sys::Response::new_with_opt_u8_array_and_init(Some(&mut owned), &init)
        else {
            return;
        };
        let _ = crate::media::await_js_promise(cache.put_with_str(&url, &resp)).await;
        web_media_cache_prune(&cache).await;
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn web_media_cache_evict_file_ids(file_ids: Vec<Uuid>) {
        use wasm_bindgen::JsCast as _;
        if file_ids.is_empty() {
            return;
        }
        let needles: Vec<(String, String)> = file_ids
            .into_iter()
            .filter(|id| !id.is_nil())
            .map(|id| (format!("f_{id}_"), format!("/{id}")))
            .collect();
        if needles.is_empty() {
            return;
        }
        let Some(cache) = web_open_media_cache().await else {
            return;
        };
        let Ok(keys_val) = crate::media::await_js_promise(cache.keys()).await else {
            return;
        };
        let arr = js_sys::Array::from(&keys_val);
        for req_val in arr.iter() {
            let Ok(req) = req_val.dyn_into::<web_sys::Request>() else {
                continue;
            };
            let url = req.url();
            if needles
                .iter()
                .any(|(img_pat, id_pat)| url.contains(img_pat) || url.contains(id_pat))
            {
                let _ = crate::media::await_js_promise(cache.delete_with_request(&req)).await;
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn web_media_cache_purge() {
        let Some(win) = web_sys::window() else {
            return;
        };
        let Ok(caches) = win.caches() else {
            return;
        };
        let _ = crate::media::await_js_promise(caches.delete(WEB_MEDIA_CACHE_NAME)).await;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_safe_cache_key(key: &str) -> bool {
        !key.is_empty()
            && key.len() <= 96
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn touch_mtime_if_stale(path: &std::path::Path) {
        let Ok(meta) = std::fs::metadata(path) else {
            return;
        };
        let stale = meta
            .modified()
            .ok()
            .and_then(|m| std::time::SystemTime::now().duration_since(m).ok())
            .is_none_or(|age| age.as_secs() >= LRU_TOUCH_AFTER_SECS);
        if stale
            && let Ok(f) = std::fs::OpenOptions::new().write(true).open(path)
        {
            let _ = f.set_modified(std::time::SystemTime::now());
        }
    }

    /// Fail-closed multi-account / multi-origin ownership guard for disk media caches.
    /// Purges all cached media in `root` whenever `owner.json` is missing/corrupt on write
    /// or belongs to a different `(user_id, origin)`.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ensure_media_cache_owner_in(
        root: &std::path::Path,
        user_id: Uuid,
        origin: &str,
        create_if_missing: bool,
    ) -> bool {
        let norm_origin = crate::state::normalize_api_origin(origin);
        if user_id.is_nil() || norm_origin.is_empty() {
            return false;
        }
        let _guard = MEDIA_CACHE_OWNER_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let owner_path = root.join("owner.json");
        if let Ok(meta) = std::fs::symlink_metadata(&owner_path) {
            if meta.file_type().is_symlink() {
                let _ = purge_private_media_caches_in_dir(root);
                return false;
            }
            if let Ok(raw) = std::fs::read_to_string(&owner_path)
                && let Ok(rec) = serde_json::from_str::<MediaCacheOwnerRecord>(&raw)
                && rec.user_id == user_id
                && crate::state::normalize_api_origin(&rec.origin) == norm_origin
            {
                return true;
            }
            // Different user/origin or corrupt stamp: purge fail-closed before proceeding.
            let _ = purge_private_media_caches_in_dir(root);
        } else if create_if_missing {
            // Unowned pre-existing cache directories must be purged before stamping a new owner.
            for sub in [
                "img-cache",
                "img-cache-inflight",
                "av-cache",
                "av-cache-inflight",
            ] {
                let d = root.join(sub);
                if d.exists() {
                    let _ = std::fs::remove_dir_all(&d);
                }
            }
        } else {
            return false;
        }
        if !create_if_missing {
            return false;
        }
        if ensure_private_dir(root).is_err() {
            return false;
        }
        let rec = MediaCacheOwnerRecord {
            user_id,
            origin: norm_origin,
        };
        let Ok(bytes) = serde_json::to_vec(&rec) else {
            return false;
        };
        let tmp = root.join(format!("owner-{}.tmp", Uuid::new_v4()));
        if write_private_file_bytes(&tmp, &bytes).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        if std::fs::rename(&tmp, &owner_path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return false;
        }
        true
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prune_img_cache_dir_with_limits(
        dir: &std::path::Path,
        keep_path: &std::path::Path,
        max_files: usize,
        max_bytes: u64,
        trim_target_bytes: u64,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut total_bytes: u64 = 0;
        let mut total_count: usize = 0;
        let mut evictable: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = Vec::new();
        for e in entries.flatten() {
            let p = e.path();
            let Ok(meta) = e.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            total_bytes = total_bytes.saturating_add(len);
            total_count = total_count.saturating_add(1);
            if p != keep_path {
                let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                evictable.push((mtime, len, p));
            }
        }
        if total_count <= max_files && total_bytes <= max_bytes {
            return;
        }
        evictable.sort_by_key(|(t, _, _)| *t);
        let byte_goal = if total_bytes > max_bytes {
            trim_target_bytes.min(max_bytes)
        } else {
            max_bytes
        };
        for (_, len, old) in evictable {
            if total_count <= max_files && total_bytes <= byte_goal {
                break;
            }
            if std::fs::remove_file(&old).is_ok() {
                total_count = total_count.saturating_sub(1);
                total_bytes = total_bytes.saturating_sub(len);
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) type CachedImageRead = (String, usize, Option<(u32, u32)>);

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read_img_media_cache_raw_in(
        root: &std::path::Path,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
    ) -> Option<(Vec<u8>, &'static str)> {
        if !is_safe_cache_key(cache_key)
            || !ensure_media_cache_owner_in(root, owner_uid, origin, false)
        {
            return None;
        }
        let path = root.join("img-cache").join(format!("{cache_key}.cache"));
        let meta = std::fs::symlink_metadata(&path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            return None;
        }
        let file_len = meta.len() as usize;
        if file_len == 0 || file_len > IMG_CACHE_MAX_ENTRY_BYTES {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        let bytes = std::fs::read(&path).ok()?;
        if bytes.is_empty() || bytes.len() > IMG_CACHE_MAX_ENTRY_BYTES {
            return None;
        }
        let Some(mime) = oarchat_ui::detect_safe_raster_image_mime(&bytes) else {
            let _ = std::fs::remove_file(&path);
            return None;
        };
        touch_mtime_if_stale(&path);
        Some((bytes, mime))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read_img_media_cache_raw_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
    ) -> Option<(Vec<u8>, &'static str)> {
        let root = private_user_cache_root(engine_data_dir).ok()?;
        read_img_media_cache_raw_in(&root, owner_uid, origin, cache_key)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read_img_media_cache_in(
        root: &std::path::Path,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
        fallback_mime: &str,
        probe_dims: bool,
    ) -> Option<CachedImageRead> {
        let _ = fallback_mime;
        let (bytes, mime) = read_img_media_cache_raw_in(root, owner_uid, origin, cache_key)?;
        let dims = probe_dims
            .then(|| crate::link_preview::probe_image_dimensions(&bytes))
            .flatten();
        let data_uri = crate::media::bytes_to_data_uri(mime, &bytes);
        Some((data_uri, bytes.len(), dims))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn read_img_media_cache_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
        fallback_mime: &str,
        probe_dims: bool,
    ) -> Option<CachedImageRead> {
        let root = private_user_cache_root(engine_data_dir).ok()?;
        read_img_media_cache_in(&root, owner_uid, origin, cache_key, fallback_mime, probe_dims)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_img_media_cache_in_with_limits(
        root: &std::path::Path,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
        bytes: &[u8],
        max_files: usize,
        max_bytes: u64,
        trim_target_bytes: u64,
    ) -> Result<(), String> {
        if bytes.is_empty() || bytes.len() > IMG_CACHE_MAX_ENTRY_BYTES {
            return Err("image cache entry out of bounds".into());
        }
        if !is_safe_cache_key(cache_key) {
            return Err("invalid image cache key".into());
        }
        if !ensure_media_cache_owner_in(root, owner_uid, origin, true) {
            return Err("invalid media cache owner".into());
        }
        let img_dir = root.join("img-cache");
        let inflight_dir = root.join("img-cache-inflight");
        ensure_private_dir(&img_dir)?;
        ensure_private_dir(&inflight_dir)?;
        let final_path = img_dir.join(format!("{cache_key}.cache"));
        if let Ok(meta) = std::fs::symlink_metadata(&final_path)
            && meta.file_type().is_symlink()
        {
            return Err("refusing symlinked image cache file".into());
        }
        let part_path = inflight_dir.join(format!("{cache_key}-{}.part", Uuid::new_v4()));
        write_private_file_bytes(&part_path, bytes)?;
        if let Err(e) = std::fs::rename(&part_path, &final_path) {
            let _ = std::fs::remove_file(&part_path);
            return Err(e.to_string());
        }
        let n = IMG_CACHE_WRITE_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if n.is_multiple_of(16)
            || bytes.len() >= 512 * 1024
            || max_files < IMG_CACHE_MAX_FILES
            || max_bytes < IMG_CACHE_MAX_BYTES
        {
            prune_img_cache_dir_with_limits(
                &img_dir,
                &final_path,
                max_files,
                max_bytes,
                trim_target_bytes,
            );
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn write_img_media_cache_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        cache_key: &str,
        bytes: &[u8],
    ) -> Result<(), String> {
        let root = private_user_cache_root(engine_data_dir)?;
        write_img_media_cache_in_with_limits(
            &root,
            owner_uid,
            origin,
            cache_key,
            bytes,
            IMG_CACHE_MAX_FILES,
            IMG_CACHE_MAX_BYTES,
            IMG_CACHE_TRIM_TARGET_BYTES,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lookup_av_media_cache_path_in(
        root: &std::path::Path,
        owner_uid: Uuid,
        origin: &str,
        file_id: Uuid,
        mime: &str,
    ) -> Option<std::path::PathBuf> {
        if !ensure_media_cache_owner_in(root, owner_uid, origin, false) {
            return None;
        }
        let av_dir = root.join("av-cache");
        if !av_dir.is_dir() {
            return None;
        }
        let preferred = infer_ext_from_mime(mime);
        const FALLBACK_AV_EXTS: &[&str] = &[
            "mp4", "mov", "webm", "m4v", "mkv", "avi", "m4a", "mp3", "ogg", "opus", "wav", "flac",
            "aac",
        ];
        for ext in preferred.into_iter().chain(FALLBACK_AV_EXTS.iter().copied()) {
            let p = av_dir.join(format!("{file_id}.{ext}"));
            if let Ok(meta) = std::fs::symlink_metadata(&p)
                && !meta.file_type().is_symlink()
                && meta.is_file()
                && meta.len() > 0
            {
                touch_mtime_if_stale(&p);
                return Some(p);
            }
        }
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lookup_av_media_cache_path_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        file_id: Uuid,
        mime: &str,
    ) -> Option<std::path::PathBuf> {
        let root = private_user_cache_root(engine_data_dir).ok()?;
        lookup_av_media_cache_path_in(&root, owner_uid, origin, file_id, mime)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lookup_av_media_cache_file_in(
        root: &std::path::Path,
        owner_uid: Uuid,
        origin: &str,
        file_id: Uuid,
        mime: &str,
    ) -> Option<String> {
        lookup_av_media_cache_path_in(root, owner_uid, origin, file_id, mime)
            .map(|p| path_to_file_url(&p))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn lookup_av_media_cache_file_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        file_id: Uuid,
        mime: &str,
    ) -> Option<String> {
        let root = private_user_cache_root(engine_data_dir).ok()?;
        lookup_av_media_cache_file_in(&root, owner_uid, origin, file_id, mime)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn sync_media_cache_owner_async(user_id: Uuid, origin: String) {
        if cfg!(test) || user_id.is_nil() || origin.is_empty() {
            return;
        }
        let engine_data_dir = capture_engine_data_dir();
        spawn_app(async move {
            let _ = nsh_core::prelude::blocking(move || {
                if let Ok(root) = private_user_cache_root(engine_data_dir.as_deref()) {
                    let _ = ensure_media_cache_owner_in(&root, user_id, &origin, true);
                }
            })
            .await;
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ensure_private_dir(dir: &std::path::Path) -> Result<(), String> {
        if let Ok(meta) = std::fs::symlink_metadata(dir) {
            if meta.file_type().is_symlink() {
                return Err("refusing symlinked cache directory".into());
            }
            if !meta.is_dir() {
                return Err("cache path is not a directory".into());
            }
        } else {
            let mut builder = std::fs::DirBuilder::new();
            builder.recursive(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt as _;
                builder.mode(0o700);
            }
            builder.create(dir).map_err(|e| e.to_string())?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn private_user_cache_dir(
        subdir: &str,
        engine_data_dir: Option<&std::path::Path>,
    ) -> Result<std::path::PathBuf, String> {
        let dir = private_user_cache_root(engine_data_dir)?.join(subdir);
        ensure_private_dir(&dir)?;
        Ok(dir)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn create_private_file(path: &std::path::Path) -> Result<std::fs::File, String> {
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err("refusing symlinked cache file".into());
            }
            let _ = std::fs::remove_file(path);
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let file = opts.open(path).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        Ok(file)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn write_private_file_bytes(path: &std::path::Path, bytes: &[u8]) -> Result<(), String> {
        use std::io::Write as _;
        let mut f = create_private_file(path)?;
        f.write_all(bytes).map_err(|e| e.to_string())?;
        f.flush().map_err(|e| e.to_string())
    }

    /// Allocates an isolated per-operation subdirectory (`<staging_dir>/<uuid>/<safe_name>`)
    /// so concurrent saves/shares/opens of different attachments with the same filename never
    /// overwrite each other while still preserving the real display filename for OS pickers
    /// and `FilesProvider` (`OpenableColumns.DISPLAY_NAME`).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn create_isolated_handoff_path(
        staging_dir: &std::path::Path,
        safe_name: &str,
    ) -> Result<(std::path::PathBuf, std::path::PathBuf), String> {
        ensure_private_dir(staging_dir)?;
        let op_dir = staging_dir.join(Uuid::new_v4().to_string());
        ensure_private_dir(&op_dir)?;
        let target = op_dir.join(safe_name);
        Ok((op_dir, target))
    }

    /// Removes a staged handoff file and reclaims its empty per-operation UUID parent directory.
    #[cfg(not(target_arch = "wasm32"))]
    fn remove_staged_handoff_file(path: &std::path::Path) {
        let _ = std::fs::remove_file(path);
        if let Some(parent) = path.parent()
            && parent
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| Uuid::parse_str(name).is_ok())
        {
            let _ = std::fs::remove_dir(parent);
        }
    }

    /// Offloads staged handoff file and UUID parent directory cleanup off the Engine thread.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn spawn_remove_staged_handoff_file(path: std::path::PathBuf) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(move || {
                    remove_staged_handoff_file(&path);
                })
                .await;
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = path;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn prune_handoff_dir(dir: &std::path::Path, keep: Option<&std::path::Path>) {
        let now = std::time::SystemTime::now();
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        let mut live: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
        for entry in entries.flatten() {
            let p = entry.path();
            if keep.is_some_and(|k| k == p) {
                continue;
            }
            // Never evict in-progress `.part` downloads even if a caller places one here.
            if p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("part"))
            {
                continue;
            }
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .unwrap_or(std::time::UNIX_EPOCH);
            let stale = now
                .duration_since(mtime)
                .is_ok_and(|age| age > Duration::from_secs(600));
            if stale {
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            } else {
                live.push((mtime, p));
            }
        }
        const MAX_HANDOFF_ITEMS: usize = 8;
        if live.len() > MAX_HANDOFF_ITEMS {
            live.sort_by_key(|(t, _)| *t);
            let excess = live.len() - MAX_HANDOFF_ITEMS;
            for (_, old) in live.into_iter().take(excess) {
                if old.is_dir() {
                    let _ = std::fs::remove_dir_all(&old);
                } else {
                    let _ = std::fs::remove_file(&old);
                }
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn purge_private_media_caches_in_dir(root: &std::path::Path) -> Result<(), String> {
        let mut first_err: Option<String> = None;
        for sub in [
            "img-cache",
            "img-cache-inflight",
            "av-cache",
            "av-cache-inflight",
            "share",
            "share-inflight",
        ] {
            let d = root.join(sub);
            if d.exists()
                && let Err(e) = std::fs::remove_dir_all(&d)
                && first_err.is_none()
            {
                first_err = Some(e.to_string());
            }
        }
        let owner_file = root.join("owner.json");
        if owner_file.exists()
            && let Err(e) = std::fs::remove_file(&owner_file)
            && first_err.is_none()
        {
            first_err = Some(e.to_string());
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Seeds the persistent thumbnail cache (`img-cache` / Browser Cache API) for a
    /// freshly extracted video poster so reloading or revisiting chat hits 100% locally.
    fn seed_uploaded_thumbnail_cache_async(
        store: ClientStore,
        file_id: Uuid,
        mime: &'static str,
        bytes: Vec<u8>,
    ) {
        if bytes.is_empty() {
            return;
        }
        let Some(owner_uid) = store.current_user_id.get_untracked() else {
            return;
        };
        let norm_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        if norm_origin.is_empty() {
            return;
        }
        let sgen = current_session_generation();
        let cache_key = file_img_cache_key(file_id, "thumbnail");
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = mime;
            if cfg!(test) {
                return;
            }
            let engine_data_dir = capture_engine_data_dir();
            spawn_app(async move {
                if current_session_generation() != sgen {
                    return;
                }
                let _ = nsh_core::prelude::blocking(move || {
                    let _ = write_img_media_cache_with_root(
                        engine_data_dir.as_deref(),
                        owner_uid,
                        &norm_origin,
                        &cache_key,
                        &bytes,
                    );
                })
                .await;
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            spawn_app(async move {
                if current_session_generation() != sgen {
                    return;
                }
                web_media_cache_write(owner_uid, &norm_origin, &cache_key, mime, &bytes).await;
            });
        }
    }

    /// Seeds the persistent local media cache (`img-cache` / `av-cache` on native, Browser
    /// Cache API `oarchat-media-v1` on Web) immediately after an attachment upload completes so
    /// even the very first reload or app update after sending hits 100% locally with 0 downloads.
    fn seed_uploaded_media_cache_async(
        store: ClientStore,
        file_id: Uuid,
        mime: String,
        bytes: std::sync::Arc<Vec<u8>>,
    ) {
        if bytes.is_empty() {
            return;
        }
        let Some(owner_uid) = store.current_user_id.get_untracked() else {
            return;
        };
        let norm_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        if norm_origin.is_empty() {
            return;
        }
        let eff_mime = crate::media::detect_mime_from_magic_bytes(&bytes)
            .map(str::to_string)
            .unwrap_or(mime);
        let lower = eff_mime.to_ascii_lowercase();
        let is_img = lower.starts_with("image/") && !lower.contains("svg");
        let is_av = lower.starts_with("video/") || lower.starts_with("audio/");
        if !is_img && !is_av {
            return;
        }
        let sgen = current_session_generation();
        #[cfg(not(target_arch = "wasm32"))]
        {
            if cfg!(test) {
                return;
            }
            let engine_data_dir = capture_engine_data_dir();
            spawn_app(async move {
                if current_session_generation() != sgen {
                    return;
                }
                let evicted_av_ids = nsh_core::prelude::blocking(move || {
                    if is_img && bytes.len() <= IMG_CACHE_MAX_ENTRY_BYTES {
                        let orig_key = file_img_cache_key(file_id, "original");
                        let _ = write_img_media_cache_with_root(
                            engine_data_dir.as_deref(),
                            owner_uid,
                            &norm_origin,
                            &orig_key,
                            &bytes,
                        );
                        if bytes.len() <= 4 * 1024 * 1024 {
                            let thumb_key = file_img_cache_key(file_id, "thumbnail");
                            let _ = write_img_media_cache_with_root(
                                engine_data_dir.as_deref(),
                                owner_uid,
                                &norm_origin,
                                &thumb_key,
                                &bytes,
                            );
                        }
                        Vec::new()
                    } else if is_av {
                        write_av_media_cache_file_with_root(
                            engine_data_dir.as_deref(),
                            owner_uid,
                            &norm_origin,
                            file_id,
                            &eff_mime,
                            &bytes,
                        )
                        .map_or_else(Vec::new, |(_, evicted)| evicted)
                    } else {
                        Vec::new()
                    }
                })
                .await
                .unwrap_or_default();
                if !evicted_av_ids.is_empty() && current_session_generation() == sgen {
                    store.resolved_file_urls.retain_with(
                        |(fid, _), _| !evicted_av_ids.contains(fid),
                        |old| crate::state::revoke_blob_url_if_needed(old.as_str()),
                    );
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            if is_img && bytes.len() <= WEB_MEDIA_CACHE_MAX_ENTRY_BYTES {
                spawn_app(async move {
                    if current_session_generation() != sgen {
                        return;
                    }
                    let orig_key = file_img_cache_key(file_id, "original");
                    web_media_cache_write(owner_uid, &norm_origin, &orig_key, &eff_mime, &bytes)
                        .await;
                    if bytes.len() <= 4 * 1024 * 1024 {
                        let thumb_key = file_img_cache_key(file_id, "thumbnail");
                        web_media_cache_write(
                            owner_uid,
                            &norm_origin,
                            &thumb_key,
                            &eff_mime,
                            &bytes,
                        )
                        .await;
                    }
                });
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn measure_dir_bytes(dir: &std::path::Path) -> u64 {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut total: u64 = 0;
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                total = total.saturating_add(measure_dir_bytes(&path));
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
        total
    }

    #[cfg(target_arch = "wasm32")]
    async fn web_media_cache_measure_bytes() -> u64 {
        use wasm_bindgen::JsCast as _;
        let Some(cache) = web_open_media_cache().await else {
            return 0;
        };
        let Ok(keys_val) = crate::media::await_js_promise(cache.keys()).await else {
            return 0;
        };
        let arr = js_sys::Array::from(&keys_val);
        let perf = web_sys::window().and_then(|w| w.performance());
        let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
        let mut total: u64 = 0;
        for req_val in arr.iter().take(512) {
            let Ok(req) = req_val.dyn_into::<web_sys::Request>() else {
                continue;
            };
            let Ok(resp_val) = crate::media::await_js_promise(cache.match_with_request(&req)).await
            else {
                continue;
            };
            let Ok(resp) = resp_val.dyn_into::<web_sys::Response>() else {
                continue;
            };
            total = total.saturating_add(web_media_cache_response_len(&resp).await);
            if let Some(ref p) = perf
                && p.now() - t0 >= 3.5
            {
                nsh_core::prelude::next_frame().await;
                t0 = p.now();
            }
        }
        total
    }

    /// Asynchronously measures the app's persistent local cache footprint (SQLite + disk
    /// `img-cache`/`av-cache` on native; IndexedDB + `oarchat-media-v1` Cache API on Web)
    /// off the UI thread so `Settings → About → Data & Cache` can display an accurate size.
    pub fn refresh_local_cache_size(store: ClientStore) {
        let sgen = current_session_generation();
        #[cfg(not(target_arch = "wasm32"))]
        {
            if cfg!(test) {
                return;
            }
            let engine_data_dir = capture_engine_data_dir();
            spawn_app(async move {
                let bytes = nsh_core::prelude::blocking(move || {
                    let mut total: u64 = 0;
                    if let Ok(root) = private_user_cache_root(engine_data_dir.as_deref()) {
                        for sub in ["img-cache", "av-cache", "share"] {
                            total = total.saturating_add(measure_dir_bytes(&root.join(sub)));
                        }
                    }
                    if let Some(app_dir) = oarchat_nshm::platform_app_data_dir() {
                        for fname in [
                            "oarchat_nsh.sqlite",
                            "oarchat_nsh.sqlite-wal",
                            "oarchat_nsh.sqlite-shm",
                        ] {
                            if let Ok(m) = std::fs::metadata(app_dir.join(fname)) {
                                total = total.saturating_add(m.len());
                            }
                        }
                    }
                    total
                })
                .await
                .unwrap_or(0);
                if current_session_generation() == sgen {
                    store.local_cache_size_bytes.set(Some(bytes));
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            spawn_app(async move {
                let media_b = web_media_cache_measure_bytes().await;
                let idb_b = crate::local_cache::web_idb_measure_bytes().await;
                if current_session_generation() == sgen {
                    store
                        .local_cache_size_bytes
                        .set(Some(media_b.saturating_add(idb_b)));
                }
            });
        }
    }

    /// Asynchronously reclaims all user-private cached media & handoff staging files
    /// (including `img-cache`, `av-cache`, and in-flight partial files). Must receive
    /// `engine_data_dir` captured on the Engine thread.
    pub(crate) async fn purge_private_media_caches_async(
        engine_data_dir: Option<std::path::PathBuf>,
    ) -> Result<(), String> {
        #[cfg(all(not(target_arch = "wasm32"), not(test)))]
        {
            nsh_core::prelude::blocking(move || -> Result<(), String> {
                let res = match private_user_cache_root(engine_data_dir.as_deref()) {
                    Ok(root) => purge_private_media_caches_in_dir(&root),
                    Err(_) => Ok(()),
                };
                // Also sweep legacy volatile cache dirs left behind by pre-upgrade installs.
                for legacy in legacy_volatile_cache_roots() {
                    let _ = purge_private_media_caches_in_dir(&legacy);
                }
                res
            })
            .await
            .map_err(|_| "media cache cleanup task failed".to_string())?
        }
        #[cfg(target_arch = "wasm32")]
        {
            let _ = engine_data_dir;
            web_media_cache_purge().await;
            Ok(())
        }
        #[cfg(all(not(target_arch = "wasm32"), test))]
        {
            let _ = engine_data_dir;
            Ok(())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn evict_cached_media_for_file_ids_in_dir(
        root: &std::path::Path,
        file_ids: &[Uuid],
    ) -> usize {
        let ids: Vec<String> = file_ids
            .iter()
            .filter(|id| !id.is_nil())
            .map(ToString::to_string)
            .collect();
        if ids.is_empty() {
            return 0;
        }
        let mut removed = 0usize;
        for (sub, mode) in [
            ("img-cache", 0u8),
            ("img-cache-inflight", 0u8),
            ("av-cache", 1u8),
            ("av-cache-inflight", 1u8),
            ("share", 2u8),
            ("share-inflight", 2u8),
        ] {
            let dir = root.join(sub);
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(fname) = name.to_str() else {
                    continue;
                };
                let matches = match mode {
                    0 => ids.iter().any(|id| {
                        fname
                            .strip_prefix("f_")
                            .and_then(|rest| rest.strip_prefix(id.as_str()))
                            .is_some_and(|rest| rest.starts_with('_'))
                    }),
                    1 => ids.iter().any(|id| {
                        fname
                            .strip_prefix(id.as_str())
                            .is_some_and(|rest| rest.starts_with('.') || rest.starts_with('-'))
                    }),
                    _ => ids.iter().any(|id| fname.contains(id.as_str())),
                };
                if matches && std::fs::remove_file(entry.path()).is_ok() {
                    removed += 1;
                }
            }
        }
        removed
    }

    /// Evicts cached media artifacts (`img-cache`, `av-cache`, `share` staging on native;
    /// `oarchat-media-v1` Cache API on Web) for revoked or deleted file IDs off the UI thread.
    pub(crate) fn evict_cached_media_for_file_ids(file_ids: Vec<Uuid>) {
        let mut dedup: Vec<Uuid> = file_ids.into_iter().filter(|id| !id.is_nil()).collect();
        dedup.sort_unstable();
        dedup.dedup();
        if dedup.is_empty() {
            return;
        }
        #[cfg(all(not(target_arch = "wasm32"), not(test)))]
        {
            let engine_data_dir = capture_engine_data_dir();
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(move || {
                    if let Ok(root) = private_user_cache_root(engine_data_dir.as_deref()) {
                        let _ = evict_cached_media_for_file_ids_in_dir(&root, &dedup);
                    }
                    for legacy in legacy_volatile_cache_roots() {
                        let _ = evict_cached_media_for_file_ids_in_dir(&legacy, &dedup);
                    }
                })
                .await;
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            spawn_app(async move {
                web_media_cache_evict_file_ids(dedup).await;
            });
        }
        #[cfg(all(not(target_arch = "wasm32"), test))]
        {
            let _ = dedup;
        }
    }

    /// Reclaims all user-private cached media & handoff staging files on sign-out or
    /// account switch so private attachments never linger on disk across sessions.
    pub(crate) fn purge_private_media_caches() {
        #[cfg(all(not(target_arch = "wasm32"), not(test)))]
        {
            let engine_data_dir = capture_engine_data_dir();
            spawn_app(async move {
                let _ = purge_private_media_caches_async(engine_data_dir).await;
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            spawn_app(async move {
                web_media_cache_purge().await;
            });
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn file_url_to_path(url: &str) -> Option<std::path::PathBuf> {
        let rest = url.strip_prefix("file://")?;
        let raw_path = rest.strip_prefix("localhost").unwrap_or(rest);
        let mut decoded = Vec::with_capacity(raw_path.len());
        let bytes = raw_path.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let (Some(hi), Some(lo)) = (
                    (bytes[i + 1] as char).to_digit(16),
                    (bytes[i + 2] as char).to_digit(16),
                )
            {
                decoded.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
            decoded.push(bytes[i]);
            i += 1;
        }
        let path_str = String::from_utf8(decoded).ok()?;
        #[cfg(windows)]
        let path_str = path_str
            .strip_prefix('/')
            .filter(|s| s.as_bytes().get(1) == Some(&b':'))
            .map(|s| s.replace('/', "\\"))
            .unwrap_or(path_str);
        Some(std::path::PathBuf::from(path_str))
    }

    /// Verifies that a local `file://` URL still points to an existing regular file on disk.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) fn file_url_exists_on_disk(url: &str) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            let _ = url;
            false
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            file_url_to_path(url).is_some_and(|p| p.is_file())
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn prune_av_cache_dir_with_limits(
        dir: &std::path::Path,
        keep_path: &std::path::Path,
        max_other_files: usize,
        max_total_bytes: u64,
    ) -> Vec<Uuid> {
        let mut evicted_ids = Vec::new();
        if let Ok(entries) = std::fs::read_dir(dir) {
            let mut total_bytes: u64 = std::fs::metadata(keep_path).map(|m| m.len()).unwrap_or(0);
            let mut items: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if p == keep_path {
                        return None;
                    }
                    let meta = e.metadata().ok()?;
                    if !meta.is_file() {
                        return None;
                    }
                    let len = meta.len();
                    total_bytes = total_bytes.saturating_add(len);
                    let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
                    Some((mtime, len, p))
                })
                .collect();
            if items.len() > max_other_files || total_bytes > max_total_bytes {
                items.sort_by_key(|(t, _, _)| *t);
                let mut remaining = items.len();
                for (_, len, old) in items {
                    if remaining <= max_other_files && total_bytes <= max_total_bytes {
                        break;
                    }
                    if let Some(stem) = old.file_stem().and_then(|s| s.to_str())
                        && let Ok(old_id) = Uuid::parse_str(stem)
                    {
                        evicted_ids.push(old_id);
                    }
                    if std::fs::remove_file(old).is_ok() {
                        remaining = remaining.saturating_sub(1);
                        total_bytes = total_bytes.saturating_sub(len);
                    }
                }
            }
        }
        evicted_ids
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn write_av_media_cache_file_in_with_limits(
        dir: &std::path::Path,
        file_id: Uuid,
        mime: &str,
        bytes: &[u8],
        max_other_files: usize,
        max_total_bytes: u64,
    ) -> Option<(String, Vec<Uuid>)> {
        ensure_private_dir(dir).ok()?;
        let ext = infer_ext_from_mime(mime).unwrap_or("mp4");
        let path = dir.join(format!("{file_id}.{ext}"));
        if let Ok(meta) = std::fs::metadata(&path)
            && meta.len() == bytes.len() as u64
            && !std::fs::symlink_metadata(&path)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(true)
        {
            touch_mtime_if_stale(&path);
            return Some((path_to_file_url(&path), Vec::new()));
        }
        write_private_file_bytes(&path, bytes).ok()?;
        let evicted_ids =
            prune_av_cache_dir_with_limits(dir, &path, max_other_files, max_total_bytes);
        Some((path_to_file_url(&path), evicted_ids))
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn write_av_media_cache_file_in(
        dir: &std::path::Path,
        file_id: Uuid,
        mime: &str,
        bytes: &[u8],
    ) -> Option<(String, Vec<Uuid>)> {
        write_av_media_cache_file_in_with_limits(dir, file_id, mime, bytes, 15, AV_CACHE_MAX_BYTES)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn write_av_media_cache_file_with_root(
        engine_data_dir: Option<&std::path::Path>,
        owner_uid: Uuid,
        origin: &str,
        file_id: Uuid,
        mime: &str,
        bytes: &[u8],
    ) -> Option<(String, Vec<Uuid>)> {
        let root = private_user_cache_root(engine_data_dir).ok()?;
        if !ensure_media_cache_owner_in(&root, owner_uid, origin, true) {
            return None;
        }
        let dir = root.join("av-cache");
        write_av_media_cache_file_in_with_limits(
            &dir,
            file_id,
            mime,
            bytes,
            AV_CACHE_MAX_FILES,
            AV_CACHE_MAX_BYTES,
        )
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    fn stream_http_to_private_file(
        url: &str,
        bearer: Option<&str>,
        allow_redirects: bool,
        base_url: &str,
        expected_sgen: u64,
        dest_path: &std::path::Path,
        max_bytes: u64,
    ) -> Result<(u16, Vec<u8>, u64), ApiClientError> {
        use std::io::{Read as _, Write as _};
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            // Bounded connect/header/per-read timeouts ensure stalled connections cannot
            // hang forever or permanently wedge `files_downloading_ids` against retry,
            // while still permitting steady streaming of large multi-hundred-MB videos.
            .timeout_resolve(Some(Duration::from_secs(10)))
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_send_request(Some(Duration::from_secs(15)))
            .timeout_recv_response(Some(Duration::from_secs(30)))
            .timeout_per_read(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .into();

        let mut cur_url = url.to_string();
        let mut resp = None;
        for _ in 0..=5 {
            if current_session_generation() != expected_sgen {
                return Err(ApiClientError {
                    status: 0,
                    code: "session_changed".into(),
                    message: String::new(),
                });
            }
            let mut req = agent.get(&cur_url);
            if let Some(tok) = bearer {
                req = req.header("Authorization", &format!("Bearer {tok}"));
            }
            let r = req.call().map_err(|_| ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: String::new(),
            })?;
            let st = r.status().as_u16();
            if allow_redirects && matches!(st, 301 | 302 | 303 | 307 | 308) {
                let Some(loc) = r
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                else {
                    resp = Some(r);
                    break;
                };
                if !is_allowed_external_url(&loc, base_url) {
                    return Err(ApiClientError {
                        status: 0,
                        code: "untrusted_redirect".into(),
                        message: String::new(),
                    });
                }
                cur_url = loc;
                continue;
            }
            resp = Some(r);
            break;
        }
        let mut r = resp.ok_or_else(|| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: String::new(),
        })?;
        let status = r.status().as_u16();
        if !(200..300).contains(&status) {
            return Ok((status, Vec::new(), 0));
        }

        let mut file = create_private_file(dest_path).map_err(|e| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: e,
        })?;
        let mut reader = r.body_mut().as_reader();
        let mut buf = vec![0u8; 64 * 1024];
        let mut head_512 = Vec::with_capacity(512);
        let mut total_written: u64 = 0;
        loop {
            if current_session_generation() != expected_sgen {
                drop(file);
                let _ = std::fs::remove_file(dest_path);
                return Err(ApiClientError {
                    status: 0,
                    code: "session_changed".into(),
                    message: String::new(),
                });
            }
            let n = reader.read(&mut buf).map_err(|_| {
                let _ = std::fs::remove_file(dest_path);
                ApiClientError {
                    status: 0,
                    code: "network_error".into(),
                    message: String::new(),
                }
            })?;
            if n == 0 {
                break;
            }
            total_written = total_written.saturating_add(n as u64);
            if max_bytes > 0 && total_written > max_bytes {
                drop(file);
                let _ = std::fs::remove_file(dest_path);
                return Err(ApiClientError {
                    status: 413,
                    code: "payload_too_large".into(),
                    message: String::new(),
                });
            }
            if head_512.len() < 512 {
                let need = (512 - head_512.len()).min(n);
                head_512.extend_from_slice(&buf[..need]);
            }
            if let Err(e) = file.write_all(&buf[..n]) {
                drop(file);
                let _ = std::fs::remove_file(dest_path);
                return Err(ApiClientError {
                    status: 0,
                    code: "write_failed".into(),
                    message: e.to_string(),
                });
            }
        }
        if let Err(e) = file.flush() {
            drop(file);
            let _ = std::fs::remove_file(dest_path);
            return Err(ApiClientError {
                status: 0,
                code: "write_failed".into(),
                message: e.to_string(),
            });
        }
        Ok((status, head_512, total_written))
    }

    /// Streams a presigned `direct_url` (or authenticated backend `fallback_url`) audio/video
    /// attachment directly into the bounded, owner-scoped persistent disk `av-cache` in 64 KiB
    /// chunks (up to `MAX_UPLOAD_BYTES` = 500 MiB), surviving restarts and app updates without
    /// buffering full media bodies in RAM.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) async fn stream_av_media_to_cache_file(
        store: ClientStore,
        file_id: Uuid,
        direct_url: Option<String>,
        fallback_url: String,
        fallback_mime: String,
        expected_sgen: u64,
    ) -> Option<(String, Vec<Uuid>)> {
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let owner_uid = store.current_user_id.get_untracked()?;
        if expected_origin.is_empty() || !is_same_api_origin(&expected_origin, &fallback_url) {
            return None;
        }
        let engine_data_dir = capture_engine_data_dir();
        let orig_owner = expected_origin.clone();
        let (av_dir, inflight_dir) = nsh_core::prelude::blocking(move || {
            let root = private_user_cache_root(engine_data_dir.as_deref()).ok()?;
            if !ensure_media_cache_owner_in(&root, owner_uid, &orig_owner, true) {
                return None;
            }
            let av = root.join("av-cache");
            let inf = root.join("av-cache-inflight");
            ensure_private_dir(&av).ok()?;
            ensure_private_dir(&inf).ok()?;
            Some((av, inf))
        })
        .await
        .ok()
        .flatten()?;

        let make_part_path = || inflight_dir.join(format!("{file_id}-{}.part", Uuid::new_v4()));
        let max_bytes = crate::state::MAX_UPLOAD_BYTES;
        let mut streamed: Option<(Vec<u8>, u64, std::path::PathBuf)> = None;
        if let Some(trimmed) = direct_url
            .map(|d| d.trim().to_string())
            .filter(|d| is_allowed_external_url(d, &base_url))
        {
            let direct_part = make_part_path();
            let p_c = direct_part.clone();
            let b_c = base_url.clone();
            if let Ok(Ok((st, head, total))) = nsh_core::prelude::blocking(move || {
                stream_http_to_private_file(&trimmed, None, true, &b_c, expected_sgen, &p_c, max_bytes)
            })
            .await
            {
                if (200..300).contains(&st) && total > 0 {
                    streamed = Some((head, total, direct_part));
                } else {
                    spawn_remove_staged_handoff_file(direct_part);
                }
            } else {
                spawn_remove_staged_handoff_file(direct_part);
            }
        }
        let (head_512, total, part_path) = if let Some(ok) = streamed {
            ok
        } else {
            let sent_tok = store.access_token.get_untracked();
            let fb_part1 = make_part_path();
            let p_c1 = fb_part1.clone();
            let u_c1 = fallback_url.clone();
            let b_c1 = base_url.clone();
            let t_c1 = sent_tok.clone();
            let first = match nsh_core::prelude::blocking(move || {
                stream_http_to_private_file(
                    &u_c1,
                    t_c1.as_deref(),
                    false,
                    &b_c1,
                    expected_sgen,
                    &p_c1,
                    max_bytes,
                )
            })
            .await
            {
                Ok(Ok(v)) => v,
                _ => {
                    spawn_remove_staged_handoff_file(fb_part1);
                    return None;
                }
            };

            if first.0 == 401 {
                spawn_remove_staged_handoff_file(fb_part1);
                let fresh =
                    resolve_401_token(store, expected_sgen, &expected_origin, &sent_tok).await?;
                if current_session_generation() != expected_sgen
                    || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        != expected_origin
                {
                    return None;
                }
                let fb_part2 = make_part_path();
                let p_c2 = fb_part2.clone();
                let b_c2 = base_url.clone();
                let second = match nsh_core::prelude::blocking(move || {
                    stream_http_to_private_file(
                        &fallback_url,
                        Some(&fresh),
                        false,
                        &b_c2,
                        expected_sgen,
                        &p_c2,
                        max_bytes,
                    )
                })
                .await
                {
                    Ok(Ok(v)) => v,
                    _ => {
                        spawn_remove_staged_handoff_file(fb_part2);
                        return None;
                    }
                };
                if !(200..300).contains(&second.0) || second.2 == 0 {
                    spawn_remove_staged_handoff_file(fb_part2);
                    return None;
                }
                (second.1, second.2, fb_part2)
            } else if !(200..300).contains(&first.0) || first.2 == 0 {
                spawn_remove_staged_handoff_file(fb_part1);
                return None;
            } else {
                (first.1, first.2, fb_part1)
            }
        };

        if total == 0 || current_session_generation() != expected_sgen {
            spawn_remove_staged_handoff_file(part_path);
            return None;
        }
        let eff_mime = crate::media::detect_mime_from_magic_bytes(&head_512)
            .map(str::to_string)
            .unwrap_or(fallback_mime);
        let ext = infer_ext_from_mime(&eff_mime).unwrap_or("mp4");
        nsh_core::prelude::blocking(move || -> Option<(String, Vec<Uuid>)> {
            let final_path = av_dir.join(format!("{file_id}.{ext}"));
            if let Ok(meta) = std::fs::symlink_metadata(&final_path) {
                if meta.file_type().is_symlink() {
                    let _ = std::fs::remove_file(&part_path);
                    return None;
                }
                let _ = std::fs::remove_file(&final_path);
            }
            if std::fs::rename(&part_path, &final_path).is_err() {
                let _ = std::fs::remove_file(&part_path);
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ =
                    std::fs::set_permissions(&final_path, std::fs::Permissions::from_mode(0o600));
            }
            let evicted = prune_av_cache_dir_with_limits(
                &av_dir,
                &final_path,
                AV_CACHE_MAX_FILES,
                AV_CACHE_MAX_BYTES,
            );
            Some((path_to_file_url(&final_path), evicted))
        })
        .await
        .ok()
        .flatten()
    }

    /// Streams the original file directly into a user-private (`0o700`/`0o600`) staging file
    /// in 64 KiB chunks so large videos never hold full-file buffers in memory, while enforcing
    /// session validity across all async boundaries.
    #[cfg(not(target_arch = "wasm32"))]
    async fn fetch_original_file_to_private_path(
        store: ClientStore,
        file_id: Uuid,
        fallback_name: Option<String>,
        fallback_mime: Option<String>,
        expected_sgen: u64,
        expected_uid: Option<Uuid>,
    ) -> Result<(String, String, std::path::PathBuf), ApiClientError> {
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let (known_name, known_mime, _, _, _, _) = store.resolve_known_file_meta(
            file_id,
            fallback_name.as_deref(),
            fallback_mime.as_deref(),
        );
        let resp = authed_request_typed::<FileDownloadUrlResponse>(
            store,
            "GET",
            &format!("/v1/files/{file_id}/download-url?variant=original"),
            None,
        )
        .await?;
        if !is_same_live_session(store, expected_sgen, expected_uid) {
            return Err(ApiClientError {
                status: 0,
                code: "session_changed".into(),
                message: String::new(),
            });
        }

        let engine_data_dir = capture_engine_data_dir();
        let (staging_dir, inflight_dir) = nsh_core::prelude::blocking(move || {
            let st = private_user_cache_dir("share", engine_data_dir.as_deref())?;
            let inf = private_user_cache_dir("share-inflight", engine_data_dir.as_deref())?;
            Ok::<_, String>((st, inf))
        })
        .await
        .map_err(|_| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: String::new(),
        })?
        .map_err(|e| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: e,
        })?;
        // Keep in-progress `.part` files inside a dedicated `share-inflight` directory so
        // `prune_handoff_dir(&staging_dir, ...)` during parallel downloads can never delete
        // another download's live `.part` file. Use a fresh unique path per attempt so async
        // cleanup of a failed attempt can never unlink the next attempt's active `.part`.
        let make_part_path = || inflight_dir.join(format!("{file_id}-{}.part", Uuid::new_v4()));
        let max_bytes = crate::state::MAX_UPLOAD_BYTES;

        let mut downloaded: Option<(Vec<u8>, u64, std::path::PathBuf)> = None;
        if let Some(trimmed) = resp
            .direct_url
            .map(|d| d.trim().to_string())
            .filter(|d| is_allowed_external_url(d, &base_url))
        {
            let direct_part = make_part_path();
            let p_clone = direct_part.clone();
            let base_c = base_url.clone();
            let res = nsh_core::prelude::blocking(move || {
                stream_http_to_private_file(
                    &trimmed,
                    None,
                    true,
                    &base_c,
                    expected_sgen,
                    &p_clone,
                    max_bytes,
                )
            })
            .await;
            match res {
                Ok(Ok((st, head, total))) if (200..300).contains(&st) && total > 0 => {
                    downloaded = Some((head, total, direct_part));
                }
                Ok(Err(e)) if e.code == "session_changed" => {
                    spawn_remove_staged_handoff_file(direct_part);
                    return Err(e);
                }
                _ => {
                    spawn_remove_staged_handoff_file(direct_part);
                }
            }
        }

        if downloaded.is_none() {
            let fb_url = resolve_backend_url(&base_url, resp.fallback_url);
            if !is_same_api_origin(&expected_origin, &fb_url) {
                return Err(ApiClientError {
                    status: 0,
                    code: "untrusted_origin".into(),
                    message: String::new(),
                });
            }
            let sent_tok = store.access_token.get_untracked();
            let fb_part1 = make_part_path();
            let p_clone = fb_part1.clone();
            let u_clone = fb_url.clone();
            let base_c = base_url.clone();
            let tok_c = sent_tok.clone();
            let first = match nsh_core::prelude::blocking(move || {
                stream_http_to_private_file(
                    &u_clone,
                    tok_c.as_deref(),
                    false,
                    &base_c,
                    expected_sgen,
                    &p_clone,
                    max_bytes,
                )
            })
            .await
            {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => {
                    spawn_remove_staged_handoff_file(fb_part1);
                    return Err(e);
                }
                Err(_) => {
                    spawn_remove_staged_handoff_file(fb_part1);
                    return Err(ApiClientError {
                        status: 0,
                        code: "network_error".into(),
                        message: String::new(),
                    });
                }
            };
            if first.0 == 401 {
                spawn_remove_staged_handoff_file(fb_part1);
                let Some(fresh) =
                    resolve_401_token(store, expected_sgen, &expected_origin, &sent_tok).await
                else {
                    return Err(ApiClientError {
                        status: 401,
                        code: "unauthorized".into(),
                        message: String::new(),
                    });
                };
                if !is_same_live_session(store, expected_sgen, expected_uid)
                    || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        != expected_origin
                {
                    return Err(ApiClientError {
                        status: 0,
                        code: "session_changed".into(),
                        message: String::new(),
                    });
                }
                let fb_part2 = make_part_path();
                let p_clone2 = fb_part2.clone();
                let base_c2 = base_url.clone();
                let second = match nsh_core::prelude::blocking(move || {
                    stream_http_to_private_file(
                        &fb_url,
                        Some(&fresh),
                        false,
                        &base_c2,
                        expected_sgen,
                        &p_clone2,
                        max_bytes,
                    )
                })
                .await
                {
                    Ok(Ok(v)) => v,
                    Ok(Err(e)) => {
                        spawn_remove_staged_handoff_file(fb_part2);
                        return Err(e);
                    }
                    Err(_) => {
                        spawn_remove_staged_handoff_file(fb_part2);
                        return Err(ApiClientError {
                            status: 0,
                            code: "network_error".into(),
                            message: String::new(),
                        });
                    }
                };
                if !(200..300).contains(&second.0) || second.2 == 0 {
                    spawn_remove_staged_handoff_file(fb_part2);
                    return Err(ApiClientError {
                        status: second.0,
                        code: if second.0 == 403 {
                            "forbidden"
                        } else if second.0 == 404 {
                            "not_found"
                        } else {
                            "download_failed"
                        }
                        .into(),
                        message: String::new(),
                    });
                }
                downloaded = Some((second.1, second.2, fb_part2));
            } else if !(200..300).contains(&first.0) || first.2 == 0 {
                spawn_remove_staged_handoff_file(fb_part1);
                return Err(ApiClientError {
                    status: first.0,
                    code: if first.0 == 403 {
                        "forbidden"
                    } else if first.0 == 404 {
                        "not_found"
                    } else {
                        "download_failed"
                    }
                    .into(),
                    message: String::new(),
                });
            } else {
                downloaded = Some((first.1, first.2, fb_part1));
            }
        }

        let (head_512, total, part_path) = downloaded.ok_or_else(|| ApiClientError {
            status: 0,
            code: "download_empty".into(),
            message: String::new(),
        })?;
        if total == 0 || !is_same_live_session(store, expected_sgen, expected_uid) {
            spawn_remove_staged_handoff_file(part_path);
            return Err(ApiClientError {
                status: 0,
                code: "session_changed".into(),
                message: String::new(),
            });
        }

        let eff_mime = crate::media::detect_mime_from_magic_bytes(&head_512)
            .map(str::to_string)
            .unwrap_or(known_mime);
        let eff_name = ensure_filename_extension(&known_name, file_id, &eff_mime, &head_512);
        let safe_name = sanitize_download_filename(&eff_name, file_id);
        let final_path = nsh_core::prelude::blocking(move || -> Result<std::path::PathBuf, String> {
            // Isolate every handoff operation inside its own UUID directory (including on
            // Android, where NSH's `FilesProvider` serves arbitrary subdirectories under app
            // files/cache and derives `DISPLAY_NAME` from `file.getName()`).
            let (op_dir, target) = create_isolated_handoff_path(&staging_dir, &safe_name)
                .inspect_err(|_| {
                    let _ = std::fs::remove_file(&part_path);
                })?;
            std::fs::rename(&part_path, &target).map_err(|e| {
                let _ = std::fs::remove_file(&part_path);
                let _ = std::fs::remove_dir(&op_dir);
                e.to_string()
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600));
            }
            prune_handoff_dir(&staging_dir, Some(op_dir.as_path()));
            Ok(target)
        })
        .await
        .map_err(|_| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: String::new(),
        })?
        .map_err(|e| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: e,
        })?;

        Ok((eff_name, eff_mime, final_path))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn save_staged_file_to_destination(
        store: ClientStore,
        staged_path: std::path::PathBuf,
        filename: String,
        mime: String,
        fallback_id: Uuid,
        expected_sgen: u64,
        expected_uid: Option<Uuid>,
    ) -> bool {
        if !is_same_live_session(store, expected_sgen, expected_uid) {
            spawn_remove_staged_handoff_file(staged_path);
            return false;
        }
        let safe_name = sanitize_download_filename(&filename, fallback_id);
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        {
            let _ = mime;
            let (target_path, used_native_dialog) =
                match nsh_core::prelude::file_dialog()
                    .file_name(safe_name.clone())
                    .save_file()
                    .await
                {
                    Ok(Some(chosen)) => (chosen, true),
                    Ok(None) => {
                        spawn_remove_staged_handoff_file(staged_path);
                        return false;
                    }
                    Err(_) => (
                        oarchat_nshm::platform_app_data_dir()
                            .unwrap_or_else(std::env::temp_dir)
                            .join("downloads")
                            .join(safe_name),
                        false,
                    ),
                };
            if !is_same_live_session(store, expected_sgen, expected_uid) {
                spawn_remove_staged_handoff_file(staged_path);
                return false;
            }
            let saved = nsh_core::prelude::blocking(move || -> Result<std::path::PathBuf, String> {
                if let Some(parent) = target_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                if std::fs::rename(&staged_path, &target_path).is_err() {
                    let mut src = std::fs::File::open(&staged_path).map_err(|e| e.to_string())?;
                    let mut dst = std::fs::File::create(&target_path).map_err(|e| e.to_string())?;
                    std::io::copy(&mut src, &mut dst).map_err(|e| e.to_string())?;
                    remove_staged_handoff_file(&staged_path);
                } else if let Some(parent) = staged_path.parent() {
                    let _ = std::fs::remove_dir(parent);
                }
                Ok(target_path)
            })
            .await;
            match saved {
                Ok(Ok(p)) => {
                    #[cfg(not(test))]
                    if used_native_dialog && is_same_live_session(store, expected_sgen, expected_uid)
                    {
                        let _ = nsh_core::prelude::reveal_path(&p).await;
                    }
                    #[cfg(test)]
                    let _ = (p, used_native_dialog);
                    true
                }
                _ => {
                    if is_same_live_session(store, expected_sgen, expected_uid) {
                        store.toast_err("downloadErrWriteFailed");
                    }
                    false
                }
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            // Mobile document export:
            // - Android API 29+: streams to public `MediaStore.Downloads` (`SavedToDownloads`)
            // - Android API 26–28: presents `ACTION_SEND` chooser via `FilesProvider` (`Presented`)
            // - iOS: presents `UIDocumentPickerViewController` export picker (`Presented`)
            let (tx, rx) = tokio::sync::oneshot::channel();
            nsh_core::prelude::dismiss_keyboard();
            oarchat_nshm::export_document_to_user(
                staged_path.clone(),
                safe_name,
                mime,
                move |res| {
                    let _ = tx.send(res);
                },
            );
            let res = rx
                .await
                .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
            if !is_same_live_session(store, expected_sgen, expected_uid) {
                spawn_remove_staged_handoff_file(staged_path);
                return false;
            }
            match res {
                oarchat_nshm::NativeShareResult::SavedToDownloads => {
                    spawn_remove_staged_handoff_file(staged_path);
                    true
                }
                // Picker/share sheet is now reading the staged file asynchronously; keep it
                // intact until `prune_handoff_dir` TTL reclaims it, and avoid premature toast.
                oarchat_nshm::NativeShareResult::Presented => false,
                oarchat_nshm::NativeShareResult::Busy => {
                    spawn_remove_staged_handoff_file(staged_path);
                    false
                }
                _ => {
                    spawn_remove_staged_handoff_file(staged_path);
                    store.toast_err("downloadErrWriteFailed");
                    false
                }
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    const MAX_WASM_IN_MEMORY_FILE_BYTES: u64 = 64 * 1024 * 1024;

    #[cfg(target_arch = "wasm32")]
    fn trigger_web_direct_url_download(url: &str, filename: &str) -> bool {
        use wasm_bindgen::JsCast;
        let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
            return false;
        };
        let Ok(el) = doc.create_element("a") else {
            return false;
        };
        let Ok(a) = el.dyn_into::<web_sys::HtmlAnchorElement>() else {
            return false;
        };
        a.set_href(url);
        a.set_download(filename);
        // Cross-origin presigned object-storage URLs ignore `download`; opening in `_blank`
        // prevents inline PDFs/MP4s from navigating away and destroying the active SPA session.
        a.set_target("_blank");
        a.set_rel("noopener noreferrer");
        if let Some(body) = doc.body() {
            let _ = body.append_child(&a);
            a.click();
            let _ = body.remove_child(&a);
        } else {
            a.click();
        }
        true
    }

    #[cfg(target_arch = "wasm32")]
    async fn fetch_authed_bytes_wasm_bounded(
        store: ClientStore,
        url: String,
        max_bytes: usize,
    ) -> Result<Vec<u8>, ApiClientError> {
        let sgen = current_session_generation();
        let expected_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        if !is_same_api_origin(&expected_origin, &url) {
            return Err(ApiClientError {
                status: 0,
                code: "untrusted_origin".into(),
                message: String::new(),
            });
        }
        let tok = store.access_token.get_untracked();
        let sent_tok = tok.clone();
        let mut hdrs = Vec::new();
        if let Some(ref t) = tok {
            hdrs.push(("Authorization".to_string(), format!("Bearer {t}")));
        }
        let (st1, b1) = crate::live_api::send_json_http_wasm_bounded(
            &url,
            "GET",
            &hdrs,
            None,
            max_bytes,
        )
        .await?;
        if st1 == 401 {
            let Some(fresh) = resolve_401_token(store, sgen, &expected_origin, &sent_tok).await
            else {
                return Err(ApiClientError {
                    status: 401,
                    code: "unauthorized".into(),
                    message: String::new(),
                });
            };
            let hdrs2 = vec![("Authorization".to_string(), format!("Bearer {fresh}"))];
            let (st2, b2) = crate::live_api::send_json_http_wasm_bounded(
                &url,
                "GET",
                &hdrs2,
                None,
                max_bytes,
            )
            .await?;
            if (200..300).contains(&st2) {
                return Ok(b2);
            }
            return Err(ApiClientError {
                status: st2,
                code: if st2 == 403 {
                    "forbidden"
                } else if st2 == 404 {
                    "not_found"
                } else {
                    "download_failed"
                }
                .into(),
                message: String::new(),
            });
        }
        if (200..300).contains(&st1) {
            return Ok(b1);
        }
        Err(ApiClientError {
            status: st1,
            code: if st1 == 403 {
                "forbidden"
            } else if st1 == 404 {
                "not_found"
            } else {
                "download_failed"
            }
            .into(),
            message: String::new(),
        })
    }

    #[cfg(target_arch = "wasm32")]
    async fn fetch_original_file_bytes_wasm(
        store: ClientStore,
        file_id: Uuid,
        fallback_name: Option<String>,
        fallback_mime: Option<String>,
    ) -> Result<(String, String, Vec<u8>), ApiClientError> {
        let base_url = store.api_base_url.get_untracked();
        let (known_name, known_mime, known_size, _, _, _) = store.resolve_known_file_meta(
            file_id,
            fallback_name.as_deref(),
            fallback_mime.as_deref(),
        );
        let resp = authed_request_typed::<FileDownloadUrlResponse>(
            store,
            "GET",
            &format!("/v1/files/{file_id}/download-url?variant=original"),
            None,
        )
        .await?;
        let direct_allowed = resp
            .direct_url
            .map(|d| d.trim().to_string())
            .filter(|d| is_allowed_external_url(d, &base_url));
        if known_size > MAX_WASM_IN_MEMORY_FILE_BYTES {
            return Err(ApiClientError {
                status: 0,
                code: "web_file_too_large".into(),
                message: direct_allowed.unwrap_or_default(),
            });
        }
        let max_bytes = MAX_WASM_IN_MEMORY_FILE_BYTES as usize;
        let map_too_large = |err: ApiClientError, direct: Option<&str>| {
            if err.code == "response_too_large" || err.status == 413 {
                ApiClientError {
                    status: 0,
                    code: "web_file_too_large".into(),
                    message: direct.unwrap_or_default().to_string(),
                }
            } else {
                err
            }
        };
        // Stream via `ReadableStreamDefaultReader` + `Content-Length` pre-check so oversized
        // responses abort before buffering into WASM linear memory (S5C-3).
        let bytes = if let Some(ref trimmed) = direct_allowed {
            match crate::live_api::send_json_http_wasm_bounded(
                trimmed,
                "GET",
                &[],
                None,
                max_bytes,
            )
            .await
            {
                Ok((st, body)) if (200..300).contains(&st) && !body.is_empty() => body,
                Err(e) if e.code == "response_too_large" || e.status == 413 => {
                    return Err(map_too_large(e, Some(trimmed.as_str())));
                }
                // Fall back to authenticated backend download on CORS/network rejection as well
                // as non-2xx or empty responses from object storage.
                _ => fetch_authed_bytes_wasm_bounded(
                    store,
                    resolve_backend_url(&base_url, resp.fallback_url),
                    max_bytes,
                )
                .await
                .map_err(|e| map_too_large(e, Some(trimmed.as_str())))?,
            }
        } else {
            fetch_authed_bytes_wasm_bounded(
                store,
                resolve_backend_url(&base_url, resp.fallback_url),
                max_bytes,
            )
            .await
            .map_err(|e| map_too_large(e, None))?
        };
        if bytes.is_empty() {
            return Err(ApiClientError {
                status: 0,
                code: "download_empty".into(),
                message: String::new(),
            });
        }
        if bytes.len() as u64 > MAX_WASM_IN_MEMORY_FILE_BYTES {
            return Err(ApiClientError {
                status: 0,
                code: "web_file_too_large".into(),
                message: direct_allowed.unwrap_or_default(),
            });
        }
        let eff_mime = crate::media::detect_mime_from_magic_bytes(&bytes)
            .map(str::to_string)
            .unwrap_or_else(|| crate::live_api::sanitize_blob_object_mime(&known_mime));
        let eff_name = ensure_filename_extension(&known_name, file_id, &eff_mime, &bytes);
        Ok((eff_name, eff_mime, bytes))
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn sanitize_download_filename(raw: &str, fallback_id: Uuid) -> String {
        fn is_windows_reserved_device(segment: &str) -> bool {
            let upper = segment.trim_end_matches(['.', ' ']).to_ascii_uppercase();
            matches!(
                upper.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        }
        fn truncate_utf8(s: &str, max_bytes: usize) -> &str {
            if s.len() <= max_bytes {
                return s;
            }
            let mut end = max_bytes;
            while end > 0 && !s.is_char_boundary(end) {
                end -= 1;
            }
            &s[..end]
        }
        let cleaned: String = raw
            .trim()
            .chars()
            .filter(|&c| {
                !c.is_control()
                    && !matches!(
                        c,
                        '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
                    )
            })
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let trimmed = cleaned.trim_matches(['.', ' ']);
        if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
            return format!("oarchat-{fallback_id}");
        }
        let (raw_stem, ext_opt) = match trimmed.rsplit_once('.') {
            Some((st, ex))
                if !st.is_empty()
                    && (1..=16).contains(&ex.len())
                    && ex.bytes().all(|b| b.is_ascii_alphanumeric()) =>
            {
                (st.trim_end_matches(['.', ' ']), Some(ex))
            }
            _ => (trimmed, None),
        };
        let mut stem = if raw_stem.is_empty() {
            format!("oarchat-{fallback_id}")
        } else {
            raw_stem.to_string()
        };
        let first_seg = stem.split('.').next().unwrap_or(&stem);
        if is_windows_reserved_device(first_seg) {
            stem.insert(0, '_');
        }
        const MAX_FILENAME_BYTES: usize = 180;
        let result = if let Some(ext) = ext_opt {
            let max_stem = MAX_FILENAME_BYTES.saturating_sub(ext.len() + 1);
            let st_trunc = truncate_utf8(&stem, max_stem).trim_end_matches(['.', ' ']);
            if st_trunc.is_empty() {
                format!("oarchat-{fallback_id}.{ext}")
            } else {
                format!("{st_trunc}.{ext}")
            }
        } else {
            let st_trunc = truncate_utf8(&stem, MAX_FILENAME_BYTES).trim_end_matches(['.', ' ']);
            if st_trunc.is_empty() {
                format!("oarchat-{fallback_id}")
            } else {
                st_trunc.to_string()
            }
        };
        if result == "." || result == ".." {
            format!("oarchat-{fallback_id}")
        } else {
            result
        }
    }
    pub fn save_file_to_device(
        store: ClientStore,
        file_id: Uuid,
        fallback_name: Option<String>,
        fallback_mime: Option<String>,
    ) {
        if store.files_downloading_ids.with_untracked(|s| s.contains(&file_id)) {
            return;
        }
        if store.is_live_restoring_untracked() {
            store.toast_warn("mediaForwardNotConnectedToast");
            return;
        }
        let (known_name, known_mime, _, _, _, _) = store.resolve_known_file_meta(
            file_id,
            fallback_name.as_deref(),
            fallback_mime.as_deref(),
        );
        if !store.is_live_connected_untracked() {
            let is_media = crate::attachments::is_raster_image_attachment(&known_name, &known_mime)
                || crate::attachments::is_video_attachment(&known_name, &known_mime);
            let msg = if cfg!(any(target_os = "ios", target_os = "android")) && is_media {
                store.tr("mediaSavedToPhotosToast")
            } else {
                store.tr_args("mediaSavedToDownloadsToast", &[("name", &known_name)])
            };
            store.show_toast(msg, OpsToastTone::Success);
            return;
        }
        let sgen = current_session_generation();
        let expected_uid = store.current_user_id.get_untracked();
        store.files_downloading_ids.update(|s| {
            s.insert(file_id);
        });
        spawn_app(async move {
            let clear_dl = || {
                if current_session_generation() == sgen {
                    store.files_downloading_ids.update(|s| {
                        s.remove(&file_id);
                    });
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (eff_name, eff_mime, staged_path) = match fetch_original_file_to_private_path(
                    store,
                    file_id,
                    Some(known_name),
                    Some(known_mime),
                    sgen,
                    expected_uid,
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        clear_dl();
                        if e.code != "session_changed"
                            && is_same_live_session(store, sgen, expected_uid)
                        {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !is_same_live_session(store, sgen, expected_uid) {
                    spawn_remove_staged_handoff_file(staged_path);
                    clear_dl();
                    return;
                }
                #[cfg(any(target_os = "ios", target_os = "android"))]
                {
                    let want_img =
                        crate::attachments::is_raster_image_attachment(&eff_name, &eff_mime);
                    let want_vid = crate::attachments::is_video_attachment(&eff_name, &eff_mime);
                    // Probe the actual staged file content before inserting into system Photos /
                    // Android MediaStore so arbitrary or mismatched non-media bytes cannot be
                    // persisted into Pictures/Movies under a spoofed MIME/extension (F-d74d400aa7).
                    let probe_path = staged_path.clone();
                    let verified_media = if want_img || want_vid {
                        nsh_core::prelude::blocking(move || {
                            oarchat_nshm::probe_verified_gallery_media_file(&probe_path, want_vid)
                                .or_else(|_| {
                                    oarchat_nshm::probe_verified_gallery_media_file(
                                        &probe_path,
                                        !want_vid,
                                    )
                                })
                                .ok()
                        })
                        .await
                        .ok()
                        .flatten()
                    } else {
                        None
                    };
                    if let Some(verified) = verified_media {
                        let (tx, rx) = tokio::sync::oneshot::channel();
                        oarchat_nshm::save_media_to_photos(
                            staged_path.clone(),
                            verified.mime.to_string(),
                            verified.is_video,
                            move |res| {
                                let _ = tx.send(res);
                            },
                        );
                        let res = rx
                            .await
                            .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                        if !is_same_live_session(store, sgen, expected_uid) {
                            spawn_remove_staged_handoff_file(staged_path);
                            clear_dl();
                            return;
                        }
                        match res {
                            oarchat_nshm::NativeShareResult::SavedToPhotos => {
                                spawn_remove_staged_handoff_file(staged_path);
                                clear_dl();
                                store.toast_ok("mediaSavedToPhotosToast");
                                return;
                            }
                            oarchat_nshm::NativeShareResult::PermissionDenied => {
                                spawn_remove_staged_handoff_file(staged_path);
                                clear_dl();
                                store.toast_err("mediaPhotosPermissionDeniedToast");
                                return;
                            }
                            _ => {
                                let (stx, srx) = tokio::sync::oneshot::channel();
                                nsh_core::prelude::dismiss_keyboard();
                                oarchat_nshm::share_local_file(
                                    staged_path.clone(),
                                    eff_mime,
                                    move |r| {
                                        let _ = stx.send(r);
                                    },
                                );
                                let sr = srx
                                    .await
                                    .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                                clear_dl();
                                if matches!(sr, oarchat_nshm::NativeShareResult::Busy) {
                                    spawn_remove_staged_handoff_file(staged_path);
                                } else if !matches!(sr, oarchat_nshm::NativeShareResult::Presented)
                                {
                                    spawn_remove_staged_handoff_file(staged_path);
                                    if is_same_live_session(store, sgen, expected_uid) {
                                        store.toast_err("downloadErrWriteFailed");
                                    }
                                }
                                return;
                            }
                        }
                    }
                }
                let saved = save_staged_file_to_destination(
                    store,
                    staged_path,
                    eff_name.clone(),
                    eff_mime,
                    file_id,
                    sgen,
                    expected_uid,
                )
                .await;
                clear_dl();
                if saved && is_same_live_session(store, sgen, expected_uid) {
                    let msg = store.tr_args("downloaded", &[("name", &eff_name)]);
                    store.show_toast(msg, OpsToastTone::Success);
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let (eff_name, eff_mime, bytes) = match fetch_original_file_bytes_wasm(
                    store,
                    file_id,
                    Some(known_name.clone()),
                    Some(known_mime),
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) if e.code == "web_file_too_large" => {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            if !e.message.is_empty()
                                && trigger_web_direct_url_download(&e.message, &known_name)
                            {
                                let msg = store.tr_args("downloaded", &[("name", &known_name)]);
                                store.show_toast(msg, OpsToastTone::Success);
                            } else {
                                store.toast_warn("toastWebFileTooLargeForMemory");
                            }
                        }
                        return;
                    }
                    Err(e) => {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !is_same_live_session(store, sgen, expected_uid) {
                    clear_dl();
                    return;
                }
                let saved =
                    save_downloaded_bytes(store, eff_name.clone(), file_id, &eff_mime, bytes).await;
                clear_dl();
                if saved && is_same_live_session(store, sgen, expected_uid) {
                    let msg = store.tr_args("downloaded", &[("name", &eff_name)]);
                    store.show_toast(msg, OpsToastTone::Success);
                }
            }
        });
    }
    pub fn open_file_download(store: ClientStore, file_id: Uuid) {
        save_file_to_device(store, file_id, None, None);
    }
    pub fn share_file_native(
        store: ClientStore,
        file_id: Uuid,
        fallback_name: Option<String>,
        fallback_mime: Option<String>,
    ) {
        if store.files_downloading_ids.with_untracked(|s| s.contains(&file_id)) {
            return;
        }
        if store.is_live_restoring_untracked() {
            store.toast_warn("mediaForwardNotConnectedToast");
            return;
        }
        let (known_name, known_mime, known_size, w, h, th) = store.resolve_known_file_meta(
            file_id,
            fallback_name.as_deref(),
            fallback_mime.as_deref(),
        );
        if !store.is_live_connected_untracked() {
            store.overlay.set(Some(ActiveOverlay::ForwardAttachment {
                file_id,
                name: known_name,
                mime: known_mime,
                size_bytes: known_size,
                width: w,
                height: h,
                thumbhash: th,
            }));
            return;
        }
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::{JsCast as _, JsValue};
            let th_fwd = th.clone();
            let open_forward = move |name: String, mime: String| {
                store.overlay.set(Some(ActiveOverlay::ForwardAttachment {
                    file_id,
                    name,
                    mime,
                    size_bytes: known_size,
                    width: w,
                    height: h,
                    thumbhash: th_fwd.clone(),
                }));
            };
            let has_web_share = web_sys::window()
                .map(|win| win.navigator())
                .and_then(|nav| js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("share")).ok())
                .is_some_and(|v| v.is_function());
            if !has_web_share || known_size > MAX_WASM_IN_MEMORY_FILE_BYTES {
                open_forward(known_name, known_mime);
                return;
            }
            let sgen = current_session_generation();
            let expected_uid = store.current_user_id.get_untracked();
            store.files_downloading_ids.update(|s| {
                s.insert(file_id);
            });
            spawn_app(async move {
                let clear_dl = || {
                    if current_session_generation() == sgen {
                        store.files_downloading_ids.update(|s| {
                            s.remove(&file_id);
                        });
                    }
                };
                let (eff_name, eff_mime, bytes) = match fetch_original_file_bytes_wasm(
                    store,
                    file_id,
                    Some(known_name.clone()),
                    Some(known_mime.clone()),
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) if e.code == "web_file_too_large" => {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            open_forward(known_name, known_mime);
                        }
                        return;
                    }
                    Err(e) => {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                clear_dl();
                if !is_same_live_session(store, sgen, expected_uid) {
                    return;
                }
                let Some(nav) = web_sys::window().map(|win| win.navigator()) else {
                    open_forward(eff_name, eff_mime);
                    return;
                };
                let arr = js_sys::Uint8Array::from(bytes.as_slice());
                let parts = js_sys::Array::new();
                parts.push(&arr.buffer());
                let bag = web_sys::FilePropertyBag::new();
                bag.set_type(&eff_mime);
                let Ok(js_file) =
                    web_sys::File::new_with_u8_array_sequence_and_options(&parts, &eff_name, &bag)
                else {
                    open_forward(eff_name, eff_mime);
                    return;
                };
                let files_arr = js_sys::Array::new();
                files_arr.push(&js_file);
                let data = js_sys::Object::new();
                let _ = js_sys::Reflect::set(&data, &JsValue::from_str("files"), &files_arr);
                let _ = js_sys::Reflect::set(
                    &data,
                    &JsValue::from_str("title"),
                    &JsValue::from_str(&eff_name),
                );
                if let Ok(can_share_val) =
                    js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("canShare"))
                    && let Ok(can_share_fn) = can_share_val.dyn_into::<js_sys::Function>()
                {
                    let supported = can_share_fn
                        .call1(nav.as_ref(), &data)
                        .ok()
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !supported {
                        open_forward(eff_name, eff_mime);
                        return;
                    }
                }
                // Stage the downloaded bytes and present a ready-to-share dialog so the
                // browser's `navigator.share({ files })` runs synchronously inside a fresh
                // user click gesture even after a slow network download.
                let eff_size = bytes.len() as u64;
                batch(|| {
                    store.web_share_ready_bytes.set(Some((file_id, bytes)));
                    store.overlay.set(Some(ActiveOverlay::WebShareReady {
                        file_id,
                        name: eff_name,
                        mime: eff_mime,
                        size_bytes: eff_size.max(known_size),
                        width: w,
                        height: h,
                        thumbhash: th.clone(),
                    }));
                });
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let sgen = current_session_generation();
            let expected_uid = store.current_user_id.get_untracked();
            store.files_downloading_ids.update(|s| {
                s.insert(file_id);
            });
            spawn_app(async move {
                let clear_dl = || {
                    if current_session_generation() == sgen {
                        store.files_downloading_ids.update(|s| {
                            s.remove(&file_id);
                        });
                    }
                };
                let (eff_name, eff_mime, path) = match fetch_original_file_to_private_path(
                    store,
                    file_id,
                    Some(known_name),
                    Some(known_mime),
                    sgen,
                    expected_uid,
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        clear_dl();
                        if e.code != "session_changed"
                            && is_same_live_session(store, sgen, expected_uid)
                        {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !is_same_live_session(store, sgen, expected_uid) {
                    spawn_remove_staged_handoff_file(path);
                    clear_dl();
                    return;
                }
                let (tx, rx) = tokio::sync::oneshot::channel();
                nsh_core::prelude::dismiss_keyboard();
                oarchat_nshm::share_local_file(path.clone(), eff_mime.clone(), move |res| {
                    let _ = tx.send(res);
                });
                let res = rx
                    .await
                    .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                clear_dl();
                if !is_same_live_session(store, sgen, expected_uid) {
                    spawn_remove_staged_handoff_file(path);
                    return;
                }
                match res {
                    oarchat_nshm::NativeShareResult::Presented => {}
                    oarchat_nshm::NativeShareResult::Busy => {
                        spawn_remove_staged_handoff_file(path);
                    }
                    oarchat_nshm::NativeShareResult::Unavailable => {
                        spawn_remove_staged_handoff_file(path);
                        store.overlay.set(Some(ActiveOverlay::ForwardAttachment {
                            file_id,
                            name: eff_name,
                            mime: eff_mime,
                            size_bytes: known_size,
                            width: w,
                            height: h,
                            thumbhash: th,
                        }));
                    }
                    _ => {
                        if is_safe_system_open_file(&eff_name, &eff_mime)
                            && nsh_core::prelude::open_path(&path).await.is_ok()
                        {
                            return;
                        }
                        spawn_remove_staged_handoff_file(path);
                        store.toast_err("mediaShareFailedToast");
                    }
                }
            });
        }
    }
    /// Invokes `navigator.share({ files })` synchronously inside the user's fresh click
    /// gesture from `ActiveOverlay::WebShareReady`, guaranteeing browser transient user
    /// activation is preserved even after slow network downloads.
    #[allow(clippy::too_many_arguments)]
    pub fn trigger_prepared_web_share_from_click(
        store: ClientStore,
        file_id: Uuid,
        name: String,
        mime: String,
        size_bytes: u64,
        width: Option<u32>,
        height: Option<u32>,
        thumbhash: Option<String>,
    ) {
        let (nm_fwd, mm_fwd) = (name.clone(), mime.clone());
        let open_forward = move || {
            store.overlay.set(Some(ActiveOverlay::ForwardAttachment {
                file_id,
                name: nm_fwd.clone(),
                mime: mm_fwd.clone(),
                size_bytes,
                width,
                height,
                thumbhash: thumbhash.clone(),
            }));
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            store.web_share_ready_bytes.set(None);
            open_forward();
        }
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::{JsCast as _, JsValue};
            let buffered = store
                .web_share_ready_bytes
                .with_untracked(|slot| slot.as_ref().filter(|(id, _)| *id == file_id).map(|(_, b)| b.clone()));
            batch(|| {
                store.web_share_ready_bytes.set(None);
                store.overlay.set(None);
            });
            let Some(bytes) = buffered else {
                open_forward();
                return;
            };
            let Some(nav) = web_sys::window().map(|win| win.navigator()) else {
                open_forward();
                return;
            };
            let arr = js_sys::Uint8Array::from(bytes.as_slice());
            let parts = js_sys::Array::new();
            parts.push(&arr.buffer());
            let bag = web_sys::FilePropertyBag::new();
            bag.set_type(&mime);
            let Ok(js_file) =
                web_sys::File::new_with_u8_array_sequence_and_options(&parts, &name, &bag)
            else {
                open_forward();
                return;
            };
            let files_arr = js_sys::Array::new();
            files_arr.push(&js_file);
            let data = js_sys::Object::new();
            let _ = js_sys::Reflect::set(&data, &JsValue::from_str("files"), &files_arr);
            let _ = js_sys::Reflect::set(
                &data,
                &JsValue::from_str("title"),
                &JsValue::from_str(&name),
            );
            let Ok(share_val) = js_sys::Reflect::get(nav.as_ref(), &JsValue::from_str("share"))
            else {
                open_forward();
                return;
            };
            let Ok(share_fn) = share_val.dyn_into::<js_sys::Function>() else {
                open_forward();
                return;
            };
            let sgen = current_session_generation();
            let expected_uid = store.current_user_id.get_untracked();
            match share_fn.call1(nav.as_ref(), &data) {
                Ok(prom_val) => {
                    if let Ok(promise) = prom_val.dyn_into::<js_sys::Promise>() {
                        spawn_app(async move {
                            if let Err(err) = crate::media::await_js_promise(promise).await {
                                let is_abort =
                                    js_sys::Reflect::get(&err, &JsValue::from_str("name"))
                                        .ok()
                                        .and_then(|v| v.as_string())
                                        .is_some_and(|n| n == "AbortError");
                                if !is_abort && is_same_live_session(store, sgen, expected_uid) {
                                    open_forward();
                                }
                            }
                        });
                    } else {
                        open_forward();
                    }
                }
                Err(_) => open_forward(),
            }
        }
    }

    pub fn open_file_with_system_app(
        store: ClientStore,
        file_id: Uuid,
        fallback_name: Option<String>,
        fallback_mime: Option<String>,
    ) {
        if store.files_downloading_ids.with_untracked(|s| s.contains(&file_id)) {
            return;
        }
        if store.is_live_restoring_untracked() {
            store.toast_warn("mediaForwardNotConnectedToast");
            return;
        }
        let (known_name, known_mime, _, _, _, _) = store.resolve_known_file_meta(
            file_id,
            fallback_name.as_deref(),
            fallback_mime.as_deref(),
        );
        // Never hand untrusted executable/script/HTML/SVG/macro files to the OS handler
        // (`ShellExecuteW` / `open` / `xdg-open`); fall back strictly to Save.
        if !is_safe_system_open_file(&known_name, &known_mime) {
            save_file_to_device(store, file_id, Some(known_name), Some(known_mime));
            return;
        }
        if !store.is_live_connected_untracked() {
            let msg = store.tr_args("mediaSavedToDownloadsToast", &[("name", &known_name)]);
            store.show_toast(msg, OpsToastTone::Info);
            return;
        }
        // On Web, open the preview tab synchronously inside the click handler BEFORE any
        // `await` so slow downloads never expire transient user activation and get blocked.
        #[cfg(target_arch = "wasm32")]
        let preopened_tab = if is_web_tab_previewable(&known_name, &known_mime) {
            web_sys::window()
                .and_then(|w| w.open_with_url_and_target("about:blank", "_blank").ok())
                .flatten()
                .inspect(|popup| {
                    let _ = js_sys::Reflect::set(
                        popup.as_ref(),
                        &wasm_bindgen::JsValue::from_str("opener"),
                        &wasm_bindgen::JsValue::NULL,
                    );
                })
        } else {
            None
        };
        let sgen = current_session_generation();
        let expected_uid = store.current_user_id.get_untracked();
        store.files_downloading_ids.update(|s| {
            s.insert(file_id);
        });
        spawn_app(async move {
            let clear_dl = || {
                if current_session_generation() == sgen {
                    store.files_downloading_ids.update(|s| {
                        s.remove(&file_id);
                    });
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            {
                let (eff_name, eff_mime, path) = match fetch_original_file_to_private_path(
                    store,
                    file_id,
                    Some(known_name),
                    Some(known_mime),
                    sgen,
                    expected_uid,
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) => {
                        clear_dl();
                        if e.code != "session_changed"
                            && is_same_live_session(store, sgen, expected_uid)
                        {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !is_same_live_session(store, sgen, expected_uid) {
                    spawn_remove_staged_handoff_file(path);
                    clear_dl();
                    return;
                }
                // Re-check allowlist after sniffing real magic bytes & finalized extension.
                if !is_safe_system_open_file(&eff_name, &eff_mime) {
                    let saved = save_staged_file_to_destination(
                        store,
                        path,
                        eff_name.clone(),
                        eff_mime,
                        file_id,
                        sgen,
                        expected_uid,
                    )
                    .await;
                    clear_dl();
                    if saved && is_same_live_session(store, sgen, expected_uid) {
                        let msg = store.tr_args("downloaded", &[("name", &eff_name)]);
                        store.show_toast(msg, OpsToastTone::Success);
                    }
                    return;
                }
                let opened = nsh_core::prelude::open_path(&path).await;
                if opened.is_ok() {
                    clear_dl();
                    return;
                }
                if !is_same_live_session(store, sgen, expected_uid) {
                    spawn_remove_staged_handoff_file(path);
                    clear_dl();
                    return;
                }
                let (tx, rx) = tokio::sync::oneshot::channel();
                nsh_core::prelude::dismiss_keyboard();
                oarchat_nshm::share_local_file(path.clone(), eff_mime, move |res| {
                    let _ = tx.send(res);
                });
                let res = rx
                    .await
                    .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                clear_dl();
                if matches!(res, oarchat_nshm::NativeShareResult::Busy) {
                    spawn_remove_staged_handoff_file(path);
                } else if !matches!(res, oarchat_nshm::NativeShareResult::Presented) {
                    spawn_remove_staged_handoff_file(path);
                    if is_same_live_session(store, sgen, expected_uid) {
                        store.toast_err("mediaNoLocalAppToast");
                    }
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let close_preopened = |tab: Option<web_sys::Window>| {
                    if let Some(t) = tab {
                        let _ = t.close();
                    }
                };
                let (eff_name, _eff_mime, bytes) = match fetch_original_file_bytes_wasm(
                    store,
                    file_id,
                    Some(known_name.clone()),
                    Some(known_mime),
                )
                .await
                {
                    Ok(v) => v,
                    Err(e) if e.code == "web_file_too_large" => {
                        clear_dl();
                        if !is_same_live_session(store, sgen, expected_uid) {
                            close_preopened(preopened_tab);
                            return;
                        }
                        if !e.message.is_empty() {
                            let reused = if let Some(tab) = preopened_tab {
                                if tab.location().set_href(&e.message).is_ok() {
                                    true
                                } else {
                                    let _ = tab.close();
                                    false
                                }
                            } else {
                                false
                            };
                            if reused || trigger_web_direct_url_download(&e.message, &known_name) {
                                let msg = store.tr_args("downloaded", &[("name", &known_name)]);
                                store.show_toast(msg, OpsToastTone::Success);
                            } else {
                                store.toast_warn("toastWebFileTooLargeForMemory");
                            }
                        } else {
                            close_preopened(preopened_tab);
                            store.toast_warn("toastWebFileTooLargeForMemory");
                        }
                        return;
                    }
                    Err(e) => {
                        close_preopened(preopened_tab);
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !is_same_live_session(store, sgen, expected_uid) {
                    close_preopened(preopened_tab);
                    clear_dl();
                    return;
                }
                // Security (S5C-1): NEVER navigate a top-level same-origin `blob:` tab using
                // unverified server/metadata MIME. Require positive magic-byte match against a
                // static safe binary preview MIME; fall back strictly to `<a download>` with
                // `"application/octet-stream"` for everything else.
                if let Some(static_mime) = sniffed_safe_web_preview_mime(&bytes)
                    && is_web_tab_previewable(&eff_name, static_mime)
                    && let Some(obj_url) = bytes_to_blob_object_url(static_mime, &bytes)
                {
                    let navigated = if let Some(tab) = preopened_tab {
                        if tab.location().set_href(&obj_url).is_ok() {
                            true
                        } else {
                            let _ = tab.close();
                            false
                        }
                    } else {
                        false
                    };
                    clear_dl();
                    spawn_app(async move {
                        timer(Duration::from_secs(60)).await;
                        let _ = web_sys::Url::revoke_object_url(&obj_url);
                    });
                    if !navigated {
                        let saved = save_downloaded_bytes(
                            store,
                            eff_name.clone(),
                            file_id,
                            "application/octet-stream",
                            bytes,
                        )
                        .await;
                        if saved && is_same_live_session(store, sgen, expected_uid) {
                            let msg = store.tr_args("downloaded", &[("name", &eff_name)]);
                            store.show_toast(msg, OpsToastTone::Success);
                        }
                    }
                } else {
                    close_preopened(preopened_tab);
                    let saved = save_downloaded_bytes(
                        store,
                        eff_name.clone(),
                        file_id,
                        "application/octet-stream",
                        bytes,
                    )
                    .await;
                    clear_dl();
                    if saved && is_same_live_session(store, sgen, expected_uid) {
                        let msg = store.tr_args("downloaded", &[("name", &eff_name)]);
                        store.show_toast(msg, OpsToastTone::Success);
                    }
                }
            }
        });
    }
    /// Maximum raw raster image size allowed for in-memory clipboard copy (20 MiB).
    pub(crate) const MAX_CLIPBOARD_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

    pub(crate) fn exceeds_clipboard_data_uri_limit(uri: &str) -> bool {
        uri.split_once(',').is_some_and(|(_, b64)| {
            let trimmed_len = b64.trim_end_matches('=').len() as u64;
            trimmed_len.saturating_mul(3) / 4 > MAX_CLIPBOARD_IMAGE_BYTES
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    enum ClipboardImageFetchErr {
        TooLarge,
        Failed,
    }

    /// Downloads original image bytes directly into memory (bounded to `MAX_CLIPBOARD_IMAGE_BYTES`)
    /// without staging a throwaway temporary file on disk, so clipboard copy completes with minimal
    /// latency and can immediately warm both the persistent disk `img-cache` and RAM cache.
    #[cfg(not(target_arch = "wasm32"))]
    async fn fetch_original_image_bytes_native(
        store: ClientStore,
        file_id: Uuid,
        expected_sgen: u64,
        expected_uid: Option<Uuid>,
    ) -> Result<(Vec<u8>, String), ClipboardImageFetchErr> {
        let base_url = store.api_base_url.get_untracked();
        let (_, known_mime, _, _, _, _) = store.resolve_known_file_meta(file_id, None, None);
        let resp = authed_request_typed::<FileDownloadUrlResponse>(
            store,
            "GET",
            &format!("/v1/files/{file_id}/download-url?variant=original"),
            None,
        )
        .await
        .map_err(|_| ClipboardImageFetchErr::Failed)?;
        if !is_same_live_session(store, expected_sgen, expected_uid) {
            return Err(ClipboardImageFetchErr::Failed);
        }
        let max_bytes = MAX_CLIPBOARD_IMAGE_BYTES as usize;
        let mut downloaded: Option<Vec<u8>> = None;
        if let Some(trimmed) = resp
            .direct_url
            .map(|d| d.trim().to_string())
            .filter(|d| is_allowed_external_url(d, &base_url))
        {
            match fetch_authed_bytes_bounded_with_status(
                &base_url,
                trimmed,
                None,
                HttpCache::Default,
                max_bytes,
                false,
            )
            .await
            {
                Ok(b) if !b.is_empty() => downloaded = Some(b),
                Err(413) => return Err(ClipboardImageFetchErr::TooLarge),
                _ => {}
            }
        }
        if downloaded.is_none() {
            if !is_same_live_session(store, expected_sgen, expected_uid) {
                return Err(ClipboardImageFetchErr::Failed);
            }
            let fb = resolve_backend_url(&base_url, resp.fallback_url);
            match fetch_authed_bytes_bounded_with_refresh(
                store,
                &base_url,
                fb,
                HttpCache::Default,
                max_bytes,
            )
            .await
            {
                Ok(b) if !b.is_empty() => downloaded = Some(b),
                Err(413) => return Err(ClipboardImageFetchErr::TooLarge),
                _ => return Err(ClipboardImageFetchErr::Failed),
            }
        }
        let bytes = downloaded.ok_or(ClipboardImageFetchErr::Failed)?;
        if (bytes.len() as u64) > MAX_CLIPBOARD_IMAGE_BYTES {
            return Err(ClipboardImageFetchErr::TooLarge);
        }
        let eff_mime = oarchat_ui::detect_safe_raster_image_mime(&bytes)
            .map(str::to_string)
            .or_else(|| {
                (!known_mime.trim().is_empty() && known_mime.starts_with("image/"))
                    .then_some(known_mime)
            })
            .unwrap_or_else(|| "image/png".to_string());
        Ok((bytes, eff_mime))
    }

    pub fn copy_image_to_clipboard(
        store: ClientStore,
        file_id: Option<Uuid>,
        fallback_url: Option<SharedString>,
    ) {
        if store.is_live_restoring_untracked() {
            store.toast_warn("mediaForwardNotConnectedToast");
            return;
        }
        if let Some(fid) = file_id
            && store.files_downloading_ids.with_untracked(|s| s.contains(&fid))
        {
            return;
        }
        let ram_uri = file_id
            .and_then(|id| {
                store
                    .resolved_file_urls
                    .get_untracked(&(id, MediaVariant::Original))
            })
            .filter(|u| u.starts_with("data:image/"))
            .or_else(|| {
                fallback_url
                    .as_ref()
                    .filter(|u| u.starts_with("data:image/"))
                    .cloned()
            });
        if let Some(ref uri) = ram_uri
            && exceeds_clipboard_data_uri_limit(uri.as_str())
        {
            store.toast_err("mediaCopyImageTooLargeToast");
            return;
        }
        if ram_uri.is_none()
            && let Some(fid) = file_id
        {
            let (_, _, known_size, _, _, _) = store.resolve_known_file_meta(fid, None, None);
            if known_size > MAX_CLIPBOARD_IMAGE_BYTES {
                store.toast_err("mediaCopyImageTooLargeToast");
                return;
            }
        }

        // Synchronous ultra-fast path for non-Apple/non-Android targets (Windows, Linux, Web,
        // and headless tests) when a non-WebP original `data:image/` URI is already in RAM.
        // Preserves synchronous user-gesture activation on Web browsers as well.
        #[cfg(any(
            test,
            target_arch = "wasm32",
            not(any(target_os = "macos", target_os = "ios", target_os = "android"))
        ))]
        if let Some(ref uri) = ram_uri
            && !uri.as_str().starts_with("data:image/webp")
        {
            nsh_core::prelude::set_clipboard_image(uri.as_str());
            store.toast_ok("mediaImageCopiedToast");
            return;
        }

        #[cfg(target_arch = "wasm32")]
        {
            let live_connected = store.is_live_connected_untracked();
            let blob_fallback = fallback_url
                .as_ref()
                .filter(|u| u.starts_with("blob:"))
                .cloned();
            if !live_connected && ram_uri.is_none() && file_id.is_none() && blob_fallback.is_none() {
                store.toast_ok("mediaImageCopiedToast");
                return;
            }
            let sgen = current_session_generation();
            let expected_uid = store.current_user_id.get_untracked();
            let norm_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            if let Some(fid) = file_id {
                store.files_downloading_ids.update(|s| {
                    s.insert(fid);
                });
            }
            spawn_app(async move {
                let clear_dl = || {
                    if let Some(fid) = file_id
                        && current_session_generation() == sgen
                    {
                        store.files_downloading_ids.update(|s| {
                            s.remove(&fid);
                        });
                    }
                };
                // Tier 0/1: RAM WebP, local `blob:` URL (e.g. Live Support attachments),
                // or persistent Web Cache Storage hit (zero network).
                let mut resolved_bytes: Option<(Vec<u8>, String)> = ram_uri
                    .as_ref()
                    .and_then(|u| crate::media::decode_image_data_uri(u.as_str()));
                if resolved_bytes.is_none()
                    && let Some(ref blob_u) = blob_fallback
                    && let Some(win) = web_sys::window()
                {
                    use wasm_bindgen::JsCast as _;
                    if let Ok(resp_val) =
                        crate::media::await_js_promise(win.fetch_with_str(blob_u.as_str())).await
                        && let Ok(resp) = resp_val.dyn_into::<web_sys::Response>()
                        && resp.ok()
                        && let Ok(ab_prom) = resp.array_buffer()
                        && let Ok(ab) = crate::media::await_js_promise(ab_prom).await
                    {
                        let bytes = js_sys::Uint8Array::new(&ab).to_vec();
                        if (bytes.len() as u64) > MAX_CLIPBOARD_IMAGE_BYTES {
                            clear_dl();
                            if !store.live_mode.get_untracked()
                                || is_same_live_session(store, sgen, expected_uid)
                            {
                                store.toast_err("mediaCopyImageTooLargeToast");
                            }
                            return;
                        }
                        if let Some(safe_mime) = oarchat_ui::detect_safe_raster_image_mime(&bytes) {
                            resolved_bytes = Some((bytes, safe_mime.to_string()));
                        }
                    }
                }
                if resolved_bytes.is_none()
                    && let (Some(fid), Some(uid)) = (file_id, expected_uid)
                    && !norm_origin.is_empty()
                {
                    let cache_key = file_img_cache_key(fid, "original");
                    if let Some((bytes, mime_opt)) =
                        web_media_cache_read(uid, &norm_origin, &cache_key).await
                    {
                        let mime = mime_opt
                            .filter(|m| m.starts_with("image/"))
                            .unwrap_or_else(|| "image/png".to_string());
                        resolved_bytes = Some((bytes, mime));
                    }
                }
                if resolved_bytes.is_none() {
                    if !live_connected {
                        clear_dl();
                        if !store.live_mode.get_untracked()
                            || is_same_live_session(store, sgen, expected_uid)
                        {
                            store.toast_ok("mediaImageCopiedToast");
                        }
                        return;
                    }
                    let Some(fid) = file_id else {
                        clear_dl();
                        store.toast_err("mediaCopyImageFailedToast");
                        return;
                    };
                    let Ok((_, _fetched_mime, bytes)) =
                        fetch_original_file_bytes_wasm(store, fid, None, None).await
                    else {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            store.toast_err("mediaCopyImageFailedToast");
                        }
                        return;
                    };
                    // F-e882f04236: Verify safe raster magic bytes BEFORE caching, creating a
                    // `blob:` URL, or copying image bytes to clipboard on wasm32.
                    let Some(safe_mime) = oarchat_ui::detect_safe_raster_image_mime(&bytes) else {
                        clear_dl();
                        if is_same_live_session(store, sgen, expected_uid) {
                            store.toast_err("mediaCopyImageFailedToast");
                        }
                        return;
                    };
                    let eff_mime = safe_mime.to_string();
                    if let Some(uid) = expected_uid
                        && !norm_origin.is_empty()
                    {
                        let cache_key = file_img_cache_key(fid, "original");
                        web_media_cache_write(uid, &norm_origin, &cache_key, &eff_mime, &bytes)
                            .await;
                    }
                    if is_same_live_session(store, sgen, expected_uid)
                        && let Some(blob) = bytes_to_blob_object_url(&eff_mime, &bytes)
                    {
                        store.insert_resolved_file_url(
                            fid,
                            MediaVariant::Original,
                            SharedString::from(blob),
                        );
                    }
                    resolved_bytes = Some((bytes, eff_mime));
                }
                clear_dl();
                if store.live_mode.get_untracked()
                    && !is_same_live_session(store, sgen, expected_uid)
                {
                    return;
                }
                let Some((raw_bytes, raw_mime)) = resolved_bytes else {
                    store.toast_err("mediaCopyImageFailedToast");
                    return;
                };
                if (raw_bytes.len() as u64) > MAX_CLIPBOARD_IMAGE_BYTES {
                    store.toast_err("mediaCopyImageTooLargeToast");
                    return;
                }
                let Some((norm_bytes, norm_mime)) =
                    crate::media::normalize_clipboard_image_bytes(raw_bytes, &raw_mime)
                else {
                    store.toast_err("mediaCopyImageFailedToast");
                    return;
                };
                let uri =
                    crate::media::bytes_to_data_uri_budgeted_wasm(norm_mime, &norm_bytes).await;
                nsh_core::prelude::set_clipboard_image(uri);
                store.toast_ok("mediaImageCopiedToast");
            });
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let live_connected = store.is_live_connected_untracked();
            let sgen = current_session_generation();
            let expected_uid = store.current_user_id.get_untracked();
            let norm_origin =
                crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            let engine_data_dir = capture_engine_data_dir();
            if let Some(fid) = file_id {
                store.files_downloading_ids.update(|s| {
                    s.insert(fid);
                });
            }
            spawn_app(async move {
                let clear_dl = || {
                    if let Some(fid) = file_id
                        && current_session_generation() == sgen
                    {
                        store.files_downloading_ids.update(|s| {
                            s.remove(&fid);
                        });
                    }
                };
                // Tier 0/1 (zero network): read raw bytes straight from persistent `img-cache`
                // on disk (fast OS page-cache hit, no Base64 round-trip) OR decode the RAM
                // `data:image/` URI off the main thread.
                let cached_bytes: Option<(Vec<u8>, String)> = {
                    let ram_c = ram_uri.clone();
                    let dir_c = engine_data_dir.clone();
                    let orig_c = norm_origin.clone();
                    nsh_core::prelude::blocking(move || {
                        if let (Some(fid), Some(uid)) = (file_id, expected_uid)
                            && !orig_c.is_empty()
                        {
                            let cache_key = file_img_cache_key(fid, "original");
                            if let Some((b, m)) = read_img_media_cache_raw_with_root(
                                dir_c.as_deref(),
                                uid,
                                &orig_c,
                                &cache_key,
                            ) {
                                return Some((b, m.to_string()));
                            }
                        }
                        ram_c
                            .as_deref()
                            .and_then(crate::media::decode_image_data_uri)
                    })
                    .await
                    .ok()
                    .flatten()
                };

                let (raw_bytes, raw_mime, from_network) = if let Some((b, m)) = cached_bytes {
                    (b, m, false)
                } else {
                    if !live_connected {
                        clear_dl();
                        if !store.live_mode.get_untracked()
                            || is_same_live_session(store, sgen, expected_uid)
                        {
                            store.toast_ok("mediaImageCopiedToast");
                        }
                        return;
                    }
                    let Some(fid) = file_id else {
                        clear_dl();
                        store.toast_err("mediaCopyImageFailedToast");
                        return;
                    };
                    match fetch_original_image_bytes_native(store, fid, sgen, expected_uid).await {
                        Ok((b, m)) => (b, m, true),
                        Err(ClipboardImageFetchErr::TooLarge) => {
                            clear_dl();
                            if is_same_live_session(store, sgen, expected_uid) {
                                store.toast_err("mediaCopyImageTooLargeToast");
                            }
                            return;
                        }
                        Err(ClipboardImageFetchErr::Failed) => {
                            clear_dl();
                            if is_same_live_session(store, sgen, expected_uid) {
                                store.toast_err("mediaCopyImageFailedToast");
                            }
                            return;
                        }
                    }
                };

                if store.live_mode.get_untracked()
                    && !is_same_live_session(store, sgen, expected_uid)
                {
                    clear_dl();
                    return;
                }
                if (raw_bytes.len() as u64) > MAX_CLIPBOARD_IMAGE_BYTES {
                    clear_dl();
                    store.toast_err("mediaCopyImageTooLargeToast");
                    return;
                }

                // Off-thread: persist network-fetched original into `img-cache`, prepare RAM
                // cache URI when within budget, and normalize WebP -> universal PNG.
                let dir_c = engine_data_dir.clone();
                let orig_c = norm_origin.clone();
                let prep = nsh_core::prelude::blocking(move || {
                    let mut ram_cache_uri: Option<String> = None;
                    if from_network
                        && let Some(fid) = file_id
                        && oarchat_ui::detect_safe_raster_image_mime(&raw_bytes).is_some()
                    {
                        if let Some(uid) = expected_uid
                            && !orig_c.is_empty()
                        {
                            let cache_key = file_img_cache_key(fid, "original");
                            let _ = write_img_media_cache_with_root(
                                dir_c.as_deref(),
                                uid,
                                &orig_c,
                                &cache_key,
                                &raw_bytes,
                            );
                        }
                        if raw_bytes.len() <= IMG_CACHE_MAX_ENTRY_BYTES {
                            let uri = crate::media::bytes_to_data_uri(&raw_mime, &raw_bytes);
                            ram_cache_uri = Some(uri);
                        }
                    }
                    let (norm_bytes, norm_mime) =
                        crate::media::normalize_clipboard_image_bytes(raw_bytes, &raw_mime)?;
                    Some((norm_bytes, norm_mime, ram_cache_uri))
                })
                .await
                .ok()
                .flatten();

                let Some((norm_bytes, norm_mime, ram_cache_uri)) = prep else {
                    clear_dl();
                    store.toast_err("mediaCopyImageFailedToast");
                    return;
                };
                if let (Some(fid), Some(uri)) = (file_id, ram_cache_uri)
                    && (!store.live_mode.get_untracked()
                        || is_same_live_session(store, sgen, expected_uid))
                {
                    store.insert_resolved_file_url(
                        fid,
                        MediaVariant::Original,
                        SharedString::from(uri),
                    );
                }

                #[cfg(target_os = "android")]
                {
                    let fid_name = file_id.unwrap_or_else(Uuid::new_v4);
                    let dir_s = engine_data_dir.clone();
                    let staged = nsh_core::prelude::blocking(move || {
                        let dir = private_user_cache_dir("share", dir_s.as_deref()).ok()?;
                        let ext = infer_ext_from_mime(norm_mime).unwrap_or("png");
                        let (op_dir, p) =
                            create_isolated_handoff_path(&dir, &format!("clip-{fid_name}.{ext}"))
                                .ok()?;
                        write_private_file_bytes(&p, &norm_bytes).ok()?;
                        prune_handoff_dir(&dir, Some(op_dir.as_path()));
                        Some(p)
                    })
                    .await
                    .ok()
                    .flatten();
                    if store.live_mode.get_untracked()
                        && !is_same_live_session(store, sgen, expected_uid)
                    {
                        if let Some(p) = staged {
                            spawn_remove_staged_handoff_file(p);
                        }
                        clear_dl();
                        return;
                    }
                    let Some(path) = staged else {
                        clear_dl();
                        store.toast_err("mediaCopyImageFailedToast");
                        return;
                    };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    oarchat_nshm::copy_local_image_to_clipboard(path, move |res| {
                        let _ = tx.send(res);
                    });
                    let res = rx
                        .await
                        .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                    clear_dl();
                    if store.live_mode.get_untracked()
                        && !is_same_live_session(store, sgen, expected_uid)
                    {
                        return;
                    }
                    if matches!(res, oarchat_nshm::NativeShareResult::Presented) {
                        store.toast_ok("mediaImageCopiedToast");
                    } else {
                        store.toast_err("mediaCopyImageFailedToast");
                    }
                }

                #[cfg(all(any(target_os = "macos", target_os = "ios"), not(test)))]
                {
                    let fallback_bytes = norm_bytes.clone();
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    oarchat_nshm::copy_image_bytes_to_clipboard(
                        norm_bytes,
                        norm_mime.to_string(),
                        move |res| {
                            let _ = tx.send(res);
                        },
                    );
                    let res = rx
                        .await
                        .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
                    clear_dl();
                    if store.live_mode.get_untracked()
                        && !is_same_live_session(store, sgen, expected_uid)
                    {
                        return;
                    }
                    match res {
                        oarchat_nshm::NativeShareResult::Presented => {
                            store.toast_ok("mediaImageCopiedToast");
                        }
                        oarchat_nshm::NativeShareResult::Unavailable => {
                            let uri = nsh_core::prelude::blocking(move || {
                                crate::media::bytes_to_data_uri(norm_mime, &fallback_bytes)
                            })
                            .await
                            .ok();
                            if let Some(u) = uri {
                                nsh_core::prelude::set_clipboard_image(u);
                                store.toast_ok("mediaImageCopiedToast");
                            } else {
                                store.toast_err("mediaCopyImageFailedToast");
                            }
                        }
                        _ => store.toast_err("mediaCopyImageFailedToast"),
                    }
                }

                #[cfg(all(
                    not(target_os = "android"),
                    any(test, not(any(target_os = "macos", target_os = "ios")))
                ))]
                {
                    let uri = nsh_core::prelude::blocking(move || {
                        crate::media::bytes_to_data_uri(norm_mime, &norm_bytes)
                    })
                    .await
                    .ok();
                    clear_dl();
                    if store.live_mode.get_untracked()
                        && !is_same_live_session(store, sgen, expected_uid)
                    {
                        return;
                    }
                    if let Some(u) = uri {
                        nsh_core::prelude::set_clipboard_image(u);
                        store.toast_ok("mediaImageCopiedToast");
                    } else {
                        store.toast_err("mediaCopyImageFailedToast");
                    }
                }
            });
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn forward_attachment_to_channels(
        store: ClientStore,
        file_id: Uuid,
        name: String,
        mime: String,
        size_bytes: u64,
        width: Option<u32>,
        height: Option<u32>,
        thumbhash: Option<String>,
        target_channel_ids: Vec<Uuid>,
        note: String,
    ) {
        if target_channel_ids.is_empty() {
            return;
        }
        // In live mode while auth/identity is not yet verified, never fake a local send or
        // display a false success toast.
        if store.is_live_restoring_untracked() {
            store.toast_warn("mediaForwardNotConnectedToast");
            return;
        }
        let note_trimmed = note.trim().to_string();
        let me_id = store.current_user_id.get_untracked();
        let me_name = store.current_user_name.get_untracked();
        let me_title = store.current_user_title.get_untracked();
        let me_avatar = store.current_user_avatar_url.get_untracked();
        let locale = store.locale.get_untracked();
        let is_live = store.is_live_connected_untracked();

        let att_item = AttachmentItem {
            id: file_id,
            name: name.clone(),
            mime: mime.clone(),
            size_bytes,
            thumbhash,
            width,
            height,
        };
        let single_target_label = if target_channel_ids.len() == 1 {
            let cid = target_channel_ids[0];
            store.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == cid)
                    .map(|c| {
                        if c.kind == "dm" {
                            c.name.clone()
                        } else {
                            format!("#{}", c.name)
                        }
                    })
                    .unwrap_or_default()
            })
        } else {
            String::new()
        };

        // Pure offline fixture mode (no live server configured): insert locally and confirm.
        if !is_live {
            for &cid in &target_channel_ids {
                let optimistic_id = Uuid::new_v4();
                let now = Utc::now();
                let next_seq = store.messages.with_untracked(|ms| {
                    ms.iter()
                        .filter(|m| m.channel_id == cid)
                        .map(|m| m.seq)
                        .max()
                        .unwrap_or(0)
                        + 1
                });
                let msg = crate::state::ChatMessageItem {
                    id: optimistic_id,
                    client_key: Some(optimistic_id),
                    seq: next_seq,
                    channel_id: cid,
                    parent_id: None,
                    sender_id: me_id,
                    sender_name: if me_name.trim().is_empty() {
                        store.tr("meShortLabel")
                    } else {
                        me_name.clone()
                    },
                    sender_title: (!me_title.trim().is_empty()).then(|| me_title.clone()),
                    sender_avatar_url: me_avatar.clone(),
                    is_webhook: false,
                    reply_to: None,
                    body: note_trimmed.clone(),
                    created_at: now,
                    date_group: oarchat_i18n::formatters::format_date_divider_local(
                        locale,
                        now,
                        chrono::Local::now(),
                    ),
                    edited: false,
                    edited_at: None,
                    pinned: false,
                    saved: false,
                    pending_outbox: false,
                    reply_count: 0,
                    reactions: Vec::new(),
                    attachments: vec![att_item.clone()],
                };
                store.update_channel_preview_for_own_message(&msg);
                store.reconcile_confirmed_message(optimistic_id, msg, None);
            }
            let toast_msg = if target_channel_ids.len() == 1 && !single_target_label.is_empty() {
                store.tr_args("mediaForwardSuccessToast", &[("target", &single_target_label)])
            } else {
                store.tr_args(
                    "mediaForwardMultiSuccessToast",
                    &[("count", &target_channel_ids.len().to_string())],
                )
            };
            store.show_toast(toast_msg, OpsToastTone::Success);
            return;
        }

        // Live server mode: await per-target server confirmations and report exact
        // confirmed / queued / failed tallies (never claiming success before confirmation).
        let att_req = oarchat_protocol::models::AttachmentRequest {
            file_id,
            name,
            mime,
            size: size_bytes.min(i64::MAX as u64) as i64,
        };
        let mut mention_user_ids = Vec::new();
        store.append_body_mention_ids(&note_trimmed, &mut mention_user_ids);
        let mention_all = crate::composer::contains_broadcast_mention(&note_trimmed);
        let sgen = current_session_generation();
        let ws_id = store.active_workspace_id.get_untracked();
        let req_seq = crate::local_cache::next_cache_op_seq();
        spawn_app(async move {
            let mut confirmed_count = 0usize;
            let mut queued_count = 0usize;
            let mut failed_count = 0usize;
            let total = target_channel_ids.len();

            for cid in target_channel_ids {
                if !is_same_live_session(store, sgen, me_id) {
                    return;
                }
                let client_id = Uuid::new_v4();
                let req = SendMessageRequest {
                    text: note_trimmed.clone(),
                    attachments: Some(vec![att_req.clone()]),
                    blocks: None,
                    mention_user_ids: mention_user_ids.clone(),
                    mention_all,
                    reply_to_message_id: None,
                    client_msg_id: Some(client_id),
                    meeting: None,
                    notebook_card: None,
                    card: None,
                    internal_only: false,
                };
                let body_val = serde_json::to_value(&req).ok();
                match authed_request_typed::<MessageDto>(
                    store,
                    "POST",
                    &format!("/v1/channels/{cid}/messages"),
                    body_val,
                )
                .await
                {
                    Ok(dto) => {
                        confirmed_count += 1;
                        if is_same_live_session(store, sgen, me_id)
                            && store.active_workspace_id.get_untracked() == ws_id
                            && store.is_channel_live_and_unpurged(cid, req_seq)
                        {
                            let confirmed = message_from_dto_at(
                                &dto,
                                store.locale.get_untracked(),
                                chrono::Utc::now(),
                            );
                            store.update_channel_preview_for_own_message(&confirmed);
                            crate::local_cache::upsert_confirmed_message_in_cache(
                                cid,
                                dto,
                                confirmed.clone(),
                                req_seq,
                            );
                            if store.is_channel_cached_in_ram(cid) {
                                store.reconcile_confirmed_message(client_id, confirmed, None);
                            }
                        }
                    }
                    Err(err) if err.is_retryable() => {
                        if is_same_live_session(store, sgen, me_id)
                            && store.can_enqueue_retryable_send(ws_id, cid, req_seq)
                        {
                            crate::local_cache::enqueue_outbox_entry(
                                me_id,
                                client_id,
                                cid,
                                None,
                                note_trimmed.clone(),
                                vec![att_req.clone()],
                                mention_user_ids.clone(),
                                None,
                            );
                            if store.ws_connected.get_untracked() {
                                crate::local_cache::schedule_outbox_retry(store);
                            }
                            let now = Utc::now();
                            let next_seq = store.messages.with_untracked(|ms| {
                                ms.iter()
                                    .filter(|m| m.channel_id == cid)
                                    .map(|m| m.seq)
                                    .max()
                                    .unwrap_or(0)
                                    + 1
                            });
                            let pending_msg = crate::state::ChatMessageItem {
                                id: client_id,
                                client_key: Some(client_id),
                                seq: next_seq,
                                channel_id: cid,
                                parent_id: None,
                                sender_id: me_id,
                                sender_name: if me_name.trim().is_empty() {
                                    store.tr("meShortLabel")
                                } else {
                                    me_name.clone()
                                },
                                sender_title: (!me_title.trim().is_empty())
                                    .then(|| me_title.clone()),
                                sender_avatar_url: me_avatar.clone(),
                                is_webhook: false,
                                reply_to: None,
                                body: note_trimmed.clone(),
                                created_at: now,
                                date_group: oarchat_i18n::formatters::format_date_divider_local(
                                    locale,
                                    now,
                                    chrono::Local::now(),
                                ),
                                edited: false,
                                edited_at: None,
                                pinned: false,
                                saved: false,
                                pending_outbox: true,
                                reply_count: 0,
                                reactions: Vec::new(),
                                attachments: vec![att_item.clone()],
                            };
                            store.update_channel_preview_for_own_message(&pending_msg);
                            if store.is_channel_cached_in_ram(cid) {
                                store.upsert_pending_outbox_message(pending_msg);
                            }
                            queued_count += 1;
                        } else {
                            failed_count += 1;
                        }
                    }
                    Err(_) => {
                        failed_count += 1;
                    }
                }
            }

            if !is_same_live_session(store, sgen, me_id) {
                return;
            }
            if confirmed_count == total {
                let toast_msg = if total == 1 && !single_target_label.is_empty() {
                    store.tr_args("mediaForwardSuccessToast", &[("target", &single_target_label)])
                } else {
                    store.tr_args(
                        "mediaForwardMultiSuccessToast",
                        &[("count", &confirmed_count.to_string())],
                    )
                };
                store.show_toast(toast_msg, OpsToastTone::Success);
            } else if queued_count == total {
                let msg = store.tr_args(
                    "mediaForwardQueuedToast",
                    &[("count", &queued_count.to_string())],
                );
                store.show_toast(msg, OpsToastTone::Warning);
            } else if confirmed_count > 0 || queued_count > 0 {
                let msg = store.tr_args(
                    "mediaForwardPartialToast",
                    &[
                        ("sent", &confirmed_count.to_string()),
                        ("queued", &queued_count.to_string()),
                        ("failed", &failed_count.to_string()),
                    ],
                );
                store.show_toast(msg, OpsToastTone::Warning);
            } else {
                store.toast_err("mediaForwardFailedToast");
            }
        });
    }
    pub(crate) fn apply_created_live_workspace(
        store: ClientStore,
        ws: WorkspaceDto,
        req_seq: u64,
    ) -> bool {
        if store.workspace_revoke_seq.with(|m| m.get(&ws.id).copied().unwrap_or(0) > req_seq) {
            return false;
        }
        let is_latest_nav = store.claim_latest_invite_nav_intent(req_seq);
        if is_latest_nav {
            store.pending_invite_switch.replace(None);
        }
        let commit_seq = crate::local_cache::next_cache_op_seq();
        store.mark_workspaces_list_sync(commit_seq);
        store.workspaces.update(|list| {
            if let Some(existing) = list.iter_mut().find(|w| w.id == ws.id) {
                existing.name = ws.name.clone();
                existing.slug = ws.slug.clone();
                existing.role = "owner".into();
            } else {
                list.push(WorkspaceItem {
                    id: ws.id,
                    name: ws.name.clone(),
                    slug: ws.slug.clone(),
                    role: "owner".into(),
                    plan: "Free".into(),
                    member_count: 1,
                });
            }
        });
        if is_latest_nav {
            if store.active_workspace_id.get_untracked() != ws.id {
                store.switch_workspace_auto(ws.id);
            } else {
                store.sync_rename_workspace_input_if_idle(ws.name);
            }
        } else if store.active_workspace_id.get_untracked() == ws.id {
            store.sync_rename_workspace_input_if_idle(ws.name);
        }
        crate::live_api::refresh_workspaces_list_only(store, is_latest_nav.then_some(ws.id));
        store.toast_ok("toastWorkspaceCreated");
        true
    }
    pub fn create_live_workspace(store: ClientStore, name: String) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() { return; }
        let req_seq = crate::local_cache::next_cache_op_seq();
        store.mark_latest_invite_req(req_seq);
        if !store.is_live_connected() {
            let slug = trimmed.to_lowercase().replace(' ', "-");
            apply_created_live_workspace(store, WorkspaceDto { id: Uuid::new_v4(), name: trimmed, slug, version: 1 }, req_seq);
            return;
        }
        spawn_authed_typed_ok::<WorkspaceDto>(store, "POST", "/v1/workspaces".into(), to_val(&CreateWorkspaceRequest { name: trimmed }), move |c| {
            apply_created_live_workspace(store, c, req_seq);
        });
    }
    thread_local! {
        static PARTIAL_READ_REFRESH_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
    }
    pub(crate) fn schedule_coalesced_channel_counts_refresh(store: ClientStore, ws_id: Uuid) {
        if ws_id.is_nil() || !store.is_live_connected_untracked() {
            return;
        }
        let sgen = current_session_generation();
        let rgen = PARTIAL_READ_REFRESH_GEN.with(|c| {
            let next = c.get().wrapping_add(1);
            c.set(next);
            next
        });
        spawn_app(async move {
            nsh_core::prelude::timer(std::time::Duration::from_millis(120)).await;
            if PARTIAL_READ_REFRESH_GEN.with(|c| c.get() == rgen)
                && current_session_generation() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && store.is_live_connected_untracked()
            {
                crate::live_api::refresh_workspace_channels_only(store);
            }
        });
    }
    /// Counts distinct loaded non-self root messages (`parent_id.is_none()`) in `channel_id`
    /// that were newly covered by advancing the read cursor `(prev_read_seq, new_read_seq]`
    /// and distinct loaded non-self root messages still unread after `new_read_seq`.
    /// Mirrors backend `CHANNEL_METRICS_COLS` semantics (excluding own non-webhook messages
    /// and thread replies) without ever estimating unread deltas from raw sequence gaps.
    fn count_confirmed_root_unread_delta(
        store: ClientStore,
        channel_id: Uuid,
        prev_read_seq: i64,
        new_read_seq: i64,
    ) -> (u32, u32) {
        let me_uid = store.current_user_id.get_untracked();
        let me_name = store.current_user_name.get_untracked();
        let mut seen_ids = HashSet::new();
        let mut confirmed_read = 0u32;
        let mut confirmed_remaining = 0u32;
        let mut visit = |list: &[crate::state::ChatMessageItem]| {
            for m in list {
                if m.channel_id != channel_id
                    || m.parent_id.is_some()
                    || m.seq <= prev_read_seq
                    || !seen_ids.insert(m.id)
                {
                    continue;
                }
                let is_own_non_webhook = !m.is_webhook
                    && match me_uid {
                        Some(uid) => m.sender_id == Some(uid),
                        None => !me_name.is_empty() && m.sender_name == me_name,
                    };
                if is_own_non_webhook {
                    continue;
                }
                if m.seq <= new_read_seq {
                    confirmed_read = confirmed_read.saturating_add(1);
                } else {
                    confirmed_remaining = confirmed_remaining.saturating_add(1);
                }
            }
        };
        store.messages.with_untracked(|list| visit(list));
        store.mentions_list.with_untracked(|list| visit(list));
        (confirmed_read, confirmed_remaining)
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum ChannelReadPutDecision {
        Ignored,
        Settled,
        CoalescedChannelCountsRefresh,
        RecoverWithAuthoritativeRefresh { refresh_mentions: bool },
    }
    /// Determines whether a `PUT /v1/channels/{id}/read` should be sent for
    /// `new_read_seq` and records it as in-flight when dispatched. Allows safely
    /// retrying an unconfirmed/failed watermark even when local `prev_read_seq`
    /// already equals `new_read_seq`, while suppressing duplicate concurrent PUTs.
    pub(crate) fn plan_channel_read_put(
        store: ClientStore,
        channel_id: Uuid,
        prev_read_seq: i64,
        new_read_seq: i64,
        is_full_read: bool,
    ) -> bool {
        if new_read_seq <= 0 {
            return false;
        }
        store.channel_read_sync.with(|m| {
            let e = m
                .entry(channel_id)
                .or_insert(crate::state::ChannelReadSyncState {
                    confirmed_seq: prev_read_seq,
                    inflight_seq: 0,
                    failed_seq: 0,
                });
            if e.inflight_seq >= new_read_seq {
                return false;
            }
            let should_send =
                new_read_seq > prev_read_seq || new_read_seq > e.confirmed_seq || is_full_read;
            if should_send {
                e.inflight_seq = e.inflight_seq.max(new_read_seq);
                if e.failed_seq <= new_read_seq {
                    e.failed_seq = 0;
                }
            }
            should_send
        })
    }
    /// Reconciles the outcome of a `PUT /v1/channels/{id}/read` request scoped to
    /// `(sgen, me_id, ws_id, channel_id)`. On transient failure, never rolls back
    /// a newer confirmed or in-flight watermark, keeps `confirmed_seq < sent_seq`
    /// so repeat attempts retry instead of skipping, surfaces a localized error
    /// toast, and requests an authoritative channel (+ mentions) refresh.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconcile_channel_read_put_result(
        store: ClientStore,
        channel_id: Uuid,
        ws_id: Uuid,
        me_id: Option<Uuid>,
        sgen: u64,
        sent_seq: i64,
        is_partial: bool,
        res: Result<(), &ApiClientError>,
    ) -> ChannelReadPutDecision {
        if current_session_generation() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || store.current_user_id.get_untracked() != me_id
            || !store
                .channels
                .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
        {
            return ChannelReadPutDecision::Ignored;
        }
        match res {
            Ok(()) => {
                store.channel_read_sync.with(|m| {
                    let e = m.entry(channel_id).or_default();
                    e.confirmed_seq = e.confirmed_seq.max(sent_seq);
                    if e.inflight_seq <= e.confirmed_seq {
                        e.inflight_seq = 0;
                    }
                    if e.failed_seq <= e.confirmed_seq {
                        e.failed_seq = 0;
                    }
                });
                let mut still_has_newer_unread = false;
                update_vec_item(store.channels, |c| c.id == channel_id, |c| {
                    if c.last_read_seq < sent_seq {
                        c.last_read_seq = sent_seq;
                    }
                    if c.last_read_seq >= c.last_seq {
                        c.unread_count = 0;
                        c.mention_count = 0;
                    } else {
                        let remaining_cap = (c.last_seq - c.last_read_seq).max(0) as u32;
                        c.unread_count = c.unread_count.min(remaining_cap);
                        c.mention_count = c.mention_count.min(remaining_cap);
                        if c.unread_count > 0 || c.mention_count > 0 {
                            still_has_newer_unread = true;
                        }
                    }
                });
                store.persist_confirmed_channel_read_in_caches(channel_id, sent_seq);
                if is_partial || still_has_newer_unread {
                    ChannelReadPutDecision::CoalescedChannelCountsRefresh
                } else {
                    ChannelReadPutDecision::Settled
                }
            }
            Err(err) => {
                let superseded = store.channel_read_sync.with(|m| {
                    let e = m.entry(channel_id).or_default();
                    if e.confirmed_seq >= sent_seq || e.inflight_seq > sent_seq {
                        return true;
                    }
                    if e.inflight_seq <= sent_seq {
                        e.inflight_seq = 0;
                    }
                    e.failed_seq = e.failed_seq.max(sent_seq);
                    false
                });
                if superseded {
                    return ChannelReadPutDecision::Ignored;
                }
                toast_err(store, err);
                let refresh_mentions = store.rail_view.get_untracked()
                    == crate::state::RailView::Mentions
                    || store.mobile_messages_segment.get_untracked()
                        == crate::state::MobileMessagesSegment::Mentions
                    || store
                        .mentions_list
                        .with_untracked(|l| l.iter().any(|m| m.channel_id == channel_id));
                ChannelReadPutDecision::RecoverWithAuthoritativeRefresh { refresh_mentions }
            }
        }
    }
    /// Advances a channel's read high-water mark either to the channel's latest seq
    /// (`target_seq = None`) or strictly up to `Some(seq)` so newer mentions and unread
    /// messages remain unread. Never clears `unread_below_count` for a different channel
    /// or when unread messages still remain below `new_read_seq`. For partial reads,
    /// avoids estimating unread counts from sparse sequence deltas and schedules a
    /// coalesced authoritative channel-counts refresh once the `/read` PUT succeeds.
    pub fn mark_channel_read_up_to_live(
        store: ClientStore,
        channel_id: Uuid,
        target_seq: Option<i64>,
    ) {
        let ch_info = store.channels.with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| (c.last_seq, c.last_read_seq, c.unread_count, c.mention_count))
        });
        let Some((ch_last_seq, prev_read_seq, prev_unread, prev_mentions)) = ch_info else {
            return;
        };
        let is_full_read = match target_seq {
            None => true,
            Some(ts) if ts <= 0 => return,
            Some(ts) => ch_last_seq == 0 || ts >= ch_last_seq,
        };
        let desired_seq = match target_seq {
            None => ch_last_seq,
            Some(ts) => {
                if ch_last_seq > 0 {
                    ts.min(ch_last_seq)
                } else {
                    ts
                }
            }
        };
        let new_read_seq = prev_read_seq.max(desired_seq);
        let (newly_marked_mentions, remaining_unread_mentions) = if new_read_seq > 0 || is_full_read
        {
            store.mark_channel_mentions_read_up_to_local(channel_id, new_read_seq, is_full_read)
        } else {
            (0, 0)
        };
        let is_partial = !is_full_read && new_read_seq < ch_last_seq;
        let (confirmed_read_roots, confirmed_remaining_roots) =
            if is_partial && new_read_seq > prev_read_seq {
                count_confirmed_root_unread_delta(store, channel_id, prev_read_seq, new_read_seq)
            } else {
                (0, 0)
            };
        let needs_upd = if !is_partial {
            prev_unread != 0 || prev_mentions != 0 || prev_read_seq != new_read_seq
        } else {
            new_read_seq != prev_read_seq || newly_marked_mentions > 0 || confirmed_read_roots > 0
        };
        if needs_upd {
            update_vec_item(store.channels, |c| c.id == channel_id, |c| {
                if !is_partial {
                    c.unread_count = 0;
                    c.mention_count = 0;
                    c.last_read_seq = c.last_read_seq.max(new_read_seq).max(c.last_seq);
                } else {
                    let remaining_cap = (c.last_seq - new_read_seq).max(0) as u32;
                    let next_mentions = c
                        .mention_count
                        .saturating_sub(newly_marked_mentions)
                        .min(remaining_cap)
                        .max(remaining_unread_mentions);
                    // Keep root-only `unread_count` independent of thread-inclusive `mention_count`
                    // (backend `CHANNEL_METRICS_COLS`: unread_count counts `parent_id IS NULL` while
                    // unread_mention_count also includes thread replies).
                    let next_unread = c
                        .unread_count
                        .saturating_sub(confirmed_read_roots)
                        .min(remaining_cap)
                        .max(confirmed_remaining_roots);
                    c.last_read_seq = new_read_seq;
                    c.mention_count = next_mentions;
                    c.unread_count = next_unread;
                }
            });
        }
        let covers_active_tail = store.active_channel_id.get_untracked() == channel_id
            && !is_partial;
        if covers_active_tail && store.unread_below_count.get_untracked() != 0 {
            store.unread_below_count.set(0);
        }
        store.clear_channel_threads_read_local(channel_id, new_read_seq, !is_partial);
        if store.is_live_restoring_untracked() && new_read_seq > 0 {
            // Preserve the true server-confirmed floor while session identity is still
            // restoring so once verified, `needs_channel_read_sync` dispatches `PUT /read`.
            store.channel_read_sync.with(|m| {
                m.entry(channel_id)
                    .or_insert(crate::state::ChannelReadSyncState {
                        confirmed_seq: prev_read_seq,
                        inflight_seq: 0,
                        failed_seq: 0,
                    });
            });
        }
        let force_full = is_full_read && (prev_unread > 0 || prev_mentions > 0);
        if store.is_live_connected_untracked()
            && plan_channel_read_put(store, channel_id, prev_read_seq, new_read_seq, force_full)
        {
            let ws_id = store.active_workspace_id.get_untracked();
            let me_id = store.current_user_id.get_untracked();
            let sgen = current_session_generation();
            let path = format!("/v1/channels/{channel_id}/read");
            let body = to_val(&ReadRequest { seq: new_read_seq });
            spawn_app(async move {
                let res = authed_request(store, "PUT", &path, body).await;
                let decision = reconcile_channel_read_put_result(
                    store,
                    channel_id,
                    ws_id,
                    me_id,
                    sgen,
                    new_read_seq,
                    is_partial,
                    res.as_ref().map(|_| ()),
                );
                match decision {
                    ChannelReadPutDecision::Ignored | ChannelReadPutDecision::Settled => {}
                    ChannelReadPutDecision::CoalescedChannelCountsRefresh => {
                        schedule_coalesced_channel_counts_refresh(store, ws_id);
                    }
                    ChannelReadPutDecision::RecoverWithAuthoritativeRefresh {
                        refresh_mentions,
                    } => {
                        crate::live_api::refresh_workspace_channels_only(store);
                        if refresh_mentions {
                            crate::live_api::fetch_mentions(store, None);
                        }
                    }
                }
            });
        }
    }
    pub fn mark_channel_read_live(store: ClientStore, channel_id: Uuid) {
        mark_channel_read_up_to_live(store, channel_id, None);
    }
    pub fn mark_channels_read_bulk(store: ClientStore, channel_ids: Vec<Uuid>) {
        let mut seen = HashSet::with_capacity(channel_ids.len());
        for cid in channel_ids {
            if !cid.is_nil() && seen.insert(cid) {
                mark_channel_read_live(store, cid);
            }
        }
    }
    pub fn mark_single_mention_read(store: ClientStore, channel_id: Uuid, message_id: Uuid) {
        let mention_info = store
            .mentions_list
            .with_untracked(|list| {
                list.iter()
                    .find(|m| m.id == message_id)
                    .map(|m| (m.seq, m.parent_id))
            })
            .or_else(|| {
                store.messages.with_untracked(|list| {
                    list.iter()
                        .find(|m| m.id == message_id)
                        .map(|m| (m.seq, m.parent_id))
                })
            });
        let (target_seq, parent_id) = mention_info.unwrap_or((0, None));
        if let Some(root_id) = parent_id {
            // Thread-reply @mention: advance only `thread_reads` for `root_id` up to `target_seq`
            // so unrelated unread main-channel messages remain intact.
            mark_thread_read_up_to(store, root_id, (target_seq > 0).then_some(target_seq));
        } else if target_seq > 0 {
            mark_channel_read_up_to_live(store, channel_id, Some(target_seq));
        } else {
            let was_unread = store
                .mentions_meta
                .with_untracked(|m| m.get(&message_id).is_none_or(|e| e.unread));
            if was_unread {
                update_vec_item(store.channels, |c| c.id == channel_id, |c| {
                    c.mention_count = c.mention_count.saturating_sub(1);
                });
            }
        }
        let ch_name = store
            .mentions_meta
            .with_untracked(|m| m.get(&message_id).map(|x| x.channel_name.clone()))
            .or_else(|| {
                store.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == channel_id)
                        .map(|c| c.name.clone())
                })
            })
            .unwrap_or_default();
        store.mentions_meta.update(|m| {
            m.insert(
                message_id,
                crate::state::MentionMeta {
                    channel_name: ch_name,
                    unread: false,
                },
            );
        });
    }
    pub fn mark_all_mentions_read(store: ClientStore) {
        let mut max_seq_by_channel: HashMap<Uuid, i64> = HashMap::new();
        let mut max_seq_by_thread: HashMap<Uuid, i64> = HashMap::new();
        let mut mention_channels: HashSet<Uuid> = HashSet::new();
        store.mentions_list.with_untracked(|list| {
            for m in list {
                if !m.channel_id.is_nil() {
                    mention_channels.insert(m.channel_id);
                }
                if store.mention_is_unread(m) && !m.channel_id.is_nil() {
                    if let Some(root_id) = m.parent_id {
                        let e = max_seq_by_thread.entry(root_id).or_insert(0);
                        *e = (*e).max(m.seq);
                    } else {
                        let e = max_seq_by_channel.entry(m.channel_id).or_insert(0);
                        *e = (*e).max(m.seq);
                    }
                }
            }
        });
        store.channel_read_sync.with(|sync| {
            for cid in mention_channels {
                if let Some(st) = sync.get(&cid)
                    && st.failed_seq > st.confirmed_seq
                {
                    let e = max_seq_by_channel.entry(cid).or_insert(0);
                    *e = (*e).max(st.failed_seq);
                }
            }
        });
        for (root_id, max_seq) in max_seq_by_thread {
            mark_thread_read_up_to(store, root_id, (max_seq > 0).then_some(max_seq));
        }
        for (cid, max_seq) in max_seq_by_channel {
            if max_seq > 0 {
                mark_channel_read_up_to_live(store, cid, Some(max_seq));
            } else {
                update_vec_item(store.channels, |c| c.id == cid, |c| {
                    c.mention_count = 0;
                });
            }
        }
        // Also clear any local/offline mention unread flags whose channel has seq == 0.
        let ids_to_clear: Vec<(Uuid, Uuid)> = store.mentions_list.with_untracked(|list| {
            list.iter()
                .filter(|m| store.mention_is_unread(m))
                .map(|m| (m.id, m.channel_id))
                .collect()
        });
        if !ids_to_clear.is_empty() {
            store.mentions_meta.update(|meta| {
                for (mid, cid) in ids_to_clear {
                    let ch_name = meta
                        .get(&mid)
                        .map(|m| m.channel_name.clone())
                        .unwrap_or_else(|| {
                            store.channels.with_untracked(|chs| {
                                chs.iter()
                                    .find(|c| c.id == cid)
                                    .map(|c| c.name.clone())
                                    .unwrap_or_default()
                            })
                        });
                    meta.insert(mid, crate::state::MentionMeta { channel_name: ch_name, unread: false });
                }
            });
        }
        store.show_toast(store.tr("mentionsMarkedAllReadToast"), OpsToastTone::Success);
    }

    fn export_item_from_dto(dto: ExportJobDto, locale: Locale) -> ExportJobItem {
        let created_label = oarchat_i18n::formatters::format_local_short_datetime(locale, dto.created_at);
        let expires_label = dto
            .expires_at
            .map(|e| {
                let hrs = (e - Utc::now()).num_hours().max(0);
                oarchat_i18n::t_plural(locale, "exportExpiresHours", hrs, &[])
            })
            .unwrap_or_default();
        ExportJobItem {
            id: dto.id,
            scope: dto.scope,
            format: dto.format,
            status: dto.status,
            progress_pct: dto.progress_pct,
            requester_name: dto.requester_name,
            file_name: dto.file_name.unwrap_or_default(),
            size_bytes: dto.size_bytes.unwrap_or(0).max(0) as u64,
            message_count: dto.message_count.max(0) as u64,
            channel_count: dto.channel_count.max(0) as u64,
            file_count: dto.file_count.max(0) as u64,
            encrypted: dto.encrypted,
            created_label,
            expires_label,
            created_at_dt: Some(dto.created_at),
            expires_at_dt: dto.expires_at,
            channel_id: dto.channel_id,
            channel_name: dto.channel_name,
            error_message: dto.error_message,
        }
    }

    fn siem_item_from_dto(dto: SiemTokenDto, locale: Locale) -> SiemTokenItem {
        let last_used_label = dto
            .last_used_at
            .map(|dt| oarchat_i18n::formatters::format_local_short_datetime(locale, dt))
            .unwrap_or_else(|| "-".into());
        SiemTokenItem {
            id: dto.id,
            name: dto.name,
            token_prefix: dto.token_prefix,
            last_used_label,
            last_used_at_dt: dto.last_used_at,
        }
    }

    pub(crate) async fn save_downloaded_bytes(store: ClientStore, filename: String, fallback_id: Uuid, mime: &str, bytes: Vec<u8>) -> bool {
        #[cfg(target_arch = "wasm32")]
        {
            use wasm_bindgen::JsCast;
            let _ = fallback_id;
            let mut ok = false;
            if let Some(obj_url) = bytes_to_blob_object_url(mime, &bytes) {
                if let Some(doc) = web_sys::window().and_then(|w| w.document())
                    && let Ok(el) = doc.create_element("a")
                    && let Ok(a) = el.dyn_into::<web_sys::HtmlAnchorElement>()
                {
                    a.set_href(&obj_url);
                    a.set_download(&filename);
                    a.click();
                    ok = true;
                }
                // Delay revoking object URL so Safari / Firefox finish initiating the blob download (#25).
                spawn_app(async move {
                    timer(Duration::from_secs(30)).await;
                    let _ = web_sys::Url::revoke_object_url(&obj_url);
                });
            }
            if !ok { store.toast_err("downloadFailed"); }
            ok
        }
        #[cfg(all(not(target_arch = "wasm32"), any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = mime;
            let safe_name = sanitize_download_filename(&filename, fallback_id);
            let (target_path, used_native_dialog) = match nsh_core::prelude::file_dialog()
                .file_name(safe_name.clone())
                .save_file()
                .await
            {
                Ok(Some(chosen)) => (chosen, true),
                Ok(None) => return false, // User canceled save dialog cleanly (#2).
                Err(_) => (
                    // Fallback when native save dialog is unavailable (e.g. headless/sandbox).
                    oarchat_nshm::platform_app_data_dir()
                        .unwrap_or_else(std::env::temp_dir)
                        .join("downloads")
                        .join(safe_name),
                    false,
                ),
            };
            let saved = nsh_core::prelude::blocking(move || -> Result<std::path::PathBuf, String> {
                if let Some(parent) = target_path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                std::fs::write(&target_path, &bytes).map_err(|e| e.to_string())?;
                Ok(target_path)
            })
            .await;
            match saved {
                Ok(Ok(p)) => {
                    #[cfg(not(test))]
                    if used_native_dialog {
                        let _ = nsh_core::prelude::reveal_path(&p).await;
                    }
                    #[cfg(test)]
                    let _ = (p, used_native_dialog);
                    true
                }
                _ => {
                    store.toast_err("downloadErrWriteFailed");
                    false
                }
            }
        }
        #[cfg(all(not(target_arch = "wasm32"), not(any(target_os = "macos", target_os = "windows", target_os = "linux"))))]
        {
            let safe_name = sanitize_download_filename(&filename, fallback_id);
            let sn_for_write = safe_name.clone();
            let engine_data_dir = capture_engine_data_dir();
            let staged = nsh_core::prelude::blocking(move || -> Result<std::path::PathBuf, String> {
                let staging_dir = private_user_cache_dir("share", engine_data_dir.as_deref())?;
                let (op_dir, target) = create_isolated_handoff_path(&staging_dir, &sn_for_write)?;
                write_private_file_bytes(&target, &bytes)?;
                prune_handoff_dir(&staging_dir, Some(op_dir.as_path()));
                Ok(target)
            })
            .await;
            let Ok(Ok(staged_path)) = staged else {
                store.toast_err("downloadErrWriteFailed");
                return false;
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            nsh_core::prelude::dismiss_keyboard();
            oarchat_nshm::export_document_to_user(
                staged_path.clone(),
                safe_name,
                mime.to_string(),
                move |res| {
                    let _ = tx.send(res);
                },
            );
            let res = rx
                .await
                .unwrap_or(oarchat_nshm::NativeShareResult::Unavailable);
            match res {
                oarchat_nshm::NativeShareResult::SavedToDownloads => {
                    spawn_remove_staged_handoff_file(staged_path);
                    true
                }
                oarchat_nshm::NativeShareResult::Presented => false,
                oarchat_nshm::NativeShareResult::Busy => {
                    spawn_remove_staged_handoff_file(staged_path);
                    false
                }
                _ => {
                    spawn_remove_staged_handoff_file(staged_path);
                    store.toast_err("downloadErrWriteFailed");
                    false
                }
            }
        }
    }

    pub fn fetch_workspace_exports(store: ClientStore) {
        if !store.is_live_connected_untracked() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() { return; }
        let poll_gen = store.export_poll_gen.get_untracked().wrapping_add(1);
        store.export_poll_gen.set(poll_gen);
        fetch_workspace_exports_inner(store, ws_id, poll_gen, 0);
    }

    fn fetch_workspace_exports_inner(store: ClientStore, ws_id: Uuid, poll_gen: u64, retry_attempt: u8) {
        let (me_id, sgen, locale) = (
            store.current_user_id.get_untracked(),
            current_session_generation(),
            store.locale.get_untracked(),
        );
        spawn_app(async move {
            let res = authed_request_typed::<WorkspaceExportsResponse>(
                store,
                "GET",
                &format!("/v1/workspaces/{ws_id}/exports"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || store.export_poll_gen.get_untracked() != poll_gen
            {
                return;
            }
            match res {
                Ok(resp) => {
                    let jobs: Vec<ExportJobItem> = resp.jobs.into_iter().map(|j| export_item_from_dto(j, locale)).collect();
                    let siems: Vec<SiemTokenItem> = resp.siem_tokens.into_iter().map(|t| siem_item_from_dto(t, locale)).collect();
                    let has_active = jobs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"));
                    batch(|| {
                        store.export_jobs.set(jobs);
                        store.siem_tokens.set(siems);
                        hydrate_server_dm_consent(store, resp.consent.self_consented);
                        store.export_consent.set(ExportConsentSummary {
                            consented_members: resp.consent.consented_members.max(0) as u32,
                            total_active_members: resp.consent.total_active_members.max(0) as u32,
                        });
                    });
                    if has_active {
                        timer(Duration::from_secs(3)).await;
                        if current_session_generation() == sgen
                            && store.settings_open.get_untracked()
                            && store.active_workspace_id.get_untracked() == ws_id
                            && store.export_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_workspace_exports_inner(store, ws_id, poll_gen, 0);
                        }
                    }
                }
                Err(_) => {
                    let has_active = store.export_jobs.with_untracked(|xs| {
                        xs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"))
                    });
                    if has_active && retry_attempt < 3 {
                        timer(Duration::from_secs(3 * u64::from(retry_attempt + 1))).await;
                        if current_session_generation() == sgen
                            && store.settings_open.get_untracked()
                            && store.active_workspace_id.get_untracked() == ws_id
                            && store.export_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_workspace_exports_inner(store, ws_id, poll_gen, retry_attempt + 1);
                        }
                    }
                }
            }
        });
    }

    pub fn fetch_personal_exports(store: ClientStore) {
        if !store.is_live_connected_untracked() { return; }
        let poll_gen = store.personal_export_poll_gen.get_untracked().wrapping_add(1);
        store.personal_export_poll_gen.set(poll_gen);
        fetch_personal_exports_inner(store, poll_gen, 0);
    }

    fn fetch_personal_exports_inner(store: ClientStore, poll_gen: u64, retry_attempt: u8) {
        let (me_id, sgen, locale) = (
            store.current_user_id.get_untracked(),
            current_session_generation(),
            store.locale.get_untracked(),
        );
        spawn_app(async move {
            let res = authed_request_typed::<PersonalExportsResponse>(store, "GET", "/v1/me/exports", None).await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.personal_export_poll_gen.get_untracked() != poll_gen
            {
                return;
            }
            match res {
                Ok(resp) => {
                    let jobs: Vec<ExportJobItem> = resp.jobs.into_iter().map(|j| export_item_from_dto(j, locale)).collect();
                    let has_active = jobs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"));
                    batch(|| {
                        store.personal_export_jobs.set(jobs);
                        hydrate_server_dm_consent(store, resp.self_consented);
                    });
                    if has_active {
                        timer(Duration::from_secs(3)).await;
                        if current_session_generation() == sgen
                            && store.settings_open.get_untracked()
                            && store.current_user_id.get_untracked() == me_id
                            && store.personal_export_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_personal_exports_inner(store, poll_gen, 0);
                        }
                    }
                }
                Err(_) => {
                    let has_active = store.personal_export_jobs.with_untracked(|xs| {
                        xs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"))
                    });
                    if has_active && retry_attempt < 3 {
                        timer(Duration::from_secs(3 * u64::from(retry_attempt + 1))).await;
                        if current_session_generation() == sgen
                            && store.settings_open.get_untracked()
                            && store.current_user_id.get_untracked() == me_id
                            && store.personal_export_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_personal_exports_inner(store, poll_gen, retry_attempt + 1);
                        }
                    }
                }
            }
        });
    }

    pub fn create_workspace_export(
        store: ClientStore,
        scope: String,
        format: Option<String>,
        range_days: Option<i32>,
        include_attachments: bool,
        passphrase: Option<String>,
    ) {
        let locale = store.locale.get_untracked();
        let is_slack = format
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case("slack_zip"));
        if !store.is_live_connected_untracked() {
            let is_mig = scope == "workspace_migration";
            let enc = !is_slack
                && is_mig
                && passphrase.as_deref().is_some_and(|p| !p.trim().is_empty());
            let (fmt_label, file_name) = if is_slack {
                ("slack_zip", "oarchat-slack-export.zip".to_string())
            } else if !is_mig {
                ("zip_html_jsonl", "oarchat-export.zip".to_string())
            } else if enc {
                ("oar_tar_gz", "oarchat-export.oar.tar.gz.enc".to_string())
            } else {
                ("oar_tar_gz", "oarchat-export.oar.tar.gz".to_string())
            };
            let now = Utc::now();
            let exp = now + ChronoDuration::hours(24);
            let item = ExportJobItem {
                id: Uuid::new_v4(),
                scope: scope.clone(),
                format: fmt_label.into(),
                status: "ready".into(),
                progress_pct: 100,
                requester_name: store.current_user_name.get_untracked(),
                file_name,
                size_bytes: if include_attachments { 48 * 1024 * 1024 } else { 2 * 1024 * 1024 },
                message_count: store.messages.with_untracked(Vec::len) as u64,
                channel_count: store.channels.with_untracked(Vec::len) as u64,
                file_count: if include_attachments { 12 } else { 0 },
                encrypted: enc,
                created_label: oarchat_i18n::formatters::format_local_short_datetime(locale, now),
                expires_label: oarchat_i18n::t_plural(locale, "exportExpiresHours", 24, &[]),
                created_at_dt: Some(now),
                expires_at_dt: Some(exp),
                channel_id: None,
                channel_name: None,
                error_message: None,
            };
            store.export_jobs.update(|xs| xs.insert(0, item));
            store.toast_ok("exportCreatedToast");
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let req = CreateWorkspaceExportRequest {
            scope,
            format: is_slack.then(|| "slack_zip".to_string()),
            range_days,
            include_attachments,
            max_file_bytes: None,
            passphrase: (!is_slack)
                .then_some(passphrase)
                .flatten()
                .filter(|p| !p.trim().is_empty()),
        };
        spawn_authed_typed_ok::<ExportJobDto>(
            store,
            "POST",
            format!("/v1/workspaces/{ws_id}/exports"),
            to_val(&req),
            move |dto| {
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                let item = export_item_from_dto(dto, store.locale.get_untracked());
                store.export_jobs.update(|xs| xs.insert(0, item));
                store.toast_ok("exportCreatedToast");
                fetch_workspace_exports(store);
            },
        );
    }

    pub fn remind_export_consent(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            let c = store.export_consent.get_untracked();
            let pending = c.total_active_members.saturating_sub(c.consented_members);
            if pending == 0 {
                store.toast_info("exportRemindConsentAllDoneToast");
            } else {
                let msg = store.tr_plural("exportRemindConsentToast", i64::from(pending), &[]);
                store.show_toast(msg, OpsToastTone::Info);
            }
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        spawn_authed_typed_ok::<ExportConsentRemindResponse>(
            store,
            "POST",
            format!("/v1/workspaces/{ws_id}/exports/remind-consent"),
            Some(json!({})),
            move |resp| {
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                if resp.reminded_count <= 0 {
                    store.toast_info("exportRemindConsentAllDoneToast");
                } else {
                    let msg = store.tr_plural("exportRemindConsentToast", resp.reminded_count, &[]);
                    store.show_toast(msg, OpsToastTone::Info);
                }
            },
        );
    }

    pub fn create_channel_export(
        store: ClientStore,
        channel_id: Uuid,
        channel_name: String,
        format: String,
        range_days: Option<i32>,
        include_attachments: bool,
    ) {
        if !store.is_live_connected_untracked() {
            let ext = match format.as_str() { "html" => "html", "jsonl" => "jsonl", _ => "md" };
            let fname = format!("{channel_name}.{ext}");
            let content = format!("# #{channel_name}\n\nExported from OarChat.\n");
            spawn_app(async move {
                if save_downloaded_bytes(store, fname, channel_id, "text/plain; charset=utf-8", content.into_bytes()).await {
                    store.toast_ok("exportChannelReadyToast");
                }
            });
            return;
        }
        let locale = store.locale.get_untracked();
        let sgen = current_session_generation();
        let req = CreateChannelExportRequest {
            format,
            range_days,
            include_attachments,
            max_file_bytes: Some(25 * 1024 * 1024),
        };
        spawn_authed_typed_ok::<ExportJobDto>(
            store,
            "POST",
            format!("/v1/channels/{channel_id}/export"),
            to_val(&req),
            move |dto| {
                let job_id = dto.id;
                let fname = dto.file_name.clone().unwrap_or_else(|| format!("{channel_name}.zip"));
                let is_ready = dto.status == "ready";
                let item = export_item_from_dto(dto, locale);
                store.personal_export_jobs.update(|xs| {
                    xs.retain(|j| j.id != job_id);
                    xs.insert(0, item);
                });
                if is_ready {
                    store.toast_ok("exportChannelReadyToast");
                    download_export_job(store, job_id, fname);
                } else {
                    store.toast_ok("exportCreatedToast");
                    spawn_app(async move {
                        for _ in 0..30 {
                            timer(Duration::from_secs(2)).await;
                            if current_session_generation() != sgen { return; }
                            if let Ok(polled) = authed_request_typed::<ExportJobDto>(
                                store,
                                "GET",
                                &format!("/v1/exports/{job_id}"),
                                None,
                            ).await {
                                let st = polled.status.clone();
                                let pf = polled.file_name.clone().unwrap_or_else(|| fname.clone());
                                let err_msg = polled.error_message.clone();
                                let item = export_item_from_dto(polled, store.locale.get_untracked());
                                store.personal_export_jobs.update(|xs| {
                                    xs.retain(|j| j.id != job_id);
                                    xs.insert(0, item);
                                });
                                if st == "ready" {
                                    store.toast_ok("exportChannelReadyToast");
                                    download_export_job(store, job_id, pf);
                                    return;
                                }
                                if st == "failed" {
                                    if let Some(em) = err_msg.filter(|m| !m.trim().is_empty()) {
                                        store.show_toast(em, OpsToastTone::Error);
                                    } else {
                                        store.toast_err("downloadFailed");
                                    }
                                    return;
                                }
                                if !matches!(st.as_str(), "queued" | "running") {
                                    return;
                                }
                            }
                        }
                    });
                }
            },
        );
    }

    pub fn create_personal_export(
        store: ClientStore,
        format: String,
        include_messages: bool,
        include_attachments: bool,
        include_profile: bool,
    ) {
        let locale = store.locale.get_untracked();
        if !store.is_live_connected_untracked() {
            let now = Utc::now();
            let exp = now + ChronoDuration::hours(24);
            let item = ExportJobItem {
                id: Uuid::new_v4(),
                scope: "personal".into(),
                format,
                status: "ready".into(),
                progress_pct: 100,
                requester_name: store.current_user_name.get_untracked(),
                file_name: "oarchat-personal-data.zip".into(),
                size_bytes: 1_840_000,
                message_count: 120,
                channel_count: 4,
                file_count: if include_attachments { 6 } else { 0 },
                encrypted: false,
                created_label: oarchat_i18n::formatters::format_local_short_datetime(locale, now),
                expires_label: oarchat_i18n::t_plural(locale, "exportExpiresHours", 24, &[]),
                created_at_dt: Some(now),
                expires_at_dt: Some(exp),
                channel_id: None,
                channel_name: None,
                error_message: None,
            };
            store.personal_export_jobs.update(|xs| xs.insert(0, item));
            store.toast_ok("exportPersonalCreatedToast");
            return;
        }
        let req = CreatePersonalExportRequest {
            format,
            include_messages,
            include_attachments,
            include_profile,
        };
        spawn_authed_typed_ok::<ExportJobDto>(
            store,
            "POST",
            "/v1/me/exports".into(),
            to_val(&req),
            move |dto| {
                let item = export_item_from_dto(dto, locale);
                store.personal_export_jobs.update(|xs| xs.insert(0, item));
                store.toast_ok("exportPersonalCreatedToast");
                fetch_personal_exports(store);
            },
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::too_many_arguments)]
    async fn stream_authed_url_to_private_staging_file(
        store: ClientStore,
        url: String,
        base_url: String,
        fallback_id: Uuid,
        filename: &str,
        max_bytes: u64,
        expected_sgen: u64,
        expected_uid: Option<Uuid>,
    ) -> Result<std::path::PathBuf, ApiClientError> {
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let engine_data_dir = capture_engine_data_dir();
        let (staging_dir, inflight_dir) = nsh_core::prelude::blocking(move || {
            let st = private_user_cache_dir("share", engine_data_dir.as_deref())?;
            let inf = private_user_cache_dir("share-inflight", engine_data_dir.as_deref())?;
            Ok::<_, String>((st, inf))
        })
        .await
        .map_err(|_| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: String::new(),
        })?
        .map_err(|e| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: e,
        })?;
        let make_part_path = || inflight_dir.join(format!("{fallback_id}-{}.part", Uuid::new_v4()));
        if !is_same_api_origin(&expected_origin, &url) {
            return Err(ApiClientError {
                status: 0,
                code: "untrusted_origin".into(),
                message: String::new(),
            });
        }
        let tok = store.access_token.get_untracked();
        if !is_same_live_session(store, expected_sgen, expected_uid)
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            return Err(ApiClientError {
                status: 0,
                code: "session_changed".into(),
                message: String::new(),
            });
        }
        let sent_tok = tok.clone();
        let part1 = make_part_path();
        let p1 = part1.clone();
        let url1 = url.clone();
        let base1 = base_url.clone();
        let first = match nsh_core::prelude::blocking(move || {
            stream_http_to_private_file(
                &url1,
                tok.as_deref(),
                false,
                &base1,
                expected_sgen,
                &p1,
                max_bytes,
            )
        })
        .await
        {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => {
                spawn_remove_staged_handoff_file(part1);
                return Err(e);
            }
            Err(_) => {
                spawn_remove_staged_handoff_file(part1);
                return Err(ApiClientError {
                    status: 0,
                    code: "network_error".into(),
                    message: String::new(),
                });
            }
        };
        let staged_part = if first.0 == 401 {
            spawn_remove_staged_handoff_file(part1);
            let Some(fresh) =
                resolve_401_token(store, expected_sgen, &expected_origin, &sent_tok).await
            else {
                return Err(ApiClientError {
                    status: 401,
                    code: "unauthorized".into(),
                    message: String::new(),
                });
            };
            if !is_same_live_session(store, expected_sgen, expected_uid)
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
            {
                return Err(ApiClientError {
                    status: 0,
                    code: "session_changed".into(),
                    message: String::new(),
                });
            }
            let part2 = make_part_path();
            let p2 = part2.clone();
            let base2 = base_url.clone();
            let second = match nsh_core::prelude::blocking(move || {
                stream_http_to_private_file(
                    &url,
                    Some(&fresh),
                    false,
                    &base2,
                    expected_sgen,
                    &p2,
                    max_bytes,
                )
            })
            .await
            {
                Ok(Ok(v)) => v,
                Ok(Err(e)) => {
                    spawn_remove_staged_handoff_file(part2);
                    return Err(e);
                }
                Err(_) => {
                    spawn_remove_staged_handoff_file(part2);
                    return Err(ApiClientError {
                        status: 0,
                        code: "network_error".into(),
                        message: String::new(),
                    });
                }
            };
            if !(200..300).contains(&second.0) || second.2 == 0 {
                spawn_remove_staged_handoff_file(part2);
                return Err(ApiClientError {
                    status: second.0,
                    code: if second.0 == 403 {
                        "forbidden"
                    } else if second.0 == 404 {
                        "not_found"
                    } else {
                        "download_failed"
                    }
                    .into(),
                    message: String::new(),
                });
            }
            part2
        } else if !(200..300).contains(&first.0) || first.2 == 0 {
            spawn_remove_staged_handoff_file(part1);
            return Err(ApiClientError {
                status: first.0,
                code: if first.0 == 403 {
                    "forbidden"
                } else if first.0 == 404 {
                    "not_found"
                } else {
                    "download_failed"
                }
                .into(),
                message: String::new(),
            });
        } else {
            part1
        };
        if !is_same_live_session(store, expected_sgen, expected_uid) {
            spawn_remove_staged_handoff_file(staged_part);
            return Err(ApiClientError {
                status: 0,
                code: "session_changed".into(),
                message: String::new(),
            });
        }
        let safe_name = sanitize_download_filename(filename, fallback_id);
        let final_name = format!("{fallback_id}-{}-{safe_name}", Uuid::new_v4().simple());
        nsh_core::prelude::blocking(move || {
            let final_path = staging_dir.join(final_name);
            if let Err(e) = std::fs::rename(&staged_part, &final_path) {
                let _ = std::fs::remove_file(&staged_part);
                return Err(ApiClientError {
                    status: 0,
                    code: "write_failed".into(),
                    message: e.to_string(),
                });
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ =
                    std::fs::set_permissions(&final_path, std::fs::Permissions::from_mode(0o600));
            }
            Ok(final_path)
        })
        .await
        .map_err(|_| ApiClientError {
            status: 0,
            code: "write_failed".into(),
            message: String::new(),
        })?
    }

    pub fn download_export_job(store: ClientStore, job_id: Uuid, fallback_name: String) {
        if !store.is_live_connected_untracked() {
            store.toast_ok("exportDownloadStartedToast");
            return;
        }
        let (sgen, me_id, base_url) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.api_base_url.get_untracked(),
        );
        let still_same_user = move || {
            current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id
        };
        spawn_app(async move {
            let resp = match authed_request_typed::<ExportDownloadUrlResponse>(
                store,
                "GET",
                &format!("/v1/exports/{job_id}/download-url"),
                None,
            )
            .await
            {
                Ok(r) => r,
                Err(e) => {
                    if still_same_user() {
                        toast_err(store, &e);
                    }
                    return;
                }
            };
            if !still_same_user() {
                return;
            }
            if let Some(trimmed) = resp
                .direct_url
                .map(|d| d.trim().to_string())
                .filter(|d| is_allowed_external_url(d, &base_url))
            {
                if open_url(trimmed).await {
                    if still_same_user() {
                        store.toast_ok("exportDownloadStartedToast");
                    }
                } else if still_same_user() {
                    store.toast_err("downloadFailed");
                }
                return;
            }
            let fname = if resp.file_name.is_empty() {
                fallback_name
            } else {
                resp.file_name
            };
            let full_url = resolve_backend_url(&base_url, resp.fallback_url);
            #[cfg(not(target_arch = "wasm32"))]
            {
                const MAX_EXPORT_STREAM_BYTES: u64 = 2 * 1024 * 1024 * 1024;
                let staged = match stream_authed_url_to_private_staging_file(
                    store,
                    full_url,
                    base_url,
                    job_id,
                    &fname,
                    MAX_EXPORT_STREAM_BYTES,
                    sgen,
                    me_id,
                )
                .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        if still_same_user() {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if save_staged_file_to_destination(
                    store,
                    staged,
                    fname,
                    "application/octet-stream".to_string(),
                    job_id,
                    sgen,
                    me_id,
                )
                .await
                    && still_same_user()
                {
                    store.toast_ok("exportDownloadStartedToast");
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let bytes = match fetch_authed_bytes_wasm_bounded(
                    store,
                    full_url,
                    MAX_WASM_IN_MEMORY_FILE_BYTES as usize,
                )
                .await
                {
                    Ok(b) => b,
                    Err(e) => {
                        if still_same_user() {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !still_same_user() {
                    return;
                }
                if save_downloaded_bytes(store, fname, job_id, "application/octet-stream", bytes)
                    .await
                    && still_same_user()
                {
                    store.toast_ok("exportDownloadStartedToast");
                }
            }
        });
    }

    pub fn cancel_export_job(store: ClientStore, job_id: Uuid) {
        let mark_canceled = move || {
            update_vec_item(store.export_jobs, |j| j.id == job_id, |j| {
                j.status = "canceled".into();
            });
            update_vec_item(store.personal_export_jobs, |j| j.id == job_id, |j| {
                j.status = "canceled".into();
            });
            store.toast_info("exportCanceledToast");
        };
        if !store.is_live_connected_untracked() {
            mark_canceled();
            return;
        }
        spawn_authed_typed_ok::<ExportJobDto>(
            store,
            "POST",
            format!("/v1/exports/{job_id}/cancel"),
            Some(json!({})),
            move |_| mark_canceled(),
        );
    }

    pub fn download_audit_logs_file(store: ClientStore, format: &'static str) {
        if store.audit_exporting.get_untracked() {
            return;
        }
        let (sgen, me_id, ws_id, base_url) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.active_workspace_id.get_untracked(),
            store.api_base_url.get_untracked(),
        );
        let still_same_ctx = move || {
            current_session_generation() == sgen
                && store.current_user_id.get_untracked() == me_id
                && store.active_workspace_id.get_untracked() == ws_id
        };
        let fname = format!(
            "oarchat-audit-logs-{}.{format}",
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let mime = if format == "jsonl" {
            "application/x-ndjson; charset=utf-8"
        } else {
            "text/csv; charset=utf-8"
        };
        let cat = store.audit_category.get_untracked();
        let sys_only = store.audit_system_only.get_untracked();
        let actor_filter = store.audit_actor_filter.get_untracked();
        let time_filter = store.audit_time_filter.get_untracked();
        let q = store.audit_query.get_untracked();
        let since_dt = match time_filter.as_str() {
            "24h" => Some(Utc::now() - ChronoDuration::hours(24)),
            "7d" => Some(Utc::now() - ChronoDuration::days(7)),
            "30d" => Some(Utc::now() - ChronoDuration::days(30)),
            "90d" => Some(Utc::now() - ChronoDuration::days(90)),
            _ => None,
        };
        store.audit_exporting.set(true);
        if !store.is_live_connected_untracked() {
            let logs = crate::audit_view::filter_audit_logs_local(store);
            if logs.is_empty() {
                store.audit_exporting.set(false);
                store.show_toast(store.tr("auditExportEmptyToast"), OpsToastTone::Info);
                return;
            }
            let content = if format == "jsonl" {
                logs.iter()
                    .map(|l| {
                        json!({
                            "id": l.id,
                            "actor": l.actor,
                            "action": l.event_code,
                            "target": l.target,
                            "ip": l.ip,
                            "timestamp": l.timestamp,
                        })
                        .to_string()
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            } else {
                crate::audit_view::build_audit_logs_csv(&logs)
            };
            spawn_app(async move {
                let saved =
                    save_downloaded_bytes(store, fname, ws_id, mime, content.into_bytes()).await;
                store.audit_exporting.set(false);
                if saved && still_same_ctx() {
                    store.toast_ok("auditExportFileToast");
                }
            });
            return;
        }
        let mut url = format!("/v1/audit_logs/export?workspace_id={ws_id}&format={format}");
        if cat != "all" {
            let wire_cat = if cat == "messages" {
                "messages_files"
            } else {
                cat.as_str()
            };
            url.push_str(&format!("&category={}", url_encode(wire_cat)));
        }
        if let Some(since) = since_dt {
            url.push_str(&format!("&since={}", url_encode(&since.to_rfc3339())));
        }
        if sys_only {
            url.push_str("&system_only=true");
        } else if actor_filter != "all" {
            if let Ok(aid) = Uuid::parse_str(actor_filter.trim()) {
                url.push_str(&format!("&actor_id={aid}"));
            } else {
                let matched_uid = store.members.with_untracked(|ms| {
                    ms.iter()
                        .find(|m| m.display_name == actor_filter || m.email == actor_filter)
                        .map(|m| m.id)
                });
                if let Some(aid) = matched_uid {
                    url.push_str(&format!("&actor_id={aid}"));
                } else if actor_filter.eq_ignore_ascii_case("system")
                    || actor_filter == store.t("systemActorName")
                    || actor_filter == store.t("auditActorSystem")
                {
                    url.push_str("&system_only=true");
                }
            }
        }
        if !q.trim().is_empty() {
            url.push_str(&format!("&q={}", url_encode(q.trim())));
        }
        spawn_app(async move {
            let full_url = resolve_backend_url(&base_url, url);
            #[cfg(not(target_arch = "wasm32"))]
            {
                const MAX_AUDIT_STREAM_BYTES: u64 = 512 * 1024 * 1024;
                let staged = match stream_authed_url_to_private_staging_file(
                    store,
                    full_url,
                    base_url,
                    ws_id,
                    &fname,
                    MAX_AUDIT_STREAM_BYTES,
                    sgen,
                    me_id,
                )
                .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        store.audit_exporting.set(false);
                        if still_same_ctx() {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                let saved = save_staged_file_to_destination(
                    store,
                    staged,
                    fname,
                    mime.to_string(),
                    ws_id,
                    sgen,
                    me_id,
                )
                .await;
                store.audit_exporting.set(false);
                if saved && still_same_ctx() {
                    store.toast_ok("auditExportFileToast");
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let bytes = match fetch_authed_bytes_wasm_bounded(
                    store,
                    full_url,
                    MAX_WASM_IN_MEMORY_FILE_BYTES as usize,
                )
                .await
                {
                    Ok(b) => b,
                    Err(e) => {
                        store.audit_exporting.set(false);
                        if still_same_ctx() {
                            toast_err(store, &e);
                        }
                        return;
                    }
                };
                if !still_same_ctx() {
                    store.audit_exporting.set(false);
                    return;
                }
                let saved = save_downloaded_bytes(store, fname, ws_id, mime, bytes).await;
                store.audit_exporting.set(false);
                if saved && still_same_ctx() {
                    store.toast_ok("auditExportFileToast");
                }
            }
        });
    }

    pub fn create_siem_token(store: ClientStore, raw_name: String) {
        let name = raw_name.trim().to_string();
        if name.is_empty() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            let raw = format!("oar_siem_demo_{}", &Uuid::new_v4().simple().to_string()[..12]);
            let prefix = format!("oar_siem_••••{}", &raw[raw.len() - 4..]);
            let item = SiemTokenItem {
                id: Uuid::new_v4(),
                name: name.clone(),
                token_prefix: prefix,
                last_used_label: "-".into(),
                last_used_at_dt: None,
            };
            store.siem_tokens.update(|xs| xs.insert(0, item));
            store.overlay.set(Some(ActiveOverlay::SiemTokenCreated {
                workspace_id: ws_id,
                name,
                token: raw,
            }));
            return;
        }
        spawn_authed_typed_ok::<CreatedSiemTokenDto>(
            store,
            "POST",
            format!("/v1/workspaces/{ws_id}/siem-tokens"),
            to_val(&CreateSiemTokenRequest { name }),
            move |resp| {
                // Prevent cross-workspace race: drop response if user switched workspaces (#13).
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                let resp_ws_id = resp.item.workspace_id;
                let item = siem_item_from_dto(resp.item, store.locale.get_untracked());
                let nm = item.name.clone();
                store.siem_tokens.update(|xs| xs.insert(0, item));
                store.overlay.set(Some(ActiveOverlay::SiemTokenCreated {
                    workspace_id: resp_ws_id,
                    name: nm,
                    token: resp.token,
                }));
            },
        );
    }

    pub fn revoke_siem_token(store: ClientStore, token_id: Uuid) {
        if !store.is_live_connected_untracked() {
            retain_vec_if(store.siem_tokens, |t| t.id != token_id);
            store.toast_warn("siemRevokedToast");
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        spawn_authed_ok(
            store,
            "DELETE",
            format!("/v1/workspaces/{ws_id}/siem-tokens/{token_id}"),
            None,
            move |_| {
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                retain_vec_if(store.siem_tokens, |t| t.id != token_id);
                store.toast_warn("siemRevokedToast");
            },
        );
    }

    fn import_job_from_dto(dto: ImportJobDto, locale: Locale) -> ImportJobItem {
        ImportJobItem {
            id: dto.id,
            source: dto.source,
            status: dto.status,
            stage: dto.stage,
            progress_pct: dto.progress_pct,
            archive_name: dto.file_name,
            archive_size_bytes: dto.file_size_bytes.max(0) as u64,
            include_dms: false,
            zulip_topic_mode: None,
            team_filter: None,
            channels_imported: dto.imported_channels.max(0) as u64,
            messages_imported: dto.imported_messages.max(0) as u64,
            files_imported: dto.imported_files.max(0) as u64,
            members_created: dto.placeholder_users.max(0) as u64,
            skipped_count: dto.skipped_files.max(0) as u64,
            rollback_available: dto.can_rollback,
            created_label: oarchat_i18n::formatters::format_local_short_datetime(locale, dto.created_at),
            completed_label: dto.completed_at.map(|t| oarchat_i18n::formatters::format_local_short_datetime(locale, t)),
            created_at_dt: Some(dto.created_at),
            completed_at_dt: dto.completed_at,
            error_message: dto.error_message,
        }
    }

    fn import_preview_from_dto(
        resp: ImportPreviewResponse,
        fallback_team: Option<String>,
        fallback_zulip_mode: String,
    ) -> ImportPreviewState {
        let source = resp.job.source.clone();
        let channels = resp
            .channels
            .into_iter()
            .map(|c| {
                let conflict_exists = c.conflict_channel_id.is_some();
                let target_name = if conflict_exists && c.default_action == "prefix" {
                    format!("{source}-{}", c.name)
                } else {
                    c.name.clone()
                };
                ImportChannelPreviewItem {
                    source_id: c.source_id,
                    source_name: c.name,
                    category_name: c.category,
                    kind: c.kind,
                    message_count: c.message_count.max(0) as u64,
                    file_count: c.file_count.max(0) as u64,
                    conflict_exists,
                    default_selected: c.default_selected,
                    default_action: c.default_action.clone(),
                    selected: c.default_selected,
                    action: c.default_action,
                    target_name,
                }
            })
            .collect();
        let members = resp
            .members
            .into_iter()
            .map(|m| ImportMemberPreviewItem {
                source_id: m.source_id,
                display_name: m.display_name,
                email: m.email,
                is_bot: false,
                is_deleted: m.deactivated,
                matched_existing: m.matched_user_id.is_some(),
                default_action: m.default_action.clone(),
                action: m.default_action,
            })
            .collect();
        let teams = resp
            .teams
            .into_iter()
            .map(|t| ImportTeamPreviewItem {
                slug: t.name,
                display_name: t.display_name,
                channel_count: t.channel_count.max(0) as u64,
                message_count: t.message_count.max(0) as u64,
            })
            .collect();
        let selected_team = resp.team_filter.or(fallback_team);
        let zulip_topic_mode = resp.zulip_topic_mode.unwrap_or(fallback_zulip_mode);
        ImportPreviewState {
            job_id: resp.job.id,
            source,
            archive_name: resp.job.file_name,
            archive_size_bytes: resp.job.file_size_bytes.max(0) as u64,
            encrypted: resp.encrypted,
            teams,
            selected_team,
            zulip_topic_mode,
            include_dms: false,
            channels,
            members,
            total_messages: resp.total_messages.max(0) as u64,
            total_files: resp.total_files.max(0) as u64,
            dm_channel_count: u64::from(resp.has_direct_messages),
            warnings: resp.warnings,
        }
    }

    pub fn open_import_wizard(store: ClientStore, source: String) {
        let next_seq = store.import_wizard_upload_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.import_wizard_upload_seq.set(next_seq);
            store.import_selected_source.set(source.clone());
            store.import_preview.set(None);
            store.import_wizard_step.set(1);
            store.import_wizard_loading.set(false);
            store.import_wizard_active_job_id.set(None);
            store.import_slack_token_input.set(String::new());
            store.import_passphrase_input.set(String::new());
            store.overlay.set(Some(ActiveOverlay::ImportWizard { source }));
        });
    }

    pub fn fetch_workspace_imports(store: ClientStore) {
        if !store.is_live_connected_untracked() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() { return; }
        let poll_gen = store.import_poll_gen.get_untracked().wrapping_add(1);
        store.import_poll_gen.set(poll_gen);
        fetch_workspace_imports_inner(store, ws_id, poll_gen, 0);
    }

    fn fetch_workspace_imports_inner(store: ClientStore, ws_id: Uuid, poll_gen: u64, retry_attempt: u8) {
        let (me_id, sgen, locale) = (
            store.current_user_id.get_untracked(),
            current_session_generation(),
            store.locale.get_untracked(),
        );
        spawn_app(async move {
            let res = authed_request_typed::<WorkspaceImportsResponse>(
                store,
                "GET",
                &format!("/v1/workspaces/{ws_id}/imports"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || store.import_poll_gen.get_untracked() != poll_gen
            {
                return;
            }
            match res {
                Ok(resp) => {
                    let prev_active: HashSet<Uuid> = store.import_jobs.with_untracked(|xs| {
                        xs.iter()
                            .filter(|j| matches!(j.status.as_str(), "queued" | "running"))
                            .map(|j| j.id)
                            .collect()
                    });
                    let jobs: Vec<ImportJobItem> = resp.jobs.into_iter().map(|j| import_job_from_dto(j, locale)).collect();
                    let just_completed = jobs.iter().any(|j| prev_active.contains(&j.id) && j.status == "completed");
                    let has_active = jobs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"));
                    store.import_jobs.set(jobs);
                    if just_completed {
                        refresh_workspace_channels_only(store);
                    }
                    if has_active {
                        timer(Duration::from_secs(2)).await;
                        let still_watching = store.settings_open.get_untracked()
                            || matches!(store.overlay.get_untracked(), Some(ActiveOverlay::ImportWizard { .. }));
                        if current_session_generation() == sgen
                            && still_watching
                            && store.active_workspace_id.get_untracked() == ws_id
                            && store.import_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_workspace_imports_inner(store, ws_id, poll_gen, 0);
                        }
                    }
                }
                Err(_) => {
                    let has_active = store.import_jobs.with_untracked(|xs| {
                        xs.iter().any(|j| matches!(j.status.as_str(), "queued" | "running"))
                    });
                    if has_active && retry_attempt < 3 {
                        timer(Duration::from_secs(2 * u64::from(retry_attempt + 1))).await;
                        let still_watching = store.settings_open.get_untracked()
                            || matches!(store.overlay.get_untracked(), Some(ActiveOverlay::ImportWizard { .. }));
                        if current_session_generation() == sgen
                            && still_watching
                            && store.active_workspace_id.get_untracked() == ws_id
                            && store.import_poll_gen.get_untracked() == poll_gen
                        {
                            fetch_workspace_imports_inner(store, ws_id, poll_gen, retry_attempt + 1);
                        }
                    }
                }
            }
        });
    }

    fn build_demo_import_preview(
        store: ClientStore,
        source: &str,
        filename: String,
        size_bytes: u64,
        team_filter: Option<String>,
        zulip_mode: String,
    ) -> ImportPreviewState {
        let job_id = Uuid::new_v4();
        let teams = if source == "mattermost" {
            vec![
                ImportTeamPreviewItem { slug: "engineering".into(), display_name: "Engineering".into(), channel_count: 3, message_count: 1_240 },
                ImportTeamPreviewItem { slug: "design".into(), display_name: "Design".into(), channel_count: 2, message_count: 420 },
            ]
        } else {
            Vec::new()
        };
        let mk_ch = |id: &str, name: &str, cat: Option<&str>, kind: &str, mc: u64, fc: u64, conf: bool| {
            let def_sel = kind == "public";
            let def_act = if !def_sel { "skip" } else if conf { "merge" } else { "create" };
            ImportChannelPreviewItem {
                source_id: id.into(), source_name: name.into(), category_name: cat.map(str::to_string),
                kind: kind.into(), message_count: mc, file_count: fc, conflict_exists: conf,
                default_selected: def_sel, default_action: def_act.into(),
                selected: def_sel, action: def_act.into(), target_name: name.into(),
            }
        };
        let mut channels = match source {
            "mattermost" => vec![
                mk_ch("mm-general", "general", Some("Engineering"), "public", 640, 14, true),
                mk_ch("mm-backend", "backend-ops", Some("Engineering"), "public", 420, 9, false),
                mk_ch("mm-design", "brand-system", Some("Design"), "public", 420, 18, false),
            ],
            "zulip" => vec![
                mk_ch("z-eng", "engineering", None, "public", 890, 11, false),
                mk_ch("z-general", "general", None, "public", 310, 4, true),
            ],
            "rocketchat" => vec![
                mk_ch("rc-general", "general", None, "public", 520, 7, true),
                mk_ch("rc-support", "customer-ops", None, "public", 340, 12, false),
            ],
            "discord" => vec![
                mk_ch("dc-general", "general", Some("Community"), "public", 1_120, 26, true),
                mk_ch("dc-releases", "release-notes", Some("Product"), "public", 280, 15, false),
            ],
            "oarchat" => vec![
                mk_ch("oar-general", "general", None, "public", 2_480, 64, true),
                mk_ch("oar-design", "design-crit", None, "public", 760, 42, false),
            ],
            _ => vec![
                mk_ch("C01GEN", "general", None, "public", 1_840, 34, true),
                mk_ch("C02ENG", "platform-rust", None, "public", 960, 21, false),
                mk_ch("C03INC", "incidents", None, "private", 215, 8, false),
            ],
        };
        if let Some(ref tf) = team_filter
            && source == "mattermost"
        {
            channels.retain(|c| {
                c.category_name
                    .as_deref()
                    .is_some_and(|cat| cat.eq_ignore_ascii_case(tf))
            });
        }
        let existing_email = store.current_user_email.get_untracked();
        let existing_name = store.current_user_name.get_untracked();
        let members = vec![
            ImportMemberPreviewItem {
                source_id: "U01".into(),
                display_name: if existing_name.is_empty() { "Su Mian".into() } else { existing_name },
                email: Some(if existing_email.is_empty() { "owner@acme.studio".into() } else { existing_email }),
                is_bot: false,
                is_deleted: false,
                matched_existing: true,
                default_action: "match".into(),
                action: "match".into(),
            },
            ImportMemberPreviewItem {
                source_id: "U02".into(),
                display_name: "Alex Chen".into(),
                email: Some("alex@acme.studio".into()),
                is_bot: false,
                is_deleted: false,
                matched_existing: false,
                default_action: "placeholder".into(),
                action: "placeholder".into(),
            },
            ImportMemberPreviewItem {
                source_id: "U03".into(),
                display_name: "Former Contractor".into(),
                email: None,
                is_bot: false,
                is_deleted: true,
                matched_existing: false,
                default_action: "departed".into(),
                action: "departed".into(),
            },
        ];
        let total_messages = channels.iter().map(|c| c.message_count).sum();
        let total_files = channels.iter().map(|c| c.file_count).sum();
        ImportPreviewState {
            job_id,
            source: source.to_string(),
            archive_name: filename,
            archive_size_bytes: size_bytes,
            encrypted: false,
            teams,
            selected_team: team_filter,
            zulip_topic_mode: zulip_mode,
            include_dms: false,
            channels,
            members,
            total_messages,
            total_files,
            dm_channel_count: 2,
            warnings: Vec::new(),
        }
    }

    pub fn run_sample_import_preview(store: ClientStore, source: String) {
        let filename = match source.as_str() {
            "mattermost" => "acme-mattermost-bulk.zip",
            "zulip" => "acme-zulip-export.tar.gz",
            "rocketchat" => "acme-rocketchat-export.zip",
            "discord" => "acme-discord-dce.zip",
            "oarchat" => "acme-backup.oar.tar.gz",
            _ => "acme-slack-export.zip",
        };
        let zmode = store.import_zulip_topic_mode.get_untracked();
        let preview = build_demo_import_preview(
            store,
            &source,
            filename.into(),
            18 * 1024 * 1024,
            None,
            zmode,
        );
        batch(|| {
            store.import_preview.set(Some(preview));
            store.import_wizard_loading.set(false);
            store.import_wizard_step.set(2);
        });
        store.toast_ok("importPreviewReadyToast");
    }

    pub fn pick_and_upload_import_archive(store: ClientStore, source: String) {
        use crate::state::{
            IMPORT_STAGING_FLOOR_BYTES, MAX_IMPORT_ARCHIVE_BYTES, RejectedUploadFile,
            UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
        };
        if !store.is_live_connected_untracked() {
            run_sample_import_preview(store, source);
            return;
        }
        if store.is_workspace_read_only_frozen_untracked() {
            store.present_upload_quota_blocked(
                QSource::ImportArchive,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                MAX_IMPORT_ARCHIVE_BYTES,
                None,
            );
            return;
        }
        let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
            return;
        };
        nsh_core::prelude::dismiss_keyboard();
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let upload_seq = store.import_wizard_upload_seq.get_untracked().wrapping_add(1);
        store.import_wizard_upload_seq.set(upload_seq);
        let pick_handle = crate::media_staging::GuardedFilePick::start(
            nsh_core::picker::FilePickRequest::new(false, 1).max_size(MAX_IMPORT_ARCHIVE_BYTES),
        );
        spawn_app(async move {
            let picked = pick_handle.finish().await;
            drop(picker_guard);
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.import_wizard_upload_seq.get_untracked() != upload_seq
            {
                return;
            }
            if let Some(f) = picked.into_iter().next() {
                match f.status {
                    nsh_core::picker::PickedStatus::Read => {
                        let name = f.name;
                        let data = f.data;
                        #[cfg(not(target_arch = "wasm32"))]
                        let Ok(bytes) = nsh_core::prelude::blocking(move || data.bytes().to_vec()).await else {
                            return;
                        };
                        #[cfg(target_arch = "wasm32")]
                        let bytes = data.bytes().to_vec();
                        if current_session_generation() != sgen
                            || store.active_workspace_id.get_untracked() != ws_id
                            || store.import_wizard_upload_seq.get_untracked() != upload_seq
                        {
                            return;
                        }
                        upload_import_archive_bytes(store, source, name, bytes);
                    }
                    nsh_core::picker::PickedStatus::TooLarge => {
                        let _ = IMPORT_STAGING_FLOOR_BYTES;
                        store.present_upload_quota_blocked(
                            QSource::ImportArchive,
                            QReason::SingleFileLimitExceeded,
                            vec![RejectedUploadFile {
                                name: f.name,
                                size_bytes: (f.len > 0).then_some(f.len),
                                reason: QReason::SingleFileLimitExceeded,
                            }],
                            0,
                            MAX_IMPORT_ARCHIVE_BYTES,
                            (f.len > 0).then_some(f.len),
                        );
                    }
                    _ => {}
                }
            }
        });
    }

    pub fn upload_import_archive_bytes(
        store: ClientStore,
        source: String,
        filename: String,
        bytes: Vec<u8>,
    ) {
        use crate::state::{
            IMPORT_STAGING_FLOOR_BYTES, MAX_IMPORT_ARCHIVE_BYTES, RejectedUploadFile,
            UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
        };
        if !store.is_live_connected_untracked() {
            let zmode = store.import_zulip_topic_mode.get_untracked();
            let preview = build_demo_import_preview(
                store,
                &source,
                filename,
                bytes.len().max(4096) as u64,
                None,
                zmode,
            );
            batch(|| {
                store.import_preview.set(Some(preview));
                store.import_wizard_loading.set(false);
                store.import_wizard_step.set(2);
            });
            store.toast_ok("importPreviewReadyToast");
            return;
        }
        let sz = bytes.len() as u64;
        if sz == 0 {
            let msg = store.tr_args("uploadIssueEmptyNamed", &[("name", filename.trim())]);
            store.show_toast(msg, oarchat_theme::OpsToastTone::Error);
            return;
        }
        if sz > MAX_IMPORT_ARCHIVE_BYTES {
            store.present_upload_quota_blocked(
                QSource::ImportArchive,
                QReason::SingleFileLimitExceeded,
                vec![RejectedUploadFile {
                    name: filename,
                    size_bytes: Some(sz),
                    reason: QReason::SingleFileLimitExceeded,
                }],
                0,
                MAX_IMPORT_ARCHIVE_BYTES,
                Some(sz),
            );
            return;
        }
        if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
            if q.is_frozen {
                store.present_upload_quota_blocked(
                    QSource::ImportArchive,
                    QReason::WorkspaceFrozen,
                    vec![RejectedUploadFile {
                        name: filename,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceFrozen,
                    }],
                    0,
                    MAX_IMPORT_ARCHIVE_BYTES,
                    Some(sz),
                );
                return;
            }
            // Mirror backend `imports/engine.rs` staging policy: tiny <= 1 MiB message-only
            // previews are allowed, while larger archives must fit within remaining quota.
            if q.quota_bytes > 0 && sz > IMPORT_STAGING_FLOOR_BYTES && sz > q.remaining_bytes {
                store.present_upload_quota_blocked(
                    QSource::ImportArchive,
                    QReason::WorkspaceStorageExceeded,
                    vec![RejectedUploadFile {
                        name: filename,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceStorageExceeded,
                    }],
                    0,
                    MAX_IMPORT_ARCHIVE_BYTES,
                    Some(sz),
                );
                return;
            }
        }
        let (ws_id, sgen, locale) = (
            store.active_workspace_id.get_untracked(),
            current_session_generation(),
            store.locale.get_untracked(),
        );
        let base_url = store.api_base_url.get_untracked();
        let zmode = store.import_zulip_topic_mode.get_untracked();
        let passphrase = store.import_passphrase_input.get_untracked();
        let Some(initial_tok) = store.access_token.get_untracked() else {
            return toast_err(
                store,
                &ApiClientError { status: 401, code: "unauthorized".into(), message: String::new() },
            );
        };
        let upload_seq = store.import_wizard_upload_seq.get_untracked().wrapping_add(1);
        store.import_wizard_upload_seq.set(upload_seq);
        store.import_wizard_loading.set(true);
        spawn_app(async move {
            let path = format!(
                "/v1/workspaces/{ws_id}/imports/upload?source={}&filename={}&zulip_topic_mode={}",
                url_encode(&source),
                url_encode(&filename),
                url_encode(&zmode),
            );
            let upload_url = resolve_backend_url(&base_url, path);
            let pass_trimmed = passphrase.trim().to_string();
            let make_headers = |tok: &str| {
                let mut h = vec![
                    ("Authorization".into(), format!("Bearer {tok}")),
                    ("Content-Type".into(), "application/octet-stream".into()),
                ];
                if !pass_trimmed.is_empty() {
                    h.push(("X-OarChat-Import-Passphrase".into(), pass_trimmed.clone()));
                }
                h
            };

            // For large archives (> 64 MiB), pre-validate/refresh short-lived access token via
            // lightweight GET before consuming the large buffer so we never clone 500 MiB or waste bandwidth (M10).
            let mut active_tok = initial_tok;
            let retry_bytes = if bytes.len() <= 64 * 1024 * 1024 {
                Some(bytes.clone())
            } else {
                match authed_request(store, "GET", &format!("/v1/workspaces/{ws_id}/imports"), None).await {
                    Ok(_) => {
                        if let Some(fresh) = store.access_token.get_untracked() {
                            active_tok = fresh;
                        }
                        None
                    }
                    Err(e) => {
                        if current_session_generation() == sgen
                            && store.import_wizard_upload_seq.get_untracked() == upload_seq
                        {
                            store.import_wizard_loading.set(false);
                            toast_err(store, &e);
                        }
                        return;
                    }
                }
            };

            if !is_same_api_origin(&base_url, &upload_url) {
                if current_session_generation() == sgen
                    && store.import_wizard_upload_seq.get_untracked() == upload_seq
                {
                    store.import_wizard_loading.set(false);
                    store.toast_err("downloadFailed");
                }
                return;
            }
            let mut resp = fetch(HttpRequest {
                method: "POST".into(),
                url: upload_url.clone(),
                headers: make_headers(&active_tok),
                body: HttpBody::Bytes(bytes),
                follow_redirects: false,
                cache: HttpCache::NoStore,
            })
            .await;

            // On 401, perform single-flight token refresh and retry upload once (M10).
            let expected_origin = crate::state::normalize_api_origin(&base_url);
            if let Ok(ref r0) = resp
                && r0.status() == 401
                && let Some(retry_payload) = retry_bytes
                && let Some(fresh_tok) =
                    resolve_401_token(store, sgen, &expected_origin, &Some(active_tok)).await
                && current_session_generation() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && store.import_wizard_upload_seq.get_untracked() == upload_seq
            {
                resp = fetch(HttpRequest {
                    method: "POST".into(),
                    url: upload_url,
                    headers: make_headers(&fresh_tok),
                    body: HttpBody::Bytes(retry_payload),
                    follow_redirects: false,
                    cache: HttpCache::NoStore,
                })
                .await;
            }

            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.import_wizard_upload_seq.get_untracked() != upload_seq
                || !matches!(store.overlay.get_untracked(), Some(ActiveOverlay::ImportWizard { .. }))
            {
                return;
            }
            store.import_wizard_loading.set(false);
            let Ok(r) = resp else {
                return toast_err(
                    store,
                    &ApiClientError { status: 0, code: "network_error".into(), message: String::new() },
                );
            };
            let (status, text) = (r.status(), r.text());
            if !(200..300).contains(&status) {
                let parsed = serde_json::from_str::<Value>(&text).ok();
                let default_code = match status {
                    401 => "unauthorized",
                    403 => "forbidden",
                    503 => "import_server_busy",
                    _ => "import_archive_invalid",
                };
                let code = parsed
                    .as_ref()
                    .and_then(|v| v.get("code").or_else(|| v.get("error")).and_then(Value::as_str))
                    .unwrap_or(default_code)
                    .to_string();
                let msg = parsed
                    .as_ref()
                    .and_then(|v| v.get("message").and_then(Value::as_str))
                    .unwrap_or("")
                    .to_string();
                return toast_err(store, &ApiClientError { status, code, message: msg });
            }
            // Offload large Dry-Run preview JSON decode off the Engine/UI thread (#29).
            #[cfg(not(target_arch = "wasm32"))]
            let decoded = nsh_core::prelude::blocking(move || {
                serde_json::from_str::<ImportPreviewResponse>(&text)
            })
            .await
            .ok()
            .and_then(Result::ok);
            #[cfg(target_arch = "wasm32")]
            let decoded = {
                nsh_core::prelude::next_frame().await;
                serde_json::from_str::<ImportPreviewResponse>(&text).ok()
            };
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.import_wizard_upload_seq.get_untracked() != upload_seq
                || !matches!(store.overlay.get_untracked(), Some(ActiveOverlay::ImportWizard { .. }))
            {
                return;
            }
            match decoded {
                Some(dto) => {
                    let job_item = import_job_from_dto(dto.job.clone(), locale);
                    let prev = import_preview_from_dto(dto, None, zmode);
                    batch(|| {
                        store.import_jobs.update(|xs| {
                            if let Some(ex) = xs.iter_mut().find(|j| j.id == job_item.id) {
                                *ex = job_item;
                            } else {
                                xs.insert(0, job_item);
                            }
                        });
                        store.import_preview.set(Some(prev));
                        store.import_wizard_step.set(2);
                    });
                    store.toast_ok("importPreviewReadyToast");
                }
                None => toast_err(
                    store,
                    &ApiClientError { status, code: "import_archive_invalid".into(), message: String::new() },
                ),
            }
        });
    }

    pub fn repreview_import_job(
        store: ClientStore,
        job_id: Uuid,
        team_filter: Option<String>,
        zulip_topic_mode: Option<String>,
    ) {
        let upload_seq = store.import_wizard_upload_seq.get_untracked().wrapping_add(1);
        store.import_wizard_upload_seq.set(upload_seq);
        if !store.is_live_connected_untracked() {
            store.import_wizard_loading.set(false);
            if let Some(cur) = store.import_preview.get_untracked() {
                let zmode = zulip_topic_mode.unwrap_or_else(|| cur.zulip_topic_mode.clone());
                let mut next = build_demo_import_preview(
                    store,
                    &cur.source,
                    cur.archive_name,
                    cur.archive_size_bytes,
                    team_filter,
                    zmode,
                );
                next.job_id = cur.job_id;
                store.import_preview.set(Some(next));
                store.import_wizard_step.set(2);
            } else if let Some(job) = store
                .import_jobs
                .with_untracked(|xs| xs.iter().find(|j| j.id == job_id).cloned())
            {
                let zmode = zulip_topic_mode
                    .or(job.zulip_topic_mode)
                    .unwrap_or_else(|| store.import_zulip_topic_mode.get_untracked());
                let mut next = build_demo_import_preview(
                    store,
                    &job.source,
                    job.archive_name,
                    job.archive_size_bytes,
                    team_filter.or(job.team_filter),
                    zmode,
                );
                next.job_id = job.id;
                store.import_preview.set(Some(next));
                store.import_wizard_step.set(2);
            } else {
                store.import_wizard_step.set(1);
            }
            return;
        }
        let passphrase = store.import_passphrase_input.get_untracked();
        let req = PreviewImportRequest {
            team_filter: team_filter.clone(),
            zulip_topic_mode: zulip_topic_mode.clone(),
            passphrase: (!passphrase.trim().is_empty()).then(|| passphrase.trim().to_string()),
        };
        store.import_wizard_loading.set(true);
        let (ws_id, sgen) = (store.active_workspace_id.get_untracked(), current_session_generation());
        spawn_app(async move {
            let res = authed_request_typed::<ImportPreviewResponse>(
                store,
                "POST",
                &format!("/v1/imports/{job_id}/preview"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.import_wizard_upload_seq.get_untracked() != upload_seq
                || !matches!(store.overlay.get_untracked(), Some(ActiveOverlay::ImportWizard { .. }))
            {
                return;
            }
            store.import_wizard_loading.set(false);
            match res {
                Ok(dto) => {
                    let fb_zmode = zulip_topic_mode
                        .unwrap_or_else(|| store.import_zulip_topic_mode.get_untracked());
                    let prev = import_preview_from_dto(dto, team_filter, fb_zmode);
                    store.import_zulip_topic_mode.set(prev.zulip_topic_mode.clone());
                    store.import_preview.set(Some(prev));
                    store.import_wizard_step.set(2);
                }
                Err(e) => {
                    // Revert to Step 1 if no preview is loaded so modal never stalls on fake loader (#12).
                    if store.import_preview.with_untracked(Option::is_none) {
                        store.import_wizard_step.set(1);
                    }
                    toast_err(store, &e);
                }
            }
        });
    }

    pub fn open_existing_import_preview(store: ClientStore, job: &ImportJobItem) {
        let (job_id, src, tf, zm) = (
            job.id,
            job.source.clone(),
            job.team_filter.clone(),
            job.zulip_topic_mode.clone(),
        );
        let next_seq = store.import_wizard_upload_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.import_wizard_upload_seq.set(next_seq);
            // Always clear stale preview from any prior job before re-previewing (#12)!
            store.import_preview.set(None);
            store.import_selected_source.set(src.clone());
            if let Some(ref z) = zm {
                store.import_zulip_topic_mode.set(z.clone());
            }
            store.import_wizard_step.set(2);
            store.overlay.set(Some(ActiveOverlay::ImportWizard { source: src }));
        });
        repreview_import_job(store, job_id, tf, zm);
    }

    pub fn start_import_job(store: ClientStore) {
        let Some(prev) = store.import_preview.get_untracked() else { return };
        if store.import_wizard_loading.get_untracked() { return; }
        if prev.encrypted && prev.channels.is_empty() {
            store.toast_err("importEncryptedUnlockRequired");
            return;
        }
        let slack_token = {
            let v = store.import_slack_token_input.get_untracked();
            (!v.trim().is_empty()).then(|| v.trim().to_string())
        };
        let passphrase = {
            let v = store.import_passphrase_input.get_untracked();
            (!v.trim().is_empty()).then(|| v.trim().to_string())
        };
        let locale = store.locale.get_untracked();
        if !store.is_live_connected_untracked() {
            store.import_slack_token_input.set(String::new());
            store.import_passphrase_input.set(String::new());
            let selected_channels: Vec<&ImportChannelPreviewItem> =
                prev.channels.iter().filter(|c| c.selected && c.action != "skip").collect();
            let ch_cnt = selected_channels.len() as u64;
            let msg_cnt: u64 = selected_channels.iter().map(|c| c.message_count).sum();
            let file_cnt: u64 = selected_channels.iter().map(|c| c.file_count).sum();
            let created_members = prev
                .members
                .iter()
                .filter(|m| m.action == "placeholder")
                .count() as u64;
            let job_id = prev.job_id;
            let now = Utc::now();
            let now_label = oarchat_i18n::formatters::format_local_short_datetime(locale, now);
            let item = ImportJobItem {
                id: job_id,
                source: prev.source.clone(),
                status: "completed".into(),
                stage: "done".into(),
                progress_pct: 100,
                archive_name: prev.archive_name.clone(),
                archive_size_bytes: prev.archive_size_bytes,
                include_dms: prev.include_dms,
                zulip_topic_mode: Some(prev.zulip_topic_mode.clone()),
                team_filter: prev.selected_team.clone(),
                channels_imported: ch_cnt,
                messages_imported: msg_cnt,
                files_imported: file_cnt,
                members_created: created_members,
                skipped_count: prev.channels.len().saturating_sub(ch_cnt as usize) as u64,
                rollback_available: true,
                created_label: now_label.clone(),
                completed_label: Some(now_label),
                created_at_dt: Some(now),
                completed_at_dt: Some(now),
                error_message: None,
            };
            let report = ImportReportState {
                job_id,
                channels_imported: ch_cnt,
                messages_imported: msg_cnt,
                files_imported: file_cnt,
                members_created: created_members,
                skipped_count: item.skipped_count,
                skipped_items: Vec::new(),
                warnings: prev.warnings.clone(),
            };
            batch(|| {
                store.import_jobs.update(|xs| xs.insert(0, item));
                store.import_reports_cache.update(|m| { m.insert(job_id, report); });
                store.import_wizard_active_job_id.set(Some(job_id));
                store.import_wizard_step.set(3);
            });
            store.toast_ok("importStartedToast");
            return;
        }
        // Only transmit diff overrides (modified channels/members) so large workspaces stay well under 256 KiB (#27).
        let channel_overrides: Vec<ImportChannelOverride> = prev
            .channels
            .iter()
            .filter(|c| c.selected != c.default_selected || c.action != c.default_action)
            .map(|c| ImportChannelOverride {
                source_id: c.source_id.clone(),
                selected: c.selected && c.action != "skip",
                action: if !c.selected {
                    "skip".into()
                } else if c.action == "skip" {
                    if c.conflict_exists { "merge".into() } else { "create".into() }
                } else if !c.conflict_exists {
                    "create".into()
                } else {
                    c.action.clone()
                },
                prefix: (c.action == "prefix").then(|| prev.source.clone()),
            })
            .collect();
        let member_overrides: Vec<ImportMemberOverride> = prev
            .members
            .iter()
            .filter(|m| m.action != m.default_action)
            .map(|m| ImportMemberOverride {
                source_id: m.source_id.clone(),
                action: m.action.clone(),
                target_user_id: None,
            })
            .collect();
        let req = StartImportRequest {
            team_filter: prev.selected_team.clone(),
            zulip_topic_mode: Some(prev.zulip_topic_mode.clone()),
            slack_token,
            passphrase,
            include_direct_messages: prev.include_dms,
            preserve_threads_reactions_pins: true,
            silent_import: true,
            channel_overrides,
            member_overrides,
        };
        let job_id = prev.job_id;
        let (ws_id, sgen) = (store.active_workspace_id.get_untracked(), current_session_generation());
        // Keep Step 2 & transient secrets intact until POST /start actually succeeds (#28)!
        store.import_wizard_loading.set(true);
        spawn_app(async move {
            let res = authed_request_typed::<ImportJobDto>(
                store,
                "POST",
                &format!("/v1/imports/{job_id}/start"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.import_wizard_loading.set(false);
            match res {
                Ok(dto) => {
                    let item = import_job_from_dto(dto, locale);
                    batch(|| {
                        store.import_slack_token_input.set(String::new());
                        store.import_passphrase_input.set(String::new());
                        store.import_jobs.update(|xs| {
                            if let Some(ex) = xs.iter_mut().find(|j| j.id == item.id) {
                                *ex = item;
                            } else {
                                xs.insert(0, item);
                            }
                        });
                        store.import_wizard_active_job_id.set(Some(job_id));
                        store.import_wizard_step.set(3);
                    });
                    store.toast_ok("importStartedToast");
                    fetch_workspace_imports(store);
                }
                Err(err) => {
                    toast_err(store, &err);
                }
            }
        });
    }

    pub fn fetch_import_report(store: ClientStore, job_id: Uuid) {
        if !store.is_live_connected_untracked() {
            if let Some(job) = store.import_jobs.with_untracked(|xs| xs.iter().find(|j| j.id == job_id).cloned()) {
                store.import_reports_cache.update(|m| {
                    m.entry(job_id).or_insert_with(|| ImportReportState {
                        job_id,
                        channels_imported: job.channels_imported,
                        messages_imported: job.messages_imported,
                        files_imported: job.files_imported,
                        members_created: job.members_created,
                        skipped_count: job.skipped_count,
                        skipped_items: Vec::new(),
                        warnings: Vec::new(),
                    });
                });
            }
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        spawn_ws_get::<ImportReportResponse>(store, ws_id, format!("/v1/imports/{job_id}/report"), move |resp| {
            let state = ImportReportState {
                job_id: resp.job.id,
                channels_imported: resp.job.imported_channels.max(0) as u64,
                messages_imported: resp.job.imported_messages.max(0) as u64,
                files_imported: resp.job.imported_files.max(0) as u64,
                members_created: resp.job.placeholder_users.max(0) as u64,
                skipped_count: (resp.job.skipped_files.max(0) as u64).max(resp.skipped_items.len() as u64),
                skipped_items: resp
                    .skipped_items
                    .into_iter()
                    .map(|s| ImportSkippedItem { scope: s.kind, source_ref: s.name, reason: s.reason })
                    .collect(),
                warnings: resp.warnings,
            };
            store.import_reports_cache.update(|m| { m.insert(job_id, state); });
        });
    }

    pub fn cancel_import_job(store: ClientStore, job_id: Uuid) {
        let ws_id = store.active_workspace_id.get_untracked();
        let mark_canceled = move || {
            update_vec_item(store.import_jobs, |j| j.id == job_id, |j| {
                j.status = "canceled".into();
            });
            store.toast_info("importCanceledToast");
        };
        if !store.is_live_connected_untracked() {
            mark_canceled();
            return;
        }
        spawn_authed_typed_ok::<ImportJobDto>(
            store,
            "POST",
            format!("/v1/imports/{job_id}/cancel"),
            Some(json!({})),
            move |_| {
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                mark_canceled();
            },
        );
    }

    pub fn rollback_import_job(store: ClientStore, job_id: Uuid) {
        let ws_id = store.active_workspace_id.get_untracked();
        let mark_rolled_back = move || {
            update_vec_item(store.import_jobs, |j| j.id == job_id, |j| {
                j.status = "rolled_back".into();
                j.rollback_available = false;
            });
            store.toast_ok("importRolledBackToast");
        };
        if !store.is_live_connected_untracked() {
            mark_rolled_back();
            return;
        }
        spawn_authed_typed_ok::<ImportJobDto>(
            store,
            "POST",
            format!("/v1/imports/{job_id}/rollback"),
            Some(json!({})),
            move |_| {
                if store.active_workspace_id.get_untracked() != ws_id {
                    return;
                }
                mark_rolled_back();
                refresh_workspace_channels_only(store);
            },
        );
    }

    // ------------------------------------------------------------------------
    // Wave 4 (#15 External Guests & Magic Link, #17 Integrations, #18 SSO/SCIM)
    // ------------------------------------------------------------------------

    pub fn fetch_workspace_guests(store: ClientStore) {
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() || !store.is_live_connected_untracked() {
            return;
        }
        store.guests_loading.set(true);
        spawn_app(async move {
            let res = authed_request_typed::<Vec<oarchat_protocol::models::WorkspaceGuestDto>>(
                store,
                "GET",
                &format!("/v1/workspaces/{ws_id}/guests"),
                None,
            )
            .await;
            store.guests_loading.set(false);
            if let Ok(list) = res
                && store.active_workspace_id.get_untracked() == ws_id
            {
                store.workspace_guests.set(list);
            }
        });
    }

    pub fn invite_workspace_guest(
        store: ClientStore,
        email: String,
        display_name: String,
        channel_ids: Vec<Uuid>,
    ) {
        let email = email.trim().to_string();
        if email.is_empty() || channel_ids.is_empty() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            let ch_summaries: Vec<oarchat_protocol::models::GuestChannelSummaryDto> = store
                .channels
                .with_untracked(|chs| {
                    chs.iter()
                        .filter(|c| channel_ids.contains(&c.id))
                        .map(|c| oarchat_protocol::models::GuestChannelSummaryDto {
                            id: c.id,
                            name: c.name.clone(),
                            kind: c.kind.clone(),
                        })
                        .collect()
                });
            let kind = if ch_summaries.len() > 1 {
                "multi_channel"
            } else {
                "single_channel"
            };
            let dn = if display_name.trim().is_empty() {
                email.split('@').next().unwrap_or("Guest").to_string()
            } else {
                display_name.trim().to_string()
            };
            let guest = oarchat_protocol::models::WorkspaceGuestDto {
                user_id: Uuid::new_v4(),
                email: email.clone(),
                display_name: dn,
                guest_kind: kind.into(),
                channels: ch_summaries,
                joined_at: Utc::now(),
                deactivated: false,
                pending: true,
                last_magic_link_expires_at: Some(Utc::now() + chrono::Duration::hours(24)),
            };
            batch(|| {
                store.workspace_guests.update(|list| list.insert(0, guest));
                store.guest_invite_email.set(String::new());
                store.guest_invite_name.set(String::new());
                store.guest_invite_channel_ids.set(Vec::new());
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::InviteGuest));
            });
            store.toast_ok("settingsGuestInvitedToast");
            return;
        }
        if ws_id.is_nil() || store.guest_invite_busy.get_untracked() {
            return;
        }
        let sgen = current_session_generation();
        store.guest_invite_busy.set(true);
        let req = oarchat_protocol::models::CreateGuestRequest {
            email,
            display_name: (!display_name.trim().is_empty()).then(|| display_name.trim().to_string()),
            channel_ids,
            ttl_hours: Some(24),
        };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::CreatedGuestResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/guests"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.guest_invite_busy.set(false);
            match res {
                Ok(created) => {
                    batch(|| {
                        store.workspace_guests.update(|list| {
                            list.retain(|g| g.user_id != created.guest.user_id);
                            list.insert(0, created.guest);
                        });
                        store.guest_invite_email.set(String::new());
                        store.guest_invite_name.set(String::new());
                        store.guest_invite_channel_ids.set(Vec::new());
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::InviteGuest));
                    });
                    store.toast_ok("settingsGuestInvitedToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn resend_guest_magic_link(store: ClientStore, email: String, channel_ids: Vec<Uuid>) {
        if !store.is_live_connected_untracked() {
            store.toast_ok("settingsGuestResentToast");
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let req = oarchat_protocol::models::CreateGuestRequest {
            email,
            display_name: None,
            channel_ids,
            ttl_hours: Some(24),
        };
        spawn_app(async move {
            match authed_request_typed::<oarchat_protocol::models::CreatedGuestResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/guests"),
                to_val(&req),
            )
            .await
            {
                Ok(_) => {
                    store.toast_ok("settingsGuestResentToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn revoke_workspace_guest(store: ClientStore, guest_user_id: Uuid) {
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            store
                .workspace_guests
                .update(|list| list.retain(|g| g.user_id != guest_user_id));
            store.toast_ok("settingsGuestRevokedToast");
            return;
        }
        spawn_app(async move {
            match authed_request_typed::<Value>(
                store,
                "DELETE",
                &format!("/v1/workspaces/{ws_id}/guests/{guest_user_id}"),
                None,
            )
            .await
            {
                Ok(_) => {
                    store
                        .workspace_guests
                        .update(|list| list.retain(|g| g.user_id != guest_user_id));
                    store.toast_ok("settingsGuestRevokedToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn preview_magic_link(store: ClientStore, raw_token: String) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            return;
        }
        let token = raw_token.trim().to_string();
        if token.is_empty() {
            return;
        }
        store.magic_link_token.set(token.clone());
        if !store.live_mode.get_untracked() {
            store.magic_link_preview.set(Some(
                oarchat_protocol::models::MagicLinkPreviewDto {
                    workspace_name: "Demo Workspace".into(),
                    workspace_slug: "demo-workspace".into(),
                    email_hint: "guest@partner.com".into(),
                    guest_kind: "single_channel".into(),
                    channel_names: vec!["general".into()],
                    expires_at: Utc::now() + chrono::Duration::hours(24),
                    hide_branding: false,
                    expired: false,
                    consumed: false,
                    revoked: false,
                },
            ));
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        store.magic_link_busy.set(true);
        let req_body = json!({ "token": token });
        spawn_app(async move {
            let res = api_request_typed::<oarchat_protocol::models::MagicLinkPreviewDto>(
                &base_url,
                "POST",
                "/v1/auth/magic-link/preview",
                None,
                Some(req_body),
            )
            .await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
                || store.magic_link_token.get_untracked().trim() != token
            {
                return;
            }
            store.magic_link_busy.set(false);
            match res {
                Ok(preview) => {
                    store.magic_link_preview.set(Some(preview));
                }
                Err(err) => {
                    store.magic_link_preview.set(None);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn request_magic_link(store: ClientStore, email: String, workspace_slug: String) {
        if store.magic_link_busy.get_untracked()
            || store.auth_stage.get_untracked() == AuthStage::Authenticated
        {
            return;
        }
        let em = email.trim().to_string();
        let slug = workspace_slug.trim().to_string();
        if !crate::live_api::is_valid_strict_email(&em) {
            store.toast_warn("nshAuthNeedValidEmail");
            return;
        }
        if slug.is_empty() {
            return;
        }
        if !store.live_mode.get_untracked() {
            store.toast_info("nshAuthResetOfflineHint");
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let expected_token = store.magic_link_token.get_untracked().trim().to_string();
        let req = oarchat_protocol::models::RequestMagicLinkRequest {
            email: em,
            workspace_slug: Some(slug),
        };
        store.magic_link_busy.set(true);
        spawn_app(async move {
            let res = api_request_typed::<Value>(
                &base_url,
                "POST",
                "/v1/auth/magic-link/request",
                None,
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
                || store.magic_link_token.get_untracked().trim() != expected_token
            {
                return;
            }
            store.magic_link_busy.set(false);
            match res {
                Ok(_) => store.toast_ok("settingsGuestResentToast"),
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn redeem_magic_link(store: ClientStore) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            return;
        }
        let token = store.magic_link_token.get_untracked().trim().to_string();
        if !store.is_live_connected_untracked() && !store.live_mode.get_untracked() {
            batch(|| {
                store.magic_link_preview.set(None);
                store.auth_loading.set(false);
                store.auth_register_sending_code.set(false);
                store.magic_link_busy.set(false);
                store.auth_stage.set(crate::state::AuthStage::Authenticated);
            });
            return;
        }
        if token.is_empty() || store.magic_link_busy.get_untracked() {
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let expected_token = token.clone();
        store.magic_link_busy.set(true);
        let req = oarchat_protocol::models::RedeemMagicLinkRequest {
            token,
            display_name: None,
            device_name: Some("OarChat Client".into()),
            platform: Some("desktop".into()),
        };
        spawn_app(async move {
            let res = api_request_typed::<AuthResponse>(
                &base_url,
                "POST",
                "/v1/auth/magic-link/redeem",
                None,
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
                || store.magic_link_token.get_untracked().trim() != expected_token
            {
                return;
            }
            store.magic_link_busy.set(false);
            match res {
                Ok(auth) => {
                    store.magic_link_preview.set(None);
                    store.magic_link_token.set(String::new());
                    store.apply_auth_response(auth);
                    crate::live_api::hydrate_active_workspace(store);
                    crate::live_api::start_live_websocket(store);
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn create_official_integration(
        store: ClientStore,
        provider: String,
        channel_id: Uuid,
        signing_secret: String,
    ) {
        let name = match provider.as_str() {
            "github" => "GitHub",
            "gitlab" => "GitLab",
            "linear" => "Linear",
            "sentry" => "Sentry",
            _ => "Integration",
        };
        if !store.is_live_connected_untracked() {
            let url = format!(
                "https://chat.oarchat.app/hooks/omh_{}_{}",
                provider,
                &Uuid::new_v4().simple().to_string()[..12]
            );
            store.integration_created_url.set(Some(url));
            store.show_toast(
                store.tr_args("settingsIntegrationsCreatedToast", &[("provider", name)]),
                OpsToastTone::Success,
            );
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() || store.integration_busy.get_untracked() {
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        store.integration_busy.set(true);
        let req = oarchat_protocol::models::CreateWebhookRequest {
            name: format!("{name} Integration"),
            provider: Some(provider.clone()),
            signing_secret: (!signing_secret.trim().is_empty())
                .then(|| signing_secret.trim().to_string()),
        };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::CreatedWebhookDto>(
                store,
                "POST",
                &format!("/v1/channels/{channel_id}/webhooks"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.integration_busy.set(false);
            match res {
                Ok(created) => {
                    store.integration_created_url.set(Some(created.url));
                    store.show_toast(
                        store.tr_args("settingsIntegrationsCreatedToast", &[("provider", name)]),
                        OpsToastTone::Success,
                    );
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn fetch_integration_templates(store: ClientStore) {
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() || !store.is_live_connected_untracked() {
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        spawn_app(async move {
            let res = authed_request_typed::<Vec<oarchat_protocol::models::IntegrationTemplateDto>>(
                store,
                "GET",
                &format!("/v1/workspaces/{ws_id}/integrations/templates"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            if let Ok(templates) = res {
                store.integration_templates.set(templates);
            }
        });
    }

    pub(crate) fn parse_sso_email_domains_input(raw: &str) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for part in raw.split([',', '，', ';', '；', '\n', '\r']) {
            let clean = part.trim().trim_start_matches('@').to_ascii_lowercase();
            if !clean.is_empty() && seen.insert(clean.clone()) {
                out.push(clean);
            }
        }
        out
    }

    pub(crate) fn hydrate_sso_form_signals(
        store: ClientStore,
        cfg: &oarchat_protocol::models::WorkspaceSsoConfigDto,
    ) {
        batch(|| {
            store.sso_protocol.set(cfg.protocol.clone());
            store.sso_enabled.set(cfg.enabled);
            store.sso_enforce.set(cfg.enforce_sso);
            store.sso_domains_input.set(cfg.email_domains.join(", "));
            store.sso_oidc_issuer.set(cfg.oidc_issuer.clone());
            store.sso_oidc_client_id.set(cfg.oidc_client_id.clone());
            store.sso_oidc_client_secret.set(String::new());
            store.sso_oidc_auth_url.set(cfg.oidc_authorize_url.clone());
            store.sso_oidc_token_url.set(cfg.oidc_token_url.clone());
            store.sso_oidc_jwks_uri.set(cfg.oidc_jwks_uri.clone());
            store.sso_saml_idp_entity.set(cfg.saml_idp_entity_id.clone());
            store.sso_saml_sso_url.set(cfg.saml_idp_sso_url.clone());
            store.sso_saml_cert.set(cfg.saml_idp_cert_pem.clone());
            store.sso_wl_title.set(cfg.white_label_title.clone());
            store.sso_wl_subtitle.set(cfg.white_label_subtitle.clone());
            store.sso_wl_logo.set(cfg.white_label_logo_url.clone());
            store
                .sso_wl_hide_brand
                .set(cfg.white_label_hide_oarchat_brand);
        });
    }

    pub(crate) fn reset_sso_form_signals_from_config(store: ClientStore) {
        // Always scrub unsaved client secret even when `sso_config` has not loaded yet.
        store.sso_oidc_client_secret.set(String::new());
        let committed = store.sso_config.get_untracked();
        if let Some(cfg) = committed {
            hydrate_sso_form_signals(store, &cfg);
        }
    }

    pub fn fetch_workspace_sso_and_scim(store: ClientStore) {
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil()
            || !store.is_live_connected_untracked()
            || store.sso_busy.get_untracked()
        {
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        batch(|| {
            store.sso_busy.set(true);
            store.scim_busy.set(true);
        });
        spawn_app(async move {
            let (sso_res, scim_res) = join2(
                authed_request_typed::<oarchat_protocol::models::WorkspaceSsoConfigDto>(
                    store,
                    "GET",
                    &format!("/v1/workspaces/{ws_id}/sso"),
                    None,
                ),
                authed_request_typed::<Vec<oarchat_protocol::models::ScimTokenDto>>(
                    store,
                    "GET",
                    &format!("/v1/workspaces/{ws_id}/scim/tokens"),
                    None,
                ),
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            let mut sso_err_toast: Option<String> = None;
            batch(|| {
                store.sso_busy.set(false);
                store.scim_busy.set(false);
                match sso_res {
                    Ok(cfg) => {
                        hydrate_sso_form_signals(store, &cfg);
                        store.sso_config.set(Some(cfg));
                    }
                    Err(err) if !matches!(err.status, 403 | 404) => {
                        sso_err_toast = Some(err.localized(store.locale.get_untracked()));
                    }
                    Err(_) => {}
                }
                if let Ok(tokens) = scim_res {
                    store.scim_tokens.set(tokens);
                }
            });
            if let Some(msg) = sso_err_toast {
                store.show_toast(msg, OpsToastTone::Error);
            }
        });
    }

    pub fn verify_workspace_sso_domains(store: ClientStore) {
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil()
            || !store.is_live_connected_untracked()
            || store.sso_busy.get_untracked()
        {
            return;
        }
        let saved_domains = store
            .sso_config
            .with_untracked(|c| c.as_ref().map(|x| x.email_domains.clone()).unwrap_or_default());
        if saved_domains.is_empty() {
            store.show_toast(
                store.tr("settingsSsoDomainsSaveFirstToast"),
                OpsToastTone::Warning,
            );
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        store.sso_busy.set(true);
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::SsoDomainVerifyResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/sso/verify-domains"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.sso_busy.set(false);
            match res {
                Ok(resp) => {
                    store.sso_config.update(|cfg_opt| {
                        if let Some(cfg) = cfg_opt.as_mut() {
                            cfg.verified_email_domains = resp.verified_email_domains.clone();
                            if !resp.verification_token.trim().is_empty() {
                                cfg.domain_verification_token = resp.verification_token.clone();
                            }
                        }
                    });
                    let verified_cnt = resp.verified_email_domains.len();
                    let pending_s = resp.pending_email_domains.join(", ");
                    if verified_cnt == 0 && !pending_s.is_empty() {
                        store.show_toast(
                            store.tr_args(
                                "settingsSsoDomainsPendingToast",
                                &[("domains", &pending_s)],
                            ),
                            OpsToastTone::Warning,
                        );
                    } else if !pending_s.is_empty() {
                        let count_s = verified_cnt.to_string();
                        store.show_toast(
                            store.tr_args(
                                "settingsSsoDomainsPartialToast",
                                &[("count", &count_s), ("domains", &pending_s)],
                            ),
                            OpsToastTone::Info,
                        );
                    } else {
                        let count_s = verified_cnt.to_string();
                        store.show_toast(
                            store.tr_args("settingsSsoDomainsVerifiedToast", &[("count", &count_s)]),
                            OpsToastTone::Success,
                        );
                    }
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn save_workspace_sso(store: ClientStore) {
        save_workspace_sso_scoped(store, false);
    }

    pub fn save_workspace_white_label(store: ClientStore) {
        save_workspace_sso_scoped(store, true);
    }

    fn save_workspace_sso_scoped(store: ClientStore, white_label_only: bool) {
        if store.sso_busy.get_untracked() {
            return;
        }
        let toast_key = if white_label_only {
            "settingsSsoWhiteLabelSavedToast"
        } else {
            "settingsSsoSavedToast"
        };
        let ws_id = store.active_workspace_id.get_untracked();
        let domains = parse_sso_email_domains_input(&store.sso_domains_input.get_untracked());
        let committed = store.sso_config.get_untracked();
        let entitled_wl = committed.as_ref().is_none_or(|c| c.entitled_white_label);
        if !store.is_live_connected_untracked() {
            store.sso_config.update(|cfg_opt| {
                if let Some(cfg) = cfg_opt.as_mut() {
                    if white_label_only {
                        cfg.white_label_title = store.sso_wl_title.get_untracked();
                        cfg.white_label_subtitle = store.sso_wl_subtitle.get_untracked();
                        cfg.white_label_logo_url = store.sso_wl_logo.get_untracked();
                        cfg.white_label_hide_oarchat_brand =
                            store.sso_wl_hide_brand.get_untracked();
                    } else {
                        cfg.protocol = if store.sso_protocol.get_untracked() == "saml" {
                            "saml".into()
                        } else {
                            "oidc".into()
                        };
                        cfg.enabled = store.sso_enabled.get_untracked();
                        cfg.enforce_sso = store.sso_enforce.get_untracked();
                        cfg.email_domains = domains.clone();
                        cfg.verified_email_domains
                            .retain(|d| cfg.email_domains.iter().any(|x| x == d));
                        cfg.oidc_issuer = store.sso_oidc_issuer.get_untracked();
                        cfg.oidc_client_id = store.sso_oidc_client_id.get_untracked();
                        cfg.oidc_authorize_url = store.sso_oidc_auth_url.get_untracked();
                        cfg.oidc_token_url = store.sso_oidc_token_url.get_untracked();
                        cfg.oidc_jwks_uri = store.sso_oidc_jwks_uri.get_untracked();
                        cfg.saml_idp_entity_id = store.sso_saml_idp_entity.get_untracked();
                        cfg.saml_idp_sso_url = store.sso_saml_sso_url.get_untracked();
                        cfg.saml_idp_cert_pem = store.sso_saml_cert.get_untracked();
                    }
                }
            });
            store.toast_ok(toast_key);
            return;
        }
        if ws_id.is_nil() {
            return;
        }
        // Security (H9): Never issue an empty `PUT /sso` in live mode when `sso_config` failed
        // to load (`None`) — doing so would wipe production SSO settings and OIDC client secret.
        if committed.is_none() {
            fetch_workspace_sso_and_scim(store);
            store.show_toast(
                store.tr("settingsSsoNotLoadedWarningToast"),
                OpsToastTone::Warning,
            );
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        // Preserve advanced fields not edited directly in the simplified form so saving
        // never silently wipes existing oidc_userinfo_url, inline oidc_jwks_json, or custom saml_sp_entity_id.
        let (prev_userinfo, prev_jwks_json, prev_sp_entity_id) = committed
            .as_ref()
            .map(|c| {
                let custom_sp = if c.saml_sp_entity_id.trim() == c.saml_metadata_url.trim() {
                    String::new()
                } else {
                    c.saml_sp_entity_id.clone()
                };
                (
                    c.oidc_userinfo_url.clone(),
                    c.oidc_jwks_json.clone(),
                    custom_sp,
                )
            })
            .unwrap_or_default();
        store.sso_busy.set(true);
        let req = if white_label_only {
            let base = committed.as_ref();
            oarchat_protocol::models::UpdateWorkspaceSsoConfigRequest {
                protocol: base
                    .map(|c| if c.protocol == "saml" { "saml" } else { "oidc" })
                    .unwrap_or("oidc")
                    .into(),
                enabled: base.is_some_and(|c| c.enabled),
                enforce_sso: base.is_some_and(|c| c.enforce_sso),
                email_domains: base.map(|c| c.email_domains.clone()).unwrap_or_default(),
                oidc_issuer: base.map(|c| c.oidc_issuer.clone()).unwrap_or_default(),
                oidc_client_id: base.map(|c| c.oidc_client_id.clone()).unwrap_or_default(),
                oidc_client_secret: None,
                oidc_authorize_url: base
                    .map(|c| c.oidc_authorize_url.clone())
                    .unwrap_or_default(),
                oidc_token_url: base.map(|c| c.oidc_token_url.clone()).unwrap_or_default(),
                oidc_userinfo_url: prev_userinfo,
                oidc_jwks_uri: base.map(|c| c.oidc_jwks_uri.clone()).unwrap_or_default(),
                oidc_jwks_json: prev_jwks_json,
                saml_idp_entity_id: base
                    .map(|c| c.saml_idp_entity_id.clone())
                    .unwrap_or_default(),
                saml_idp_sso_url: base.map(|c| c.saml_idp_sso_url.clone()).unwrap_or_default(),
                saml_idp_cert_pem: base
                    .map(|c| c.saml_idp_cert_pem.clone())
                    .unwrap_or_default(),
                saml_sp_entity_id: prev_sp_entity_id,
                white_label_title: store.sso_wl_title.get_untracked(),
                white_label_subtitle: store.sso_wl_subtitle.get_untracked(),
                white_label_logo_url: store.sso_wl_logo.get_untracked(),
                white_label_hide_oarchat_brand: store.sso_wl_hide_brand.get_untracked(),
            }
        } else {
            let secret_raw = store.sso_oidc_client_secret.get_untracked();
            let oidc_client_secret =
                (!secret_raw.trim().is_empty()).then(|| secret_raw.trim().to_string());
            let (wl_title, wl_sub, wl_logo, wl_hide) = if entitled_wl {
                committed
                    .as_ref()
                    .map(|c| {
                        (
                            c.white_label_title.clone(),
                            c.white_label_subtitle.clone(),
                            c.white_label_logo_url.clone(),
                            c.white_label_hide_oarchat_brand,
                        )
                    })
                    .unwrap_or_default()
            } else {
                (String::new(), String::new(), String::new(), false)
            };
            oarchat_protocol::models::UpdateWorkspaceSsoConfigRequest {
                protocol: {
                    let p = store.sso_protocol.get_untracked();
                    if p == "saml" {
                        "saml".into()
                    } else {
                        "oidc".into()
                    }
                },
                enabled: store.sso_enabled.get_untracked(),
                enforce_sso: store.sso_enforce.get_untracked(),
                email_domains: domains,
                oidc_issuer: store.sso_oidc_issuer.get_untracked(),
                oidc_client_id: store.sso_oidc_client_id.get_untracked(),
                oidc_client_secret,
                oidc_authorize_url: store.sso_oidc_auth_url.get_untracked(),
                oidc_token_url: store.sso_oidc_token_url.get_untracked(),
                oidc_userinfo_url: prev_userinfo,
                oidc_jwks_uri: store.sso_oidc_jwks_uri.get_untracked(),
                oidc_jwks_json: prev_jwks_json,
                saml_idp_entity_id: store.sso_saml_idp_entity.get_untracked(),
                saml_idp_sso_url: store.sso_saml_sso_url.get_untracked(),
                saml_idp_cert_pem: store.sso_saml_cert.get_untracked(),
                saml_sp_entity_id: prev_sp_entity_id,
                white_label_title: wl_title,
                white_label_subtitle: wl_sub,
                white_label_logo_url: wl_logo,
                white_label_hide_oarchat_brand: wl_hide,
            }
        };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::WorkspaceSsoConfigDto>(
                store,
                "PUT",
                &format!("/v1/workspaces/{ws_id}/sso"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.sso_busy.set(false);
            match res {
                Ok(cfg) => {
                    hydrate_sso_form_signals(store, &cfg);
                    store.sso_config.set(Some(cfg));
                    store.toast_ok(toast_key);
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn create_scim_token(store: ClientStore, name: String) {
        if store.scim_busy.get_untracked() {
            return;
        }
        let clean = name.trim().to_string();
        if clean.is_empty() {
            store.show_toast(
                store.tr("settingsScimTokenNameRequiredToast"),
                OpsToastTone::Warning,
            );
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            let tok = format!("scim_offline_{}", Uuid::new_v4().simple());
            let info = oarchat_protocol::models::ScimTokenDto {
                id: Uuid::new_v4(),
                workspace_id: ws_id,
                name: clean,
                token_prefix: tok.chars().take(12).collect(),
                created_at: Utc::now(),
                last_used_at: None,
                revoked_at: None,
            };
            batch(|| {
                store.scim_tokens.update(|l| l.insert(0, info));
                store.scim_last_created_token.set(Some(tok));
                store.scim_token_name_input.set(String::new());
            });
            store.toast_ok("settingsScimTokenCreatedToast");
            return;
        }
        if ws_id.is_nil() {
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        store.scim_busy.set(true);
        let req = oarchat_protocol::models::CreateScimTokenRequest { name: clean };
        spawn_app(async move {
            let res = authed_request_typed::<oarchat_protocol::models::CreatedScimTokenResponse>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/scim/tokens"),
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.scim_busy.set(false);
            match res {
                Ok(created) => {
                    batch(|| {
                        store.scim_last_created_token.set(Some(created.token));
                        store.scim_tokens.update(|l| l.insert(0, created.info));
                        store.scim_token_name_input.set(String::new());
                    });
                    store.toast_ok("settingsScimTokenCreatedToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    fn remove_revoked_scim_token_local(store: ClientStore, token_id: Uuid) {
        let revoked_prefix = store.scim_tokens.with_untracked(|l| {
            l.iter()
                .find(|t| t.id == token_id)
                .map(|t| t.token_prefix.clone())
        });
        batch(|| {
            store.scim_tokens.update(|l| l.retain(|t| t.id != token_id));
            if let Some(pfx) = revoked_prefix
                && !pfx.is_empty()
                && store
                    .scim_last_created_token
                    .with_untracked(|tok| tok.as_deref().is_some_and(|raw| raw.starts_with(&pfx)))
            {
                store.scim_last_created_token.set(None);
            }
        });
    }

    pub fn revoke_scim_token(store: ClientStore, token_id: Uuid) {
        if store.scim_busy.get_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if !store.is_live_connected_untracked() {
            remove_revoked_scim_token_local(store, token_id);
            store.toast_ok("settingsScimTokenRevokedToast");
            return;
        }
        if ws_id.is_nil() {
            return;
        }
        let (sgen, me_id) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
        );
        store.scim_busy.set(true);
        spawn_app(async move {
            let res = authed_request_typed::<Value>(
                store,
                "DELETE",
                &format!("/v1/workspaces/{ws_id}/scim/tokens/{token_id}"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.scim_busy.set(false);
            match res {
                Ok(_) => {
                    remove_revoked_scim_token_local(store, token_id);
                    store.toast_ok("settingsScimTokenRevokedToast");
                }
                Err(err) => {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        });
    }

    pub fn discover_enterprise_sso(store: ClientStore, email: String) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            return;
        }
        let em = email.trim().to_string();
        if em.is_empty() || !store.live_mode.get_untracked() {
            store.sso_discover_result.set(None);
            store.toast_info("authEnterpriseSsoNotFoundToast");
            return;
        }
        let sgen = current_session_generation();
        let base = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base);
        let path = format!("/v1/auth/sso/discover?email={}", url_encode(&em));
        spawn_app(async move {
            let res = api_request_typed::<oarchat_protocol::models::SsoDiscoverResponse>(
                &base, "GET", &path, None, None,
            )
            .await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
                || !store
                    .auth_email
                    .get_untracked()
                    .trim()
                    .eq_ignore_ascii_case(&em)
            {
                return;
            }
            match res {
                Ok(disc) if disc.sso_enabled || disc.white_label_hide_oarchat_brand => {
                    store.sso_discover_result.set(Some(disc));
                }
                _ => {
                    store.sso_discover_result.set(None);
                    store.toast_info("authEnterpriseSsoNotFoundToast");
                }
            }
        });
    }

    const AUTH_PKCE_STORAGE_KEY: &str = "oarchat.oauth.pkce";
    const AUTH_SSO_STORAGE_KEY: &str = "oarchat.sso.verifier";
    const AUTH_PKCE_TTL_MS: i64 = 10 * 60 * 1000;

    #[derive(serde::Serialize, serde::Deserialize)]
    struct PersistedOAuthPkce {
        provider: String,
        state: String,
        verifier: String,
        #[serde(default)]
        origin: String,
        expires_at_ms: i64,
    }

    #[derive(serde::Serialize, serde::Deserialize)]
    struct PersistedSsoVerifier {
        verifier: String,
        #[serde(default)]
        origin: String,
        expires_at_ms: i64,
    }

    #[cfg(target_arch = "wasm32")]
    fn web_session_storage() -> Option<web_sys::Storage> {
        web_sys::window().and_then(|w| w.session_storage().ok().flatten())
    }

    fn write_ephemeral_auth_item(key: &str, value: &str) {
        #[cfg(target_arch = "wasm32")]
        if let Some(ss) = web_session_storage() {
            let _ = ss.set_item(key, value);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = nsh_core::storage::Storage::set_item(key, value);
        }
    }

    fn read_ephemeral_auth_item(key: &str) -> Option<String> {
        #[cfg(target_arch = "wasm32")]
        {
            web_session_storage()?.get_item(key).ok().flatten()
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            nsh_core::storage::Storage::get_item(key)
        }
    }

    fn remove_ephemeral_auth_item(key: &str) {
        #[cfg(target_arch = "wasm32")]
        if let Some(ss) = web_session_storage() {
            let _ = ss.remove_item(key);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            nsh_core::storage::Storage::remove_item(key);
        }
    }

    pub(crate) fn persist_session_oauth_pkce(
        origin: &str,
        provider: &str,
        state: &str,
        verifier: &str,
    ) {
        let norm_origin = crate::state::normalize_api_origin(origin);
        if norm_origin.is_empty() {
            return;
        }
        let payload = PersistedOAuthPkce {
            provider: provider.to_string(),
            state: state.to_string(),
            verifier: verifier.to_string(),
            origin: norm_origin,
            expires_at_ms: chrono::Utc::now().timestamp_millis() + AUTH_PKCE_TTL_MS,
        };
        if let Ok(raw) = serde_json::to_string(&payload) {
            write_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY, &raw);
        }
    }

    pub(crate) fn load_session_oauth_pkce_for_origin(
        expected_origin: &str,
    ) -> Option<(String, String, String)> {
        let expected_norm = crate::state::normalize_api_origin(expected_origin);
        if expected_norm.is_empty() {
            return None;
        }
        let raw = read_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY)?;
        let Ok(p) = serde_json::from_str::<PersistedOAuthPkce>(&raw) else {
            // Fail closed on legacy originless records that cannot be bound to an origin.
            remove_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY);
            return None;
        };
        let stored_norm = crate::state::normalize_api_origin(&p.origin);
        if p.expires_at_ms <= chrono::Utc::now().timestamp_millis()
            || p.provider.trim().is_empty()
            || p.state.trim().is_empty()
            || p.verifier.trim().is_empty()
            || stored_norm.is_empty()
        {
            remove_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY);
            return None;
        }
        if stored_norm != expected_norm {
            return None;
        }
        Some((p.provider, p.state, p.verifier))
    }

    pub(crate) fn clear_session_oauth_pkce() {
        remove_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY);
    }

    pub(crate) fn persist_session_sso_verifier(origin: &str, verifier: &str) {
        let norm_origin = crate::state::normalize_api_origin(origin);
        if norm_origin.is_empty() {
            return;
        }
        let payload = PersistedSsoVerifier {
            verifier: verifier.to_string(),
            origin: norm_origin,
            expires_at_ms: chrono::Utc::now().timestamp_millis() + AUTH_PKCE_TTL_MS,
        };
        if let Ok(raw) = serde_json::to_string(&payload) {
            write_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY, &raw);
        }
    }

    pub(crate) fn load_session_sso_verifier_for_origin(expected_origin: &str) -> Option<String> {
        let expected_norm = crate::state::normalize_api_origin(expected_origin);
        if expected_norm.is_empty() {
            return None;
        }
        let raw = read_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY)?;
        let Ok(p) = serde_json::from_str::<PersistedSsoVerifier>(&raw) else {
            // Fail closed on legacy originless verifier records (X-d84e567645).
            remove_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY);
            return None;
        };
        let stored_norm = crate::state::normalize_api_origin(&p.origin);
        if p.expires_at_ms <= chrono::Utc::now().timestamp_millis()
            || p.verifier.trim().is_empty()
            || stored_norm.is_empty()
        {
            remove_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY);
            return None;
        }
        if stored_norm != expected_norm {
            return None;
        }
        Some(p.verifier)
    }

    pub(crate) fn has_persisted_auth_pkce() -> bool {
        read_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY).is_some()
            || read_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY).is_some()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn has_persisted_auth_pkce_for_other_origin(origin: &str) -> bool {
        let norm = crate::state::normalize_api_origin(origin);
        let oauth_mismatch = read_ephemeral_auth_item(AUTH_PKCE_STORAGE_KEY).is_some_and(|raw| {
            serde_json::from_str::<PersistedOAuthPkce>(&raw)
                .map(|p| {
                    let s = crate::state::normalize_api_origin(&p.origin);
                    s.is_empty() || s != norm
                })
                .unwrap_or(true)
        });
        let sso_mismatch = read_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY).is_some_and(|raw| {
            serde_json::from_str::<PersistedSsoVerifier>(&raw)
                .map(|p| {
                    let s = crate::state::normalize_api_origin(&p.origin);
                    s.is_empty() || s != norm
                })
                .unwrap_or(true)
        });
        oauth_mismatch || sso_mismatch
    }

    pub(crate) fn clear_session_sso_verifier() {
        remove_ephemeral_auth_item(AUTH_SSO_STORAGE_KEY);
    }

    pub fn persist_session_post_auth_action(
        _action: Option<&crate::state::PendingPostAuthAction>,
    ) {
        #[cfg(target_arch = "wasm32")]
        if let Some(ss) = web_session_storage() {
            match _action {
                Some(crate::state::PendingPostAuthAction::CreateWorkspace) => {
                    let _ = ss.set_item("oarchat.post_auth.action", "create_workspace");
                }
                Some(crate::state::PendingPostAuthAction::OpenBilling { checkout }) => {
                    let val = match checkout.as_deref() {
                        Some(c) if !c.is_empty() => format!("billing:{c}"),
                        _ => "billing".to_string(),
                    };
                    let _ = ss.set_item("oarchat.post_auth.action", &val);
                }
                Some(crate::state::PendingPostAuthAction::VerifyEmail { .. }) | None => {
                    // Never persist email verification OTP tokens into browser sessionStorage.
                    let _ = ss.remove_item("oarchat.post_auth.action");
                }
            }
        }
    }

    fn load_session_post_auth_action() -> Option<crate::state::PendingPostAuthAction> {
        #[cfg(target_arch = "wasm32")]
        {
            let ss = web_session_storage()?;
            let raw = ss.get_item("oarchat.post_auth.action").ok().flatten()?;
            let t = raw.trim();
            if t == "create_workspace" {
                return Some(crate::state::PendingPostAuthAction::CreateWorkspace);
            }
            if t == "billing" {
                return Some(crate::state::PendingPostAuthAction::OpenBilling { checkout: None });
            }
            if let Some(c) = t.strip_prefix("billing:")
                && !c.is_empty()
            {
                return Some(crate::state::PendingPostAuthAction::OpenBilling {
                    checkout: Some(c.to_string()),
                });
            }
            None
        }
        #[cfg(not(target_arch = "wasm32"))]
        None
    }

    pub fn hydrate_pending_auth_flows_from_session(store: ClientStore) {
        let cur_origin = store.api_base_url.get_untracked();
        if store.pending_oauth_pkce.with_untracked(Option::is_none)
            && let Some(pkce) = load_session_oauth_pkce_for_origin(&cur_origin)
        {
            store.pending_oauth_pkce.set(Some(pkce));
        }
        if store.pending_sso_verifier.with_untracked(Option::is_none)
            && let Some(ver) = load_session_sso_verifier_for_origin(&cur_origin)
        {
            store.pending_sso_verifier.set(Some(ver));
        }
        if store.pending_post_auth_action.with_untracked(Option::is_none)
            && let Some(act) = load_session_post_auth_action()
        {
            store.pending_post_auth_action.set(Some(act));
        }
    }

    pub fn clear_persisted_auth_pkce() {
        clear_session_oauth_pkce();
        clear_session_sso_verifier();
    }

    /// On Web (`wasm32`), perform a same-tab navigation (`window.location.assign`) so
    /// `window.sessionStorage` (`oarchat.oauth.pkce` / `oarchat.sso.verifier`) survives the
    /// IdP round-trip and Safari/Firefox do not block async `_blank` popups. On native desktop
    /// and fallback mobile targets, open the system browser via `nsh_core::open_url`.
    async fn navigate_for_external_auth(url: String) {
        #[cfg(target_arch = "wasm32")]
        {
            if let Some(win) = web_sys::window()
                && win.location().assign(&url).is_ok()
            {
                return;
            }
        }
        let _ = open_url(url).await;
    }

    /// Launches OAuth / Enterprise SSO using the platform's best-practice authentication
    /// presentation:
    /// - **iOS**: in-app `ASWebAuthenticationSession` (shares Safari session, delivers callback directly).
    /// - **Android**: in-app Chrome Custom Tabs inside the host Activity task.
    /// - **Desktop**: default system browser (auto-returns via `<meta http-equiv="refresh">` to `oarchat://`).
    /// - **Web**: same-tab `window.location.assign` (returns to validated `return_origin`).
    async fn launch_external_auth_session(
        store: ClientStore,
        url: String,
        is_sso: bool,
        sgen: u64,
        base_url: String,
    ) {
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let is_stale = || {
            current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
        };
        if is_stale() {
            return;
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            let is_dark = match store.theme.get_untracked() {
                ThemePreference::Dark => true,
                ThemePreference::Light => false,
                ThemePreference::System => nsh_core::prelude::dark(),
            };
            let toolbar_argb = if is_dark {
                oarchat_theme::TidePalette::dark().surface().to_argb()
            } else {
                oarchat_theme::TidePalette::light().subtle().to_argb()
            };
            let (tx, rx) = tokio::sync::oneshot::channel();
            nsh_core::prelude::dismiss_keyboard();
            oarchat_nshm::start_in_app_auth_session(
                url.clone(),
                "oarchat".to_string(),
                is_dark,
                toolbar_argb,
                move |res| {
                    let _ = tx.send(res);
                },
            );
            let res = rx.await;
            if is_stale() {
                return;
            }
            match res {
                Ok(oarchat_nshm::NativeAuthSessionResult::CallbackUrl(cb_url)) => {
                    store.auth_loading.set(false);
                    match oarchat_core::parse_oarchat_link(&cb_url) {
                        Some(oarchat_core::ParsedOarChatLink::OAuthCallback {
                            code, state, ..
                        }) => {
                            complete_oauth_callback(store, code, state);
                        }
                        Some(oarchat_core::ParsedOarChatLink::OAuthError {
                            error, state, ..
                        }) => {
                            handle_oauth_error(store, error, state);
                        }
                        Some(oarchat_core::ParsedOarChatLink::SsoCallback {
                            code, state, ..
                        }) => {
                            complete_sso_callback(store, code, state);
                        }
                        Some(oarchat_core::ParsedOarChatLink::SsoError {
                            error, state, ..
                        }) => {
                            handle_sso_error(store, error, state);
                        }
                        _ => {
                            if is_sso {
                                store.pending_sso_verifier.set(None);
                                clear_session_sso_verifier();
                                store.toast_err("toastSsoFailed");
                            } else {
                                store.pending_oauth_pkce.set(None);
                                clear_session_oauth_pkce();
                                store.toast_err("toastOAuthFailed");
                            }
                        }
                    }
                    return;
                }
                Ok(oarchat_nshm::NativeAuthSessionResult::Cancelled) => {
                    batch(|| {
                        if is_sso {
                            store.pending_sso_verifier.set(None);
                        } else {
                            store.pending_oauth_pkce.set(None);
                        }
                        store.auth_loading.set(false);
                    });
                    if is_sso {
                        clear_session_sso_verifier();
                    } else {
                        clear_session_oauth_pkce();
                        store.toast_info("toastOAuthCancelled");
                    }
                    return;
                }
                Ok(oarchat_nshm::NativeAuthSessionResult::LaunchedInApp) => {
                    store.auth_loading.set(false);
                    return;
                }
                Ok(
                    oarchat_nshm::NativeAuthSessionResult::Unavailable
                    | oarchat_nshm::NativeAuthSessionResult::Failed(_),
                )
                | Err(_) => {}
            }
        }
        let _ = is_sso;
        if is_stale() {
            return;
        }
        store.auth_loading.set(false);
        navigate_for_external_auth(url).await;
    }

    pub fn start_enterprise_sso_login(store: ClientStore, authorize_url: String) {
        if store.auth_loading.get_untracked()
            || store.auth_stage.get_untracked() == AuthStage::Authenticated
        {
            return;
        }
        let trimmed = authorize_url.trim();
        let base_url = store.api_base_url.get_untracked();
        if !crate::auth::is_allowed_sso_launch_url(trimmed, &base_url) {
            store.toast_err("toastSsoFailed");
            return;
        }
        let sgen = current_session_generation();
        let verifier = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let kind = oauth_client_kind();
        persist_session_sso_verifier(&base_url, &verifier);
        batch(|| {
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
            store.pending_sso_verifier.set(Some(verifier));
            store.auth_loading.set(true);
        });
        let sep = if trimmed.contains('?') { '&' } else { '?' };
        #[allow(unused_mut)]
        let mut launch_url =
            format!("{trimmed}{sep}handoff_challenge={challenge}&client_kind={kind}");
        #[cfg(target_arch = "wasm32")]
        if let Some(ret_origin) = current_web_return_origin() {
            launch_url.push_str(&format!("&return_origin={}", url_encode(&ret_origin)));
        }
        spawn_app(async move {
            launch_external_auth_session(store, launch_url, true, sgen, base_url).await;
        });
    }

    pub fn complete_sso_callback(store: ClientStore, code: String, state_str: String) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            store.pending_sso_verifier.set(None);
            clear_session_sso_verifier();
            return;
        }
        if store.auth_loading.get_untracked() {
            return;
        }
        let trimmed_state = state_str.trim();
        let cur_base_url = store.api_base_url.get_untracked();
        let verifier_opt = store
            .pending_sso_verifier
            .get_untracked()
            .or_else(|| load_session_sso_verifier_for_origin(&cur_base_url));
        let (Ok(state_uuid), Some(verifier)) = (Uuid::parse_str(trimmed_state), verifier_opt)
        else {
            let msg = store.tr("toastSsoFailed");
            batch(|| {
                store.pending_sso_verifier.set(None);
                store.auth_loading.set(false);
                store.auth_status_banner.set(Some(msg));
                store.auth_status_banner_is_error.set(true);
                store.auth_status_banner_go_signin.set(false);
            });
            clear_session_sso_verifier();
            return;
        };
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        batch(|| {
            store.pending_sso_verifier.set(None);
            store.auth_loading.set(true);
        });
        clear_session_sso_verifier();
        store.toast_info("toastSsoCompleting");
        spawn_app(async move {
            let req = oarchat_protocol::models::SsoExchangeRequest {
                code,
                state: state_uuid,
                verifier,
                device_name: Some(client_device_name()),
                platform: Some(client_platform_tag().into()),
            };
            let res = api_request_typed::<AuthResponse>(
                &base_url,
                "POST",
                "/v1/auth/sso/exchange",
                None,
                to_val(&req),
            )
            .await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                return;
            }
            match res {
                Ok(auth) => {
                    store.pending_sso_verifier.set(None);
                    clear_session_sso_verifier();
                    store.apply_auth_response(auth);
                    store.auth_loading.set(false);
                    hydrate_active_workspace(store);
                    start_live_websocket(store);
                }
                Err(e) => {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.pending_sso_verifier.set(None);
                        store.auth_loading.set(false);
                        store.auth_status_banner.set(Some(msg));
                        store.auth_status_banner_is_error.set(true);
                        store.auth_status_banner_go_signin.set(false);
                    });
                    clear_session_sso_verifier();
                }
            }
        });
    }
}

#[cfg(test)]
mod url_ssrf_guard_tests {
    use super::{is_allowed_external_url, is_private_or_loopback_host, parse_scheme_host_port};

    #[test]
    fn rejects_unicode_dot_and_fullwidth_host_ssrf_bypasses() {
        for bad_host in [
            "127\u{3002}0\u{3002}0\u{3002}1",
            "169\u{3002}254\u{3002}169\u{3002}254",
            "\u{FF11}\u{FF12}\u{FF17}.\u{FF10}.\u{FF10}.\u{FF11}",
            "\u{FF4C}\u{FF4F}\u{FF43}\u{FF41}\u{FF4C}\u{FF48}\u{FF4F}\u{FF53}\u{FF54}",
            "foo\u{3002}localhost",
            "admin\u{3002}internal",
            "gitlab\u{FF0E}local",
            "127\u{FF61}0\u{FF61}0\u{FF61}1",
        ] {
            assert!(
                is_private_or_loopback_host(bad_host),
                "is_private_or_loopback_host must treat non-ASCII host as blocked: {bad_host:?}"
            );
            let url = format!("https://{bad_host}/secret");
            assert!(
                parse_scheme_host_port(&url).is_none(),
                "parse_scheme_host_port must reject non-ASCII hostname: {url:?}"
            );
            assert!(
                !is_allowed_external_url(&url, "https://api.oarchat.com"),
                "is_allowed_external_url must reject non-ASCII hostname: {url:?}"
            );
            assert!(
                !crate::auth::is_safe_sso_launch_url(&url),
                "is_safe_sso_launch_url must reject non-ASCII hostname: {url:?}"
            );
        }
        assert!(is_allowed_external_url(
            "https://cdn.example.com/assets/file.png",
            "https://api.oarchat.com"
        ));
    }
}
