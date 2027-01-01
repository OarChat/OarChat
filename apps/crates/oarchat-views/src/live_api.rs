//! Cross-platform strongly-typed live REST and real-time WebSocket client.
use crate::live_api_ext::{
    authed_request, authed_request_typed, created_invite_to_item,
    fetch_authed_bytes_bounded_with_refresh, fetch_authed_bytes_bounded_with_status,
    fetch_authed_bytes_prefix_with_refresh, is_allowed_external_url, make_offline_invite,
    resolve_backend_url, spawn_authed_typed_ok, to_val, toast_err,
};
use crate::local_cache::current_session_generation;
use crate::state::{
    ActiveOverlay, AttachmentItem, AuditLogItem, AuthStage, BillingSummary, ChannelItem,
    ChannelLastMessagePreviewItem, ChannelParticipantItem, ChatMessageItem, ClientStore,
    DeviceSessionItem, LaterMeta, MediaFetchJob, MediaVariant, MemberItem, MentionMeta,
    MessageQuoteItem, RailView, ReactionItem, RightPanel, SavedMeta, SettingsSection,
    ThreadSummaryMeta, WorkspaceFileItem, WorkspaceInviteItem, WorkspaceItem, update_vec_item,
};
use chrono::{DateTime, Local, Utc};
use nsh_core::element::Owner;
use nsh_core::platform::HttpCache;
use nsh_core::prelude::{SharedString, batch, spawn, timer};
use oarchat_i18n::Locale;
use oarchat_i18n::api_error_text::api_error_text;
use oarchat_i18n::formatters::{
    format_date_divider_local, format_local_date, format_local_short_datetime,
};
use oarchat_protocol::billing::WorkspaceBillingDto;
use oarchat_protocol::models::{
    AttachmentRequest, AuditLogDto, AuthResponse, ChannelCategoryDto, ChannelDto,
    CreateChannelRequest, CreateWorkspaceInviteRequest, CreatedWorkspaceInviteDto, DraftDto,
    EditMessageRequest, FileDownloadUrlResponse, FileDto, LaterItemDto, LoginRequest,
    LogoutRequest, MentionDto, MessageDto, MessagePageDto, PatchMeRequest, PatchWorkspaceRequest,
    PresenceDto, ReactionRequest, ReactionResponse, RegisterCodeSendRequest,
    RegisterCodeSendResponse, RegisterRequest, SavedItemDto, SearchResponse, SendMessageRequest,
    SetChannelNotificationLevelRequest, ThreadSummaryDto, UserDto, UserSessionDto, WorkspaceDto,
    WorkspaceInviteDto, WorkspaceMemberDto, WsClientMessage, WsServerEvent,
};
#[cfg(target_arch = "wasm32")]
use oarchat_protocol::models::{WebRefreshResponse, WebSessionCookieRequest};
use oarchat_theme::OpsToastTone;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use uuid::Uuid;

macro_rules! compact_items {
    ($($item:item)*) => { $($item)* };
}

compact_items! {
    #[derive(Debug, Clone, Deserialize)]
    pub struct MeEnvelopeResponse {
        pub user: UserDto,
        #[serde(default)]
        pub workspaces: Vec<WorkspaceDto>,
        #[serde(default)]
        pub messaging_limits: Option<oarchat_protocol::models::ClientMessagingLimitsDto>,
    }
    impl MeEnvelopeResponse {
        pub fn from_json(json: &str) -> Result<Self, String> {
            serde_json::from_str(json).map_err(|e| e.to_string())
        }
    }
    #[derive(Debug, Clone, Deserialize)]
    pub(crate) struct UserEnvelopeResponse { pub user: UserDto }
    pub(crate) fn spawn_app(future: impl Future<Output = ()> + 'static) { drop(Owner::detached().run(|| spawn(future))); }

    #[derive(Debug, Clone)]
    pub struct ApiClientError { pub status: u16, pub code: String, pub message: String }
    impl ApiClientError {
        pub fn is_retryable(&self) -> bool { self.status == 0 || self.status == 429 || self.status >= 500 }
        pub fn localized(&self, locale: Locale) -> String {
            api_error_text(locale, &self.code, (!self.message.is_empty()).then_some(self.message.as_str()))
        }
    }
    impl std::fmt::Display for ApiClientError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            if self.message.is_empty() { write!(f, "HTTP {} ({})", self.status, self.code) } else { write!(f, "{}", self.message) }
        }
    }

    /// Returns an explicit **runtime** `OARCHAT_API_BASE_URL` environment override
    /// (used for CLI/test origin pinning). Deliberately excludes the compile-time
    /// default `option_env!("OARCHAT_API_BASE_URL")` baked into release builds so
    /// users logged into China Mainland (`OARCHAT_API_CN_BASE_URL`) or Self-Hosted
    /// servers are NEVER forced back to `https://api.oarchat.com` on cold start or
    /// app update.
    pub(crate) fn runtime_pinned_api_base_url() -> Option<String> {
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(v) = std::env::var("OARCHAT_API_BASE_URL") {
            let t = v.trim().trim_end_matches('/');
            if !t.is_empty() { return Some(t.to_string()); }
        }
        None
    }
    pub(crate) fn explicit_api_base_url() -> Option<String> {
        if let Some(v) = runtime_pinned_api_base_url() {
            return Some(v);
        }
        if let Some(v) = option_env!("OARCHAT_API_BASE_URL") {
            let t = v.trim().trim_end_matches('/');
            if !t.is_empty() { return Some(t.to_string()); }
        }
        None
    }
    /// Decodes the unverified `exp` claim from a standard 3-segment JWT access token
    /// and returns `true` when the token is expired or within `leeway_secs` of expiry.
    /// Non-JWT synthetic tokens return `false` so callers rely on server 401 signals.
    pub(crate) fn jwt_access_token_needs_refresh(token: &str, leeway_secs: i64) -> bool {
        use base64::Engine as _;
        let mut parts = token.trim().split('.');
        let (Some(_hdr), Some(payload), Some(_sig), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(payload)
            .or_else(|_| base64::engine::general_purpose::URL_SAFE.decode(payload));
        let Ok(bytes) = bytes else {
            return false;
        };
        let Ok(val) = serde_json::from_slice::<Value>(&bytes) else {
            return false;
        };
        let Some(exp) = val.get("exp").and_then(Value::as_i64) else {
            return false;
        };
        Utc::now().timestamp().saturating_add(leeway_secs.max(0)) >= exp
    }
    pub fn default_api_base_url() -> String {
        if let Some(explicit) = explicit_api_base_url() {
            return explicit;
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(win) = web_sys::window()
            && let Ok(origin) = win.location().origin()
            && !origin.is_empty() && !origin.ends_with(":4321") && !origin.ends_with(":8791")
        {
            return origin;
        }
        "http://127.0.0.1:8091".to_string()
    }
    fn parse_json_slice<T: DeserializeOwned>(raw: &[u8]) -> Result<T, String> {
        let trimmed = raw.iter().position(|b| !b.is_ascii_whitespace()).map_or(&[][..], |i| &raw[i..]);
        serde_json::from_slice::<T>(if trimmed.is_empty() { b"{}" } else { trimmed }).map_err(|e| e.to_string())
    }
    pub(crate) async fn decode_json_bytes_off_engine<T: DeserializeOwned + Send + 'static>(raw: Vec<u8>) -> Result<T, String> {
        #[cfg(not(target_arch = "wasm32"))]
        { nsh_core::prelude::blocking(move || parse_json_slice::<T>(&raw)).await.map_err(|e| format!("{e:?}"))? }
        #[cfg(target_arch = "wasm32")]
        { parse_json_slice::<T>(&raw) }
    }
    pub(crate) async fn join2<A: Future, B: Future>(a: A, b: B) -> (A::Output, B::Output) {
        struct Join2<FA: Future, FB: Future> { a: Option<FA>, b: Option<FB>, out_a: Option<FA::Output>, out_b: Option<FB::Output> }
        impl<FA: Future, FB: Future> Future for Join2<FA, FB> {
            type Output = (FA::Output, FB::Output);
            fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                let this = unsafe { self.get_unchecked_mut() };
                if let Some(fa) = this.a.as_mut() && let Poll::Ready(val) = unsafe { Pin::new_unchecked(fa) }.poll(cx) {
                    this.out_a = Some(val); this.a = None;
                }
                if let Some(fb) = this.b.as_mut() && let Poll::Ready(val) = unsafe { Pin::new_unchecked(fb) }.poll(cx) {
                    this.out_b = Some(val); this.b = None;
                }
                if this.out_a.is_some() && this.out_b.is_some() {
                    Poll::Ready((this.out_a.take().unwrap(), this.out_b.take().unwrap()))
                } else { Poll::Pending }
            }
        }
        Join2 { a: Some(a), b: Some(b), out_a: None, out_b: None }.await
    }
    /// Strips MIME parameters, validates printable ASCII `type/subtype`, and
    /// coerces any empty, malformed, or active web content type (`html`, `xhtml`,
    /// `svg`, `+xml`, `xml`, `javascript`, `ecmascript`, etc.) to
    /// `"application/octet-stream"` so W3C `Blob` construction can never silently
    /// normalize a tainted MIME to `""` or execute active content in a same-origin
    /// `blob:` context (S5C-1).
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn sanitize_blob_object_mime(mime: &str) -> String {
        let base = mime
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let valid_token = |part: &str| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))
        };
        let is_valid = base.len() <= 128
            && base
                .split_once('/')
                .is_some_and(|(t, s)| !s.contains('/') && valid_token(t) && valid_token(s));
        let is_active = base.is_empty()
            || base.ends_with("+xml")
            || base.contains("html")
            || base.contains("xhtml")
            || base.contains("svg")
            || base.contains("xml")
            || base.contains("javascript")
            || base.contains("ecmascript")
            || matches!(
                base.as_str(),
                "text/xsl"
                    | "text/cache-manifest"
                    | "application/x-shockwave-flash"
                    | "message/rfc822"
                    | "multipart/related"
            );
        if is_valid && !is_active {
            base
        } else {
            "application/octet-stream".to_string()
        }
    }

    #[cfg(target_arch = "wasm32")]
    pub(crate) fn bytes_to_blob_object_url(mime: &str, bytes: &[u8]) -> Option<String> {
        let safe_mime = sanitize_blob_object_mime(mime);
        let arr = js_sys::Uint8Array::from(bytes);
        let parts = js_sys::Array::new();
        parts.push(&arr.buffer());
        let bag = web_sys::BlobPropertyBag::new();
        bag.set_type(&safe_mime);
        let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag).ok()?;
        web_sys::Url::create_object_url_with_blob(&blob).ok()
    }

    pub(crate) const MAX_API_JSON_RESPONSE_BYTES: usize = 16 * 1024 * 1024;

    pub(crate) const MAX_WEB_WS_QUEUE_ITEMS: usize = 512;
    pub(crate) const MAX_WEB_WS_FRAME_BYTES: usize = 1024 * 1024;
    pub(crate) const MAX_WEB_WS_QUEUE_BYTES: usize = 8 * 1024 * 1024;

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) enum WebWsMsg {
        Connected,
        Disconnected,
        RawText(String),
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) struct WebWsQueueState {
        pub(crate) items: std::collections::VecDeque<WebWsMsg>,
        pub(crate) queued_bytes: usize,
        pub(crate) waker: Option<std::task::Waker>,
        pub(crate) closed: bool,
        pub(crate) overflowed: bool,
    }

    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    impl WebWsQueueState {
        pub(crate) fn new() -> Self {
            Self {
                items: std::collections::VecDeque::new(),
                queued_bytes: 0,
                waker: None,
                closed: false,
                overflowed: false,
            }
        }

        /// Enqueues an inbound browser WebSocket message while strictly capping frame size,
        /// queued frame count, and total buffered bytes (F-debdc58b3b). Returns `false` if
        /// limits were exceeded so the caller can immediately close the socket and reconnect.
        pub(crate) fn push(&mut self, msg: WebWsMsg, close: bool) -> bool {
            match &msg {
                WebWsMsg::RawText(txt) => {
                    if self.closed || self.overflowed {
                        return false;
                    }
                    if txt.len() > MAX_WEB_WS_FRAME_BYTES
                        || self.items.len() >= MAX_WEB_WS_QUEUE_ITEMS
                        || self.queued_bytes.saturating_add(txt.len()) > MAX_WEB_WS_QUEUE_BYTES
                    {
                        self.items.clear();
                        self.queued_bytes = 0;
                        self.overflowed = true;
                        self.closed = true;
                        self.items.push_back(WebWsMsg::Disconnected);
                        if let Some(w) = self.waker.take() {
                            w.wake();
                        }
                        return false;
                    }
                    self.queued_bytes = self.queued_bytes.saturating_add(txt.len());
                    self.items.push_back(msg);
                }
                WebWsMsg::Connected | WebWsMsg::Disconnected => {
                    if close {
                        self.closed = true;
                    }
                    if !(matches!(msg, WebWsMsg::Disconnected)
                        && matches!(self.items.back(), Some(WebWsMsg::Disconnected)))
                    {
                        self.items.push_back(msg);
                    }
                }
            }
            if close {
                self.closed = true;
            }
            if let Some(w) = self.waker.take() {
                w.wake();
            }
            true
        }

        pub(crate) fn pop_front(&mut self) -> Option<WebWsMsg> {
            let item = self.items.pop_front()?;
            if let WebWsMsg::RawText(ref s) = item {
                self.queued_bytes = self.queued_bytes.saturating_sub(s.len());
            }
            Some(item)
        }

        pub(crate) fn pop_front_raw_text(&mut self) -> Option<String> {
            if !matches!(self.items.front(), Some(WebWsMsg::RawText(_))) {
                return None;
            }
            match self.pop_front() {
                Some(WebWsMsg::RawText(s)) => Some(s),
                _ => None,
            }
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn native_json_http_agent() -> &'static ureq::Agent {
        static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
        AGENT.get_or_init(|| {
            ureq::Agent::config_builder()
                .tls_config(
                    ureq::tls::TlsConfig::builder()
                        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                        .build(),
                )
                .proxy(ureq::Proxy::try_from_env())
                .timeout_resolve(Some(Duration::from_secs(10)))
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_send_request(Some(Duration::from_secs(20)))
                .timeout_recv_response(Some(Duration::from_secs(45)))
                .timeout_per_read(Some(Duration::from_secs(30)))
                .http_status_as_error(false)
                .max_redirects(0)
                .max_redirects_will_error(false)
                .build()
                .into()
        })
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn send_json_http_native_bounded(
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body: Option<Vec<u8>>,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>), ApiClientError> {
        use std::io::Read as _;
        let mut builder = ureq::http::Request::builder().method(method).uri(url);
        for (k, v) in headers {
            builder = builder.header(k.as_str(), v.as_str());
        }
        let map_net_err = |msg: String| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: msg,
        };
        let map_ureq_err = |e: ureq::Error| {
            let code = if matches!(e, ureq::Error::Timeout(_)) {
                "timeout"
            } else {
                "network_error"
            };
            ApiClientError {
                status: 0,
                code: code.into(),
                message: e.to_string(),
            }
        };
        let mut resp = match body {
            Some(bytes) => {
                let req = builder.body(bytes).map_err(|e| map_net_err(e.to_string()))?;
                native_json_http_agent()
                    .run(req)
                    .map_err(map_ureq_err)?
            }
            None => {
                // RFC 9110 §8.6: bodyless GET/HEAD/DELETE omit `Content-Length`, while
                // POST/PUT/PATCH emit `Content-Length: 0` so strict CDNs/proxies never return 411.
                let expects_body = method.eq_ignore_ascii_case("POST")
                    || method.eq_ignore_ascii_case("PUT")
                    || method.eq_ignore_ascii_case("PATCH");
                if expects_body {
                    let req = builder
                        .body(b"".as_slice())
                        .map_err(|e| map_net_err(e.to_string()))?;
                    native_json_http_agent()
                        .run(req)
                        .map_err(map_ureq_err)?
                } else {
                    let req = builder.body(()).map_err(|e| map_net_err(e.to_string()))?;
                    native_json_http_agent()
                        .run(req)
                        .map_err(map_ureq_err)?
                }
            }
        };
        let status = resp.status().as_u16();
        if let Some(cl) = resp
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            && cl > max_bytes as u64
        {
            return Err(ApiClientError {
                status: 413,
                code: "response_too_large".into(),
                message: "API response exceeded size limit".into(),
            });
        }
        let mut out = Vec::new();
        let limit = (max_bytes as u64).saturating_add(1);
        resp.body_mut()
            .as_reader()
            .take(limit)
            .read_to_end(&mut out)
            .map_err(|e| {
                let code = if e.kind() == std::io::ErrorKind::TimedOut {
                    "timeout"
                } else {
                    "network_error"
                };
                ApiClientError {
                    status: 0,
                    code: code.into(),
                    message: e.to_string(),
                }
            })?;
        if out.len() > max_bytes {
            return Err(ApiClientError {
                status: 413,
                code: "response_too_large".into(),
                message: "API response exceeded size limit".into(),
            });
        }
        Ok((status, out))
    }

    /// Streams a browser Fetch API response via `ReadableStreamDefaultReader` with strict
    /// pre-buffering byte capping (`Content-Length` pre-check + per-chunk limit + `AbortController`
    /// cancel) so oversized API JSON responses are aborted before exhausting memory (F-3978abf6a4).
    #[cfg(target_arch = "wasm32")]
    pub(crate) async fn send_json_http_wasm_bounded(
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body_bytes: Option<Vec<u8>>,
        max_bytes: usize,
    ) -> Result<(u16, Vec<u8>), ApiClientError> {
        use wasm_bindgen::JsCast as _;
        let net_err = |msg: String| ApiClientError {
            status: 0,
            code: "network_error".into(),
            message: msg,
        };
        let too_large = || ApiClientError {
            status: 413,
            code: "response_too_large".into(),
            message: "API response exceeded size limit".into(),
        };
        let win = web_sys::window().ok_or_else(|| net_err("window unavailable".into()))?;
        let abort_ctrl = web_sys::AbortController::new()
            .map_err(|_| net_err("AbortController unavailable".into()))?;
        let init = web_sys::RequestInit::new();
        init.set_method(method);
        init.set_redirect(web_sys::RequestRedirect::Manual);
        init.set_cache(web_sys::RequestCache::NoStore);
        init.set_signal(Some(&abort_ctrl.signal()));
        let js_headers = web_sys::Headers::new()
            .map_err(|_| net_err("Headers unavailable".into()))?;
        for (k, v) in headers {
            let _ = js_headers.append(k, v);
        }
        init.set_headers(&js_headers);
        if let Some(bytes) = body_bytes {
            let arr = js_sys::Uint8Array::from(bytes.as_slice());
            init.set_body(&arr.into());
        }
        let resp_val = crate::media::await_js_promise(win.fetch_with_str_and_init(url, &init))
            .await
            .map_err(|e| net_err(format!("{e:?}")))?;
        let resp: web_sys::Response = resp_val
            .dyn_into()
            .map_err(|_| net_err("invalid fetch Response".into()))?;
        let status = resp.status();
        if let Ok(Some(cl_raw)) = resp.headers().get("content-length")
            && let Ok(cl) = cl_raw.trim().parse::<u64>()
            && cl > max_bytes as u64
        {
            abort_ctrl.abort();
            return Err(too_large());
        }
        let Some(stream) = resp.body() else {
            return Ok((status, Vec::new()));
        };
        let reader_val = stream.get_reader();
        let reader: web_sys::ReadableStreamDefaultReader = reader_val
            .dyn_into()
            .map_err(|_| net_err("ReadableStreamDefaultReader unavailable".into()))?;
        let mut out = Vec::new();
        loop {
            let next_val = crate::media::await_js_promise(reader.read())
                .await
                .map_err(|e| {
                    abort_ctrl.abort();
                    net_err(format!("{e:?}"))
                })?;
            let done = js_sys::Reflect::get(&next_val, &wasm_bindgen::JsValue::from_str("done"))
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if done {
                break;
            }
            let val = js_sys::Reflect::get(&next_val, &wasm_bindgen::JsValue::from_str("value"))
                .map_err(|_| net_err("stream chunk missing value".into()))?;
            if val.is_undefined() || val.is_null() {
                continue;
            }
            let chunk: js_sys::Uint8Array = val
                .dyn_into()
                .map_err(|_| net_err("stream chunk is not Uint8Array".into()))?;
            let chunk_len = chunk.byte_length() as usize;
            if out.len().saturating_add(chunk_len) > max_bytes {
                let _ = reader.cancel();
                abort_ctrl.abort();
                return Err(too_large());
            }
            let prev = out.len();
            out.resize(prev + chunk_len, 0);
            chunk.copy_to(&mut out[prev..]);
        }
        Ok((status, out))
    }

    pub(crate) fn is_idempotent_transport_retryable(method: &str, path: &str) -> bool {
        method.eq_ignore_ascii_case("GET")
            || method.eq_ignore_ascii_case("HEAD")
            || (method.eq_ignore_ascii_case("POST")
                && (path == "/v1/auth/refresh" || path == "/v1/auth/web-refresh"))
    }

    async fn send_json_http_once(
        url: String,
        method: &str,
        headers: Vec<(String, String)>,
        body_bytes: Option<Vec<u8>>,
    ) -> Result<(u16, Vec<u8>), ApiClientError> {
        #[cfg(all(not(target_arch = "wasm32"), test))]
        let res = if url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:") {
            let method_owned = method.to_string();
            nsh_core::prelude::blocking(move || {
                send_json_http_native_bounded(
                    &url,
                    &method_owned,
                    &headers,
                    body_bytes,
                    MAX_API_JSON_RESPONSE_BYTES,
                )
            })
            .await
            .map_err(|e| ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: format!("{e:?}"),
            })??
        } else {
            let req = nsh_core::platform::HttpRequest {
                method: method.to_string(),
                url,
                headers,
                body: body_bytes.map_or(
                    nsh_core::platform::HttpBody::Empty,
                    nsh_core::platform::HttpBody::Bytes,
                ),
                follow_redirects: false,
                cache: HttpCache::NoStore,
            };
            let r = nsh_core::prelude::fetch(req).await.map_err(|e| ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: format!("{e:?}"),
            })?;
            if r.body.len() > MAX_API_JSON_RESPONSE_BYTES {
                return Err(ApiClientError {
                    status: 413,
                    code: "response_too_large".into(),
                    message: "API response exceeded size limit".into(),
                });
            }
            (r.status(), r.body)
        };
        #[cfg(all(not(target_arch = "wasm32"), not(test)))]
        let res = {
            let method_owned = method.to_string();
            nsh_core::prelude::blocking(move || {
                send_json_http_native_bounded(
                    &url,
                    &method_owned,
                    &headers,
                    body_bytes,
                    MAX_API_JSON_RESPONSE_BYTES,
                )
            })
            .await
            .map_err(|e| ApiClientError {
                status: 0,
                code: "network_error".into(),
                message: format!("{e:?}"),
            })??
        };
        #[cfg(target_arch = "wasm32")]
        let res = send_json_http_wasm_bounded(
            &url,
            method,
            &headers,
            body_bytes,
            MAX_API_JSON_RESPONSE_BYTES,
        )
        .await?;
        Ok(res)
    }

    async fn send_json_http(
        base_url: &str, method: &str, path: &str, token: Option<&str>, extra_headers: &[(&str, &str)], body: Option<&Value>,
    ) -> Result<Vec<u8>, ApiClientError> {
        let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
        if let Some(tok) = token.filter(|t| !t.is_empty()) {
            headers.push(("Authorization".into(), format!("Bearer {tok}")));
        }
        headers.extend(extra_headers.iter().map(|(k, v)| ((*k).to_string(), (*v).to_string())));
        let body_bytes = match body {
            Some(v) => {
                headers.push(("Content-Type".into(), "application/json".into()));
                Some(serde_json::to_vec(v).unwrap_or_default())
            }
            None => None,
        };
        let url = format!("{}{}", base_url.trim_end_matches('/'), path);
        let can_retry = is_idempotent_transport_retryable(method, path);
        let (status, resp_body) = match send_json_http_once(
            url.clone(),
            method,
            headers.clone(),
            body_bytes.clone(),
        )
        .await
        {
            Ok(ok) => ok,
            Err(err)
                if can_retry
                    && err.status == 0
                    && err.code == "network_error"
                    && crate::state::current_os_network().online() =>
            {
                // Transient transport reset (e.g. stale pooled keep-alive socket after sleep
                // or mobile Wi-Fi/cellular handoff): retry once after 250ms on a fresh socket.
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if nsh_core::prelude::try_os().is_some() {
                        timer(Duration::from_millis(250)).await;
                    } else {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                    }
                    if !headers
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("connection"))
                    {
                        headers.push(("Connection".to_string(), "close".to_string()));
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    timer(Duration::from_millis(250)).await;
                }
                send_json_http_once(url, method, headers, body_bytes).await?
            }
            Err(err) => return Err(err),
        };
        if (200..300).contains(&status) { return Ok(resp_body); }
        let parsed = decode_json_bytes_off_engine::<Value>(resp_body).await.unwrap_or_else(|_| json!({}));
        let fallback = match status {
            401 => "unauthorized", 403 => "forbidden", 404 => "not_found", 409 => "conflict", 429 => "rate_limited", _ => "request_failed",
        };
        Err(ApiClientError {
            status,
            code: parsed.get("code").and_then(Value::as_str).unwrap_or(fallback).into(),
            message: parsed.get("message").and_then(Value::as_str).unwrap_or("").into(),
        })
    }
    pub async fn api_request_raw_ref(base_url: &str, method: &str, path: &str, token: Option<&str>, extra_headers: &[(&str, &str)], body: Option<&Value>) -> Result<Value, ApiClientError> {
        let raw = send_json_http(base_url, method, path, token, extra_headers, body).await?;
        Ok(decode_json_bytes_off_engine::<Value>(raw).await.unwrap_or_else(|_| json!({})))
    }
    pub async fn api_request_raw(base_url: &str, method: &str, path: &str, token: Option<&str>, extra_headers: &[(&str, &str)], body: Option<Value>) -> Result<Value, ApiClientError> {
        api_request_raw_ref(base_url, method, path, token, extra_headers, body.as_ref()).await
    }
    pub async fn api_request(base_url: &str, method: &str, path: &str, token: Option<&str>, body: Option<Value>) -> Result<Value, ApiClientError> {
        api_request_raw_ref(base_url, method, path, token, &[], body.as_ref()).await
    }
    pub async fn api_request_typed_with_headers_ref<Resp: DeserializeOwned + Send + 'static>(
        base_url: &str, method: &str, path: &str, token: Option<&str>, extra_headers: &[(&str, &str)], body: Option<&Value>,
    ) -> Result<Resp, ApiClientError> {
        let raw = send_json_http(base_url, method, path, token, extra_headers, body).await?;
        decode_json_bytes_off_engine::<Resp>(raw).await.map_err(|message| ApiClientError { status: 500, code: "protocol_decode_error".into(), message })
    }
    pub async fn api_request_typed_with_headers<Resp: DeserializeOwned + Send + 'static>(
        base_url: &str, method: &str, path: &str, token: Option<&str>, extra_headers: &[(&str, &str)], body: Option<Value>,
    ) -> Result<Resp, ApiClientError> {
        api_request_typed_with_headers_ref(base_url, method, path, token, extra_headers, body.as_ref()).await
    }
    pub async fn api_request_typed<Resp: DeserializeOwned + Send + 'static>(
        base_url: &str, method: &str, path: &str, token: Option<&str>, body: Option<Value>,
    ) -> Result<Resp, ApiClientError> {
        api_request_typed_with_headers_ref(base_url, method, path, token, &[], body.as_ref()).await
    }

    pub fn message_from_dto(dto: &MessageDto, locale: Locale) -> ChatMessageItem { message_from_dto_local(dto, locale, Local::now()) }
    pub fn message_from_dto_at(dto: &MessageDto, locale: Locale, now: DateTime<Utc>) -> ChatMessageItem { message_from_dto_local(dto, locale, now.with_timezone(&Local)) }
    pub fn message_from_dto_local(dto: &MessageDto, locale: Locale, local_now: DateTime<Local>) -> ChatMessageItem {
        let body = dto.body.get("text").and_then(Value::as_str).unwrap_or("").to_string();
        let attachments = dto.body.get("attachments").and_then(Value::as_array).map(|arr| {
            arr.iter().filter_map(|a| Some(AttachmentItem {
                id: Uuid::parse_str(a.get("file_id")?.as_str()?).ok()?,
                name: a.get("name")?.as_str()?.to_string(),
                mime: a.get("mime").and_then(Value::as_str).unwrap_or("application/octet-stream").to_string(),
                size_bytes: a.get("size").and_then(Value::as_u64).unwrap_or(0),
                thumbhash: a.get("thumbhash").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
                width: a.get("width").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0),
                height: a.get("height").and_then(Value::as_u64).and_then(|v| u32::try_from(v).ok()).filter(|&v| v > 0),
            })).collect()
        }).unwrap_or_default();
        let reactions = dto.reactions.iter().map(|r| ReactionItem { emoji: r.emoji.clone(), count: r.count.max(0) as u32, mine: r.mine }).collect();
        let reply_to = dto.body.get("reply_to").and_then(Value::as_object).and_then(|o| Some(MessageQuoteItem {
            message_id: Uuid::parse_str(o.get("message_id")?.as_str()?).ok()?,
            sender_id: o.get("sender_id").and_then(Value::as_str).and_then(|s| Uuid::parse_str(s).ok()).filter(|id| !id.is_nil()),
            sender_name: o.get("sender_name").and_then(Value::as_str).unwrap_or("").into(),
            text: o.get("text").and_then(Value::as_str).unwrap_or("").into(),
            attachment_count: o.get("attachment_count").and_then(Value::as_u64).unwrap_or(0) as u32,
        }));
        let bot_avatar_url = if dto.webhook {
            dto.body
                .get("avatar_file_id")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
                .filter(|id| !id.is_nil())
                .map(|fid| format!("file:{fid}"))
        } else {
            None
        };
        ChatMessageItem {
            seq: dto.seq, parent_id: dto.parent_id, is_webhook: dto.webhook,
            sender_avatar_url: bot_avatar_url, reply_to,
            edited: dto.edited_at.is_some(), edited_at: dto.edited_at, pinned: dto.pinned, saved: dto.saved,
            reply_count: dto.reply_count.max(0) as u32, reactions, attachments,
            ..ChatMessageItem::new_base(
                dto.id, dto.channel_id, (!dto.sender_id.is_nil()).then_some(dto.sender_id),
                dto.sender_name.clone(), body, dto.created_at, format_date_divider_local(locale, dto.created_at, local_now),
            )
        }
    }
    pub fn channel_from_dto(dto: &ChannelDto, current_user_id: Option<Uuid>) -> ChannelItem {
        let kind = if dto.kind == "direct" { "dm" } else { dto.kind.as_str() };
        let is_group_dm = kind == "dm" && (dto.is_group_dm || dto.participants.len() >= 3);
        let mut name = dto.name.clone();
        if kind == "dm" && !dto.participants.is_empty() {
            let has_group_custom_title = is_group_dm && !dto.topic.trim().is_empty();
            if has_group_custom_title {
                name = dto.topic.trim().to_string();
            } else {
                let others: Vec<&str> = dto.participants.iter().filter(|p| current_user_id != Some(p.id)).map(|p| p.display_name.as_str()).collect();
                if !others.is_empty() { name = others.join(", "); }
            }
        }
        let can_manage = kind != "dm" && (dto.can_manage || dto.created_by.is_some_and(|u| Some(u) == current_user_id));
        let last_message_preview = dto.last_message_preview.as_ref().map(|p| ChannelLastMessagePreviewItem {
            seq: p.seq,
            sender_id: p.sender_id,
            sender_name: p.sender_name.clone(),
            text: p.text.clone(),
            attachment_kind: p.attachment_kind.clone(),
            attachment_count: p.attachment_count.max(0) as u32,
        });
        let participants: Vec<ChannelParticipantItem> = dto.participants.iter().map(|p| {
            let (status_emoji, status_text, status_expires_at) = crate::state::parse_member_status_json(p.status.as_ref());
            ChannelParticipantItem {
                id: p.id,
                display_name: p.display_name.clone(),
                online: p.online,
                avatar_url: p.avatar_file_id.map(|fid| format!("file:{fid}")),
                title: p.title.clone(),
                status_emoji,
                status_text,
                status_expires_at,
            }
        }).collect();
        ChannelItem {
            is_default: dto.is_default, can_manage,
            unread_count: dto.unread_count.max(0) as u32, mention_count: dto.unread_mention_count.max(0) as u32,
            pinned_count: dto.pinned_count.max(0) as u32, last_seq: dto.last_seq, last_read_seq: dto.last_read_seq,
            last_message_at: dto.last_message_at,
            last_message_preview,
            participants,
            cleared_before_seq: dto.cleared_before_seq,
            is_group_dm,
            ..ChannelItem::new_basic(dto.id, name, dto.topic.clone(), kind)
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconciled_channel_messages_unchanged(
        existing: &[ChatMessageItem],
        channel_id: Uuid,
        fetched_sorted: &[ChatMessageItem],
        fetched_ids: &HashSet<Uuid>,
        client_ids: &HashSet<Uuid>,
        cleared_floor: i64,
        fetched_min_seq: i64,
        preserve_older_tail: bool,
        recently_deleted: &crate::state::FifoSet<Uuid>,
    ) -> bool {
        let fetched_max_seq = fetched_sorted.iter().map(|m| m.seq).max().unwrap_or(0);
        let mut matched = 0usize;
        for m in existing {
            if recently_deleted.contains(&m.id)
                || m.parent_id.is_some_and(|p| recently_deleted.contains(&p))
                || m.client_key.is_some_and(|ck| recently_deleted.contains(&ck))
            {
                return false;
            }
            if m.channel_id != channel_id {
                if fetched_ids.contains(&m.id) {
                    return false;
                }
                continue;
            }
            if m.parent_id.is_some() {
                if fetched_ids.contains(&m.id) {
                    return false;
                }
                continue;
            }
            if m.pending_outbox {
                if client_ids.contains(&m.id) || fetched_ids.contains(&m.id) {
                    return false;
                }
                continue;
            }
            if preserve_older_tail && m.seq > cleared_floor && m.seq < fetched_min_seq {
                if fetched_ids.contains(&m.id) {
                    return false;
                }
                continue;
            }
            if fetched_max_seq > 0 && m.seq > fetched_max_seq {
                if fetched_ids.contains(&m.id) {
                    return false;
                }
                continue;
            }
            let Some(expected) = fetched_sorted.get(matched) else {
                return false;
            };
            if m != expected {
                return false;
            }
            matched += 1;
        }
        matched == fetched_sorted.len()
    }
    fn sort_channel_messages(msgs: &mut [ChatMessageItem]) {
        msgs.sort_by_key(|m| (m.channel_id, if m.pending_outbox { i64::MAX } else { m.seq }, m.created_at));
    }
    fn preserve_client_keys(
        existing: &[ChatMessageItem],
        incoming: &mut [ChatMessageItem],
        dto_clients: &HashMap<Uuid, Uuid>,
    ) {
        let mut by_id: HashMap<Uuid, &ChatMessageItem> = HashMap::with_capacity(existing.len() * 2);
        for m in existing {
            by_id.insert(m.id, m);
            let sk = m.stable_key();
            if sk != m.id {
                by_id.insert(sk, m);
            }
        }
        if by_id.is_empty() {
            return;
        }
        for m in incoming {
            let prev = by_id.get(&m.id).copied().or_else(|| {
                dto_clients
                    .get(&m.id)
                    .filter(|cid| !cid.is_nil())
                    .and_then(|cid| by_id.get(cid).copied())
            });
            if let Some(p) = prev {
                if p.client_key.is_some() || p.pending_outbox {
                    m.client_key = Some(p.stable_key());
                }
                m.saved = p.saved || m.saved;
                if m.reply_to.is_none() {
                    m.reply_to = p.reply_to.clone();
                }
                if m.sender_title.is_none() {
                    m.sender_title = p.sender_title.clone();
                }
                if m.sender_avatar_url.is_none() {
                    m.sender_avatar_url = p.sender_avatar_url.clone();
                }
                for rx in &mut m.reactions {
                    if let Some(pr) = p.reactions.iter().find(|pr| pr.emoji == rx.emoji) {
                        rx.mine = rx.mine || pr.mine;
                    }
                }
            }
        }
    }
    pub(crate) fn prefetch_attachments_media(store: ClientStore, atts: &[AttachmentItem]) {
        for att in atts {
            if let Some(ref th) = att.thumbhash { decode_thumbhash_async(store, att.id, th.clone()); }
            if crate::attachments::is_raster_image_attachment(&att.name, &att.mime) {
                resolve_file_media_url(store, att.id, "thumbnail", &att.mime);
            } else if crate::attachments::is_video_attachment(&att.name, &att.mime) {
                resolve_file_media_url(
                    store,
                    att.id,
                    "thumbnail",
                    crate::attachments::effective_video_mime(&att.name, &att.mime),
                );
            }
        }
    }
    pub(crate) fn prefetch_messages_media(store: ClientStore, msgs: &[ChatMessageItem]) {
        for m in msgs {
            if let Some(fid) = crate::state::parse_avatar_file_id(m.sender_avatar_url.as_deref()) {
                resolve_avatar_media_url(store, fid);
            }
            prefetch_attachments_media(store, &m.attachments);
        }
    }
    pub(crate) fn prefetch_members_avatars(store: ClientStore, members: &[MemberItem]) {
        for m in members.iter().take(256) {
            if let Some(fid) = crate::state::parse_avatar_file_id(m.avatar_url.as_deref()) {
                resolve_avatar_media_url(store, fid);
            }
        }
    }
    pub(crate) fn prefetch_channels_avatars(store: ClientStore, channels: &[ChannelItem]) {
        for ch in channels.iter().take(128) {
            for p in ch.participants.iter().take(8) {
                if let Some(fid) = crate::state::parse_avatar_file_id(p.avatar_url.as_deref()) {
                    resolve_avatar_media_url(store, fid);
                }
            }
        }
    }
    pub(crate) fn replay_pending_live_media_resolutions(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let pending: Vec<(Uuid, MediaVariant, String, bool)> = store
            .pending_live_media_resolutions
            .with(|m| {
                m.drain()
                    .map(|((fid, var), (mime, is_av))| (fid, var, mime, is_av))
                    .collect()
            });
        for (fid, var, mime, is_avatar) in pending {
            resolve_media_url_inner(store, fid, var, &mime, is_avatar, is_avatar);
        }
    }
    pub(crate) async fn map_messages_off_engine(dtos: Vec<MessageDto>, locale: Locale, sort_by_seq: bool) -> (Vec<MessageDto>, Vec<ChatMessageItem>) {
        if dtos.is_empty() { return (dtos, Vec::new()); }
        #[cfg(not(target_arch = "wasm32"))]
        {
            nsh_core::prelude::blocking(move || {
                let local_now = Local::now();
                let mut items: Vec<_> = dtos.iter().map(|m| message_from_dto_local(m, locale, local_now)).collect();
                if sort_by_seq { items.sort_by_key(|m| (m.seq, m.created_at)); }
                (dtos, items)
            }).await.unwrap_or_default()
        }
        #[cfg(target_arch = "wasm32")]
        {
            let local_now = Local::now();
            let mut items = Vec::with_capacity(dtos.len());
            let perf = (dtos.len() > 20).then(|| web_sys::window().and_then(|w| w.performance())).flatten();
            let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
            for (i, m) in dtos.iter().enumerate() {
                items.push(message_from_dto_local(m, locale, local_now));
                if i % 16 == 15 && let Some(ref p) = perf && p.now() - t0 >= 3.5 {
                    nsh_core::prelude::next_frame().await;
                    t0 = p.now();
                }
            }
            if sort_by_seq { items.sort_by_key(|m| (m.seq, m.created_at)); }
            (dtos, items)
        }
    }

    pub fn decode_thumbhash_async(store: ClientStore, file_id: Uuid, thumbhash: String) {
        if store.thumbhash_srcs.contains_key_untracked(&file_id)
            || store.thumbhash_negative_cache.with(|c| c.contains(&file_id))
            || !store.thumbhash_inflight.with(|s| s.insert(file_id))
        {
            return;
        }
        let (sgen, wgen, cgen) = (
            current_session_generation(),
            store.workspace_generation.with(|g| *g),
            store.current_cache_generation(),
        );
        store.thumbhash_queue.with(|q| q.push_back((file_id, thumbhash, sgen, wgen, cgen)));
        let claim = move || store.thumbhash_drain_scheduled.with(|flag| (!*flag).then(|| *flag = true).is_some());
        if !claim() { return; }
        spawn_app(async move {
            loop {
                if current_session_generation() != sgen
                    || store.workspace_generation.with(|g| *g != wgen)
                    || store.current_cache_generation() != cgen
                {
                    break;
                }
                let jobs: Vec<_> = store.thumbhash_queue.with(|q| { let n = q.len().min(32); q.drain(..n).collect() });
                if jobs.is_empty() {
                    if current_session_generation() == sgen
                        && store.workspace_generation.with(|g| *g == wgen)
                    {
                        store.thumbhash_drain_scheduled.replace(false);
                        if store.thumbhash_queue.with(|q| q.is_empty()) || !claim() { break; }
                        continue;
                    }
                    break;
                }
                let live: Vec<_> = jobs
                    .into_iter()
                    .filter(|(_, _, s, w, c)| *s == sgen && *w == wgen && *c == cgen)
                    .map(|(id, th, _, _, _)| (id, th))
                    .collect();
                if live.is_empty() { continue; }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let decoded = nsh_core::prelude::blocking(move || {
                        live.into_iter().map(|(fid, th)| (fid, crate::media::thumbhash_to_image_src(&th))).collect::<Vec<_>>()
                    }).await.unwrap_or_default();
                    if current_session_generation() == sgen
                        && store.workspace_generation.with(|g| *g == wgen)
                        && store.current_cache_generation() == cgen
                    {
                        let mut ok = Vec::with_capacity(decoded.len());
                        for (fid, res) in decoded {
                            // Skip files purged (channel revoked) while decoding (L5).
                            if !store.thumbhash_inflight.with(|s| s.remove(&fid)) { continue; }
                            match res { Some(src) => ok.push((fid, src)), None => { store.thumbhash_negative_cache.with(|c| c.insert(fid)); } }
                        }
                        store.insert_thumbhash_batch(ok);
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let perf = web_sys::window().and_then(|w| w.performance());
                    let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
                    let mut ok = Vec::new();
                    for (fid, th) in live {
                        if current_session_generation() != sgen
                            || store.workspace_generation.with(|g| *g != wgen)
                            || store.current_cache_generation() != cgen
                        {
                            break;
                        }
                        // Skip files purged (channel revoked) while queued/decoding (L5).
                        if !store.thumbhash_inflight.with(|s| s.remove(&fid)) { continue; }
                        match crate::media::thumbhash_to_image_src(&th) {
                            Some(src) => ok.push((fid, src)),
                            None => { store.thumbhash_negative_cache.with(|c| c.insert(fid)); }
                        }
                        if let Some(ref p) = perf && p.now() - t0 >= 3.5 {
                            store.insert_thumbhash_batch(std::mem::take(&mut ok));
                            nsh_core::prelude::next_frame().await;
                            t0 = p.now();
                        }
                    }
                    if !ok.is_empty()
                        && current_session_generation() == sgen
                        && store.workspace_generation.with(|g| *g == wgen)
                        && store.current_cache_generation() == cgen
                    {
                        store.insert_thumbhash_batch(ok);
                    }
                }
            }
        });
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    enum MediaFetchOutcome {
        Loaded,
        Cancelled,
        TransientFailure,
        PermanentFailure,
    }

    pub fn resolve_avatar_media_url(store: ClientStore, file_id: Uuid) {
        resolve_media_url_inner(store, file_id, MediaVariant::Thumbnail, "image/png", false, true);
    }
    pub fn resolve_avatar_media_url_priority(store: ClientStore, file_id: Uuid, high_priority: bool) {
        resolve_media_url_inner(
            store,
            file_id,
            MediaVariant::Thumbnail,
            "image/png",
            high_priority,
            true,
        );
    }
    pub fn resolve_file_media_url(store: ClientStore, file_id: Uuid, variant: &str, mime: &str) {
        resolve_file_media_url_priority(store, file_id, variant, mime, false);
    }
    pub fn resolve_file_media_url_priority(store: ClientStore, file_id: Uuid, variant: &str, mime: &str, high_priority: bool) {
        let variant_enum = MediaVariant::from_str_lossy(variant);
        resolve_media_url_inner(store, file_id, variant_enum, mime, high_priority, false);
    }
    fn resolve_media_url_inner(
        store: ClientStore,
        file_id: Uuid,
        variant_enum: MediaVariant,
        mime: &str,
        high_priority: bool,
        is_avatar: bool,
    ) {
        let can_try_local_or_live = store.is_live_connected_untracked()
            || (store.live_mode.get_untracked()
                && store.current_user_id.get_untracked().is_some()
                && store.auth_stage.get_untracked() == AuthStage::Authenticated);
        if !can_try_local_or_live {
            if store.live_mode.get_untracked() {
                let key = (file_id, variant_enum);
                store.pending_live_media_resolutions.with(|m| {
                    if m.len() < crate::state::MAX_MEDIA_FETCH_QUEUE {
                        m.insert(key, (mime.to_string(), is_avatar));
                    }
                });
            }
            return;
        }
        let key = (file_id, variant_enum);
        let mime_low = mime.trim().to_ascii_lowercase();
        let is_av_mime = mime_low.starts_with("video/") || mime_low.starts_with("audio/");
        let now = Utc::now();
        // Evict expired presigned `http(s)://` URLs without synchronous disk I/O on the Engine
        // thread; deleted local `file://` entries are evicted on cache prune, load error, or
        // explicit high-priority background verification.
        #[cfg(not(target_arch = "wasm32"))]
        let mut verify_file_url_bg: Option<(MediaVariant, String)> = None;
        let check_keys: &[(Uuid, MediaVariant)] = if is_av_mime && variant_enum == MediaVariant::Thumbnail {
            &[key]
        } else {
            &[key, (file_id, MediaVariant::Original)]
        };
        for &check_key in check_keys {
            let expired_direct = store
                .direct_url_expiries
                .with(|m| m.get(&check_key).is_some_and(|exp| *exp <= now));
            if expired_direct {
                store.evict_resolved_file_url(check_key.0, Some(check_key.1));
                continue;
            }
            #[cfg(not(target_arch = "wasm32"))]
            if high_priority
                && verify_file_url_bg.is_none()
                && let Some(existing) = store.resolved_file_urls.get_untracked(&check_key)
                && existing.starts_with("file://")
            {
                verify_file_url_bg = Some((check_key.1, existing.to_string()));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((check_var, url_to_check)) = verify_file_url_bg {
            let sgen = current_session_generation();
            let mime_bg = mime.to_string();
            spawn_app(async move {
                let exists = nsh_core::prelude::blocking(move || {
                    crate::live_api_ext::file_url_exists_on_disk(&url_to_check)
                })
                .await
                .unwrap_or(true);
                if !exists && current_session_generation() == sgen {
                    store.evict_resolved_file_url(file_id, Some(check_var));
                    resolve_media_url_inner(store, file_id, variant_enum, &mime_bg, true, is_avatar);
                }
            });
        }
        if high_priority {
            // Explicit user-driven fetches (lightbox open, retry tap, profile avatar swap)
            // always bypass prior negative backoff.
            store.file_url_negative_cache.with(|c| {
                c.remove(&key);
            });
            if is_av_mime && variant_enum == MediaVariant::Thumbnail {
                store.clear_video_poster_settled(file_id);
            }
            if is_avatar {
                store.avatar_auto_retry_counts.with(|m| {
                    m.remove(&file_id);
                });
            }
        }
        let already_cached = if is_avatar {
            store.resolved_avatar_urls.contains_key_untracked(&file_id)
                || store.resolved_file_urls.contains_key_untracked(&key)
        } else {
            store.resolved_file_urls.contains_key_untracked(&key)
                || (!is_av_mime
                    && variant_enum == MediaVariant::Thumbnail
                    && store
                        .resolved_file_urls
                        .contains_key_untracked(&(file_id, MediaVariant::Original)))
        };
        if already_cached
            || store.file_url_negative_cache.with(|c| c.is_active(&key, now))
            || !store.file_url_inflight.with(|s| s.insert(key))
        {
            return;
        }
        let job = MediaFetchJob {
            file_id, variant: variant_enum, mime: mime.to_string(),
            session_gen: current_session_generation(), workspace_gen: store.workspace_generation.with(|g| *g),
            cache_gen: store.current_cache_generation(), high_priority, is_avatar,
        };
        if !store.media_active_count.with(|cnt| (*cnt < 6).then(|| *cnt += 1).is_some()) {
            let evicted = store.media_queue.with(|q| {
                let dropped = (q.len() >= crate::state::MAX_MEDIA_FETCH_QUEUE)
                    .then(|| q.pop_back().map(|j| (j.file_id, j.variant)))
                    .flatten();
                if high_priority || is_avatar {
                    q.push_front(job);
                } else {
                    q.push_back(job);
                }
                dropped
            });
            if let Some(ek) = evicted { store.file_url_inflight.with(|s| { s.remove(&ek); }); }
            return;
        }
        spawn_media_fetch_worker(store, job);
    }
    pub(crate) fn should_fallback_to_direct_media_url(
        is_av_media: bool,
        last_err_status: u16,
        oversized_raster_head_verified: bool,
    ) -> bool {
        if is_av_media {
            !matches!(last_err_status, 403 | 404 | 410 | 415)
        } else {
            // Defense-in-depth (F-e882f04236): non-AV raster images (both avatars and chat
            // attachments) MUST NEVER fall back to an unvalidated presigned direct URL after
            // sniffing rejects the payload (415) or on arbitrary fetch errors; only genuine
            // oversized (>16 MiB) images whose leading bytes pass raster magic-byte verification
            // may fall back to `direct_url`.
            last_err_status == 413 && oversized_raster_head_verified
        }
    }
    async fn process_media_fetch_job(store: ClientStore, job: MediaFetchJob) -> MediaFetchOutcome {
        let key = (job.file_id, job.variant);
        let valid = || {
            current_session_generation() == job.session_gen
                && store.workspace_generation.with(|g| *g == job.workspace_gen)
                && store.current_cache_generation() == job.cache_gen
                // Per-file cancellation: `purge_channel_data` drops the key from the
                // inflight set when the file's channel is revoked (L5).
                && store.file_url_inflight.with(|s| s.contains(&key))
        };
        if !valid() { return MediaFetchOutcome::Cancelled; }
        let store_resolved = |u: SharedString, accounted: usize| {
            if job.is_avatar {
                store.insert_resolved_avatar_url_with_bytes(job.file_id, u, accounted);
            } else {
                store.insert_resolved_file_url_with_bytes(job.file_id, job.variant, u, accounted);
            }
        };
        let mime_low = job.mime.trim().to_ascii_lowercase();
        let is_av_mime = mime_low.starts_with("video/") || mime_low.starts_with("audio/");
        let is_video_thumb = job.variant == MediaVariant::Thumbnail && mime_low.starts_with("video/");
        let is_av_media = is_av_mime && job.variant == MediaVariant::Original;
        let owner_uid = store.current_user_id.get_untracked();
        let base_url = store.api_base_url.get_untracked();
        let norm_origin = crate::state::normalize_api_origin(&base_url);

        // Stage 1: Content-addressed persistent local cache lookup keyed by `(file_id, variant)`
        // (independent of rotating S3/R2/COS presigned URL signatures). Works offline and during
        // verified local boot before `/v1/me` completes.
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(uid) = owner_uid
            && !norm_origin.is_empty()
        {
            let engine_data_dir = crate::live_api_ext::capture_engine_data_dir();
            if is_av_media {
                let orig_c = norm_origin.clone();
                let mime_c = job.mime.clone();
                let fid = job.file_id;
                if let Ok(Some(file_url)) = nsh_core::prelude::blocking(move || {
                    crate::live_api_ext::lookup_av_media_cache_file_with_root(
                        engine_data_dir.as_deref(),
                        uid,
                        &orig_c,
                        fid,
                        &mime_c,
                    )
                })
                .await
                {
                    if valid() {
                        let accounted = file_url.len();
                        store_resolved(SharedString::from(file_url), accounted);
                        return MediaFetchOutcome::Loaded;
                    }
                    return MediaFetchOutcome::Cancelled;
                }
            } else {
                let cache_key =
                    crate::live_api_ext::file_img_cache_key(job.file_id, job.variant.as_str());
                let orig_c = norm_origin.clone();
                let mime_c = job.mime.clone();
                let probe_dims = is_video_thumb;
                if let Ok(Some((data_uri, byte_len, dims_opt))) = nsh_core::prelude::blocking(move || {
                    crate::live_api_ext::read_img_media_cache_with_root(
                        engine_data_dir.as_deref(),
                        uid,
                        &orig_c,
                        &cache_key,
                        &mime_c,
                        probe_dims,
                    )
                })
                .await
                {
                    if valid() {
                        if let Some((w, h)) = dims_opt
                            && w > 0
                            && h > 0
                        {
                            store.insert_media_dimensions(job.file_id, w, h);
                        }
                        let accounted = data_uri.len().max(byte_len);
                        store_resolved(SharedString::from(data_uri), accounted);
                        return MediaFetchOutcome::Loaded;
                    }
                    return MediaFetchOutcome::Cancelled;
                }
            }
        }

        #[cfg(target_arch = "wasm32")]
        if let Some(uid) = owner_uid
            && !norm_origin.is_empty()
        {
            let cache_key =
                crate::live_api_ext::file_img_cache_key(job.file_id, job.variant.as_str());
            if let Some((bytes, cached_mime)) =
                crate::live_api_ext::web_media_cache_read(uid, &norm_origin, &cache_key).await
            {
                if !valid() {
                    return MediaFetchOutcome::Cancelled;
                }
                // F-e882f04236: On Stage 1 wasm cache reads:
                // - For AV media (`video/*` / `audio/*`), verify non-empty bytes and safe AV MIME
                //   (never HTML/SVG/JS) so cached audio/video playback continues working offline.
                // - For all non-AV raster images (avatars, chat images, and video poster thumbs),
                //   strictly sniff safe raster magic bytes and use the sniffed MIME directly.
                let safe_eff_mime = if is_av_media {
                    if bytes.is_empty() {
                        None
                    } else {
                        let sniffed = crate::media::detect_mime_from_magic_bytes(&bytes)
                            .map(str::to_string)
                            .or(cached_mime);
                        sniffed.filter(|m| {
                            let low = m.to_ascii_lowercase();
                            low.starts_with("video/") || low.starts_with("audio/")
                        })
                    }
                } else {
                    oarchat_ui::detect_safe_raster_image_mime(&bytes).map(str::to_string)
                };
                if let Some(eff_mime) = safe_eff_mime {
                    if is_video_thumb
                        && let Some((w, h)) = crate::media::probe_image_dimensions(&bytes)
                        && w > 0
                        && h > 0
                    {
                        store.insert_media_dimensions(job.file_id, w as u32, h as u32);
                    }
                    let byte_len = bytes.len();
                    let uri = match bytes_to_blob_object_url(&eff_mime, &bytes) {
                        Some(blob) => Some(blob),
                        None => Some(
                            crate::media::bytes_to_data_uri_budgeted_wasm(&eff_mime, &bytes).await,
                        ),
                    };
                    if valid()
                        && let Some(u) = uri
                    {
                        let accounted = u.len().max(byte_len);
                        store_resolved(SharedString::from(u), accounted);
                        return MediaFetchOutcome::Loaded;
                    } else if let Some(ref stale) = uri {
                        crate::state::revoke_blob_url_if_needed(stale);
                        return MediaFetchOutcome::Cancelled;
                    }
                }
                // Corrupt/empty/unverified cached entry: fall through to Stage 2 validated fetch.
            }
        }

        // Stage 2: Network fetch strictly requires verified live session.
        if !store.is_live_connected_untracked() {
            if valid() {
                store.pending_live_media_resolutions.with(|m| {
                    if m.len() < crate::state::MAX_MEDIA_FETCH_QUEUE {
                        m.insert(key, (job.mime.clone(), job.is_avatar));
                    }
                });
            }
            return MediaFetchOutcome::Cancelled;
        }
        let path = format!("/v1/files/{}/download-url?variant={}", job.file_id, job.variant.as_str());
        let resp = match authed_request_typed::<FileDownloadUrlResponse>(store, "GET", &path, None).await {
            Ok(r) if valid() => r,
            Ok(_) => return MediaFetchOutcome::Cancelled,
            Err(err) => {
                if !valid() {
                    return MediaFetchOutcome::Cancelled;
                }
                return if matches!(err.status, 403 | 404 | 410) {
                    MediaFetchOutcome::PermanentFailure
                } else {
                    MediaFetchOutcome::TransientFailure
                };
            }
        };
        let base = store.api_base_url.get_untracked();
        let direct_opt = resp
            .direct_url
            .map(|d| d.trim().to_string())
            .filter(|d| is_allowed_external_url(d, &base));
        let direct_exp = resp
            .expires_at
            .map(|e| e - chrono::Duration::seconds(60))
            .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(25));
        // On native targets, stream audio/video attachments (both presigned S3 direct URLs
        // and local backend fallback URLs) directly to the bounded owner-scoped persistent
        // disk `av-cache` in 64 KiB chunks so playback survives restarts and app updates.
        #[cfg(not(target_arch = "wasm32"))]
        if is_av_media {
            let fb_url = resolve_backend_url(&base, resp.fallback_url);
            if let Some((u, evicted_av_ids)) =
                crate::live_api_ext::stream_av_media_to_cache_file(
                    store,
                    job.file_id,
                    direct_opt.clone(),
                    fb_url,
                    job.mime,
                    job.session_gen,
                )
                .await
            {
                if !evicted_av_ids.is_empty() {
                    store.resolved_file_urls.retain_with(
                        |(fid, _), _| !evicted_av_ids.contains(fid),
                        |old| crate::state::revoke_blob_url_if_needed(old.as_str()),
                    );
                }
                if valid() {
                    let accounted = u.len();
                    store_resolved(SharedString::from(u), accounted);
                    return MediaFetchOutcome::Loaded;
                }
                return MediaFetchOutcome::Cancelled;
            }
            if let Some(direct) = direct_opt
                && valid()
            {
                let len = direct.len();
                store.direct_url_expiries.with(|m| {
                    m.insert(key, direct_exp);
                });
                store_resolved(SharedString::from(direct), len);
                return MediaFetchOutcome::Loaded;
            }
            return if valid() {
                MediaFetchOutcome::TransientFailure
            } else {
                MediaFetchOutcome::Cancelled
            };
        }
        let fetch_cap = if is_av_media {
            64 * 1024 * 1024
        } else {
            16 * 1024 * 1024
        };
        let accept_fetched_bytes = |b: &[u8]| -> Result<(), u16> {
            if b.is_empty() || b.len() > fetch_cap {
                return Err(if b.len() > fetch_cap { 413 } else { 0 });
            }
            if is_video_thumb && oarchat_ui::detect_safe_raster_image_mime(b).is_none() {
                // Reject raw video passthrough from older servers so Stage 3 native/web
                // poster extraction can generate a real raster cover instead.
                return Err(415);
            }
            if job.is_avatar {
                let Some(mime) = oarchat_ui::detect_safe_raster_image_mime(b) else {
                    return Err(415);
                };
                let est_uri_len = 13 + mime.len() + b.len().div_ceil(3) * 4;
                if est_uri_len > oarchat_ui::MAX_AVATAR_DATA_URI_LEN {
                    // Signal 413 so oversized avatars (3-16 MiB) immediately fall back to
                    // `direct_url` instead of wasting 3 transient retry rounds.
                    return Err(413);
                }
            } else if !is_av_media {
                // Defense-in-depth (F-e882f04236): non-AV previews routed through the raster
                // image/lightbox pipeline must carry verified raster image magic bytes so
                // spoofed SVG/HTML payloads can never reach the image decoder or data URI.
                let is_verified_raster = crate::media::detect_mime_from_magic_bytes(b)
                    .is_some_and(|m| m.starts_with("image/") && m != "image/svg+xml");
                if !is_verified_raster {
                    return Err(415);
                }
            }
            Ok(())
        };
        let fallback_url = resolve_backend_url(&base, resp.fallback_url);
        let mut fetched_bytes: Option<Vec<u8>> = None;
        let mut last_err_status: u16 = 0;
        if let Some(ref direct) = direct_opt {
            match fetch_authed_bytes_bounded_with_status(
                &base,
                direct.clone(),
                None,
                HttpCache::Default,
                fetch_cap,
                false,
            )
            .await
            {
                Ok(b) => match accept_fetched_bytes(&b) {
                    Ok(()) => fetched_bytes = Some(b),
                    Err(st) => last_err_status = st,
                },
                Err(st) => last_err_status = st,
            }
        }
        if fetched_bytes.is_none()
            && valid()
            && last_err_status != 415
            && !(job.is_avatar && last_err_status == 413)
        {
            match fetch_authed_bytes_bounded_with_refresh(
                store,
                &base,
                fallback_url.clone(),
                HttpCache::Default,
                fetch_cap,
            )
            .await
            {
                Ok(b) => match accept_fetched_bytes(&b) {
                    Ok(()) => fetched_bytes = Some(b),
                    Err(st) => last_err_status = st,
                },
                Err(st) => last_err_status = st,
            }
        }
        // If thumbnail generation/fetch failed with a non-permission, non-sniffing error,
        // automatically fall back to the original file endpoint for raster images & avatars
        // (NEVER for videos).
        if fetched_bytes.is_none()
            && valid()
            && job.variant == MediaVariant::Thumbnail
            && !is_av_mime
            && !matches!(last_err_status, 403 | 404 | 410 | 413 | 415)
        {
            let orig_url = resolve_backend_url(&base, format!("/v1/files/{}", job.file_id));
            match fetch_authed_bytes_bounded_with_refresh(
                store,
                &base,
                orig_url,
                HttpCache::Default,
                fetch_cap,
            )
            .await
            {
                Ok(b) => match accept_fetched_bytes(&b) {
                    Ok(()) => fetched_bytes = Some(b),
                    Err(st) => last_err_status = st,
                },
                Err(st) => last_err_status = st,
            }
        }
        // Stage 3: Legacy / pre-existing videos without a server-side `-thumb` object extract a
        // crisp poster frame on demand via local `av-cache` or native HTTP Range requests
        // (fetching only the container header + opening keyframe, never the full video), cache
        // it persistently in local `img-cache`, and silently backfill to the server when the
        // current user is the video's uploader.
        if is_video_thumb
            && fetched_bytes.is_none()
            && valid()
            && !matches!(last_err_status, 403 | 410)
        {
            let mut extracted: Option<crate::media::VideoPosterResult> = None;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some(uid) = owner_uid
                && !norm_origin.is_empty()
            {
                let engine_data_dir = crate::live_api_ext::capture_engine_data_dir();
                let orig_c = norm_origin.clone();
                let mime_c = job.mime.clone();
                let fid = job.file_id;
                if let Ok(Some(cached_path)) = nsh_core::prelude::blocking(move || {
                    crate::live_api_ext::lookup_av_media_cache_path_with_root(
                        engine_data_dir.as_deref(),
                        uid,
                        &orig_c,
                        fid,
                        &mime_c,
                    )
                })
                .await
                {
                    extracted = crate::media::extract_video_poster_from_path_async(
                        cached_path,
                        crate::media::RETINA_PREVIEW_MAX_DIM,
                    )
                    .await;
                }
            }
            if extracted.is_none() && valid() {
                let orig_path = format!("/v1/files/{}/download-url?variant=original", job.file_id);
                if let Ok(orig_resp) =
                    authed_request_typed::<FileDownloadUrlResponse>(store, "GET", &orig_path, None)
                        .await
                    && valid()
                {
                    let orig_direct = orig_resp
                        .direct_url
                        .map(|d| d.trim().to_string())
                        .filter(|d| is_allowed_external_url(d, &base));
                    if let Some(ref du) = orig_direct {
                        extracted = crate::media::extract_video_poster_from_url_async(
                            du.clone(),
                            None,
                            crate::media::RETINA_PREVIEW_MAX_DIM,
                        )
                        .await;
                    }
                    #[cfg(not(target_arch = "wasm32"))]
                    if extracted.is_none() && valid() {
                        let fb = resolve_backend_url(&base, orig_resp.fallback_url);
                        let tok = store.access_token.get_untracked();
                        if !fb.is_empty()
                            && tok.is_some()
                            && crate::live_api_ext::is_same_api_origin(&base, &fb)
                        {
                            // Security (H6/H8/S6-1): Never pass Bearer JWT to `ffmpeg`,
                            // `AVURLAsset`, or `MediaMetadataRetriever` (which may follow
                            // redirects or log headers). Fetch a bounded prefix in-process
                            // (same-origin, `follow_redirects: false`) and decode locally.
                            const MAX_VIDEO_PREFIX_BYTES: usize = 4 * 1024 * 1024;
                            if let Ok(prefix_bytes) = fetch_authed_bytes_prefix_with_refresh(
                                store,
                                &base,
                                fb,
                                HttpCache::Default,
                                MAX_VIDEO_PREFIX_BYTES,
                            )
                            .await
                                && !prefix_bytes.is_empty()
                                && valid()
                            {
                                let ext = crate::media::extension_for_mime(&job.mime)
                                    .unwrap_or("mp4");
                                extracted = crate::media::extract_video_poster_from_bytes_async(
                                    std::sync::Arc::new(prefix_bytes),
                                    format!("poster.{ext}"),
                                    job.mime.clone(),
                                    crate::media::RETINA_PREVIEW_MAX_DIM,
                                )
                                .await;
                            }
                        }
                    }
                }
            }
            if let Some(poster) = extracted
                && valid()
            {
                if poster.width > 0 && poster.height > 0 {
                    store.insert_media_dimensions(job.file_id, poster.width, poster.height);
                }
                if store.is_file_uploaded_by_current_user_untracked(job.file_id) {
                    let backfill_bytes = poster.bytes.clone();
                    let backfill_mime = poster.mime;
                    let backfill_fid = job.file_id;
                    let backfill_sgen = job.session_gen;
                    spawn_app(async move {
                        if current_session_generation() == backfill_sgen {
                            let _ = crate::live_api_ext::upload_video_thumbnail_to_server(
                                store,
                                backfill_fid,
                                backfill_bytes,
                                backfill_mime,
                            )
                            .await;
                        }
                    });
                }
                fetched_bytes = Some(poster.bytes);
            }
        }
        if let Some(bytes) = fetched_bytes
            && valid()
        {
                if is_video_thumb
                    && let Some((w, h)) = crate::media::probe_image_dimensions(&bytes)
                    && w > 0
                    && h > 0
                {
                    store.insert_media_dimensions(job.file_id, w as u32, h as u32);
                }
                let byte_len = bytes.len();
                let eff_mime = crate::media::detect_mime_from_magic_bytes(&bytes)
                    .map(str::to_string)
                    .unwrap_or_else(|| {
                        if job.variant == MediaVariant::Thumbnail {
                            "image/webp".into()
                        } else {
                            job.mime
                        }
                    });
                let eff_is_av = is_av_media
                    || eff_mime.to_ascii_lowercase().starts_with("video/")
                    || eff_mime.to_ascii_lowercase().starts_with("audio/");
                #[cfg(not(target_arch = "wasm32"))]
                let (uri, evicted_av_ids) = if eff_is_av {
                    // Native AVPlayer (iOS/macOS) and MediaPlayer/ExoPlayer (Android) cannot
                    // play `data:video/*;base64,...` URIs; persist to a bounded user-private
                    // disk cache and serve a percent-encoded `file://` URL instead.
                    let fid = job.file_id;
                    let mime_for_ext = eff_mime.clone();
                    let engine_data_dir = crate::live_api_ext::capture_engine_data_dir();
                    let orig_c = norm_origin.clone();
                    match owner_uid {
                        Some(uid) if !orig_c.is_empty() => {
                            match nsh_core::prelude::blocking(move || {
                                crate::live_api_ext::write_av_media_cache_file_with_root(
                                    engine_data_dir.as_deref(),
                                    uid,
                                    &orig_c,
                                    fid,
                                    &mime_for_ext,
                                    &bytes,
                                )
                            })
                            .await
                            .ok()
                            .flatten()
                            {
                                Some((u, ev)) => (Some(u), ev),
                                None => (None, Vec::new()),
                            }
                        }
                        _ => (None, Vec::new()),
                    }
                } else {
                    let cache_key = crate::live_api_ext::file_img_cache_key(
                        job.file_id,
                        job.variant.as_str(),
                    );
                    let engine_data_dir = crate::live_api_ext::capture_engine_data_dir();
                    let orig_c = norm_origin.clone();
                    (
                        nsh_core::prelude::blocking(move || {
                            if let Some(uid) = owner_uid
                                && !orig_c.is_empty()
                            {
                                let _ = crate::live_api_ext::write_img_media_cache_with_root(
                                    engine_data_dir.as_deref(),
                                    uid,
                                    &orig_c,
                                    &cache_key,
                                    &bytes,
                                );
                            }
                            crate::media::bytes_to_data_uri(&eff_mime, &bytes)
                        })
                        .await
                        .ok(),
                        Vec::new(),
                    )
                };
                #[cfg(target_arch = "wasm32")]
                let (uri, evicted_av_ids): (Option<String>, Vec<Uuid>) = if valid() {
                    let _ = eff_is_av;
                    if let Some(uid) = owner_uid
                        && !norm_origin.is_empty()
                    {
                        let cache_key = crate::live_api_ext::file_img_cache_key(
                            job.file_id,
                            job.variant.as_str(),
                        );
                        crate::live_api_ext::web_media_cache_write(
                            uid,
                            &norm_origin,
                            &cache_key,
                            &eff_mime,
                            &bytes,
                        )
                        .await;
                    }
                    let u = match bytes_to_blob_object_url(&eff_mime, &bytes) {
                        Some(blob) => Some(blob),
                        None => Some(
                            crate::media::bytes_to_data_uri_budgeted_wasm(&eff_mime, &bytes).await,
                        ),
                    };
                    (u, Vec::new())
                } else {
                    (None, Vec::new())
                };
                if !evicted_av_ids.is_empty() {
                    store.resolved_file_urls.retain_with(
                        |(fid, _), _| !evicted_av_ids.contains(fid),
                        |old| crate::state::revoke_blob_url_if_needed(old.as_str()),
                    );
                }
                if valid() && let Some(u) = uri {
                    // Only disk-backed `file://` URLs use string length for RAM cache accounting;
                    // in-memory `blob:` and `data:` URLs MUST account for the full media bytes.
                    let accounted = if u.starts_with("file://") {
                        u.len()
                    } else {
                        u.len().max(byte_len)
                    };
                    store_resolved(SharedString::from(u), accounted);
                    return MediaFetchOutcome::Loaded;
                } else if let Some(ref stale) = uri {
                    crate::state::revoke_blob_url_if_needed(stale);
                    return MediaFetchOutcome::Cancelled;
                }
        } else if let Some(direct) = direct_opt
            && valid()
            && !is_video_thumb
            && (is_av_media || last_err_status == 413)
        {
            // Defense-in-depth (F-e882f04236): For oversized (>16 MiB) non-AV images, sniff the
            // leading 4 KiB header before handing `direct_url` to the renderer so oversized spoofed
            // SVG/HTML payloads cannot bypass byte sniffing via 413 fallback either.
            let oversized_raster_head_verified = if !is_av_media {
                let head_opt = match fetch_authed_bytes_bounded_with_status(
                    &base,
                    direct.clone(),
                    None,
                    HttpCache::Default,
                    4096,
                    true,
                )
                .await
                {
                    Ok(h) if !h.is_empty() => Some(h),
                    _ => fetch_authed_bytes_prefix_with_refresh(
                        store,
                        &base,
                        fallback_url.clone(),
                        HttpCache::Default,
                        4096,
                    )
                    .await
                    .ok()
                    .filter(|h| !h.is_empty()),
                };
                match head_opt {
                    Some(head) => {
                        let ok = if job.is_avatar {
                            oarchat_ui::detect_safe_raster_image_mime(&head).is_some()
                        } else {
                            crate::media::detect_mime_from_magic_bytes(&head)
                                .is_some_and(|m| m.starts_with("image/") && m != "image/svg+xml")
                        };
                        if !ok {
                            last_err_status = 415;
                        }
                        ok
                    }
                    None => false,
                }
            } else {
                false
            };
            if valid()
                && should_fallback_to_direct_media_url(
                    is_av_media,
                    last_err_status,
                    oversized_raster_head_verified,
                )
            {
                // Verified oversized original (>16 MiB raster image or Web video) falls back to direct URL.
                let len = direct.len();
                store.direct_url_expiries.with(|m| {
                    m.insert(key, direct_exp);
                });
                store_resolved(SharedString::from(direct), len);
                return MediaFetchOutcome::Loaded;
            }
        }
        if !valid() {
            MediaFetchOutcome::Cancelled
        } else if matches!(last_err_status, 403 | 404 | 410 | 413 | 415) {
            MediaFetchOutcome::PermanentFailure
        } else {
            MediaFetchOutcome::TransientFailure
        }
    }
    fn spawn_media_fetch_worker(store: ClientStore, initial_job: MediaFetchJob) {
        let (worker_sgen, worker_wgen, worker_cgen) = (initial_job.session_gen, initial_job.workspace_gen, initial_job.cache_gen);
        spawn_app(async move {
            let mut current = Some(initial_job);
            while let Some(job) = current {
                let key = (job.file_id, job.variant);
                let is_avatar = job.is_avatar;
                let is_video_thumb = job.variant == MediaVariant::Thumbnail
                    && job.mime.trim().to_ascii_lowercase().starts_with("video/");
                let file_id = job.file_id;
                let res = process_media_fetch_job(store, job).await;
                match res {
                    MediaFetchOutcome::TransientFailure => {
                        if is_video_thumb {
                            store.mark_video_poster_settled(file_id);
                        }
                        store
                            .file_url_negative_cache
                            .with(|c| c.insert_ttl(key, 8, Utc::now()));
                        if is_avatar {
                            let should_schedule = store.avatar_auto_retry_counts.with(|counts| {
                                let entry = counts.entry(file_id).or_insert(0);
                                if *entry < 3 {
                                    *entry += 1;
                                    true
                                } else {
                                    false
                                }
                            });
                            if should_schedule
                                && store.avatar_retry_timer_armed.with(|armed| {
                                    if *armed {
                                        false
                                    } else {
                                        *armed = true;
                                        true
                                    }
                                })
                            {
                                spawn_app(async move {
                                    timer(Duration::from_secs(9)).await;
                                    if current_session_generation() != worker_sgen
                                        || store.workspace_generation.with(|g| *g != worker_wgen)
                                        || store.current_cache_generation() != worker_cgen
                                    {
                                        return;
                                    }
                                    store.avatar_retry_timer_armed.replace(false);
                                    if store.is_live_connected_untracked() {
                                        store.bump_media_retry_epoch();
                                    }
                                });
                            }
                        }
                    }
                    MediaFetchOutcome::PermanentFailure => {
                        if is_video_thumb {
                            store.mark_video_poster_settled(file_id);
                        }
                        store
                            .file_url_negative_cache
                            .with(|c| c.insert_ttl(key, 120, Utc::now()));
                    }
                    MediaFetchOutcome::Loaded => {
                        if is_video_thumb {
                            store.clear_video_poster_settled(file_id);
                        }
                        if is_avatar {
                            store.avatar_auto_retry_counts.with(|m| {
                                m.remove(&file_id);
                            });
                        }
                    }
                    MediaFetchOutcome::Cancelled => {}
                }
                // Always release the key (also on `Cancelled`), so a cancelled or stale job
                // can never leave it stuck in the inflight set.
                store.file_url_inflight.with(|s| { s.remove(&key); });
                if current_session_generation() != worker_sgen
                    || store.workspace_generation.with(|g| *g != worker_wgen)
                    || store.current_cache_generation() != worker_cgen
                {
                    break;
                }
                current = store.media_queue.with(|q| q.pop_front());
            }
            if current_session_generation() == worker_sgen
                && store.workspace_generation.with(|g| *g == worker_wgen)
            {
                store.media_active_count.with(|cnt| *cnt = cnt.saturating_sub(1));
            }
        });
    }

    #[cfg(target_arch = "wasm32")]
    pub fn establish_web_session_cookie(store: ClientStore, refresh_token: String) {
        let (base_url, sgen) = (store.api_base_url.get(), current_session_generation());
        let req = WebSessionCookieRequest { refresh_token, attempt_id: Some(Uuid::new_v4().to_string()) };
        spawn_app(async move {
            if let Ok(refreshed) = api_request_typed_with_headers::<WebRefreshResponse>(
                &base_url, "POST", "/v1/auth/web-session", None, &[("X-OarChat-Web", "1")], to_val(&req),
            ).await && current_session_generation() == sgen {
                store.access_token.set(Some(refreshed.token));
            }
        });
    }
    pub fn start_register_code_countdown(store: ClientStore, seconds: u32) {
        let next_gen = store.auth_register_cooldown_gen.get_untracked().wrapping_add(1);
        store.auth_register_cooldown_gen.set(next_gen);
        store.auth_register_cooldown_secs.set(seconds);
        if seconds == 0 { return; }
        spawn_app(async move {
            let mut rem = seconds;
            while rem > 0 {
                timer(Duration::from_secs(1)).await;
                if store.auth_register_cooldown_gen.get_untracked() != next_gen { return; }
                rem -= 1;
                store.auth_register_cooldown_secs.set(rem);
            }
        });
    }
    pub(crate) fn is_valid_lookup_email(raw: &str) -> bool {
        let a = raw.trim();
        if a.is_empty() || a.len() > 254 || a.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return false;
        }
        let Some((local, domain)) = a.split_once('@') else {
            return false;
        };
        !local.is_empty() && local.len() <= 64 && !domain.is_empty() && !domain.contains('@')
    }
    pub(crate) fn is_valid_strict_email(raw: &str) -> bool {
        if !is_valid_lookup_email(raw) {
            return false;
        }
        let Some((_, domain)) = raw.trim().split_once('@') else {
            return false;
        };
        domain.contains('.') && !domain.split('.').any(str::is_empty)
    }
    pub fn send_register_email_code(store: ClientStore, email: String) {
        if store.auth_register_sending_code.get() || store.auth_loading.get() { return; }
        let trimmed = email.trim().to_string();
        if !is_valid_strict_email(&trimmed) {
            crate::auth::set_auth_error_banner(store, store.tr("nshAuthNeedValidEmail"), false);
            return;
        }
        if !store.live_mode.get() {
            batch(|| {
                store.auth_email.set(trimmed);
                store.auth_register_code.set(String::new());
                store.auth_status_banner.set(None);
                store.auth_status_banner_is_error.set(false);
                store.auth_status_banner_go_signin.set(false);
                store.auth_register_step.set(2);
            });
            start_register_code_countdown(store, 60);
            return store.toast_info("nshAuthRegCodeOfflineHint");
        }
        let (sgen, base_url, inv) = (
            current_session_generation(),
            store.api_base_url.get(),
            store.join_invite_code_input.get(),
        );
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let invite_code = (!inv.trim().is_empty()).then(|| inv.trim().to_string());
        batch(|| {
            store.auth_register_sending_code.set(true);
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
        });
        let dto = RegisterCodeSendRequest { email: trimmed, invite_code };
        spawn_app(async move {
            let res = api_request_typed::<RegisterCodeSendResponse>(&base_url, "POST", "/v1/auth/register/code", None, to_val(&dto)).await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                return;
            }
            match res {
                Ok(resp) => {
                    batch(|| {
                        store.auth_register_sending_code.set(false);
                        store.auth_email.set(resp.email.clone());
                        store.auth_register_code.set(String::new());
                        store.auth_status_banner.set(None);
                        store.auth_status_banner_is_error.set(false);
                        store.auth_status_banner_go_signin.set(false);
                        store.auth_register_step.set(2);
                    });
                    start_register_code_countdown(store, u32::try_from(resp.cooldown_seconds.clamp(1, 300)).unwrap_or(60));
                    store.show_toast(store.tr_args("nshAuthRegCodeSentToast", &[("email", &resp.email)]), OpsToastTone::Success);
                }
                Err(err) => {
                    let is_taken = err.code == "email_taken";
                    let msg = err.localized(store.locale.get());
                    batch(|| {
                        store.auth_register_sending_code.set(false);
                        store.auth_status_banner.set(Some(msg));
                        store.auth_status_banner_is_error.set(true);
                        store.auth_status_banner_go_signin.set(is_taken);
                    });
                }
            }
        });
    }
    pub fn submit_live_auth(
        store: ClientStore, is_register: bool, email: String, password: String,
        display_name: String, verification_code: Option<String>,
    ) {
        if store.auth_loading.get()
            || store.auth_stage.get_untracked() == AuthStage::Authenticated
        {
            return;
        }
        let (sgen, base_url, inv) = (
            current_session_generation(),
            store.api_base_url.get(),
            store.join_invite_code_input.get(),
        );
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let invite_code = (!inv.trim().is_empty()).then(|| inv.trim().to_string());
        let platform = current_platform_tag().to_string();
        let device_name = Some(format!("OarChat Pure Rust ({platform})"));
        batch(|| {
            store.auth_loading.set(true);
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
        });
        spawn_app(async move {
            let (path, payload) = if is_register {
                let name = display_name.trim();
                let dto = RegisterRequest {
                    email: email.trim().to_string(), password,
                    display_name: if name.is_empty() { "OarChat Member".into() } else { name.into() },
                    verification_code: verification_code.map(|c| c.trim().to_string()).filter(|c| !c.is_empty()),
                    invite_code, device_name, platform: Some(platform),
                };
                ("/v1/auth/register", to_val(&dto))
            } else {
                let dto = LoginRequest { email: email.trim().to_string(), password, invite_code, device_name, platform: Some(platform) };
                ("/v1/auth/login", to_val(&dto))
            };
            let res = api_request_typed::<AuthResponse>(&base_url, "POST", path, None, payload).await;
            if current_session_generation() != sgen
                || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    != expected_origin
                || store.auth_stage.get_untracked() == AuthStage::Authenticated
            {
                return;
            }
            match res {
                Ok(auth) => {
                    batch(|| {
                        store.auth_register_step.set(1);
                        store.auth_register_code.set(String::new());
                        store.auth_password.set(String::new());
                        store.auth_password_confirm.set(String::new());
                        store.auth_status_banner.set(None);
                        store.auth_status_banner_is_error.set(false);
                        store.auth_status_banner_go_signin.set(false);
                    });
                    start_register_code_countdown(store, 0);
                    store.apply_auth_response(auth);
                    store.auth_loading.set(false);
                    hydrate_active_workspace(store);
                    start_live_websocket(store);
                }
                Err(err) => {
                    let is_taken = is_register && err.code == "email_taken";
                    let msg = err.localized(store.locale.get());
                    batch(|| {
                        store.auth_loading.set(false);
                        store.auth_status_banner.set(Some(msg));
                        store.auth_status_banner_is_error.set(true);
                        store.auth_status_banner_go_signin.set(is_taken);
                    });
                }
            }
        });
    }
    pub fn submit_demo_sandbox_login(store: ClientStore) {
        if store.auth_loading.get_untracked()
            || store.auth_stage.get_untracked() == AuthStage::Authenticated
        {
            return;
        }
        if !store.live_mode.get_untracked() {
            batch(|| {
                store.auth_loading.set(false);
                store.auth_register_sending_code.set(false);
                store.magic_link_busy.set(false);
                store.auth_stage.set(AuthStage::Authenticated);
            });
            store.show_toast(store.tr("nshAuthEnteredDemo"), OpsToastTone::Success);
            return;
        }
        let sgen = current_session_generation();
        let base_url = store.api_base_url.get_untracked();
        let expected_origin = crate::state::normalize_api_origin(&base_url);
        let platform = current_platform_tag().to_string();
        let device_name = Some(format!("OarChat Pure Rust ({platform})"));
        batch(|| {
            store.auth_loading.set(true);
            store.auth_status_banner.set(None);
            store.auth_status_banner_is_error.set(false);
            store.auth_status_banner_go_signin.set(false);
        });
        spawn_app(async move {
            let dto = oarchat_protocol::models::DemoLoginRequest {
                device_name,
                platform: Some(platform),
            };
            let res = api_request_typed::<AuthResponse>(
                &base_url,
                "POST",
                "/v1/auth/demo",
                None,
                to_val(&dto),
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
                    store.apply_auth_response(auth);
                    store.auth_loading.set(false);
                    hydrate_active_workspace(store);
                    start_live_websocket(store);
                }
                Err(err) => {
                    let msg = err.localized(store.locale.get());
                    batch(|| {
                        store.auth_loading.set(false);
                        store.auth_status_banner.set(Some(msg));
                        store.auth_status_banner_is_error.set(true);
                        store.auth_status_banner_go_signin.set(false);
                    });
                }
            }
        });
    }
    const fn current_platform_tag() -> &'static str {
        #[cfg(target_os = "macos")] return "macos";
        #[cfg(target_os = "windows")] return "windows";
        #[cfg(target_os = "linux")] return "linux";
        #[cfg(target_os = "ios")] return "ios";
        #[cfg(target_os = "android")] return "android";
        #[cfg(target_arch = "wasm32")] return "web";
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub enum RestoreStepPlan {
        AlreadyVerified,
        InFlightSkipped,
        VerifyMeWithExistingToken { sgen: u64, expected_origin: String },
        FullCredentialRestore { sgen: u64, expected_origin: String },
    }
    pub fn begin_session_restore_step(store: ClientStore) -> RestoreStepPlan {
        if !store.live_mode.get_untracked()
            || (store.session_identity_verified.get_untracked()
                && store.access_token.with_untracked(Option::is_some))
        {
            return RestoreStepPlan::AlreadyVerified;
        }
        let cur_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        let mut sgen = current_session_generation();
        let in_flight = store
            .session_restore_inflight
            .with(|(g, active)| *g == sgen && *active);
        if in_flight {
            return RestoreStepPlan::InFlightSkipped;
        }
        let token_origin_mismatch = store.access_token.with_untracked(Option::is_some)
            && store.session_token_origin.with(|o| {
                o.as_deref()
                    .is_some_and(|tok_o| !tok_o.is_empty() && tok_o != cur_origin)
            });
        if token_origin_mismatch {
            sgen = store.wipe_for_account_or_origin_switch();
            store.access_token.set(None);
            store.refresh_token.set(None);
            store.session_token_origin.replace(None);
        }
        store.session_restore_inflight.replace((sgen, true));
        store.session_restoring.set(true);
        store.session_restore_backoff_pending.set(false);
        if store.access_token.with_untracked(Option::is_some) {
            RestoreStepPlan::VerifyMeWithExistingToken {
                sgen,
                expected_origin: cur_origin,
            }
        } else {
            RestoreStepPlan::FullCredentialRestore {
                sgen,
                expected_origin: cur_origin,
            }
        }
    }
    pub fn finish_session_restore_flight(store: ClientStore, sgen: u64) {
        let cleared = store.session_restore_inflight.with(|slot| {
            if slot.0 == sgen {
                slot.1 = false;
                true
            } else {
                false
            }
        });
        if cleared {
            store.session_restoring.set(false);
        }
    }
    pub(crate) const MAX_RESTORING_SPLASH_RETRIES: u32 = 2;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum SessionRestoreRetryPlan {
        Ignored,
        ScheduleBackoff {
            delay_secs: u64,
            show_restoring_actions: bool,
        },
        FallbackToSignInPreservingData,
    }
    /// Decides whether a temporary restore error should schedule a backoff retry
    /// or exit `AuthStage::Restoring` non-destructively into `AuthStage::SignIn`.
    /// Verified local-cache sessions (`AuthStage::Authenticated`) keep bounded-interval
    /// background retries, whereas the user-data-free `AuthStage::Restoring` splash
    /// retries only `MAX_RESTORING_SPLASH_RETRIES` times (and surfaces manual Retry /
    /// Sign-in controls immediately after the first failure) before falling back to
    /// `SignIn` without clearing credentials, drafts, outbox, or snapshots.
    pub(crate) fn plan_session_restore_retry(
        store: ClientStore,
        sgen: u64,
        expected_origin: &str,
    ) -> SessionRestoreRetryPlan {
        const BACKOFF_SECS: [u64; 5] = [2, 4, 8, 15, 30];
        if current_session_generation() != sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
            || !store.needs_session_restore_untracked()
        {
            return SessionRestoreRetryPlan::Ignored;
        }
        // On mobile (notably iOS 15+ App Pre-warming right after an update or reboot while
        // the device is still locked), do not burn through the splash retry budget or fall
        // back to SignIn while the app is not active in the foreground; foreground resume
        // immediately retries `restore_saved_session_if_any`.
        if nsh_core::prelude::lifecycle() != nsh_core::platform::Lifecycle::Active {
            return SessionRestoreRetryPlan::Ignored;
        }
        // When the OS explicitly reports no network route (`NetworkKind::None`) or iOS
        // wireless data restriction, pause bounded splash retries so we do NOT kick the
        // user to SignIn after 6s offline; the reactive `network()` observer retries at
        // once as soon as connectivity returns.
        if !store.os_network_online() || store.os_cellular_restricted() {
            if store.auth_stage.get_untracked() == AuthStage::Restoring {
                store.session_restore_retry_actions_visible.set(true);
            }
            return SessionRestoreRetryPlan::Ignored;
        }
        let attempt = store.session_restore_retry_attempt.with(|n| {
            let cur = *n;
            *n = cur.saturating_add(1);
            cur
        });
        if store.auth_stage.get_untracked() == AuthStage::Restoring {
            if attempt >= MAX_RESTORING_SPLASH_RETRIES {
                let _ = store.exit_restoring_to_sign_in_preserving_local_data();
                return SessionRestoreRetryPlan::FallbackToSignInPreservingData;
            }
            store.session_restore_retry_actions_visible.set(true);
            let delay_secs = BACKOFF_SECS[(attempt as usize).min(BACKOFF_SECS.len() - 1)];
            return SessionRestoreRetryPlan::ScheduleBackoff {
                delay_secs,
                show_restoring_actions: true,
            };
        }
        store
            .ws_consecutive_failures
            .update(|n| *n = n.saturating_add(1));
        let delay_secs = BACKOFF_SECS[(attempt as usize).min(BACKOFF_SECS.len() - 1)];
        SessionRestoreRetryPlan::ScheduleBackoff {
            delay_secs,
            show_restoring_actions: false,
        }
    }
    fn schedule_session_restore_retry(store: ClientStore, sgen: u64, expected_origin: String) {
        match plan_session_restore_retry(store, sgen, &expected_origin) {
            SessionRestoreRetryPlan::Ignored => {
                store.session_restore_backoff_pending.set(false);
            }
            SessionRestoreRetryPlan::FallbackToSignInPreservingData => {
                store.session_restore_backoff_pending.set(false);
                crate::live_api_ext::fetch_auth_providers(store);
            }
            SessionRestoreRetryPlan::ScheduleBackoff { delay_secs, .. } => {
                if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                    store.session_restore_backoff_pending.set(true);
                }
                spawn_app(async move {
                    nsh_core::prelude::timer(std::time::Duration::from_secs(delay_secs)).await;
                    if current_session_generation() == sgen
                        && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                            == expected_origin
                        && store.needs_session_restore_untracked()
                    {
                        restore_saved_session_if_any(store);
                    } else if current_session_generation() == sgen {
                        store.session_restore_backoff_pending.set(false);
                    }
                });
            }
        }
    }
    /// Manually retries session restoration from the `AuthStage::Restoring` splash,
    /// cancelling any pending backoff timer first and resetting the retry counter.
    pub fn retry_session_restore_from_restoring(store: ClientStore) {
        if store.auth_stage.get_untracked() != AuthStage::Restoring {
            return;
        }
        let in_flight = store.session_restore_inflight.with(|(g, active)| {
            *g == current_session_generation() && *active
        });
        if in_flight {
            return;
        }
        let next_gen = crate::local_cache::bump_session_generation();
        store.session_generation.set(next_gen);
        store.session_restore_inflight.replace((next_gen, false));
        store.session_restoring.set(false);
        store.session_restore_backoff_pending.set(false);
        store.ws_consecutive_failures.set(0);
        store.session_restore_retry_attempt.replace(0);
        restore_saved_session_if_any(store);
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn reconcile_native_loaded_credentials(
        store: ClientStore,
        sgen: u64,
        creds_user_id: Option<Uuid>,
        creds_api_base_url: &str,
    ) -> (u64, bool) {
        let actual_base = creds_api_base_url.trim().trim_end_matches('/');
        let saved_origin = crate::state::normalize_api_origin(actual_base);
        let prev_uid = store.current_user_id.get_untracked();
        let boot_origin = store.boot_snapshot_origin.with(|o| o.clone());
        let disk_snap = crate::state::load_boot_snapshot();

        let effective_base = if !actual_base.is_empty() {
            actual_base.to_string()
        } else {
            store
                .api_base_url
                .get_untracked()
                .trim()
                .trim_end_matches('/')
                .to_string()
        };
        let effective_origin = crate::state::normalize_api_origin(&effective_base);

        let disk_matches_creds = creds_user_id.is_some()
            && !effective_origin.is_empty()
            && disk_snap.as_ref().is_some_and(|snap| {
                Some(snap.user_id) == creds_user_id
                    && crate::state::normalize_api_origin(&snap.api_base_url) == effective_origin
            });
        let disk_mismatches_creds = disk_snap.as_ref().is_some_and(|snap| {
            (creds_user_id.is_some() && Some(snap.user_id) != creds_user_id)
                || (!effective_origin.is_empty()
                    && crate::state::normalize_api_origin(&snap.api_base_url) != effective_origin)
        });
        let cur_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        let cur_origin_differs =
            !effective_origin.is_empty() && !cur_origin.is_empty() && cur_origin != effective_origin;
        let has_pending_cross_origin_auth = (cur_origin_differs
            && (store.has_active_unauthenticated_auth_flow()
                || crate::live_api_ext::has_persisted_auth_pkce()))
            || (!effective_origin.is_empty()
                && crate::live_api_ext::has_persisted_auth_pkce_for_other_origin(
                    &effective_origin,
                ));

        let mem_origin_mismatch = !saved_origin.is_empty()
            && boot_origin
                .as_deref()
                .is_some_and(|b| !b.is_empty() && b != saved_origin);
        let mem_user_mismatch =
            creds_user_id.is_some() && prev_uid.is_some() && creds_user_id != prev_uid;

        if mem_origin_mismatch
            || mem_user_mismatch
            || disk_mismatches_creds
            || has_pending_cross_origin_auth
        {
            let was_in_flight = store
                .session_restore_inflight
                .with(|(g, active)| *g == sgen && *active);
            let next_sgen = store.wipe_for_account_or_origin_switch();
            if was_in_flight {
                store.session_restore_inflight.replace((next_sgen, true));
            }
            store.auth_stage.set(AuthStage::Restoring);
            if !effective_base.is_empty() {
                store.api_base_url.set(effective_base);
            }
            if let Some(uid) = creds_user_id {
                store.current_user_id.set(Some(uid));
                store.hydrate_emoji_memory_for_user(Some(uid));
                crate::local_cache::bind_cache_owner_for_origin(uid, &effective_origin);
            }
            return (next_sgen, false);
        }

        if !actual_base.is_empty() && store.api_base_url.get_untracked() != actual_base {
            // Even when cold-start disk snapshot matches the saved origin, clear all
            // in-memory/persisted unauthenticated auth secrets & PKCE verifiers before
            // changing `api_base_url` (X-37bd533505).
            if cur_origin_differs {
                store.clear_sensitive_auth_inputs();
            }
            store.api_base_url.set(actual_base.to_string());
        }

        if let Some(uid) = creds_user_id {
            if store.current_user_id.get_untracked() != Some(uid) {
                store.current_user_id.set(Some(uid));
            }
            store.hydrate_emoji_memory_for_user(Some(uid));
            crate::local_cache::bind_cache_owner_for_origin(uid, &effective_origin);
            if disk_matches_creds
                && store.apply_verified_local_boot_snapshot(uid, &effective_base)
            {
                let ws_id = store.active_workspace_id.get_untracked();
                let ch_id = store.active_channel_id.get_untracked();
                if let Some(av_fid) = crate::state::parse_avatar_file_id(
                    store.current_user_avatar_url.get_untracked().as_deref(),
                ) {
                    resolve_avatar_media_url(store, av_fid);
                }
                if !ws_id.is_nil() {
                    crate::local_cache::hydrate_cached_user_preferences(store);
                    crate::local_cache::hydrate_cached_workspace_members(store, ws_id);
                    crate::local_cache::hydrate_cached_workspace_rail_snapshots(store, ws_id);
                }
                let boot_chs = store.channels.get_untracked();
                if !boot_chs.is_empty() {
                    prefetch_channels_avatars(store, &boot_chs);
                }
                if !boot_chs.is_empty() && !ch_id.is_nil() {
                    crate::local_cache::hydrate_cached_channel_messages(store, ch_id);
                    crate::local_cache::load_local_draft(store, ch_id);
                } else if !ws_id.is_nil() {
                    crate::local_cache::hydrate_cached_workspace_channels(store, ws_id);
                }
                crate::local_cache::hydrate_cached_link_previews(store);
                return (sgen, true);
            }
        }
        (sgen, false)
    }
    pub fn apply_restored_me_envelope_for_origin(
        store: ClientStore,
        sgen: u64,
        expected_origin: &str,
        req_seq: u64,
        me_resp: MeEnvelopeResponse,
    ) -> Option<(u64, bool, bool)> {
        let expected = crate::state::normalize_api_origin(expected_origin);
        let cur_origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        if current_session_generation() != sgen || expected.is_empty() || cur_origin != expected {
            return None;
        }
        if store.session_token_origin.with(|o| {
            o.as_deref()
                .is_some_and(|tok_o| !tok_o.is_empty() && tok_o != expected)
        }) {
            return None;
        }
        let prev_uid = store.current_user_id.get_untracked();
        let boot_origin = store.boot_snapshot_origin.with(|o| o.clone());
        let disk_mismatch = crate::state::load_boot_snapshot().is_some_and(|snap| {
            snap.user_id != me_resp.user.id
                || (!cur_origin.is_empty()
                    && crate::state::normalize_api_origin(&snap.api_base_url) != cur_origin)
        });
        let account_mismatch = prev_uid.is_some() && prev_uid != Some(me_resp.user.id);
        let origin_mismatch = boot_origin
            .as_deref()
            .is_some_and(|b| !b.is_empty() && !cur_origin.is_empty() && b != cur_origin);
        let switched = account_mismatch || origin_mismatch || disk_mismatch;
        let (next_sgen, effective_req_seq) = if switched {
            (
                store.wipe_for_account_or_origin_switch(),
                crate::local_cache::next_cache_op_seq(),
            )
        } else {
            (sgen, req_seq)
        };
        store.boot_restored_optimistically.replace(false);
        store.boot_snapshot_origin.replace(None);
        store.session_restore_retry_attempt.replace(0);
        store.session_restore_retry_actions_visible.set(false);
        store.session_restore_backoff_pending.set(false);
        store.ws_consecutive_failures.set(0);
        store
            .session_token_origin
            .replace((!cur_origin.is_empty()).then_some(cur_origin.clone()));
        store.deep_link_pinned_origin.replace(None);
        store.session_identity_verified.set(true);
        crate::local_cache::bind_cache_owner_for_origin(me_resp.user.id, &cur_origin);
        store.apply_user_dto(&me_resp.user);
        if let Some(ref limits) = me_resp.messaging_limits {
            store.apply_messaging_limits(limits);
        }
        // Flush any DM export consent change toggled while restoring before `/v1/me` verified
        // identity so revocations are never silently dropped (F-9dca0be362).
        if !switched {
            crate::live_api_ext::flush_pending_dm_consent(store);
        }
        if (prev_uid.is_none() || switched)
            && let Some(rt) = store.refresh_token.get_untracked().filter(|s| !s.is_empty())
        {
            crate::local_cache::save_credentials_async(oarchat_core::StoredCredentials {
                refresh_token: rt,
                api_base_url: store.api_base_url.get_untracked(),
                user_id: Some(me_resp.user.id),
            });
        }
        let apply_ws = store.workspaces_list_sync_seq.with(|v| *v <= effective_req_seq);
        let list: Vec<WorkspaceItem> = store.workspaces.with_untracked(|existing| {
            me_resp
                .workspaces
                .into_iter()
                .filter(|w| {
                    store
                        .workspace_revoke_seq
                        .with(|m| m.get(&w.id).copied().unwrap_or(0) <= effective_req_seq)
                })
                .map(|w| match existing.iter().find(|p| p.id == w.id) {
                    Some(prev) => WorkspaceItem {
                        id: w.id,
                        name: w.name,
                        slug: w.slug,
                        role: prev.role.clone(),
                        plan: prev.plan.clone(),
                        member_count: prev.member_count,
                    },
                    None => WorkspaceItem::new_member(w.id, w.name, w.slug),
                })
                .collect()
        });
        batch(|| {
            if apply_ws {
                store.mark_workspaces_list_sync(effective_req_seq);
                let prev_ws = store.active_workspace_id.get_untracked();
                let matching_snap = (!switched && prev_ws.is_nil())
                    .then(crate::state::load_boot_snapshot)
                    .flatten()
                    .filter(|snap| {
                        snap.user_id == me_resp.user.id
                            && !cur_origin.is_empty()
                            && crate::state::normalize_api_origin(&snap.api_base_url) == cur_origin
                    });
                if let Some(ref snap) = matching_snap
                    && store.last_active_channels.with(|m| m.is_empty())
                    && !snap.active_channel_ids.is_empty()
                {
                    store.last_active_channels.replace(snap.active_channel_ids.clone());
                }
                let remembered_ws = matching_snap
                    .as_ref()
                    .map(|s| s.active_workspace_id)
                    .filter(|id| !id.is_nil());
                let next_ws = (!prev_ws.is_nil() && list.iter().any(|w| w.id == prev_ws))
                    .then(|| list.iter().find(|w| w.id == prev_ws).cloned())
                    .flatten()
                    .or_else(|| {
                        remembered_ws
                            .and_then(|rid| list.iter().find(|w| w.id == rid).cloned())
                    })
                    .or_else(|| list.first().cloned());
                match next_ws {
                    Some(ws) => {
                        if ws.id != prev_ws {
                            store.clear_active_workspace_view_state();
                            let restored_ch = matching_snap
                                .as_ref()
                                .and_then(|s| s.active_channel_ids.get(&ws.id).copied())
                                .unwrap_or_default();
                            store.active_channel_id.set(restored_ch);
                            store.active_workspace_id.set(ws.id);
                            // On Web (and same-account native re-auth where local boot snapshot
                            // did not run pre-auth), hydrate the persisted sidebar snapshot
                            // immediately so channels and categories paint on this exact frame
                            // without waiting for `/v1/workspaces/{id}/channels`.
                            if let Some(ws_snap) = crate::state::load_workspace_sidebar_snapshot(
                                me_resp.user.id,
                                ws.id,
                                &store.api_base_url.get_untracked(),
                            ) && store.channels.with_untracked(Vec::is_empty)
                                && !ws_snap.channels.is_empty()
                            {
                                let compact_notify = crate::state::load_workspace_notify_levels(
                                    me_resp.user.id,
                                    ws.id,
                                    &store.api_base_url.get_untracked(),
                                );
                                let chs: Vec<ChannelItem> = ws_snap
                                    .channels
                                    .iter()
                                    .map(|dto| {
                                        let mut item = channel_from_dto(dto, Some(me_resp.user.id));
                                        if let Some(lv) = compact_notify
                                            .as_ref()
                                            .and_then(|m| m.get(&item.id))
                                            .or_else(|| ws_snap.notify_levels.get(&item.id))
                                        {
                                            item.notify_level = lv.clone();
                                        }
                                        item
                                    })
                                    .collect();
                                let picked = (!restored_ch.is_nil()
                                    && chs.iter().any(|c| c.id == restored_ch))
                                    .then_some(restored_ch)
                                    .or_else(|| {
                                        chs.iter()
                                            .find(|c| c.is_default)
                                            .or_else(|| chs.first())
                                            .map(|c| c.id)
                                    })
                                    .unwrap_or_default();
                                if !ws_snap.categories.is_empty()
                                    && store.channel_categories.with_untracked(Vec::is_empty)
                                {
                                    store.apply_channel_categories_local(ws_snap.categories);
                                }
                                store.known_workspace_channels.with(|m| {
                                    m.insert(ws.id, chs.iter().map(|c| c.id).collect());
                                });
                                prefetch_channels_avatars(store, &chs);
                                store.channels.set(chs);
                                if !picked.is_nil() {
                                    store.active_channel_id.set(picked);
                                }
                            }
                        }
                        store.sync_rename_workspace_input_if_idle(ws.name);
                    }
                    None => {
                        if !prev_ws.is_nil() {
                            store.clear_active_workspace_view_state();
                        }
                        store.active_channel_id.set(Uuid::nil());
                        store.active_workspace_id.set(Uuid::nil());
                    }
                }
                if store.workspaces.with_untracked(|cur| *cur != list) {
                    store.workspaces.set(list);
                }
            }
            crate::state::clear_boot_signed_out();
            store.auth_loading.set(false);
            store.auth_register_sending_code.set(false);
            store.magic_link_busy.set(false);
            if store.auth_stage.get_untracked() != AuthStage::Authenticated {
                store.auth_stage.set(AuthStage::Authenticated);
            }
        });
        store.clear_media_negative_cache();
        replay_pending_live_media_resolutions(store);
        store.bump_media_retry_epoch();
        crate::notebook_api::flush_pending_offline_saves(store);
        if apply_ws {
            let guest_ws_ids: Vec<Uuid> = store.workspaces.with_untracked(|ws| {
                ws.iter()
                    .filter(|w| w.role == "guest")
                    .map(|w| w.id)
                    .collect()
            });
            for guest_ws_id in guest_ws_ids {
                store.scrub_restricted_cards_for_guest_downgrade(guest_ws_id);
            }
        }
        store.persist_boot_snapshot();
        Some((next_sgen, apply_ws, switched))
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn apply_restored_me_envelope(
        store: ClientStore,
        sgen: u64,
        req_seq: u64,
        me_resp: MeEnvelopeResponse,
    ) -> (u64, bool, bool) {
        let cur_base = store.api_base_url.get_untracked();
        apply_restored_me_envelope_for_origin(store, sgen, &cur_base, req_seq, me_resp)
            .expect("apply_restored_me_envelope test helper expects matching sgen and origin")
    }
    #[cfg(not(target_arch = "wasm32"))]
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum NativeCredLoadDecision {
        Proceed(oarchat_core::StoredCredentials),
        RetryTemporaryError,
        SignInPreservingLocalData,
        MissingCredentials { clear_stale_session: bool },
        Ignored,
    }
    /// Classifies the outcome of reading native Keychain credentials during
    /// startup restore. Strictly separates:
    /// - temporary read/blocking errors (`Err(())`) -> preserve local data and retry (bounded),
    /// - unavailable/non-persistent native storage (`!store_persistent` + `Ok(None)`, e.g. Linux
    ///   without DBUS/secret-tool) -> enter `SignIn` without wiping local data/snapshots,
    /// - definitively missing credentials from a persistent store (`store_persistent && Ok(None)`)
    ///   -> clean up stale snapshots/session as before.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn classify_native_credential_load_result(
        store: ClientStore,
        sgen: u64,
        expected_origin: &str,
        store_persistent: bool,
        load_res: Result<Option<oarchat_core::StoredCredentials>, ()>,
    ) -> NativeCredLoadDecision {
        if current_session_generation() != sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
            || store.session_identity_verified.get_untracked()
        {
            finish_session_restore_flight(store, sgen);
            return NativeCredLoadDecision::Ignored;
        }
        match load_res {
            Err(()) => {
                finish_session_restore_flight(store, sgen);
                NativeCredLoadDecision::RetryTemporaryError
            }
            Ok(Some(creds)) if !creds.refresh_token.is_empty() => {
                NativeCredLoadDecision::Proceed(creds)
            }
            Ok(_) if !store_persistent => {
                finish_session_restore_flight(store, sgen);
                NativeCredLoadDecision::SignInPreservingLocalData
            }
            Ok(_) => {
                finish_session_restore_flight(store, sgen);
                let has_stale_snap = store.boot_restored_optimistically.with(|b| *b)
                    || crate::state::load_boot_snapshot().is_some();
                NativeCredLoadDecision::MissingCredentials {
                    clear_stale_session: has_stale_snap,
                }
            }
        }
    }
    /// Handles an authoritative 401 refresh failure across boot restore, HTTP 401 retry,
    /// and WS reconnect: when an earlier refresh-token rotation failed to flush to the OS
    /// Keychain (indicated by `has_unsynced_credential_write()`), returns to `SignIn`
    /// while preserving owner-scoped local SQLite drafts & outbox instead of wiping them.
    pub(crate) fn handle_auth_refresh_401(store: ClientStore) {
        if crate::local_cache::has_unsynced_credential_write() {
            let _ = store.reauth_preserving_local_data();
        } else {
            store.clear_persisted_session();
            store.auth_stage.set(AuthStage::SignIn);
        }
    }
    /// Handles an unauthenticated boot-restore fallback (e.g. cold-start `POST /v1/auth/web-refresh`
    /// returning `401` or empty native keychain) without clobbering an active cold-start deep-link
    /// auth flow (magic link, password reset, email verification, invite, SSO/OAuth callback).
    pub fn handle_boot_restore_unauthenticated_401(store: ClientStore, clear_session: bool) {
        if store.auth_stage.get_untracked() == AuthStage::Authenticated {
            return;
        }
        if clear_session {
            if store.has_active_unauthenticated_auth_flow() {
                store.clear_persisted_session_preserving_auth_flow();
            } else {
                store.clear_persisted_session();
            }
        } else {
            crate::state::mark_boot_signed_out();
        }
        store.auth_stage.set(store.resolve_unauthenticated_auth_stage());
        crate::live_api_ext::fetch_auth_providers(store);
    }
    pub fn restore_saved_session_if_any(store: ClientStore) {
        nsh_core::storage::Storage::remove_item("oarchat.session.v1");
        // Respect explicit logout marker even if a previous OS keychain clear failed (L33).
        if crate::state::is_boot_signed_out() {
            crate::local_cache::clear_credentials_async();
            store.auth_stage.set(store.resolve_unauthenticated_auth_stage());
            crate::live_api_ext::fetch_auth_providers(store);
            return;
        }
        let plan = begin_session_restore_step(store);
        match plan {
            RestoreStepPlan::AlreadyVerified | RestoreStepPlan::InFlightSkipped => {}
            RestoreStepPlan::VerifyMeWithExistingToken {
                sgen,
                expected_origin,
            } => {
                spawn_app(async move {
                    finish_session_restore(store, sgen, expected_origin).await;
                });
            }
            RestoreStepPlan::FullCredentialRestore {
                sgen,
                expected_origin,
            } => {
                let fallback_to_sign_in = move |clear_session: bool| {
                    handle_boot_restore_unauthenticated_401(store, clear_session);
                };
                // Transient / non-authoritative exits to SignIn (origin-pinned deep link for
                // another server, flaky web-refresh) must NOT set the boot signed-out marker:
                // `restore_saved_session_if_any` treats that marker as an explicit logout and
                // wipes saved credentials on the next launch.
                let sign_in_keep_session = move || {
                    store.auth_stage.set(store.resolve_unauthenticated_auth_stage());
                    crate::live_api_ext::fetch_auth_providers(store);
                };
                #[cfg(not(target_arch = "wasm32"))]
                spawn_app(async move {
                    let (prewarm_cgen, prewarm_raws) =
                        crate::state::collect_sidebar_snapshot_raws_for_prewarm();
                    let (store_persistent, load_res, prewarmed_snaps): (
                        bool,
                        Result<Option<oarchat_core::StoredCredentials>, ()>,
                        Vec<crate::state::WorkspaceSidebarSnapshot>,
                    ) = match nsh_core::prelude::blocking(move || {
                        let (p, res) = crate::local_cache::load_credentials_serialized();
                        let snaps = crate::state::decode_sidebar_snapshots_batch(prewarm_raws);
                        (p, res, snaps)
                    })
                    .await
                    {
                        Ok(res) => res,
                        Err(_) => (true, Err(()), Vec::new()),
                    };
                    if !prewarmed_snaps.is_empty() {
                        crate::state::insert_prewarmed_sidebar_snapshots(
                            prewarm_cgen,
                            prewarmed_snaps,
                        );
                    }
                    let creds = match classify_native_credential_load_result(
                        store,
                        sgen,
                        &expected_origin,
                        store_persistent,
                        load_res,
                    ) {
                        NativeCredLoadDecision::Ignored => return,
                        NativeCredLoadDecision::RetryTemporaryError => {
                            schedule_session_restore_retry(store, sgen, expected_origin);
                            return;
                        }
                        NativeCredLoadDecision::SignInPreservingLocalData => {
                            let _ = store.exit_restoring_to_sign_in_preserving_local_data();
                            crate::live_api_ext::fetch_auth_providers(store);
                            return;
                        }
                        NativeCredLoadDecision::MissingCredentials {
                            clear_stale_session,
                        } => {
                            return fallback_to_sign_in(clear_stale_session);
                        }
                        NativeCredLoadDecision::Proceed(creds) => creds,
                    };
                    let saved_base = creds.api_base_url.trim().trim_end_matches('/');
                    let saved_origin = crate::state::normalize_api_origin(saved_base);
                    let pinned_origin = runtime_pinned_api_base_url()
                        .map(|u| crate::state::normalize_api_origin(&u))
                        .or_else(|| store.deep_link_pinned_origin.with(|o| o.clone()));
                    if let Some(pinned) = pinned_origin
                        && !pinned.is_empty()
                        && saved_origin != pinned
                    {
                        finish_session_restore_flight(store, sgen);
                        if store.boot_restored_optimistically.with(|b| *b)
                            || crate::state::load_boot_snapshot().is_some()
                        {
                            let _ = store.wipe_for_account_or_origin_switch();
                            store.deep_link_pinned_origin.replace(Some(pinned));
                        }
                        return sign_in_keep_session();
                    }
                    let (active_sgen, _hydrated_local) = reconcile_native_loaded_credentials(
                        store,
                        sgen,
                        creds.user_id,
                        saved_base,
                    );
                    let restore_origin =
                        crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
                    store.refresh_token.set(Some(creds.refresh_token));
                    store
                        .session_token_origin
                        .replace((!restore_origin.is_empty()).then_some(restore_origin.clone()));
                    let still_same_origin = || {
                        current_session_generation() == active_sgen
                            && crate::state::normalize_api_origin(
                                &store.api_base_url.get_untracked(),
                            ) == restore_origin
                    };
                    match crate::live_api_ext::refresh_session_single_flight(store).await {
                        Ok(_) if still_same_origin() => {
                            finish_session_restore(store, active_sgen, restore_origin).await
                        }
                        Err((401, _)) if still_same_origin() => {
                            finish_session_restore_flight(store, active_sgen);
                            handle_auth_refresh_401(store);
                            crate::live_api_ext::fetch_auth_providers(store);
                        }
                        Err(_) if still_same_origin() => {
                            // Transient network / 5xx / 409 error during boot restore: always
                            // retry with bounded backoff (and show manual Retry controls on the
                            // Restoring splash) instead of immediately dumping users to SignIn.
                            finish_session_restore_flight(store, active_sgen);
                            schedule_session_restore_retry(store, active_sgen, restore_origin);
                        }
                        _ => {
                            finish_session_restore_flight(store, active_sgen);
                        }
                    }
                });
                #[cfg(target_arch = "wasm32")]
                {
                    let base_url = store.api_base_url.get_untracked();
                    spawn_app(async move {
                        let mut res = api_request_typed_with_headers::<WebRefreshResponse>(
                            &base_url,
                            "POST",
                            "/v1/auth/web-refresh",
                            None,
                            &[("X-OarChat-Web", "1")],
                            None,
                        )
                        .await;
                        if matches!(&res, Err(err) if err.status == 409 && err.code == "refresh_recently_rotated")
                            && current_session_generation() == sgen
                            && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                                == expected_origin
                        {
                            timer(Duration::from_millis(450)).await;
                            if current_session_generation() == sgen
                                && crate::state::normalize_api_origin(
                                    &store.api_base_url.get_untracked(),
                                ) == expected_origin
                            {
                                res = api_request_typed_with_headers::<WebRefreshResponse>(
                                    &base_url,
                                    "POST",
                                    "/v1/auth/web-refresh",
                                    None,
                                    &[("X-OarChat-Web", "1")],
                                    None,
                                )
                                .await;
                            }
                        }
                        if current_session_generation() != sgen
                            || crate::state::normalize_api_origin(
                                &store.api_base_url.get_untracked(),
                            ) != expected_origin
                            || store.session_identity_verified.get_untracked()
                        {
                            finish_session_restore_flight(store, sgen);
                            return;
                        }
                        match res {
                            Ok(refreshed) => {
                                store.access_token.set(Some(refreshed.token));
                                store.session_token_origin.replace(
                                    (!expected_origin.is_empty())
                                        .then_some(expected_origin.clone()),
                                );
                                finish_session_restore(store, sgen, expected_origin).await;
                            }
                            Err(err) if err.status == 401 => {
                                finish_session_restore_flight(store, sgen);
                                fallback_to_sign_in(true);
                            }
                            Err(_) => {
                                finish_session_restore_flight(store, sgen);
                                if store.auth_stage.get_untracked() != AuthStage::Authenticated {
                                    sign_in_keep_session();
                                } else {
                                    schedule_session_restore_retry(store, sgen, expected_origin);
                                }
                            }
                        }
                    });
                }
            }
        }
    }
    async fn finish_session_restore(store: ClientStore, sgen: u64, expected_origin: String) {
        if current_session_generation() != sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            finish_session_restore_flight(store, sgen);
            return;
        }
        let req_seq = crate::local_cache::next_cache_op_seq();
        let me_resp =
            match authed_request_typed::<MeEnvelopeResponse>(store, "GET", "/v1/me", None).await {
                Ok(r) => r,
                Err(err) => {
                    finish_session_restore_flight(store, sgen);
                    if current_session_generation() != sgen
                        || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                            != expected_origin
                    {
                        return;
                    }
                    if err.status == 401 {
                        handle_auth_refresh_401(store);
                        crate::live_api_ext::fetch_auth_providers(store);
                    } else {
                        // Transient /v1/me error while access_token is present: stay unverified
                        // (WS not started, live writes blocked) and automatically retry with backoff
                        // + allow immediate foreground-resume retry via `needs_session_restore_untracked`.
                        schedule_session_restore_retry(store, sgen, expected_origin);
                    }
                    return;
                }
            };
        let Some((next_sgen, apply_ws, _switched)) = apply_restored_me_envelope_for_origin(
            store,
            sgen,
            &expected_origin,
            req_seq,
            me_resp,
        ) else {
            finish_session_restore_flight(store, sgen);
            return;
        };
        if current_session_generation() != next_sgen
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            finish_session_restore_flight(store, sgen);
            finish_session_restore_flight(store, next_sgen);
            return;
        }
        // Start WS before clearing `session_restoring` so `ws_connecting` hands off
        // without a single-frame Offline flicker between `/v1/me` and WS handshake.
        batch(|| {
            store.session_restore_backoff_pending.set(false);
            start_live_websocket(store);
            finish_session_restore_flight(store, sgen);
            finish_session_restore_flight(store, next_sgen);
        });
        if apply_ws {
            hydrate_active_workspace(store);
        }
        if !store.is_workspace_guest_untracked() {
            if (store.rail_view.get_untracked() == RailView::Apps
                && store.active_workspace_app.get_untracked()
                    == Some(crate::state::WorkspaceAppId::Beacon))
                || store.monitor.mobile_node_open.get_untracked()
            {
                crate::monitor_api::hydrate_monitor(store, false);
            } else if store.rail_view.get_untracked() == RailView::Apps
                && store.active_workspace_app.get_untracked()
                    == Some(crate::state::WorkspaceAppId::Pulse)
            {
                crate::analytics_api::hydrate_analytics(store, false);
            } else if store.rail_view.get_untracked() == RailView::Apps
                && store.active_workspace_app.get_untracked().is_none()
            {
                crate::issues_api::hydrate_issues(store, false);
                crate::analytics_api::hydrate_analytics(store, false);
                crate::monitor_api::hydrate_monitor(store, false);
            }
        }
        store.consume_pending_post_auth_action();
    }

    pub fn audit_category_for_action(event_code: &str) -> &'static str {
        if event_code.contains("export")
            || event_code.contains("import")
            || event_code.starts_with("siem.")
        {
            "exports"
        } else if event_code.starts_with("channel.") {
            "channels"
        } else if event_code.starts_with("message.") || event_code.starts_with("file.") {
            "messages_files"
        } else if event_code.starts_with("webhook.") || event_code.starts_with("billing.") {
            "integrations"
        } else {
            "members"
        }
    }
    pub fn audit_action_label(locale: Locale, event_code: &str) -> String {
        let key = match event_code {
            "workspace.renamed" => "auditVerbWorkspaceRenamed",
            "workspace.updated" => "auditActionWorkspaceUpdated",
            "workspace.role_changed" | "member.role_changed" => "auditVerbWorkspaceRoleChanged",
            "workspace.member_added" => "auditVerbWorkspaceMemberAdded",
            "workspace.member_removed" => "auditVerbWorkspaceMemberRemoved",
            "workspace.member_deactivated" => "auditVerbWorkspaceMemberDeactivated",
            "workspace.member_reactivated" => "auditVerbWorkspaceMemberReactivated",
            "workspace.invite_created" | "invite.created" => "auditVerbWorkspaceInviteCreated",
            "workspace.invite_accepted" => "auditVerbWorkspaceInviteAccepted",
            "workspace.invite_revoked" => "auditVerbWorkspaceInviteRevoked",
            "workspace.invite_reset" => "auditVerbWorkspaceInviteReset",
            "workspace.invite_resent" => "auditVerbWorkspaceInviteResent",
            "channel.create" | "channel.created" => "auditVerbChannelCreated",
            "channel.updated" | "channel.update" => "auditVerbChannelUpdated",
            "channel.delete" | "channel.deleted" => "auditVerbChannelDeleted",
            "channel.privacy_changed" => "auditVerbChannelPrivacyChanged",
            "channel.member_added" => "auditVerbChannelMemberAdded",
            "channel.member_removed" => "auditVerbChannelMemberRemoved",
            "channel.self_joined" => "auditVerbChannelSelfJoined",
            "channel.self_left" => "auditVerbChannelSelfLeft",
            "channel.group_dm_renamed" => "auditVerbChannelGroupDmRenamed",
            "message.delete" => "auditVerbMessageDeleted",
            "file.upload" => "auditVerbFileUploaded",
            "file.delete" => "auditVerbFileDeleted",
            "webhook.created" => "auditVerbWebhookCreated",
            "webhook.revoked" => "auditVerbWebhookRevoked",
            "webhook.delivered" => "auditVerbWebhookDelivered",
            "billing.checkout_created" => "auditVerbBillingCheckout",
            "auth.login" | "auth.oauth_login" => "auditVerbAuthLogin",
            "auth.login_failed" => "auditVerbAuthLoginFailed",
            "auth.logout" => "auditVerbAuthLogout",
            "auth.register" => "auditVerbAuthRegister",
            "user.password_changed" => "auditVerbAuthPasswordChanged",
            "user.password_change_code_sent" => "auditVerbUserPasswordChangeCodeSent",
            "auth.password_reset" => "auditVerbAuthPasswordReset",
            "auth.session_revoked" | "auth.other_sessions_revoked" => "auditVerbAuthSessionRevoked",
            "auth.refresh_reuse_detected" => "auditVerbAuthRefreshReuse",
            "user.profile_updated" => "auditVerbUserProfileUpdated",
            "workspace.export.created" => "auditActionWorkspaceExportCreated",
            "workspace.export.downloaded" => "auditActionWorkspaceExportDownloaded",
            "workspace.export.canceled" => "auditActionWorkspaceExportCanceled",
            "workspace.export.consent_reminded" => "auditActionWorkspaceExportConsentReminded",
            "channel.export.created" => "auditActionChannelExportCreated",
            "user.export_personal.created" => "auditActionPersonalExportCreated",
            "user.export_consent.enabled" => "auditActionExportConsentEnabled",
            "user.export_consent.disabled" => "auditActionExportConsentDisabled",
            "audit.export" => "auditActionAuditExport",
            "siem.token.created" => "auditActionSiemTokenCreated",
            "siem.token.revoked" => "auditActionSiemTokenRevoked",
            "workspace.import.previewed" => "auditActionWorkspaceImportPreviewed",
            "workspace.import.started" => "auditActionWorkspaceImportStarted",
            "workspace.import.completed" => "auditActionWorkspaceImportCompleted",
            "workspace.import.canceled" => "auditActionWorkspaceImportCanceled",
            "workspace.import.rolled_back" => "auditActionWorkspaceImportRolledBack",
            other => return oarchat_i18n::t_args(locale, "auditVerbGeneric", &[("action", other)]),
        };
        oarchat_i18n::t(locale, key).to_string()
    }
    pub(crate) fn audit_item_from_dto(dto: &AuditLogDto, locale: Locale) -> AuditLogItem {
        let code = dto.action.as_str();
        let category = audit_category_for_action(code).to_string();
        let target = ["file_name", "channel_name", "name", "display_name", "email", "target_email", "code", "role", "scope"].into_iter()
            .find_map(|k| dto.meta.get(k).and_then(Value::as_str).filter(|s| !s.trim().is_empty()))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| if Uuid::parse_str(&dto.target_id).is_ok() { dto.target_type.clone() } else { dto.target_id.clone() });
        let meta_json = if dto.meta.is_null() { "{}".into() } else { serde_json::to_string(&dto.meta).unwrap_or_else(|_| "{}".into()) };
        let detail = if dto.meta.is_null() || dto.meta.as_object().is_some_and(serde_json::Map::is_empty) {
            format!("{} \u{00B7} {target}", dto.target_type)
        } else { meta_json.clone() };
        let mut payload = serde_json::Map::new();
        payload.insert("id".into(), json!(dto.id));
        payload.insert("created_at".into(), json!(dto.created_at.to_rfc3339()));
        if let Some(aid) = dto.actor_id { payload.insert("actor_id".into(), json!(aid)); }
        if let Some(ref an) = dto.actor_name && !an.trim().is_empty() { payload.insert("actor_name".into(), json!(an)); }
        payload.insert("action".into(), json!(dto.action));
        payload.insert("target_type".into(), json!(dto.target_type));
        payload.insert("target_id".into(), json!(dto.target_id));
        if let Some(ref ip) = dto.ip && !ip.trim().is_empty() { payload.insert("ip".into(), json!(ip)); }
        payload.insert("meta".into(), dto.meta.clone());
        AuditLogItem {
            id: dto.id.to_string(),
            actor_id: dto.actor_id,
            actor: dto.actor_name.clone().filter(|s| !s.trim().is_empty()).unwrap_or_default(),
            actor_avatar_url: None, verb_key: audit_action_label(locale, code),
            target, target_type: dto.target_type.clone(), target_id: dto.target_id.clone(),
            timestamp: format_local_short_datetime(locale, dto.created_at),
            date_group: format_local_date(locale, dto.created_at),
            created_at_dt: Some(dto.created_at), category, event_code: dto.action.clone(),
            ip: dto.ip.clone().unwrap_or_default(), detail, meta_json,
            raw_json: serde_json::to_string_pretty(&Value::Object(payload)).unwrap_or_else(|_| "{}".into()),
        }
    }

    pub(crate) fn reconcile_workspaces_list(
        store: ClientStore,
        ws_dtos: Vec<WorkspaceDto>,
        preferred_workspace_id: Option<Uuid>,
        req_seq: u64,
    ) -> bool {
        reconcile_workspaces_list_with_mode(store, ws_dtos, preferred_workspace_id, req_seq, true)
    }
    pub(crate) fn reconcile_workspaces_list_with_mode(
        store: ClientStore,
        ws_dtos: Vec<WorkspaceDto>,
        preferred_workspace_id: Option<Uuid>,
        req_seq: u64,
        hydrate_if_unchanged: bool,
    ) -> bool {
        if store.workspaces_list_sync_seq.with(|v| *v > req_seq) {
            return false;
        }
        let ws_dtos: Vec<WorkspaceDto> = ws_dtos
            .into_iter()
            .filter(|w| store.workspace_revoke_seq.with(|m| m.get(&w.id).copied().unwrap_or(0) <= req_seq))
            .collect();
        store.mark_workspaces_list_sync(req_seq);
        let prev_ws_ids: Vec<Uuid> = store.workspaces.with_untracked(|existing| existing.iter().map(|w| w.id).collect());
        let list: Vec<WorkspaceItem> = store.workspaces.with_untracked(|existing| {
            ws_dtos.into_iter().map(|w| match existing.iter().find(|p| p.id == w.id) {
                Some(prev) => WorkspaceItem { id: w.id, name: w.name, slug: w.slug, role: prev.role.clone(), plan: prev.plan.clone(), member_count: prev.member_count },
                None => WorkspaceItem::new_member(w.id, w.name, w.slug),
            }).collect()
        });
        let cur_ws = store.active_workspace_id.get_untracked();
        let new_ws_ids: HashSet<Uuid> = list.iter().map(|w| w.id).collect();
        for prev_ws in prev_ws_ids {
            if !new_ws_ids.contains(&prev_ws) {
                // Record workspace revocation at `req_seq` so an older list response cannot
                // poison a newer in-flight invite acceptance / workspace creation, while using a
                // fresh monotonic cache-op seq solely for clearing local SQLite channel rows (L30).
                store.mark_workspace_revoked(prev_ws, req_seq);
                let cache_purge_seq = crate::local_cache::next_cache_op_seq();
                crate::local_cache::purge_workspace_channels_at(prev_ws, cache_purge_seq);
            }
        }
        if !cur_ws.is_nil() && !new_ws_ids.contains(&cur_ws) {
            store.mark_workspace_revoked(cur_ws, req_seq);
            let cache_purge_seq = crate::local_cache::next_cache_op_seq();
            crate::local_cache::purge_workspace_channels_at(cur_ws, cache_purge_seq);
        }
        let confirmed_invite_target = store.pending_invite_switch.with(|slot| {
            let (target_id, confirm_after_seq) = (*slot)?;
            if req_seq <= confirm_after_seq {
                return None;
            }
            *slot = None;
            list.iter().any(|w| w.id == target_id).then_some(target_id)
        });
        let pending_push_ws = store
            .pending_notification_jump
            .with(|slot| slot.map(|(ws_id, _, _, _)| ws_id))
            .or_else(|| {
                store
                    .pending_support_deep_link
                    .with(|slot| slot.map(|(ws_id, _)| ws_id))
            })
            .filter(|ws_id| !ws_id.is_nil() && list.iter().any(|w| w.id == *ws_id));
        let target = if let Some(confirmed_id) = confirmed_invite_target {
            Some(confirmed_id)
        } else if let Some(push_ws) = pending_push_ws {
            Some(push_ws)
        } else if !cur_ws.is_nil() && list.iter().any(|w| w.id == cur_ws) {
            Some(cur_ws)
        } else {
            preferred_workspace_id
                .filter(|p| list.iter().any(|w| w.id == *p))
                .or_else(|| list.first().map(|w| w.id))
        };
        store.workspaces.set(list.clone());
        for w in &list {
            if w.role == "guest" {
                store.scrub_restricted_cards_for_guest_downgrade(w.id);
            }
        }
        // Preload compact channel notification overrides for ALL workspaces asynchronously
        // (off-engine JSON decode on native; cooperative yielded slices on single-threaded web)
        // so muted channels in non-active workspaces never trigger OS notifications without
        // blocking the Engine thread during workspace reconciliation (L7).
        if let Some(uid) = store.current_user_id.get_untracked() {
            let base_url = store.api_base_url.get_untracked();
            let all_ws_ids: Vec<Uuid> = list.iter().map(|w| w.id).collect();
            let preload_sgen = current_session_generation();
            spawn_app(async move {
                if current_session_generation() != preload_sgen
                    || store.current_user_id.get_untracked() != Some(uid)
                {
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let raw_entries: Vec<(Uuid, String)> = all_ws_ids
                        .into_iter()
                        .filter(|wid| !store.is_workspace_revoked_since(*wid, req_seq))
                        .filter_map(|wid| {
                            crate::state::read_workspace_notify_levels_raw(wid).map(|raw| (wid, raw))
                        })
                        .collect();
                    if raw_entries.is_empty() {
                        return;
                    }
                    let Ok(decoded) = nsh_core::prelude::blocking(move || {
                        crate::state::decode_workspace_notify_levels_batch(uid, &base_url, raw_entries)
                    })
                    .await
                    else {
                        return;
                    };
                    if current_session_generation() != preload_sgen
                        || store.current_user_id.get_untracked() != Some(uid)
                    {
                        return;
                    }
                    for (wid, notify_levels) in decoded {
                        if store.is_workspace_revoked_since(wid, req_seq) {
                            continue;
                        }
                        for (cid, lv) in notify_levels {
                            if !store.is_channel_currently_purged(cid) {
                                store.record_channel_notify_level(cid, lv, false);
                            }
                        }
                    }
                }
                #[cfg(target_arch = "wasm32")]
                {
                    for (idx, wid) in all_ws_ids.into_iter().enumerate() {
                        if idx > 0 && idx % 2 == 0 {
                            nsh_core::prelude::next_frame().await;
                        }
                        if current_session_generation() != preload_sgen
                            || store.current_user_id.get_untracked() != Some(uid)
                        {
                            return;
                        }
                        if store.is_workspace_revoked_since(wid, req_seq) {
                            continue;
                        }
                        if let Some(notify_levels) =
                            crate::state::load_workspace_notify_levels(uid, wid, &base_url)
                        {
                            for (cid, lv) in notify_levels {
                                if !store.is_channel_currently_purged(cid) {
                                    store.record_channel_notify_level(cid, lv, false);
                                }
                            }
                        }
                    }
                }
            });
            let bg_ws_ids: Vec<Uuid> = list
                .iter()
                .map(|w| w.id)
                .filter(|wid| Some(*wid) != target)
                .collect();
            if !bg_ws_ids.is_empty() {
                crate::live_api_ext::fetch_background_workspace_notify_prefs(store, bg_ws_ids);
            }
        }
        crate::local_cache::hydrate_deleted_tombstones(store);
        match target {
            Some(tid) if tid != cur_ws => store.switch_workspace_auto(tid),
            Some(tid) => {
                if let Some(w) = list.iter().find(|w| w.id == tid) { store.sync_rename_workspace_input_if_idle(w.name.clone()); }
                if hydrate_if_unchanged || (confirmed_invite_target == Some(tid) && store.channels.with_untracked(Vec::is_empty)) {
                    hydrate_active_workspace(store);
                }
            }
            None => {
                if !cur_ws.is_nil() { store.clear_active_workspace_view_state(); }
                store.active_workspace_id.set(Uuid::nil());
            }
        }
        if confirmed_invite_target.is_some() {
            store.toast_ok("toastJoinedWorkspace");
        }
        store.persist_boot_snapshot();
        true
    }
    fn refresh_workspaces_with_mode(
        store: ClientStore,
        preferred_workspace_id: Option<Uuid>,
        hydrate_if_unchanged: bool,
    ) {
        if !store.is_live_connected() { return; }
        let (sgen, me_id, req_seq) = (
            current_session_generation(),
            store.current_user_id.get(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_app(async move {
            let Ok(ws_dtos) = authed_request_typed::<Vec<WorkspaceDto>>(store, "GET", "/v1/workspaces", None).await else { return };
            if current_session_generation() != sgen || store.current_user_id.get() != me_id { return; }
            reconcile_workspaces_list_with_mode(store, ws_dtos, preferred_workspace_id, req_seq, hydrate_if_unchanged);
        });
    }
    pub fn refresh_workspaces_and_hydrate(store: ClientStore, preferred_workspace_id: Option<Uuid>) {
        refresh_workspaces_with_mode(store, preferred_workspace_id, true);
    }
    pub(crate) fn refresh_workspaces_list_only(store: ClientStore, preferred_workspace_id: Option<Uuid>) {
        refresh_workspaces_with_mode(store, preferred_workspace_id, false);
    }
    pub fn refresh_workspace_channels_only(store: ClientStore) {
        if !store.is_live_connected_untracked() { return; }
        let (ws_id, me_id, sgen) = (
            store.active_workspace_id.get_untracked(),
            store.current_user_id.get_untracked(),
            current_session_generation(),
        );
        if ws_id.is_nil() { return; }
        let req_seq = crate::local_cache::next_cache_op_seq();
        spawn_app(async move {
            let (ch_res, cats_res) = join2(
                authed_request_typed::<Vec<ChannelDto>>(store, "GET", &format!("/v1/workspaces/{ws_id}/channels"), None),
                authed_request_typed::<Vec<ChannelCategoryDto>>(store, "GET", &format!("/v1/channel_categories?workspace_id={ws_id}"), None),
            ).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.current_user_id.get_untracked() != me_id
            {
                return;
            }
            if let Ok(ch_dtos) = ch_res {
                reconcile_workspace_channels_with_categories(store, ws_id, ch_dtos, cats_res.ok(), me_id, None, false, req_seq);
            } else if let Ok(cat_dtos) = cats_res
                && !store.is_workspace_revoked_since(ws_id, req_seq)
                && store.workspace_channels_sync_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) <= req_seq)
            {
                let filtered = store.filter_unpurged_categories_at(cat_dtos, req_seq, None);
                store.apply_channel_categories_local(filtered);
                store.persist_categories_cache_at(Some(req_seq));
            }
        });
    }
    pub(crate) fn reconcile_workspace_channels(
        store: ClientStore, ws_id: Uuid, ch_dtos: Vec<ChannelDto>, me_id: Option<Uuid>,
        prefetched_drafts: Option<Vec<DraftDto>>, trigger_active_hydrate: bool, req_seq: u64,
    ) {
        reconcile_workspace_channels_with_categories(
            store, ws_id, ch_dtos, None, me_id, prefetched_drafts, trigger_active_hydrate, req_seq,
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconcile_workspace_channels_with_categories(
        store: ClientStore, ws_id: Uuid, ch_dtos: Vec<ChannelDto>,
        prefetched_categories: Option<Vec<ChannelCategoryDto>>, me_id: Option<Uuid>,
        prefetched_drafts: Option<Vec<DraftDto>>, trigger_active_hydrate: bool, req_seq: u64,
    ) {
        if store.is_workspace_revoked_since(ws_id, req_seq)
            || store.workspace_channels_sync_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) > req_seq)
        {
            return;
        }
        let prev_known_opt = store.known_workspace_channels.with(|m| m.get(&ws_id).cloned());
        let ch_dtos: Vec<ChannelDto> = ch_dtos
            .into_iter()
            .filter(|c| store.channel_purge_seq.with(|m| m.get(&c.id).copied().unwrap_or(0) <= req_seq))
            .collect();
        store.mark_workspace_channels_sync(ws_id, req_seq);
        for c in &ch_dtos {
            let was_purged = store.channel_purge_seq.with(|m| m.get(&c.id).copied().unwrap_or(0));
            let last_rejoin = store.channel_rejoin_seq.with(|m| m.get(&c.id).copied().unwrap_or(0));
            let is_post_purge_rejoin = was_purged > last_rejoin && req_seq > was_purged;
            let is_newly_appeared = prev_known_opt.as_ref().is_some_and(|prev| !prev.contains(&c.id)) && req_seq > was_purged;
            if is_post_purge_rejoin || is_newly_appeared {
                store.mark_channel_rejoined(c.id, req_seq);
            }
        }
        struct ExistingChannelSnap {
            kind: String,
            notify_level: String,
            last_seq: i64,
            last_read_seq: i64,
            unread_count: u32,
            mention_count: u32,
            cleared_before_seq: i64,
        }
        let existing_channels: HashMap<Uuid, ExistingChannelSnap> = store
            .channels
            .with_untracked(|chs| {
                chs.iter()
                    .map(|c| {
                        (
                            c.id,
                            ExistingChannelSnap {
                                kind: c.kind.clone(),
                                notify_level: c.notify_level.clone(),
                                last_seq: c.last_seq,
                                last_read_seq: c.last_read_seq,
                                unread_count: c.unread_count,
                                mention_count: c.mention_count,
                                cleared_before_seq: c.cleared_before_seq,
                            },
                        )
                    })
                    .collect()
            });
        let mut channels_to_restore_mentions: Vec<(Uuid, i64, i64)> = Vec::new();
        let mut channels_newly_cleared: Vec<(Uuid, i64)> = Vec::new();
        let channels: Vec<ChannelItem> = ch_dtos.iter().map(|c| {
            let mut item = channel_from_dto(c, me_id);
            let existing = existing_channels.get(&item.id);
            if let Some(ex) = existing {
                if ex.notify_level != "inherit" {
                    item.notify_level = ex.notify_level.clone();
                } else if let Some((recorded, _)) = store
                    .channel_notify_levels
                    .with(|m| m.get(&item.id).cloned())
                    && recorded != "inherit"
                {
                    item.notify_level = recorded;
                }
                if item.cleared_before_seq > ex.cleared_before_seq {
                    channels_newly_cleared.push((item.id, item.cleared_before_seq));
                }
            } else {
                if let Some((recorded, _)) = store
                    .channel_notify_levels
                    .with(|m| m.get(&item.id).cloned())
                    && recorded != "inherit"
                {
                    item.notify_level = recorded;
                }
                if item.cleared_before_seq > 0 {
                    channels_newly_cleared.push((item.id, item.cleared_before_seq));
                }
            }
            store.channel_read_sync.with(|m| {
                let e = m.entry(item.id).or_insert(crate::state::ChannelReadSyncState {
                    confirmed_seq: item.last_read_seq,
                    inflight_seq: 0,
                    failed_seq: 0,
                });
                if item.last_read_seq >= e.confirmed_seq {
                    e.confirmed_seq = item.last_read_seq;
                    if e.inflight_seq <= e.confirmed_seq {
                        e.inflight_seq = 0;
                    }
                    if e.failed_seq <= e.confirmed_seq {
                        e.failed_seq = 0;
                    } else if e.inflight_seq == 0 {
                        channels_to_restore_mentions.push((item.id, item.last_read_seq, e.failed_seq));
                        e.failed_seq = 0;
                    }
                }
                // Protect both a higher server-confirmed watermark (stale GET) and an
                // in-flight `PUT /read` watermark so unread counts never flash back while
                // `PUT /read` is still on the wire; `e.confirmed_seq` itself is NEVER
                // promoted until `PUT /read` succeeds.
                let effective_seq = e.confirmed_seq.max(e.inflight_seq);
                if item.last_read_seq < effective_seq {
                    item.last_read_seq = effective_seq;
                    if item.last_read_seq >= item.last_seq {
                        item.unread_count = 0;
                        item.mention_count = 0;
                    } else {
                        let remaining_cap = (item.last_seq - item.last_read_seq).max(0) as u32;
                        if let Some(ex) = existing
                            && ex.last_read_seq >= effective_seq
                            && item.last_seq <= ex.last_seq
                        {
                            item.unread_count =
                                item.unread_count.min(ex.unread_count).min(remaining_cap);
                            item.mention_count =
                                item.mention_count.min(ex.mention_count).min(remaining_cap);
                        } else {
                            item.unread_count = item.unread_count.min(remaining_cap);
                            item.mention_count = item.mention_count.min(remaining_cap);
                        }
                    }
                }
            });
            item
        }).collect();
        let prev_active = store.active_channel_id.get_untracked();
        let new_ids: HashSet<Uuid> = channels.iter().map(|c| c.id).collect();
        let mut removed: Vec<Uuid> = store.channels.with_untracked(|chs| chs.iter().filter(|c| !new_ids.contains(&c.id)).map(|c| c.id).collect());
        if let Some(ref prev_known) = prev_known_opt {
            for &cid in prev_known {
                if !new_ids.contains(&cid) && !removed.contains(&cid) {
                    removed.push(cid);
                }
            }
        }
        if !prev_active.is_nil() && !new_ids.contains(&prev_active) && !removed.contains(&prev_active) { removed.push(prev_active); }
        for cid in removed {
            let pending_hide = store.pending_hide_direct_channels.with(|s| s.remove(&cid));
            let is_direct = existing_channels
                .get(&cid)
                .is_some_and(|ex| ex.kind == "dm")
                || store
                    .channel_notify_levels
                    .with(|m| m.get(&cid).is_some_and(|(_, is_dm)| *is_dm));
            let explicitly_revoked = store
                .channel_purge_seq
                .with(|m| m.get(&cid).copied().unwrap_or(0))
                > store
                    .channel_rejoin_seq
                    .with(|m| m.get(&cid).copied().unwrap_or(0));
            if pending_hide || (is_direct && !explicitly_revoked) {
                store.hide_direct_channel_sidebar_data(cid);
            } else {
                store.purge_channel_data(cid);
            }
        }
        store.pending_granted_channel_hints.with(|hints| {
            hints.retain(|cid, _| !new_ids.contains(cid));
        });
        if store
            .external_channel_unread_counts
            .with_untracked(|ext| new_ids.iter().any(|cid| ext.contains_key(cid)))
        {
            store.external_channel_unread_counts.update(|ext| {
                ext.retain(|cid, _| !new_ids.contains(cid));
            });
        }
        for (cid, cleared_seq) in channels_newly_cleared {
            store.prune_cleared_channel_messages_local(cid, cleared_seq);
        }
        let prefetched_categories = prefetched_categories
            .map(|cats| store.filter_unpurged_categories_at(cats, req_seq, Some(&new_ids)));
        store.known_workspace_channels.with(|m| { m.insert(ws_id, new_ids); });
        store.record_channels_notify_levels(&channels);
        if let Some(uid) = me_id {
            let notify_map: HashMap<Uuid, String> = channels
                .iter()
                .filter(|c| c.notify_level != "inherit")
                .map(|c| (c.id, c.notify_level.clone()))
                .collect();
            let base_url = store.api_base_url.get_untracked();
            crate::state::save_workspace_sidebar_snapshot(
                uid,
                ws_id,
                &base_url,
                Some(ch_dtos.clone()),
                prefetched_categories.clone(),
                Some(notify_map),
            );
        }
        if let Some(ref cats) = prefetched_categories {
            crate::local_cache::cache_workspace_categories_at(ws_id, cats.clone(), req_seq);
        }
        crate::local_cache::cache_workspace_channels_at(ws_id, ch_dtos, req_seq);
        if channels.is_empty() {
            batch(|| {
                if let Some(cats) = prefetched_categories {
                    store.apply_channel_categories_local(cats);
                }
                store.channels.set(Vec::new());
                store.mobile_chat_open.set(false);
                let active_ch = store.active_channel_id.get_untracked();
                if !active_ch.is_nil() {
                    store.clear_active_channel_ephemeral_state(Some(active_ch));
                    store.active_channel_id.set(Uuid::nil());
                }
            });
            store.persist_boot_snapshot();
            return;
        }
        let post_purge = store.active_channel_id.get_untracked();
        let remembered = store.last_active_channels.with(|m| m.get(&ws_id).copied());
        let active_id = if channels.iter().any(|c| c.id == post_purge) {
            post_purge
        } else if let Some(cid) = remembered.filter(|cid| channels.iter().any(|c| c.id == *cid)) {
            cid
        } else {
            channels.iter().find(|c| c.is_default).or_else(|| channels.first()).map_or_else(Uuid::new_v4, |c| c.id)
        };
        let switched = active_id != prev_active || post_purge.is_nil();
        if !post_purge.is_nil() && active_id != post_purge { store.clear_active_channel_ephemeral_state(Some(post_purge)); }
        let active_ch = channels.iter().find(|c| c.id == active_id);
        let prev_read = active_ch.filter(|c| c.unread_count > 0 && c.last_read_seq < c.last_seq).map(|c| c.last_read_seq);
        let pinned_cnt = active_ch.map_or(0, |c| c.pinned_count);
        batch(|| {
            if let Some(cats) = prefetched_categories {
                store.apply_channel_categories_local(cats);
            }
            prefetch_channels_avatars(store, &channels);
            if store.channels.with_untracked(|cur| *cur != channels) {
                store.channels.set(channels);
            }
            if !channels_to_restore_mentions.is_empty() {
                let to_restore: Vec<Uuid> = store.mentions_list.with_untracked(|list| {
                    list.iter()
                        .filter(|m| {
                            channels_to_restore_mentions.iter().any(
                                |&(cid, server_read, failed_seq)| {
                                    m.channel_id == cid
                                        && m.seq > server_read
                                        && m.seq <= failed_seq
                                },
                            )
                        })
                        .map(|m| m.id)
                        .collect()
                });
                if !to_restore.is_empty() {
                    store.mentions_meta.update(|meta| {
                        for mid in to_restore {
                            if let Some(entry) = meta.get_mut(&mid) {
                                entry.unread = true;
                            }
                        }
                    });
                }
            }
            if store.active_channel_id.get_untracked() != active_id {
                store.active_channel_id.set(active_id);
                store.restore_channel_attachments(active_id);
            }
        });
        store.persist_boot_snapshot();
        if let Some(drafts) = prefetched_drafts { crate::local_cache::seed_remote_drafts_if_absent_at(store, drafts, req_seq); }
        if trigger_active_hydrate || switched {
            crate::local_cache::hydrate_cached_channel_messages(store, active_id);
            if switched { crate::local_cache::load_local_draft(store, active_id); }
            fetch_channel_messages(store, active_id, prev_read);
            if pinned_cnt > 0 {
                crate::live_api_ext::fetch_channel_pinned(store, active_id);
            } else {
                store
                    .pinned_fetch_seq
                    .set(store.pinned_fetch_seq.get_untracked().wrapping_add(1));
                store.pinned_loading.set(false);
                store.pinned_items.set(Vec::new());
                store.pinned_meta.set(HashMap::new());
            }
        }
        let _ = store.consume_pending_notification_jump_if_ready();
        let _ = store.consume_pending_support_deep_link_if_ready();
    }

    pub(crate) fn refresh_workspace_members_and_presence(store: ClientStore, ws_id: Uuid) {
        if !store.is_live_connected_untracked() || ws_id.is_nil() {
            return;
        }
        let (me_id, sgen, locale) = (
            store.current_user_id.get_untracked(),
            current_session_generation(),
            store.locale.get_untracked(),
        );
        let is_cur = move || {
            current_session_generation() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && store.current_user_id.get_untracked() == me_id
        };
        crate::support_api::hydrate_support_config(store);
        spawn_app(async move {
            let (pres_res, mem_res) = join2(
                authed_request_typed::<Vec<PresenceDto>>(
                    store,
                    "GET",
                    &format!("/v1/workspaces/{ws_id}/presence"),
                    None,
                ),
                authed_request_typed::<Vec<WorkspaceMemberDto>>(
                    store,
                    "GET",
                    &format!("/v1/workspaces/{ws_id}/members"),
                    None,
                ),
            )
            .await;
            if !is_cur() {
                return;
            }
            let mut online: HashSet<Uuid> = pres_res
                .unwrap_or_default()
                .into_iter()
                .filter(|p| p.status.eq_ignore_ascii_case("online"))
                .map(|p| p.user_id)
                .collect();
            online.extend(me_id);
            if let Ok(mem_dtos) = mem_res {
                crate::local_cache::cache_workspace_members(ws_id, mem_dtos.clone());
                let prev_profiles: HashMap<Uuid, (String, String, Option<String>)> = store
                    .members
                    .with_untracked(|ms| {
                        ms.iter()
                            .map(|m| (m.id, (m.display_name.clone(), m.title.clone(), m.avatar_url.clone())))
                            .collect()
                    });
                let mut my_role = None;
                let mut changed_profiles: Vec<(Uuid, String, Option<Uuid>, Option<String>)> = Vec::new();
                let members: Vec<MemberItem> = mem_dtos
                    .into_iter()
                    .map(|m| {
                        if Some(m.user_id) == me_id {
                            my_role = Some(m.role.clone());
                        }
                        let dt = m.last_seen.unwrap_or(m.joined_at);
                        let (status_emoji, status_text, status_expires_at) =
                            crate::state::parse_member_status_json(m.status.as_ref());
                        let next_av = m.avatar_file_id.map(|fid| format!("file:{fid}"));
                        let next_title = m.title.clone().unwrap_or_default();
                        if let Some((old_name, old_title, old_av)) = prev_profiles.get(&m.user_id)
                            && (old_name != &m.display_name
                                || old_title != &next_title
                                || old_av != &next_av)
                        {
                            changed_profiles.push((
                                m.user_id,
                                m.display_name.clone(),
                                m.avatar_file_id,
                                m.title.clone(),
                            ));
                        }
                        MemberItem {
                            id: m.user_id,
                            display_name: m.display_name,
                            email: String::new(),
                            role: m.role,
                            title: next_title,
                            status_emoji,
                            status_text,
                            status_expires_at,
                            avatar_url: next_av,
                            online: online.contains(&m.user_id),
                            last_active: format_local_short_datetime(locale, dt),
                            last_active_at: Some(dt),
                            deactivated: m.deactivated,
                        }
                    })
                    .collect();
                prefetch_members_avatars(store, &members);
                let count = members.len() as u32;
                batch(|| {
                    update_vec_item(
                        store.workspaces,
                        |w| w.id == ws_id,
                        |w| {
                            w.member_count = count;
                            if let Some(ref r) = my_role {
                                w.role = r.clone();
                            }
                        },
                    );
                    store.sync_members_with_presence(members);
                    for (uid, name, av_fid, title) in changed_profiles {
                        store.apply_user_profile_update(uid, name, av_fid, title);
                    }
                });
                if my_role.as_deref() == Some("guest") {
                    store.scrub_restricted_cards_for_guest_downgrade(ws_id);
                }
            }
        });
    }

    /// Ensures the realtime WebSocket is healthy after foreground resume, laptop wake,
    /// or OS network route change:
    /// - If disconnected (or `force_reconnect`, e.g. Wi-Fi <-> Cellular handoff), interrupts
    ///   any sleeping exponential backoff timer immediately and restarts WS with a quiet grace window.
    /// - If currently marked connected, dispatches an immediate `Ping` and verifies activity
    ///   within 3.5s so half-open zombie sockets reconnect in seconds instead of waiting 65s.
    pub fn trigger_manual_reconnect(store: ClientStore) {
        if !store.live_mode.get_untracked() {
            return;
        }
        if !store.os_network_online() || store.os_cellular_restricted() {
            store.toast_warn("errOfflineCached");
            return;
        }
        batch(|| {
            store.ws_consecutive_failures.set(0);
            store.clear_connection_grace_window();
            store.end_reconnect_sync_indicator(0);
        });
        if store.needs_session_restore_untracked() {
            let in_flight = store
                .session_restore_inflight
                .with(|(g, active)| *g == current_session_generation() && *active);
            if !in_flight {
                let next_gen = crate::local_cache::bump_session_generation();
                store.session_generation.set(next_gen);
                store.session_restore_inflight.replace((next_gen, false));
                store.session_restore_backoff_pending.set(false);
                store.session_restore_retry_attempt.replace(0);
                store.session_restoring.set(false);
                restore_saved_session_if_any(store);
                store.clear_connection_grace_window();
            } else {
                store.session_restoring.set(true);
            }
            return;
        }
        if store.is_live_connected_untracked() {
            start_live_websocket_inner(store, false);
            return;
        }
        store.toast_warn("errOfflineCached");
    }

    pub fn ensure_ws_alive_or_reconnect(store: ClientStore, force_reconnect: bool) {
        if !store.is_live_connected_untracked()
            || !store.os_network_online()
            || store.os_cellular_restricted()
        {
            return;
        }
        if force_reconnect || !store.ws_connected.get_untracked() {
            if !force_reconnect
                && store.ws_connecting.get_untracked()
                && store.ws_consecutive_failures.get_untracked() == 0
            {
                return;
            }
            store.ws_consecutive_failures.set(0);
            store.arm_connection_grace_window(crate::state::CONNECTION_GRACE_MS);
            start_live_websocket(store);
            return;
        }
        let probe_sent_ms = Utc::now().timestamp_millis();
        let probe_gen = store.ws_probe_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        let ping_frame =
            serde_json::to_string(&WsClientMessage::Ping).unwrap_or_else(|_| r#"{"type":"ping"}"#.into());
        send_ws_raw_frame(ping_frame);
        let sgen = current_session_generation();
        spawn_app(async move {
            timer(Duration::from_millis(3_500)).await;
            let same_probe = store
                .ws_probe_gen
                .try_with(|g| *g == probe_gen)
                .unwrap_or(false);
            if !same_probe
                || current_session_generation() != sgen
                || !store.is_live_connected_untracked()
                || !store.ws_connected.get_untracked()
                || !store.os_network_online()
                || store.os_cellular_restricted()
            {
                return;
            }
            let last_rx = store.ws_last_rx_ms.with(|t| *t);
            if last_rx < probe_sent_ms {
                store.ws_consecutive_failures.set(0);
                store.arm_connection_grace_window(crate::state::CONNECTION_GRACE_MS);
                start_live_websocket(store);
            }
        });
    }

    /// Foreground-resume / desktop-focus session restore entry point: resets prior
    /// backoff failure counts and arms a quiet connection grace window when the OS
    /// reports an online, unrestricted route before re-invoking `restore_saved_session_if_any`.
    pub fn on_app_foreground_restore(store: ClientStore) {
        if !store.needs_session_restore_untracked() {
            return;
        }
        if store.os_network_online() && !store.os_cellular_restricted() {
            store.session_restore_retry_attempt.replace(0);
            store.ws_consecutive_failures.set(0);
            if store.auth_stage.get_untracked() == AuthStage::Authenticated {
                store.arm_connection_grace_window(crate::state::CONNECTION_GRACE_MS);
            }
        }
        restore_saved_session_if_any(store);
    }

    /// Reacts to OS network reachability / route transitions (`nsh_core::prelude::network()`)
    /// and desktop OS sleep-wake cycles (`nsh_core::prelude::wake_count()`).
    pub fn on_network_or_wake_recovered(store: ClientStore, route_changed: bool) {
        if !store.live_mode.get_untracked() {
            return;
        }
        if !store.os_network_online() || store.os_cellular_restricted() {
            // Proactively tear down any dead/dangling WS when the OS drops its network route
            // so we don't sit on a zombie socket for 65s; coming back online immediately starts
            // a clean fresh socket at 0ms.
            let next_ws_gen = store.ws_generation.get_untracked().wrapping_add(1);
            batch(|| {
                store.clear_connection_grace_window();
                store.session_restore_backoff_pending.set(false);
                store.ws_generation.set(next_ws_gen);
                store.ws_connected.set(false);
                store.ws_connecting.set(false);
                if store.auth_stage.get_untracked() == AuthStage::Restoring {
                    store.session_restore_retry_actions_visible.set(true);
                }
            });
            store.ws_probe_gen.with(|g| *g = g.wrapping_add(1));
            clear_ws_outbound_tx();
            return;
        }
        if store.needs_session_restore_untracked() {
            // If an earlier `/v1/me` verification flight (with an already-refreshed access token)
            // is stuck on a dead pre-drop/pre-sleep/pre-handoff socket, supersede it on any network
            // recovery or OS wake so the fresh route finishes immediately instead of hanging until
            // the 45s read timeout. Never supersede an in-flight `/v1/auth/refresh` (when
            // `access_token` is still `None`) to preserve single-flight refresh-token rotation safety.
            let inflight = store
                .session_restore_inflight
                .with(|(g, active)| *g == current_session_generation() && *active);
            if inflight && store.access_token.with_untracked(Option::is_some) {
                let next_gen = crate::local_cache::bump_session_generation();
                store.session_generation.set(next_gen);
                store.session_restore_inflight.replace((next_gen, false));
                store.session_restoring.set(false);
            }
            on_app_foreground_restore(store);
            return;
        }
        if store.is_live_connected_untracked() {
            crate::local_cache::flush_offline_outbox(store);
            if nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active {
                on_app_foreground_resume_inner(store, route_changed);
            } else {
                ensure_ws_alive_or_reconnect(store, route_changed);
            }
        }
    }

    pub fn on_app_foreground_resume(store: ClientStore) {
        on_app_foreground_resume_inner(store, false);
    }

    fn on_app_foreground_resume_inner(store: ClientStore, force_ws_reconnect: bool) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let run_sync = move || {
            if !store.is_live_connected_untracked() {
                return;
            }
            ensure_ws_alive_or_reconnect(store, force_ws_reconnect);
            crate::live_api_ext::retry_mobile_push_device_sync_if_needed(store);
            store.clear_media_negative_cache();
            replay_pending_live_media_resolutions(store);
            store.bump_media_retry_epoch();
            crate::notebook_api::flush_pending_offline_saves(store);
            let ws_id = store.active_workspace_id.get_untracked();
            if ws_id.is_nil() {
                return;
            }
            if !store.is_workspace_guest_untracked()
                && ((store.rail_view.get_untracked() == crate::state::RailView::Apps
                    && store.active_workspace_app.get_untracked()
                        == Some(crate::state::WorkspaceAppId::Beacon))
                    || store.monitor.mobile_node_open.get_untracked())
            {
                crate::monitor_api::hydrate_monitor(store, true);
            }
            if store.issues.hydrated_workspace_id.get_untracked() == Some(ws_id)
                || store.right_panel.get_untracked() == crate::state::RightPanel::ChannelIssues
                || store.issues.mobile_channel_issues_id.get_untracked().is_some()
                || (store.rail_view.get_untracked() == crate::state::RailView::Apps
                    && store.active_workspace_app.get_untracked()
                        == Some(crate::state::WorkspaceAppId::Issues))
            {
                crate::issues_api::hydrate_issues(store, true);
            }
            let now_ms = Utc::now().timestamp_millis();
            let should_refresh_members = store.last_foreground_members_refresh_ms.with(|last| {
                if now_ms.saturating_sub(*last) >= 15_000 {
                    *last = now_ms;
                    true
                } else {
                    false
                }
            });
            if should_refresh_members {
                refresh_workspace_members_and_presence(store, ws_id);
                crate::integrations_api::load_scheduled_messages(store);
                crate::integrations_api::load_custom_slash_commands(store);
                refresh_workspace_channels_only(store);
                fetch_threads(store);
            }
        };
        // If the access token expired (or is within 2 minutes of expiry) while backgrounded,
        // refresh once up front before firing parallel foreground API calls.
        let needs_proactive_refresh = store
            .access_token
            .get_untracked()
            .as_deref()
            .is_some_and(|tok| jwt_access_token_needs_refresh(tok, 120));
        if needs_proactive_refresh {
            let sgen = current_session_generation();
            spawn_app(async move {
                match crate::live_api_ext::refresh_session_single_flight(store).await {
                    Ok(_) if current_session_generation() == sgen => run_sync(),
                    Err((401, _)) if current_session_generation() == sgen => {
                        handle_auth_refresh_401(store);
                    }
                    _ => {}
                }
            });
            return;
        }
        run_sync();
    }

    pub fn hydrate_active_workspace(store: ClientStore) {
        if !store.active_workspace_id.get_untracked().is_nil() {
            store.workspace_hydration_count.with(|c| *c = c.wrapping_add(1));
        }
        if !store.is_live_connected_untracked() { return; }
        let (ws_id, me_id, sgen, locale) = (
            store.active_workspace_id.get_untracked(), store.current_user_id.get_untracked(),
            current_session_generation(), store.locale.get_untracked(),
        );
        let is_cur = move || current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id && store.current_user_id.get_untracked() == me_id;
        if ws_id.is_nil() {
            crate::local_cache::hydrate_cached_user_preferences(store);
            crate::live_api_ext::fetch_preferences(store);
            fetch_active_sessions(store);
            return;
        }
        crate::local_cache::hydrate_cached_user_preferences(store);
        crate::local_cache::hydrate_cached_workspace_channels(store, ws_id);
        let pre_ch = store.active_channel_id.get_untracked();
        if !pre_ch.is_nil() {
            crate::local_cache::hydrate_cached_channel_messages(store, pre_ch);
            crate::local_cache::load_local_draft(store, pre_ch);
        }
        crate::local_cache::hydrate_cached_workspace_members(store, ws_id);
        crate::local_cache::hydrate_cached_workspace_rail_snapshots(store, ws_id);
        crate::local_cache::hydrate_cached_link_previews(store);
        crate::issues_api::hydrate_issues(store, false);
        crate::live_api_ext::fetch_preferences(store);
        let req_seq = crate::local_cache::next_cache_op_seq();
        spawn_app(async move {
            let prev_ch = store.active_channel_id.get_untracked();
            let (ch_res, (cats_res, drafts_res)) = join2(
                authed_request_typed::<Vec<ChannelDto>>(store, "GET", &format!("/v1/workspaces/{ws_id}/channels"), None),
                join2(
                    authed_request_typed::<Vec<ChannelCategoryDto>>(store, "GET", &format!("/v1/channel_categories?workspace_id={ws_id}"), None),
                    authed_request_typed::<Vec<DraftDto>>(store, "GET", "/v1/drafts", None),
                ),
            ).await;
            if is_cur() {
                match ch_res {
                    Ok(ch_dtos) => {
                        let prefetched = if prev_ch.is_nil() { drafts_res.ok() } else {
                            if let Ok(d) = drafts_res { crate::local_cache::seed_remote_drafts_if_absent_at(store, d, req_seq); }
                            None
                        };
                        reconcile_workspace_channels_with_categories(
                            store, ws_id, ch_dtos, cats_res.ok(), me_id, prefetched, true, req_seq,
                        );
                    }
                    Err(err) if err.status == 403 => {
                        // Never purge workspace cache on generic 403 (e.g., global IP blacklist);
                        // only purge after authoritative 200 OK `/v1/workspaces` confirms removal.
                        let verify_seq = crate::local_cache::next_cache_op_seq();
                        if let Ok(ws_dtos) = authed_request_typed::<Vec<WorkspaceDto>>(store, "GET", "/v1/workspaces", None).await
                            && is_cur()
                            && !ws_dtos.iter().any(|w| w.id == ws_id)
                        {
                            reconcile_workspace_channels(store, ws_id, Vec::new(), me_id, None, false, verify_seq);
                            reconcile_workspaces_list(store, ws_dtos, None, verify_seq);
                        }
                    }
                    Err(_) => {
                        if let Ok(cat_dtos) = cats_res
                            && !store.is_workspace_revoked_since(ws_id, req_seq)
                            && store.workspace_channels_sync_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) <= req_seq)
                        {
                            let filtered = store.filter_unpurged_categories_at(cat_dtos, req_seq, None);
                            store.apply_channel_categories_local(filtered);
                            store.persist_categories_cache_at(Some(req_seq));
                        }
                    }
                }
            }
        });
        refresh_workspace_members_and_presence(store, ws_id);
        crate::integrations_api::load_scheduled_messages(store);
        crate::integrations_api::load_custom_slash_commands(store);
        let init_mentions_seq = store.mentions_fetch_seq.get_untracked();
        spawn_app(async move {
            let fetch_unfiltered_mentions = !store.mentions_unread_only.get_untracked();
            let threads_path = format!("/v1/threads?workspace_id={ws_id}");
            let threads_fut = authed_request_typed::<Vec<ThreadSummaryDto>>(store, "GET", &threads_path, None);
            let mentions_fut = async {
                if fetch_unfiltered_mentions {
                    Some(authed_request_typed::<Vec<MentionDto>>(store, "GET", &format!("/v1/mentions?workspace_id={ws_id}"), None).await)
                } else {
                    None
                }
            };
            let (threads_res, mentions_res) = join2(threads_fut, mentions_fut).await;
            if !is_cur() { return; }
            let now = Utc::now();
            let allow_mentions = store.mentions_fetch_seq.get_untracked() == init_mentions_seq
                && !store.mentions_unread_only.get_untracked();
            batch(|| {
                if let Ok(dtos) = threads_res {
                    crate::local_cache::cache_workspace_threads(ws_id, dtos.clone());
                    apply_thread_summary_dtos(store, dtos, locale, now);
                }
                if allow_mentions && let Some(Ok(dtos)) = mentions_res {
                    crate::local_cache::cache_workspace_mentions(ws_id, dtos.clone());
                    apply_mention_dtos(store, dtos, locale, now);
                }
            });
        });
        spawn_app(async move {
            let (later_res, saved_res) = join2(
                authed_request_typed::<Vec<LaterItemDto>>(store, "GET", &format!("/v1/later?workspace_id={ws_id}"), None),
                authed_request_typed::<Vec<SavedItemDto>>(store, "GET", &format!("/v1/saved?workspace_id={ws_id}"), None),
            ).await;
            if !is_cur() { return; }
            let now = Utc::now();
            batch(|| {
                if let Ok(dtos) = later_res {
                    crate::local_cache::cache_workspace_later(ws_id, dtos.clone());
                    apply_later_dtos(store, dtos, locale, now);
                }
                if let Ok(dtos) = saved_res {
                    crate::local_cache::cache_workspace_saved(ws_id, dtos.clone());
                    apply_saved_dtos(store, dtos, locale, now);
                }
            });
        });
        let billing_needs_immediate = store.workspace_billing.with_untracked(Option::is_none);
        if billing_needs_immediate {
            spawn_app(async move {
                if let Ok(dto) = authed_request_typed::<WorkspaceBillingDto>(
                    store,
                    "GET",
                    &format!("/v1/workspaces/{ws_id}/billing"),
                    None,
                )
                .await
                    && is_cur()
                {
                    crate::local_cache::cache_workspace_billing(ws_id, dto.clone());
                    apply_billing_dto(store, dto, locale);
                }
            });
        }
        let init_files_seq = store.files_fetch_seq.get_untracked();
        spawn_app(async move {
            timer(Duration::from_millis(350)).await;
            if !is_cur() { return; }
            let files_unfiltered_unchanged = move || {
                store.files_fetch_seq.get_untracked() == init_files_seq
                    && store.files_channel_filter.get_untracked().is_none()
                    && !store.files_only_mine.get_untracked()
                    && store.files_search_query.with_untracked(|q| q.trim().is_empty())
                    && store.files_cursor_created_at.with_untracked(Option::is_none)
            };
            let is_admin = store.workspaces.with_untracked(|ws| ws.iter().find(|w| w.id == ws_id).is_some_and(|w| matches!(w.role.as_str(), "owner" | "admin")));
            let files_fut = async {
                if files_unfiltered_unchanged() {
                    Some(authed_request_typed::<Vec<FileDto>>(store, "GET", &format!("/v1/files?workspace_id={ws_id}"), None).await)
                } else {
                    None
                }
            };
            let billing_fut = async {
                if billing_needs_immediate {
                    None
                } else {
                    Some(authed_request_typed::<WorkspaceBillingDto>(store, "GET", &format!("/v1/workspaces/{ws_id}/billing"), None).await)
                }
            };
            let (files_res, billing_res) = join2(files_fut, billing_fut).await;
            if !is_cur() { return; }
            let allow_files = files_unfiltered_unchanged();
            batch(|| {
                if allow_files && let Some(Ok(dtos)) = files_res {
                    crate::local_cache::cache_workspace_files(ws_id, dtos.clone());
                    apply_file_dtos(store, dtos, false);
                }
                if let Some(Ok(dto)) = billing_res {
                    crate::local_cache::cache_workspace_billing(ws_id, dto.clone());
                    apply_billing_dto(store, dto, locale);
                }
            });
            if is_admin { fetch_workspace_invites(store); fetch_audit_logs(store); }
            fetch_active_sessions(store);
        });
    }

    pub(crate) fn apply_billing_dto(store: ClientStore, dto: WorkspaceBillingDto, locale: Locale) {
        let plan_tier = dto.raw_plan_tier.trim().to_ascii_lowercase();
        let plan_tier = if plan_tier.is_empty() {
            dto.plan_tier.trim().to_ascii_lowercase()
        } else {
            plan_tier
        };
        let plan_name = match plan_tier.as_str() {
            "business" => "Business",
            "team" => "Team",
            "pro" => "Pro",
            "enterprise" => "Enterprise",
            "official" => "Official",
            _ => "Free",
        }
        .to_string();
        let auto_renew = || oarchat_i18n::t(locale, "billingAutoRenew").to_string();
        let (status, renewal_date) = match dto.subscription.as_ref() {
            Some(sub) => (
                sub.status.clone(),
                sub.current_period_end
                    .map_or_else(auto_renew, |dt| format_local_date(locale, dt)),
            ),
            None => (
                if plan_tier == "free" { "free" } else { "active" }.into(),
                auto_renew(),
            ),
        };
        let summary = BillingSummary {
            plan_name,
            plan_tier,
            self_hosted_unrestricted: dto.self_hosted_unrestricted,
            active_seats: dto.usage.active_members.max(0) as u32,
            seat_limit: dto.usage.seat_limit.unwrap_or(1000).max(1) as u32,
            storage_used_mb: (dto.usage.storage_used_bytes.max(0) as u64) / (1024 * 1024),
            storage_limit_mb: ((dto.usage.storage_quota_bytes.max(0) as u64) / (1024 * 1024)).max(1024),
            renewal_date,
            status,
        };
        batch(|| {
            store.billing_summary.set(summary);
            store.workspace_billing.set(Some(dto.into()));
            store.billing_loading.set(false);
            store.billing_error.set(None);
        });
    }
    pub fn fetch_workspace_billing(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.billing_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.billing_loading.set(false);
            return;
        }
        let (sgen, me_id, locale) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.locale.get_untracked(),
        );
        batch(|| {
            store.billing_loading.set(true);
            store.billing_error.set(None);
        });
        spawn_app(async move {
            let res = authed_request_typed::<WorkspaceBillingDto>(
                store,
                "GET",
                &format!("/v1/workspaces/{ws_id}/billing"),
                None,
            )
            .await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(dto) => {
                    crate::local_cache::cache_workspace_billing(ws_id, dto.clone());
                    apply_billing_dto(store, dto, locale);
                }
                Err(err) => {
                    let msg = err.localized(store.locale.get_untracked());
                    batch(|| {
                        store.billing_loading.set(false);
                        store.billing_error.set(Some(msg));
                    });
                }
            }
        });
    }
    fn map_audit_dtos(store: ClientStore, dtos: &[AuditLogDto], locale: Locale) -> Vec<AuditLogItem> {
        store.member_index_memo.with_untracked(|midx| {
            dtos.iter().map(|a| {
                let mut item = audit_item_from_dto(a, locale);
                let mem = item.actor_id.and_then(|id| midx.by_id(id)).or_else(|| {
                    (!item.actor.is_empty()).then(|| midx.by_name(&item.actor)).flatten()
                });
                if let Some(m) = mem {
                    if item.actor.is_empty() { item.actor = m.display_name.clone(); }
                    item.actor_avatar_url = m.avatar_url.clone();
                }
                item
            }).collect()
        })
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) struct AuditLogsQuerySnapshot {
        pub ws_id: Uuid,
        pub category: String,
        pub system_only: bool,
        pub actor_filter: String,
        pub query: String,
        pub since_rfc3339: Option<String>,
    }
    impl AuditLogsQuerySnapshot {
        pub(crate) fn capture(store: ClientStore, ws_id: Uuid) -> Self {
            let tf = store.audit_time_filter.get_untracked();
            let days = match tf.as_str() {
                "7d" => Some(7),
                "30d" => Some(30),
                "90d" => Some(90),
                _ => None,
            };
            let since_rfc3339 = days.map(|d| (Utc::now() - chrono::Duration::days(d)).to_rfc3339());
            Self {
                ws_id,
                category: store.audit_category.get_untracked(),
                system_only: store.audit_system_only.get_untracked(),
                actor_filter: store.audit_actor_filter.get_untracked(),
                query: store.audit_query.get_untracked(),
                since_rfc3339,
            }
        }
        pub(crate) fn build_path(&self, limit: usize, before_id: Option<i64>) -> String {
            let mut path = format!("/v1/audit_logs?workspace_id={}&limit={limit}", self.ws_id);
            if matches!(self.category.as_str(), "members" | "channels" | "messages_files" | "integrations") {
                path.push_str(&format!("&category={}", self.category));
            }
            if self.system_only {
                path.push_str("&system_only=true");
            } else if let Ok(uid) = Uuid::parse_str(self.actor_filter.trim()) {
                path.push_str(&format!("&actor_id={uid}"));
            }
            let qt = self.query.trim();
            if !qt.is_empty() {
                path.push_str(&format!("&q={}", url_encode(qt)));
            }
            if let Some(ref since) = self.since_rfc3339 {
                path.push_str(&format!("&since={}", url_encode(since)));
            }
            if let Some(bid) = before_id {
                path.push_str(&format!("&before_id={bid}"));
            }
            path
        }
    }
    pub(crate) fn build_audit_logs_query_path(store: ClientStore, ws_id: Uuid, limit: usize, before_id: Option<i64>) -> String {
        AuditLogsQuerySnapshot::capture(store, ws_id).build_path(limit, before_id)
    }
    pub fn fetch_audit_logs(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.audit_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.audit_loading.set(false);
            return;
        }
        let (sgen, me_id, locale) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.locale.get_untracked(),
        );
        let seq = store.audit_fetch_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.audit_fetch_seq.set(seq);
            store.audit_loading.set(true);
            store.audit_load_error.set(None);
        });
        let path = build_audit_logs_query_path(store, ws_id, 50, None);
        spawn_app(async move {
            let res = authed_request_typed::<Vec<AuditLogDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || store.audit_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let logs = map_audit_dtos(store, &dtos, locale);
                    batch(|| {
                        store.audit_loading.set(false);
                        store.audit_load_error.set(None);
                        store.audit_has_more.set(dtos.len() >= 50);
                        store.audit_last_id.set(dtos.last().map(|d| d.id));
                        store.audit_logs.set(logs);
                    });
                }
                Err(e) => {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.audit_loading.set(false);
                        store.audit_load_error.set(Some(msg));
                    });
                }
            }
        });
    }
    pub fn fetch_active_sessions(store: ClientStore) {
        if !store.is_live_connected_untracked() { return; }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        batch(|| {
            store.sessions_loading.set(true);
            store.sessions_error.set(None);
        });
        spawn_app(async move {
            match authed_request_typed::<Vec<UserSessionDto>>(store, "GET", "/v1/me/sessions", None).await {
                Ok(dtos) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.sessions_loading.set(false);
                        store.sessions_error.set(None);
                        store.active_sessions.set(dtos.into_iter().map(|s| DeviceSessionItem {
                            id: s.id.to_string(),
                            device_name: s.device_name,
                            platform: s.platform,
                            ip: s.last_ip.unwrap_or_default(),
                            last_used_at: Some(s.last_used_at),
                            current: s.current,
                        }).collect());
                    });
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.sessions_loading.set(false);
                        store.sessions_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    pub fn ensure_settings_section_hydrated(store: ClientStore, sec: SettingsSection) {
        if !store.is_live_connected_untracked() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        let my_role = store
            .current_user_id
            .get_untracked()
            .and_then(|id| {
                store
                    .member_index_memo
                    .with_untracked(|idx| idx.by_id(id).map(|m| m.role.clone()))
            })
            .or_else(|| {
                store
                    .workspaces
                    .with_untracked(|ws| ws.iter().find(|w| w.id == ws_id).map(|w| w.role.clone()))
            });
        let is_ws_admin = matches!(my_role.as_deref(), Some("owner" | "admin"));
        match sec {
            SettingsSection::Account if store.active_sessions.with_untracked(Vec::is_empty) => fetch_active_sessions(store),
            SettingsSection::Notifications
            | SettingsSection::Appearance
            | SettingsSection::Messages
            | SettingsSection::Language
            | SettingsSection::Shortcuts => {
                crate::live_api_ext::fetch_preferences(store);
            }
            SettingsSection::Privacy => {
                crate::live_api_ext::fetch_preferences(store);
                crate::live_api_ext::fetch_personal_exports(store);
            }
            SettingsSection::About => {
                crate::live_api_ext::fetch_client_config(store);
                crate::live_api_ext::refresh_local_cache_size(store);
            }
            SettingsSection::Members => {
                if is_ws_admin
                    && store.workspace_invites.with_untracked(Vec::is_empty)
                    && !store.invites_loading.get_untracked()
                {
                    fetch_workspace_invites(store);
                }
                if is_ws_admin
                    && store.workspace_guests.with_untracked(Vec::is_empty)
                    && !store.guests_loading.get_untracked()
                {
                    crate::live_api_ext::fetch_workspace_guests(store);
                }
            }
            SettingsSection::LiveSupport => {
                if is_ws_admin {
                    crate::support_api::hydrate_support_config(store);
                }
            }
            SettingsSection::Developer => {
                crate::integrations_api::load_workspace_bots(store);
                crate::integrations_api::load_custom_slash_commands(store);
            }
            SettingsSection::DataExport => {
                crate::live_api_ext::fetch_workspace_exports(store);
                crate::live_api_ext::fetch_workspace_imports(store);
            }
            SettingsSection::AuditLogs => {
                if store.audit_logs.with_untracked(Vec::is_empty) {
                    fetch_audit_logs(store);
                }
                crate::live_api_ext::fetch_workspace_exports(store);
            }
            SettingsSection::Billing
                if !store.is_mobile_store_billing_hidden_untracked()
                    && store.workspace_billing.with_untracked(Option::is_none)
                    && !store.billing_loading.get_untracked() =>
            {
                fetch_workspace_billing(store);
            }
            SettingsSection::Workspace => {
                if !store.is_mobile_store_billing_hidden_untracked()
                    && store.billing_summary.with_untracked(|b| b.plan_tier.is_empty())
                    && !store.billing_loading.get_untracked()
                {
                    fetch_workspace_billing(store);
                }
                if is_ws_admin
                    && store.sso_config.with_untracked(Option::is_none)
                    && !store.sso_busy.get_untracked()
                {
                    crate::live_api_ext::fetch_workspace_sso_and_scim(store);
                }
                if is_ws_admin && store.integration_templates.with_untracked(Vec::is_empty) {
                    crate::live_api_ext::fetch_integration_templates(store);
                }
            }
            _ => {}
        }
    }
    pub fn fetch_more_audit_logs(store: ClientStore) {
        if !store.is_live_connected_untracked() || store.audit_loading.get_untracked() { return; }
        let Some(before_id) = store.audit_last_id.get_untracked() else { return };
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() { return; }
        let (sgen, me_id) = (current_session_generation(), store.current_user_id.get_untracked());
        let seq = store.audit_fetch_seq.get_untracked().wrapping_add(1);
        batch(|| {
            store.audit_fetch_seq.set(seq);
            store.audit_loading.set(true);
            store.audit_load_error.set(None);
        });
        let path = build_audit_logs_query_path(store, ws_id, 50, Some(before_id));
        spawn_app(async move {
            let res = authed_request_typed::<Vec<AuditLogDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || store.audit_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let mapped = map_audit_dtos(store, &dtos, store.locale.get_untracked());
                    batch(|| {
                        store.audit_loading.set(false);
                        store.audit_load_error.set(None);
                        store.audit_has_more.set(dtos.len() >= 50);
                        if let Some(lid) = dtos.last().map(|d| d.id) { store.audit_last_id.set(Some(lid)); }
                        store.audit_logs.update(|logs| {
                            let mut seen: HashSet<String> = logs.iter().map(|e| e.id.clone()).collect();
                            for item in mapped {
                                if logs.len() >= 1_000 { break; }
                                if seen.insert(item.id.clone()) { logs.push(item); }
                            }
                        });
                    });
                }
                Err(e) => {
                    let msg = e.localized(store.locale.get_untracked());
                    batch(|| {
                        store.audit_loading.set(false);
                        store.audit_load_error.set(Some(msg));
                    });
                }
            }
        });
    }
    pub(crate) enum AuditExportFetchOutcome {
        Offline,
        Stale,
        Loaded(Vec<AuditLogItem>),
        Failed(ApiClientError),
    }

    pub(crate) async fn fetch_filtered_audit_logs_for_export(store: ClientStore) -> AuditExportFetchOutcome {
        if !store.is_live_connected_untracked() {
            return AuditExportFetchOutcome::Offline;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            return AuditExportFetchOutcome::Offline;
        }
        let (sgen, me_id, locale) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.locale.get_untracked(),
        );
        let query_snap = AuditLogsQuerySnapshot::capture(store, ws_id);
        let mut all = Vec::new();
        let mut before_id: Option<i64> = None;
        for _ in 0..10 {
            let path = query_snap.build_path(100, before_id);
            let dtos = match authed_request_typed::<Vec<AuditLogDto>>(store, "GET", &path, None).await {
                Ok(dtos) => dtos,
                Err(err) => {
                    if current_session_generation() != sgen
                        || store.current_user_id.get_untracked() != me_id
                        || store.active_workspace_id.get_untracked() != ws_id
                    {
                        return AuditExportFetchOutcome::Stale;
                    }
                    return AuditExportFetchOutcome::Failed(err);
                }
            };
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return AuditExportFetchOutcome::Stale;
            }
            let n = dtos.len();
            before_id = dtos.last().map(|d| d.id);
            all.extend(map_audit_dtos(store, &dtos, locale));
            if n < 100 || all.len() >= 1_000 { break; }
        }
        AuditExportFetchOutcome::Loaded(all)
    }

    pub(crate) fn handle_not_channel_member_error(
        store: ClientStore,
        sgen: u64,
        me_id: Option<Uuid>,
        ws_id: Uuid,
        channel_id: Uuid,
        req_seq: u64,
    ) -> bool {
        if current_session_generation() != sgen
            || store.current_user_id.get_untracked() != me_id
            || store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
            || store.channel_rejoin_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
            || (!ws_id.is_nil()
                && store.workspace_wildcard_grant_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) > req_seq))
        {
            return false;
        }
        store.purge_channel_state(channel_id);
        true
    }
    pub(crate) fn plan_channel_fetch_limit(cached_count: usize, cached_max_seq: i64, channel_last_seq: i64) -> (usize, bool) {
        if cached_count == 0 {
            return (80, true);
        }
        // Stale-while-revalidate: never flash a loading spinner over already-hydrated messages.
        // Choose a compact tail window when the local cache is already up-to-date or within a
        // small delta so edits, reactions, deletions, and new messages reconcile cleanly with
        // minimal payload, preserving older cached history below the fetched tail window.
        let limit = if channel_last_seq > 0 && cached_max_seq >= channel_last_seq {
            30
        } else if cached_max_seq > 0 && channel_last_seq > cached_max_seq && (channel_last_seq - cached_max_seq) <= 30 {
            40
        } else {
            80
        };
        (limit, false)
    }
    pub fn fetch_channel_messages(store: ClientStore, channel_id: Uuid, prev_read_seq_for_divider: Option<i64>) {
        if !store.is_live_connected() { return; }
        let (sgen, me_id, ws_id, req_seq, initial_send_seq) = (
            current_session_generation(),
            store.current_user_id.get(),
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
            store.channel_send_seq.get_untracked(),
        );
        let (cached_count, cached_max_seq) = store.messages.with_untracked(|ms| {
            let mut cnt = 0usize;
            let mut max_seq = 0i64;
            for m in ms {
                if m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox {
                    cnt += 1;
                    max_seq = max_seq.max(m.seq);
                }
            }
            (cnt, max_seq)
        });
        let channel_seq_meta = store.channels.with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| (c.last_seq, c.cleared_before_seq))
        });
        let (channel_last_seq, known_cleared) = match channel_seq_meta {
            Some((last_seq, cleared_before)) => {
                (last_seq, last_seq == 0 || cleared_before >= last_seq)
            }
            None => (0, false),
        };
        let (fetch_limit, show_spinner) =
            plan_channel_fetch_limit(cached_count, cached_max_seq, channel_last_seq);
        if show_spinner && !known_cleared {
            store.history_loading.set(true);
        }
        spawn_app(async move {
            let locale = store.locale.get();
            match authed_request_typed::<MessagePageDto>(store, "GET", &format!("/v1/channels/{channel_id}/messages?limit={fetch_limit}"), None).await {
                Ok(page) => {
                    let valid = || {
                        current_session_generation() == sgen
                            && store.current_user_id.get_untracked() == me_id
                            && store.active_channel_id.get_untracked() == channel_id
                            && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                    };
                    if !valid() {
                        if current_session_generation() == sgen
                            && store.active_channel_id.get_untracked() == channel_id
                        {
                            store.history_loading.set(false);
                        }
                        return;
                    }
                    let has_more = page.has_more;
                    let (mut raw_dtos, mut fetched) = map_messages_off_engine(page.messages, locale, true).await;
                    if !valid() {
                        if current_session_generation() == sgen
                            && store.active_channel_id.get_untracked() == channel_id
                        {
                            store.history_loading.set(false);
                        }
                        return;
                    }
                    let cleared_floor = store.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == channel_id)
                            .map_or(0, |c| c.cleared_before_seq)
                    });
                    if cleared_floor > 0 {
                        raw_dtos.retain(|m| m.seq > cleared_floor);
                        fetched.retain(|m| m.seq > cleared_floor);
                    }
                    let dto_clients: HashMap<Uuid, Uuid> = raw_dtos.iter().map(|m| (m.id, m.client_msg_id)).collect();
                    let client_ids: HashSet<Uuid> = raw_dtos.iter().map(|m| m.client_msg_id).collect();
                    let fetched_ids: HashSet<Uuid> = fetched.iter().map(|m| m.id).collect();
                    let fetched_min_seq = fetched.iter().map(|m| m.seq).min().unwrap_or(0);
                    let max_seq = fetched.iter().map(|m| m.seq).max().unwrap_or(0);
                    let jump_active = store.scroll_to_message_request.get_untracked().is_some()
                        || store.jump_context_loading.get_untracked().is_some();
                    if store.channel_has_newer_gap.get_untracked() == Some(channel_id) {
                        // Do not clobber a deep-archive jump window with a stale latest-page response.
                        store.history_loading.set(false);
                        return;
                    }
                    let preserve_older_tail =
                        (fetch_limit < 80 || jump_active) && !fetched.is_empty() && fetched_min_seq > 0;
                    hydrate_meeting_cards_from_dtos(store, &raw_dtos);
                    prefetch_messages_media(store, &fetched);
                    store.messages.with_untracked(|existing| {
                        preserve_client_keys(existing, &mut fetched, &dto_clients);
                    });
                    // Filter newly fetched messages against recently deleted IDs (L4) before
                    // comparing with in-memory state so deleted messages/replies never resurrect.
                    fetched.retain(|m| {
                        !store.recently_deleted_message_ids.with(|d| {
                            d.contains(&m.id)
                                || m.parent_id.is_some_and(|p| d.contains(&p))
                                || m.client_key.is_some_and(|ck| d.contains(&ck))
                        })
                    });
                    sort_channel_messages(&mut fetched);
                    let msgs_unchanged = store.messages.with_untracked(|existing| {
                        store.recently_deleted_message_ids.with(|deleted| {
                            reconciled_channel_messages_unchanged(
                                existing,
                                channel_id,
                                &fetched,
                                &fetched_ids,
                                &client_ids,
                                cleared_floor,
                                fetched_min_seq,
                                preserve_older_tail,
                                deleted,
                            )
                        })
                    });
                    crate::local_cache::cache_channel_messages_dtos_and_items_at(channel_id, raw_dtos, &fetched, req_seq);
                    batch(|| {
                        if !preserve_older_tail || !has_more {
                            store.has_more_history.set(has_more);
                        }
                        store.history_more_confirmed.set(true);
                        store.history_load_error.set(false);
                        if store
                            .pending_unread_read_seq
                            .get_untracked()
                            .is_some_and(|(cid, _)| cid == channel_id)
                        {
                            store.pending_unread_read_seq.set(None);
                        }
                        if let Some(prev_seq) = prev_read_seq_for_divider
                            && store.channel_send_seq.get_untracked() == initial_send_seq
                            && !jump_active
                            && store.highlighted_message_id.get_untracked().is_none()
                        {
                            let new_unread = fetched.iter().find(|m| m.seq > prev_seq).map(|m| m.id);
                            let changed = store.first_unread_message_id.get_untracked() != new_unread;
                            store.first_unread_message_id.set(new_unread);
                            if changed
                                && new_unread.is_some()
                                && !store.show_scroll_to_bottom.get_untracked()
                            {
                                store.channel_scroll_anchors.update(|m| {
                                    m.remove(&channel_id);
                                });
                                store.channel_open_seq.set(store.channel_open_seq.get_untracked().wrapping_add(1));
                            }
                        }
                        if !msgs_unchanged {
                            store.messages.update(|existing| {
                                existing.retain(|m| {
                                    !fetched_ids.contains(&m.id)
                                        && !store.recently_deleted_message_ids.with(|d| {
                                            d.contains(&m.id)
                                                || m.parent_id.is_some_and(|p| d.contains(&p))
                                                || m.client_key.is_some_and(|ck| d.contains(&ck))
                                        })
                                        && (m.channel_id != channel_id
                                            || m.parent_id.is_some()
                                            || (m.pending_outbox
                                                && !client_ids.contains(&m.id)
                                                && !m.client_key.is_some_and(|ck| client_ids.contains(&ck)))
                                            || (preserve_older_tail && m.seq > cleared_floor && m.seq < fetched_min_seq)
                                            || (max_seq > 0 && m.seq > max_seq))
                                });
                                existing.extend(fetched);
                                sort_channel_messages(existing);
                            });
                        }
                        if max_seq > 0
                            && store.channels.with_untracked(|chs| {
                                chs.iter().any(|c| c.id == channel_id && c.last_seq < max_seq)
                            })
                        {
                            update_vec_item(store.channels, |c| c.id == channel_id, |c| {
                                c.last_seq = c.last_seq.max(max_seq);
                            });
                        }
                        store.retain_recent_channels_in_memory(channel_id);
                        store.history_loading.set(false);
                    });
                    let app_active =
                        nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active;
                    let desktop_focused = store.desktop_window_focused.get_untracked();
                    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
                    let viewing_tail_now = app_active
                        && desktop_focused
                        && !store.settings_open.get_untracked()
                        && store.rail_view.get_untracked() == RailView::Home
                        && (!is_compact || store.mobile_chat_open.get_untracked())
                        && !store.show_scroll_to_bottom.get_untracked()
                        && !jump_active
                        && store.channel_has_newer_gap.get_untracked() != Some(channel_id);
                    if viewing_tail_now && store.needs_channel_read_sync(channel_id) {
                        // Full tail read covers both `max_seq` of root messages and any
                        // trailing thread-reply/deleted seqs up to `ch.last_seq`, and also
                        // retries if a previous optimistic `PUT /read` was unconfirmed.
                        crate::live_api_ext::mark_channel_read_live(store, channel_id);
                    }
                    return;
                }
                Err(err) if err.code == "not_channel_member" => {
                    if current_session_generation() == sgen && store.active_channel_id.get_untracked() == channel_id {
                        store.history_loading.set(false);
                    }
                    handle_not_channel_member_error(store, sgen, me_id, ws_id, channel_id, req_seq);
                    return;
                }
                Err(_) => {}
            }
            if current_session_generation() == sgen && store.active_channel_id.get_untracked() == channel_id {
                store.history_loading.set(false);
            }
        });
    }
    pub fn catch_up_channel_messages_after_seq(store: ClientStore, channel_id: Uuid) {
        catch_up_channel_messages_after_seq_inner(store, channel_id, None);
    }
    fn catch_up_channel_messages_after_seq_inner(
        store: ClientStore,
        channel_id: Uuid,
        sync_gen: Option<u64>,
    ) {
        if !store.is_live_connected_untracked() {
            if let Some(g) = sync_gen {
                store.end_reconnect_sync_indicator(g);
            }
            return;
        }
        let (sgen, me_id, ws_id, req_seq) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        let mut cursor = if channel_id.is_nil() { 0 } else {
            store.messages.with_untracked(|ms| ms.iter().filter(|m| m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox).map(|m| m.seq).max().unwrap_or(0))
        };
        let in_archive_gap_start =
            !channel_id.is_nil() && store.channel_has_newer_gap.get_untracked() == Some(channel_id);
        if !channel_id.is_nil() && cursor <= 0 && !in_archive_gap_start {
            fetch_channel_messages(store, channel_id, None);
        }
        spawn_app(async move {
            struct SyncIndicatorGuard(ClientStore, Option<u64>);
            impl Drop for SyncIndicatorGuard {
                fn drop(&mut self) {
                    if let Some(g) = self.1 {
                        self.0.end_reconnect_sync_indicator(g);
                    }
                }
            }
            let _sync_guard = SyncIndicatorGuard(store, sync_gen);
            let locale = store.locale.get_untracked();
            let after_fut = async move {
                if channel_id.is_nil() || cursor <= 0 || in_archive_gap_start { return; }
                let (mut caught, mut dtos, mut client_ids) = (Vec::new(), Vec::new(), HashSet::new());
                let valid = || {
                    current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id
                        && store.active_channel_id.get_untracked() == channel_id
                        && store.channel_has_newer_gap.get_untracked() != Some(channel_id)
                        && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                };
                for _ in 0..20 {
                    let page = match authed_request_typed::<MessagePageDto>(store, "GET", &format!("/v1/channels/{channel_id}/messages?limit=100&after_seq={cursor}"), None).await {
                        Ok(p) => p,
                        Err(err) if err.code == "not_channel_member" => {
                            handle_not_channel_member_error(store, sgen, me_id, ws_id, channel_id, req_seq);
                            return;
                        }
                        Err(_) => break,
                    };
                    if !valid() || page.messages.is_empty() { break; }
                    client_ids.extend(page.messages.iter().map(|d| d.client_msg_id));
                    let has_more = page.has_more;
                    let (raw_dtos, newer) = map_messages_off_engine(page.messages, locale, false).await;
                    if !valid() { break; }
                    let page_max = newer.iter().map(|m| m.seq).max().unwrap_or(cursor);
                    prefetch_messages_media(store, &newer);
                    caught.extend(newer);
                    dtos.extend(raw_dtos);
                    if !has_more || page_max <= cursor { break; }
                    cursor = page_max;
                }
                if !caught.is_empty() && valid() {
                    caught.retain(|m| {
                        !store.recently_deleted_message_ids.with(|d| {
                            d.contains(&m.id)
                                || m.parent_id.is_some_and(|p| d.contains(&p))
                                || m.client_key.is_some_and(|ck| d.contains(&ck))
                        })
                    });
                    dtos.retain(|d| {
                        !store.recently_deleted_message_ids.with(|del| {
                            del.contains(&d.id)
                                || d.parent_id.is_some_and(|p| del.contains(&p))
                                || del.contains(&d.client_msg_id)
                        })
                    });
                }
                if !caught.is_empty() && valid() {
                    let dto_clients: HashMap<Uuid, Uuid> = dtos.iter().map(|m| (m.id, m.client_msg_id)).collect();
                    hydrate_meeting_cards_from_dtos(store, &dtos);
                    crate::local_cache::cache_channel_messages_dtos_and_items_at(channel_id, dtos, &caught, req_seq);
                    let ids: HashSet<Uuid> = caught.iter().map(|m| m.id).collect();
                    store.messages.update(|all| {
                        preserve_client_keys(all, &mut caught, &dto_clients);
                        all.retain(|e| {
                            !ids.contains(&e.id)
                                && !(e.pending_outbox
                                    && (client_ids.contains(&e.id)
                                        || e.client_key.is_some_and(|ck| client_ids.contains(&ck))))
                        });
                        all.extend(caught);
                        sort_channel_messages(all);
                    });
                    store.enforce_channel_ram_cap(channel_id);
                }
                // Reconcile the visible tail (<= 50 latest root messages) so edits, deletions,
                // and reaction updates that occurred on pre-disconnect messages (`seq <= cursor`)
                // are synchronized cleanly after WS reconnect, while protecting newer realtime WS
                // messages arriving during the HTTP fetch and evicting stale un-reconciled older
                // history outside the reconciled tail window.
                let pre_tail_max_seq = store.messages.with_untracked(|all| {
                    all.iter()
                        .filter(|m| m.channel_id == channel_id && !m.pending_outbox)
                        .map(|m| m.seq)
                        .max()
                        .unwrap_or(0)
                });
                if valid()
                    && let Ok(tail_page) = authed_request_typed::<MessagePageDto>(
                        store,
                        "GET",
                        &format!("/v1/channels/{channel_id}/messages?limit=50"),
                        None,
                    )
                    .await
                    && valid()
                {
                    let tail_has_more = tail_page.has_more;
                    let (mut tail_dtos, mut tail_items) =
                        map_messages_off_engine(tail_page.messages, locale, false).await;
                    if valid() {
                        tail_items.retain(|m| {
                            !store.recently_deleted_message_ids.with(|d| {
                                d.contains(&m.id)
                                    || m.parent_id.is_some_and(|p| d.contains(&p))
                                    || m.client_key.is_some_and(|ck| d.contains(&ck))
                            })
                        });
                        tail_dtos.retain(|d| {
                            !store.recently_deleted_message_ids.with(|del| {
                                del.contains(&d.id)
                                    || d.parent_id.is_some_and(|p| del.contains(&p))
                                    || del.contains(&d.client_msg_id)
                            })
                        });
                        let tail_clients: HashSet<Uuid> =
                            tail_dtos.iter().map(|d| d.client_msg_id).collect();
                        let dto_clients: HashMap<Uuid, Uuid> =
                            tail_dtos.iter().map(|d| (d.id, d.client_msg_id)).collect();
                        let active_thread_root = store.active_thread_root_id.get_untracked();
                        hydrate_meeting_cards_from_dtos(store, &tail_dtos);
                        prefetch_messages_media(store, &tail_items);
                        if !tail_dtos.is_empty() {
                            crate::local_cache::cache_channel_messages_dtos_and_items_at(
                                channel_id,
                                tail_dtos,
                                &tail_items,
                                req_seq,
                            );
                        }
                        let tail_max_seq = tail_items.iter().map(|m| m.seq).max().unwrap_or(0);
                        batch(|| {
                            store.messages.update(|all| {
                                reconcile_reconnect_tail_messages(
                                    all,
                                    channel_id,
                                    pre_tail_max_seq,
                                    tail_has_more,
                                    tail_items,
                                    &dto_clients,
                                    &tail_clients,
                                    active_thread_root,
                                );
                            });
                            let synced_max_seq = tail_max_seq.max(cursor);
                            if synced_max_seq > 0
                                && store.channels.with_untracked(|chs| {
                                    chs.iter().any(|c| c.id == channel_id && c.last_seq < synced_max_seq)
                                })
                            {
                                update_vec_item(store.channels, |c| c.id == channel_id, |c| {
                                    c.last_seq = c.last_seq.max(synced_max_seq);
                                });
                            }
                            if store.active_channel_id.get_untracked() == channel_id {
                                store.has_more_history.set(tail_has_more);
                                store.history_more_confirmed.set(true);
                                store.history_load_error.set(false);
                                if store.channel_has_newer_gap.get_untracked() == Some(channel_id) {
                                    store.channel_has_newer_gap.set(None);
                                }
                            }
                        });
                        store.enforce_channel_ram_cap(channel_id);
                    }
                }
            };
            let ch_fut = async move {
                if ws_id.is_nil() { None } else { authed_request_typed::<Vec<ChannelDto>>(store, "GET", &format!("/v1/workspaces/{ws_id}/channels"), None).await.ok() }
            };
            let ((), ch_opt) = join2(after_fut, ch_fut).await;
            if current_session_generation() != sgen || store.current_user_id.get_untracked() != me_id { return; }
            if ws_id.is_nil() {
                if store.active_workspace_id.get_untracked().is_nil() { refresh_workspaces_and_hydrate(store, None); }
            } else if let Some(ch_dtos) = ch_opt && store.active_workspace_id.get_untracked() == ws_id {
                reconcile_workspace_channels(store, ws_id, ch_dtos, me_id, None, false, req_seq);
            }
            if nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active {
                store.mark_active_channel_read_if_visible();
            }
        });
    }
    /// Loads the message context window directly around `target_id` (using `GET /v1/messages/{id}`
    /// when `known_seq` is unavailable and a single `before_seq = seq + 36, limit = 80` page) so
    /// jumping to messages arbitrarily far back in history (Mentions, Later, Saved, Pinned, Search,
    /// Files, Quote Replies) resolves in 1–2 requests without 50-by-50 pagination or RAM-cap loops.
    pub fn fetch_message_jump_context(
        store: ClientStore,
        channel_id: Uuid,
        target_id: Uuid,
        known_seq: Option<i64>,
    ) {
        if !store.is_live_connected_untracked() || channel_id.is_nil() {
            return;
        }
        if store.jump_context_loading.get_untracked() == Some(target_id) {
            return;
        }
        let mut jump_req_seq = store.next_jump_context_req_seq();
        let (sgen, me_id, req_seq, locale) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
            store.locale.get_untracked(),
        );
        store.jump_context_loading.set(Some(target_id));
        spawn_app(async move {
            let mut active_loading_id = target_id;
            let clear_loading = |id: Uuid| {
                if store.jump_context_loading.get_untracked() == Some(id) {
                    store.jump_context_loading.set(None);
                }
            };
            let request_valid = |seq: u64| {
                current_session_generation() == sgen
                    && store.current_user_id.get_untracked() == me_id
                    && store.is_latest_jump_context_req(seq)
            };

            let mut eff_cid = channel_id;
            let mut eff_target = target_id;
            let mut eff_seq = known_seq.filter(|&s| s > 0);

            // Step 1: When `seq` is unknown (e.g. quoted reply or file origin not in RAM),
            // resolve the exact message metadata via `GET /v1/messages/{target_id}`.
            if eff_seq.is_none() {
                match authed_request_typed::<MessageDto>(
                    store,
                    "GET",
                    &format!("/v1/messages/{target_id}"),
                    None,
                )
                .await
                {
                    Ok(dto) => {
                        if !request_valid(jump_req_seq) {
                            return;
                        }
                        if dto.channel_id != eff_cid && !dto.channel_id.is_nil() {
                            let belongs_to_active_ws = store
                                .channels
                                .with_untracked(|chs| chs.iter().any(|c| c.id == dto.channel_id));
                            if !belongs_to_active_ws {
                                clear_loading(active_loading_id);
                                if store.scroll_to_message_request.get_untracked()
                                    == Some(target_id)
                                {
                                    store.scroll_to_message_request.set(None);
                                }
                                store.toast_warn("jumpMessageUnavailableToast");
                                return;
                            }
                            eff_cid = dto.channel_id;
                            if store.active_channel_id.get_untracked() != eff_cid {
                                store.select_channel_for_jump(eff_cid);
                                // Allocate a fresh monotonic jump seq (never rewind) and restore
                                // root scroll/highlight cleared by `select_channel_for_jump`.
                                jump_req_seq = store.next_jump_context_req_seq();
                                batch(|| {
                                    store.jump_context_loading.set(Some(active_loading_id));
                                    if dto.parent_id.is_none() {
                                        store.scroll_to_message_request.set(Some(target_id));
                                        store.trigger_message_highlight(target_id);
                                    }
                                });
                            }
                        }
                        if let Some(root_id) = dto.parent_id {
                            // Target turned out to be a thread reply: open its thread and target the root in main stream.
                            eff_target = root_id;
                            active_loading_id = root_id;
                            batch(|| {
                                store.jump_context_loading.set(Some(root_id));
                                store.open_thread(root_id);
                                store.thread_scroll_to_message_request.set(Some(target_id));
                                store.scroll_to_message_request.set(Some(root_id));
                                store.trigger_message_highlight(target_id);
                            });
                            let root_seq_local = store.messages.with_untracked(|all| {
                                all.iter()
                                    .find(|m| m.channel_id == eff_cid && m.parent_id.is_none() && m.id == root_id && m.seq > 0)
                                    .map(|m| m.seq)
                            });
                            if root_seq_local.is_some() {
                                clear_loading(active_loading_id);
                                return;
                            }
                            match authed_request_typed::<MessageDto>(
                                store,
                                "GET",
                                &format!("/v1/messages/{root_id}"),
                                None,
                            )
                            .await
                            {
                                Ok(root_dto) => {
                                    if !request_valid(jump_req_seq) {
                                        return;
                                    }
                                    eff_seq = (root_dto.seq > 0).then_some(root_dto.seq);
                                }
                                Err(err) => {
                                    if request_valid(jump_req_seq) {
                                        clear_loading(active_loading_id);
                                        if store.scroll_to_message_request.get_untracked()
                                            == Some(root_id)
                                        {
                                            store.scroll_to_message_request.set(None);
                                        }
                                        if matches!(err.status, 403 | 404 | 410) {
                                            store.toast_warn("jumpMessageUnavailableToast");
                                        }
                                    }
                                    return;
                                }
                            }
                        } else if dto.seq > 0 {
                            eff_seq = Some(dto.seq);
                        }
                    }
                    Err(err) => {
                        if request_valid(jump_req_seq) {
                            clear_loading(active_loading_id);
                            if store.scroll_to_message_request.get_untracked() == Some(target_id) {
                                store.scroll_to_message_request.set(None);
                            }
                            if matches!(err.status, 403 | 404 | 410) {
                                store.toast_warn("jumpMessageUnavailableToast");
                            }
                        }
                        return;
                    }
                }
            }

            if !request_valid(jump_req_seq)
                || store.active_channel_id.get_untracked() != eff_cid
                || store.channel_purge_seq.with(|m| m.get(&eff_cid).copied().unwrap_or(0) > req_seq)
            {
                if request_valid(jump_req_seq) {
                    clear_loading(active_loading_id);
                }
                return;
            }

            // Already materialized in RAM (e.g. from SQLite cache hydration or concurrent fetch).
            let already_in_ram = store.messages.with_untracked(|all| {
                all.iter()
                    .any(|m| m.channel_id == eff_cid && m.parent_id.is_none() && m.id == eff_target)
            });
            if already_in_ram {
                clear_loading(active_loading_id);
                if store.channel_has_newer_gap.get_untracked() != Some(eff_cid) {
                    crate::live_api_ext::mark_channel_read_live(store, eff_cid);
                } else if let Some(seq) = eff_seq {
                    crate::live_api_ext::mark_channel_read_up_to_live(store, eff_cid, Some(seq));
                }
                return;
            }

            let Some(target_seq) = eff_seq else {
                clear_loading(active_loading_id);
                if store.scroll_to_message_request.get_untracked() == Some(eff_target) {
                    store.scroll_to_message_request.set(None);
                }
                store.toast_warn("jumpMessageUnavailableToast");
                return;
            };

            // Step 2: Fetch a single 80-message window centered around `target_seq`
            // (~35 newer + target + ~44 older) so deep-archive jumps finish in 1 round-trip.
            let before_seq = target_seq.saturating_add(36);
            let Ok(page) = authed_request_typed::<MessagePageDto>(
                store,
                "GET",
                &format!("/v1/channels/{eff_cid}/messages?limit=80&before_seq={before_seq}"),
                None,
            )
            .await
            else {
                if request_valid(jump_req_seq) {
                    clear_loading(active_loading_id);
                    if store.scroll_to_message_request.get_untracked() == Some(eff_target) {
                        store.scroll_to_message_request.set(None);
                    }
                }
                return;
            };

            let has_more = page.has_more;
            let (raw_dtos, mut fetched) = map_messages_off_engine(page.messages, locale, false).await;
            if !request_valid(jump_req_seq)
                || store.active_channel_id.get_untracked() != eff_cid
                || store.channel_purge_seq.with(|m| m.get(&eff_cid).copied().unwrap_or(0) > req_seq)
            {
                if request_valid(jump_req_seq) {
                    clear_loading(active_loading_id);
                }
                return;
            }
            let cleared_floor = store.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == eff_cid)
                    .map_or(0, |c| c.cleared_before_seq)
            });
            if cleared_floor > 0 {
                fetched.retain(|m| m.seq > cleared_floor);
            }
            fetched.retain(|m| {
                !store.recently_deleted_message_ids.with(|d| {
                    d.contains(&m.id)
                        || m.parent_id.is_some_and(|p| d.contains(&p))
                        || m.client_key.is_some_and(|ck| d.contains(&ck))
                })
            });
            hydrate_meeting_cards_from_dtos(store, &raw_dtos);
            prefetch_messages_media(store, &fetched);

            let contains_target = fetched.iter().any(|m| m.id == eff_target);
            if !contains_target {
                batch(|| {
                    clear_loading(active_loading_id);
                    if store.scroll_to_message_request.get_untracked() == Some(eff_target) {
                        store.scroll_to_message_request.set(None);
                    }
                });
                store.toast_warn("jumpMessageUnavailableToast");
                return;
            }

            let window_min_seq = fetched.iter().map(|m| m.seq).min().unwrap_or(0);
            let window_max_seq = fetched.iter().map(|m| m.seq).max().unwrap_or(0);
            let (existing_min_seq, existing_max_seq) = store.messages.with_untracked(|all| {
                let mut mn = i64::MAX;
                let mut mx = 0i64;
                for m in all {
                    if m.channel_id == eff_cid && m.parent_id.is_none() && !m.pending_outbox && m.seq > 0 {
                        mn = mn.min(m.seq);
                        mx = mx.max(m.seq);
                    }
                }
                (if mn == i64::MAX { 0 } else { mn }, mx)
            });
            let ch_last_seq = store.channels.with_untracked(|chs| {
                chs.iter().find(|c| c.id == eff_cid).map_or(0, |c| c.last_seq)
            });
            let had_gap_before = store.channel_has_newer_gap.get_untracked() == Some(eff_cid);
            let (replace_existing_window, has_newer_gap_after) = resolve_jump_window_gap(
                (existing_min_seq, existing_max_seq),
                (window_min_seq, window_max_seq),
                ch_last_seq,
                had_gap_before,
            );

            batch(|| {
                if replace_existing_window {
                    store.messages.update(|existing| {
                        existing.retain(|m| {
                            m.channel_id != eff_cid || m.parent_id.is_some() || m.pending_outbox
                        });
                        existing.extend(fetched);
                        sort_channel_messages(existing);
                    });
                    store.has_more_history.set(has_more);
                    store.history_more_confirmed.set(true);
                    store.history_load_error.set(false);
                } else {
                    store.messages.update(|existing| {
                        let mut seen: HashSet<Uuid> = existing.iter().map(|e| e.id).collect();
                        let mut added = false;
                        for m in fetched {
                            if seen.insert(m.id) {
                                existing.push(m);
                                added = true;
                            }
                        }
                        if added {
                            sort_channel_messages(existing);
                        }
                    });
                    if existing_min_seq == 0 || window_min_seq < existing_min_seq {
                        store.has_more_history.set(has_more);
                        store.history_more_confirmed.set(true);
                        store.history_load_error.set(false);
                    }
                }
                if has_newer_gap_after {
                    store.channel_has_newer_gap.set(Some(eff_cid));
                    store.show_scroll_to_bottom.set(true);
                } else if store.channel_has_newer_gap.get_untracked() == Some(eff_cid) {
                    store.channel_has_newer_gap.set(None);
                }
                clear_loading(active_loading_id);
            });
            if !has_newer_gap_after {
                crate::live_api_ext::mark_channel_read_live(store, eff_cid);
            } else {
                let read_target = window_max_seq.max(target_seq);
                if read_target > 0 {
                    crate::live_api_ext::mark_channel_read_up_to_live(
                        store,
                        eff_cid,
                        Some(read_target),
                    );
                }
            }
        });
    }

    /// Computes `(replace_existing_window, has_newer_gap_after)` when landing a fetched jump
    /// window `(window_min, window_max)` onto existing channel messages `(existing_min, existing_max)`.
    /// Any non-empty existing range that does not touch the incoming jump window MUST be replaced
    /// (both backward archive jumps and forward jumps to newer history) to prevent permanent
    /// interior holes, while `has_newer_gap_after` tracks independently whether `merged_max` has
    /// reached `ch_last_seq`.
    pub(crate) fn resolve_jump_window_gap(
        existing_range: (i64, i64),
        window_range: (i64, i64),
        ch_last_seq: i64,
        had_gap_before: bool,
    ) -> (bool, bool) {
        let (existing_min, existing_max) = existing_range;
        let (window_min, window_max) = window_range;
        let touches_existing = existing_min > 0
            && window_max.saturating_add(1) >= existing_min
            && window_min <= existing_max.saturating_add(1);
        let replace_existing = existing_min > 0 && !touches_existing;
        let merged_max = if replace_existing {
            window_max
        } else {
            existing_max.max(window_max)
        };
        let has_newer_gap_after = if ch_last_seq > 0 {
            merged_max < ch_last_seq
        } else if replace_existing {
            existing_max > 0 && window_max < existing_max
        } else {
            had_gap_before && existing_max > 0 && window_max < existing_max
        };
        (replace_existing, has_newer_gap_after)
    }

    pub fn load_older_messages(store: ClientStore, channel_id: Uuid, before_seq: i64) {
        if store.history_loading.get_untracked() { return; }
        if before_seq <= 1 || !store.is_live_connected_untracked() {
            store.has_more_history.set(false);
            store.history_more_confirmed.set(true);
            store.history_load_error.set(false);
            return;
        }
        let (sgen, me_id, req_seq) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        batch(|| {
            store.history_load_error.set(false);
            store.history_loading.set(true);
        });
        spawn_app(async move {
            let locale = store.locale.get_untracked();
            if let Ok(page) = authed_request_typed::<MessagePageDto>(store, "GET", &format!("/v1/channels/{channel_id}/messages?limit=50&before_seq={before_seq}"), None).await {
                let has_more = page.has_more;
                let (older_dtos, older) = map_messages_off_engine(page.messages, locale, false).await;
                if current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != me_id
                    || store.active_channel_id.get_untracked() != channel_id
                    || store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
                {
                    if current_session_generation() == sgen
                        && store.active_channel_id.get_untracked() == channel_id
                    {
                        store.history_loading.set(false);
                    }
                    return;
                }
                hydrate_meeting_cards_from_dtos(store, &older_dtos);
                let mut older = older;
                older.retain(|m| {
                    !store.recently_deleted_message_ids.with(|d| {
                        d.contains(&m.id)
                            || m.parent_id.is_some_and(|p| d.contains(&p))
                            || m.client_key.is_some_and(|ck| d.contains(&ck))
                    })
                });
                prefetch_messages_media(store, &older);
                batch(|| {
                    store.has_more_history.set(has_more);
                    store.history_more_confirmed.set(true);
                    store.history_load_error.set(false);
                    if !older.is_empty() {
                        store.messages.update(|existing| {
                            let mut seen: HashSet<Uuid> = existing.iter().map(|e| e.id).collect();
                            let mut added = false;
                            for m in older { if seen.insert(m.id) { existing.push(m); added = true; } }
                            if added { sort_channel_messages(existing); }
                        });
                        store.enforce_channel_ram_cap(channel_id);
                    }
                    store.history_loading.set(false);
                });
                return;
            }
            if current_session_generation() == sgen && store.active_channel_id.get_untracked() == channel_id {
                // Keep `has_more_history` intact on transient network failure and surface a
                // retryable pill inside the list header instead of permanently hiding older history.
                batch(|| {
                    store.history_more_confirmed.set(true);
                    store.history_load_error.set(true);
                    store.history_loading.set(false);
                });
            }
        });
    }
    pub fn fetch_thread_replies(store: ClientStore, root_id: Uuid, channel_id: Uuid) {
        if !store.is_live_connected() { return; }
        let has_cached_replies = store.messages.with_untracked(|ms| {
            ms.iter().any(|m| m.parent_id == Some(root_id) && !m.pending_outbox)
        });
        store.thread_replies_fetching_root.set(Some(root_id));
        if !has_cached_replies {
            store.thread_replies_loading_root.set(Some(root_id));
        }
        let (sgen, me_id, ws_id, locale, req_seq, initial_open_seq, initial_send_seq) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.active_workspace_id.get_untracked(),
            store.locale.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
            store.thread_open_seq.get_untracked(),
            store.thread_send_seq.get_untracked(),
        );
        spawn_app(async move {
            let clear_loading = || {
                if store.thread_replies_loading_root.get_untracked() == Some(root_id) {
                    store.thread_replies_loading_root.set(None);
                }
                if store.thread_replies_fetching_root.get_untracked() == Some(root_id) {
                    store.thread_replies_fetching_root.set(None);
                }
            };
            let Ok(dtos) = authed_request_typed::<Vec<MessageDto>>(store, "GET", &format!("/v1/messages/{root_id}/replies"), None).await else {
                clear_loading();
                return;
            };
            let (raw_dtos, mut replies) = map_messages_off_engine(dtos, locale, false).await;
            let eff_ch = if !channel_id.is_nil() {
                channel_id
            } else {
                raw_dtos.first().map_or(Uuid::nil(), |d| d.channel_id)
            };
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != me_id
                || store.active_workspace_id.get_untracked() != ws_id
                || (!eff_ch.is_nil() && !store.is_channel_live_and_unpurged(eff_ch, req_seq))
                || store.recently_deleted_message_ids.with(|d| d.contains(&root_id))
            {
                clear_loading();
                return;
            }
            replies.retain(|m| {
                !store.recently_deleted_message_ids.with(|d| {
                    d.contains(&m.id)
                        || m.parent_id.is_some_and(|p| d.contains(&p))
                        || m.client_key.is_some_and(|ck| d.contains(&ck))
                })
            });
            let dto_clients: HashMap<Uuid, Uuid> = raw_dtos.iter().map(|m| (m.id, m.client_msg_id)).collect();
            let client_ids: HashSet<Uuid> = raw_dtos.iter().map(|m| m.client_msg_id).collect();
            let reply_ids: HashSet<Uuid> = raw_dtos.iter().map(|m| m.id).collect();
            let max_reply_seq = replies.iter().map(|m| m.seq).max().unwrap_or(0);
            hydrate_meeting_cards_from_dtos(store, &raw_dtos);
            prefetch_messages_media(store, &replies);
            crate::local_cache::cache_thread_replies_dtos_and_items_at(
                root_id,
                eff_ch,
                raw_dtos,
                &replies,
                req_seq,
            );
            batch(|| {
                store.messages.update(|all| {
                    preserve_client_keys(all, &mut replies, &dto_clients);
                    all.retain(|m| {
                        !reply_ids.contains(&m.id)
                            && (m.parent_id != Some(root_id)
                                || (m.pending_outbox
                                    && !client_ids.contains(&m.id)
                                    && !m.client_key.is_some_and(|ck| client_ids.contains(&ck)))
                                || (max_reply_seq > 0 && m.seq > max_reply_seq))
                    });
                    all.extend(replies);
                    sort_channel_messages(all);
                });
                clear_loading();
                if store.active_thread_root_id.get_untracked() == Some(root_id)
                    && store.thread_open_seq.get_untracked() == initial_open_seq
                    && store.thread_send_seq.get_untracked() == initial_send_seq
                    && !store.thread_show_scroll_to_bottom.get_untracked()
                    && store.thread_scroll_to_message_request.get_untracked().is_none()
                {
                    store.thread_scroll_to_bottom_animate.set(false);
                    store.thread_scroll_to_bottom_seq.set(
                        store.thread_scroll_to_bottom_seq.get_untracked().wrapping_add(1),
                    );
                }
            });
            if !eff_ch.is_nil() {
                store.enforce_channel_ram_cap(eff_ch);
            }
            if nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active
                && (store.right_panel.get_untracked() == RightPanel::Thread
                    || store.rail_view.get_untracked() == RailView::Threads)
                && store.active_thread_root_id.get_untracked() == Some(root_id)
            {
                crate::live_api_ext::mark_thread_read(store, root_id);
            }
        });
    }

    /// Extracts a `StructuredCardDto` from `body["card"]`, or synthesizes a `kv_summary` card
    /// from legacy `body["blocks"]` (Slack attachments / GitHub / GitLab / Linear / Sentry)
    /// so all persisted and live webhook messages render consistently as structured cards.
    pub(crate) fn extract_structured_card_from_body(
        body: &serde_json::Value,
    ) -> Option<oarchat_protocol::StructuredCardDto> {
        if let Some(val) = body.get("card")
            && let Ok(mut card) =
                serde_json::from_value::<oarchat_protocol::StructuredCardDto>(val.clone())
        {
            card.url = card
                .url
                .as_deref()
                .map(str::trim)
                .filter(|u| crate::stream_cards::is_safe_http_card_url(u))
                .map(ToString::to_string);
            return Some(card);
        }
        let blocks = body.get("blocks").and_then(|v| v.as_array())?;
        if blocks.is_empty() {
            return None;
        }
        let mut title = String::new();
        let mut subtitle = None::<String>;
        let mut badge = None::<String>;
        let mut tone = None::<String>;
        let mut url = None::<String>;
        let mut fields = Vec::new();
        for b in blocks {
            let Some(obj) = b.as_object() else { continue };
            let btype = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if !matches!(btype, "card" | "callout") {
                continue;
            }
            if title.is_empty()
                && let Some(t) = obj
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                title = t.chars().take(120).collect();
            }
            if badge.is_none()
                && let Some(st) = obj
                    .get("status")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                badge = Some(st.chars().take(32).collect());
                if tone.is_none() {
                    tone = match st.to_ascii_lowercase().as_str() {
                        s if s.contains("error") || s.contains("fail") || s.contains("danger") => {
                            Some("danger".to_string())
                        }
                        s if s.contains("warn") => Some("warning".to_string()),
                        s if s.contains("success") || s.contains("merged") || s.contains("good") => {
                            Some("success".to_string())
                        }
                        _ => Some("accent".to_string()),
                    };
                }
            }
            if tone.is_none()
                && let Some(tn) = obj
                    .get("tone")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                tone = Some(tn.to_ascii_lowercase());
            }
            if url.is_none()
                && let Some(u) = obj
                    .get("url")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| crate::stream_cards::is_safe_http_card_url(s))
            {
                url = Some(u.to_string());
            }
            if subtitle.is_none()
                && let Some(txt) = obj
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            {
                subtitle = Some(txt.chars().take(240).collect());
            }
            if let Some(arr) = obj.get("fields").and_then(|v| v.as_array()) {
                for f in arr {
                    if fields.len() >= 8 {
                        break;
                    }
                    let lbl = f
                        .get("label")
                        .or_else(|| f.get("title"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let val = f
                        .get("value")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if !lbl.is_empty() || !val.is_empty() {
                        fields.push(oarchat_protocol::CardFieldDto {
                            label: if lbl.is_empty() {
                                "Info".to_string()
                            } else {
                                lbl.chars().take(64).collect()
                            },
                            value: if val.is_empty() {
                                "-".to_string()
                            } else {
                                val.chars().take(240).collect()
                            },
                        });
                    }
                }
            }
        }
        if title.is_empty() {
            let sub = subtitle.take()?;
            title = sub.chars().take(120).collect();
        }
        Some(oarchat_protocol::StructuredCardDto {
            template: oarchat_protocol::CARD_TEMPLATE_KV_SUMMARY.to_string(),
            tone: tone.or_else(|| Some("neutral".to_string())),
            title,
            subtitle,
            badge,
            url,
            fields,
            ..Default::default()
        })
    }

    pub(crate) fn hydrate_meeting_cards_from_dtos(store: ClientStore, dtos: &[MessageDto]) {
        let mut parsed: Vec<(Uuid, Uuid, oarchat_protocol::models::MeetingCardDto)> = Vec::new();
        let mut parsed_nb: Vec<(Uuid, Uuid, oarchat_protocol::notebook::NotebookCardDto)> = Vec::new();
        let mut parsed_sc: Vec<(Uuid, Uuid, oarchat_protocol::StructuredCardDto)> = Vec::new();
        let mut parsed_em: Vec<(Uuid, Uuid, oarchat_protocol::EmailMessageMetaDto)> = Vec::new();
        let mut parsed_internal: Vec<(Uuid, Uuid)> = Vec::new();
        let mut parsed_icons: Vec<(Uuid, Uuid, String)> = Vec::new();
        let mut parsed_an: Vec<(Uuid, Uuid, oarchat_protocol::AnalyticsCardDto)> = Vec::new();
        let mut parsed_mon: Vec<(Uuid, Uuid, oarchat_protocol::MonitorCardDto)> = Vec::new();
        let mut parsed_iss: Vec<(Uuid, Uuid, oarchat_protocol::IssueCardDto)> = Vec::new();
        for dto in dtos {
            if let Some(val) = dto.body.get("meeting")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::models::MeetingCardDto>(val.clone())
            {
                parsed.push((dto.id, dto.client_msg_id, card));
            }
            if let Some(val) = dto.body.get("notebook_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::notebook::NotebookCardDto>(val.clone())
            {
                parsed_nb.push((dto.id, dto.client_msg_id, card));
            }
            if let Some(card) = extract_structured_card_from_body(&dto.body) {
                parsed_sc.push((dto.id, dto.client_msg_id, card));
            }
            if let Some(val) = dto.body.get("email_meta")
                && let Ok(meta) =
                    serde_json::from_value::<oarchat_protocol::EmailMessageMetaDto>(val.clone())
            {
                parsed_em.push((dto.id, dto.client_msg_id, meta));
            }
            if dto.body.get("internal_only").and_then(|v| v.as_bool()) == Some(true)
                || dto.body.get("only_visible_to_user_id").is_some()
            {
                parsed_internal.push((dto.id, dto.client_msg_id));
            }
            if let Some(em) = dto.body.get("icon_emoji").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                parsed_icons.push((dto.id, dto.client_msg_id, em.to_string()));
            }
            if let Some(val) = dto.body.get("analytics_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::AnalyticsCardDto>(val.clone())
            {
                let effective = if store.is_workspace_guest_untracked() {
                    oarchat_protocol::AnalyticsCardDto::redacted_placeholder()
                } else {
                    card
                };
                parsed_an.push((dto.id, dto.client_msg_id, effective));
            }
            if let Some(val) = dto.body.get("monitor_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::MonitorCardDto>(val.clone())
            {
                let effective = if store.is_workspace_guest_untracked() {
                    oarchat_protocol::MonitorCardDto::redacted_placeholder()
                } else {
                    card
                };
                parsed_mon.push((dto.id, dto.client_msg_id, effective));
            }
            if let Some(val) = dto.body.get("issue_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::IssueCardDto>(val.clone())
            {
                let effective = if store.is_workspace_guest_untracked()
                    && card.is_restricted_for_guest()
                {
                    oarchat_protocol::IssueCardDto::redacted_placeholder()
                } else {
                    card
                };
                parsed_iss.push((dto.id, dto.client_msg_id, effective));
            }
        }
        if !parsed.is_empty() {
            store.meeting_cards.update(|m| {
                for (id, cid, card) in parsed {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_nb.is_empty() {
            store.notebook_cards.update(|m| {
                for (id, cid, card) in parsed_nb {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_sc.is_empty() {
            store.structured_cards.update(|m| {
                for (id, cid, card) in parsed_sc {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_an.is_empty() {
            store.analytics_cards.update(|m| {
                for (id, cid, card) in parsed_an {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_mon.is_empty() {
            store.monitor_cards.update(|m| {
                for (id, cid, card) in parsed_mon {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_iss.is_empty() {
            store.issue_cards.update(|m| {
                for (id, cid, card) in parsed_iss {
                    if !cid.is_nil() {
                        m.insert(cid, card.clone());
                    }
                    m.insert(id, card);
                }
            });
        }
        if !parsed_em.is_empty() {
            store.email_metas.update(|m| {
                for (id, cid, meta) in parsed_em {
                    if !cid.is_nil() {
                        m.insert(cid, meta.clone());
                    }
                    m.insert(id, meta);
                }
            });
        }
        if !parsed_internal.is_empty() {
            store.internal_only_msg_ids.update(|s| {
                for (id, cid) in parsed_internal {
                    if !cid.is_nil() {
                        s.insert(cid);
                    }
                    s.insert(id);
                }
            });
        }
        if !parsed_icons.is_empty() {
            store.message_icon_emojis.update(|m| {
                for (id, cid, em) in parsed_icons {
                    if !cid.is_nil() {
                        m.insert(cid, em.clone());
                    }
                    m.insert(id, em);
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) type PrevChannelPreview = (
        DateTime<Utc>,
        Option<DateTime<Utc>>,
        Option<ChannelLastMessagePreviewItem>,
    );

    struct PendingSendJob {
        sgen: u64,
        user_id: Option<Uuid>,
        ws_id: Uuid,
        req_seq: u64,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        optimistic_id: Uuid,
        body_text: String,
        attachments: Vec<AttachmentRequest>,
        mention_user_ids: Vec<Uuid>,
        reply_to_message_id: Option<Uuid>,
        prev_thread_meta: Option<ThreadSummaryMeta>,
        prev_channel_preview: Option<PrevChannelPreview>,
    }

    #[derive(Default)]
    struct SendFifoState {
        queues: HashMap<(u64, Uuid, Option<Uuid>), std::collections::VecDeque<PendingSendJob>>,
        inflight: HashSet<(u64, Uuid, Option<Uuid>)>,
    }

    thread_local! {
        static SEND_FIFO: std::cell::RefCell<SendFifoState> =
            std::cell::RefCell::new(SendFifoState::default());
    }

    async fn execute_single_send_job(store: ClientStore, job: PendingSendJob) -> bool {
        let PendingSendJob {
            sgen,
            user_id,
            ws_id,
            req_seq,
            channel_id,
            parent_id,
            optimistic_id,
            body_text,
            attachments,
            mention_user_ids,
            reply_to_message_id,
            prev_thread_meta,
            prev_channel_preview,
        } = job;
        if current_session_generation() != sgen || store.current_user_id.get_untracked() != user_id {
            return false;
        }
        let path = match parent_id {
            Some(pid) => format!("/v1/messages/{pid}/replies"),
            None => format!("/v1/channels/{channel_id}/messages"),
        };
        let req = SendMessageRequest {
            text: body_text.clone(),
            attachments: (!attachments.is_empty()).then(|| attachments.clone()),
            blocks: None,
            mention_user_ids: mention_user_ids.clone(),
            mention_all: crate::composer::contains_broadcast_mention(&body_text),
            reply_to_message_id,
            client_msg_id: Some(optimistic_id),
            meeting: None,
            notebook_card: None,
            card: None,
            internal_only: false,
        };
        match authed_request_typed::<MessageDto>(store, "POST", &path, to_val(&req)).await {
            Ok(dto) => {
                crate::local_cache::remove_outbox_entry(optimistic_id);
                let same_session = current_session_generation() == sgen
                    && store.current_user_id.get_untracked() == user_id;
                let ch_unpurged = store
                    .channel_purge_seq
                    .with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                    && (ws_id.is_nil() || !store.is_workspace_revoked_since(ws_id, req_seq));
                if same_session && ch_unpurged {
                    let confirmed = message_from_dto(&dto, store.locale.get_untracked());
                    crate::local_cache::upsert_confirmed_message_in_cache(
                        channel_id,
                        dto.clone(),
                        confirmed.clone(),
                        req_seq,
                    );
                    if store.active_workspace_id.get_untracked() == ws_id
                        && store.is_channel_live_and_unpurged(channel_id, req_seq)
                    {
                        if let Some(meeting_val) = dto.body.get("meeting")
                            && let Ok(card) = serde_json::from_value::<
                                oarchat_protocol::models::MeetingCardDto,
                            >(meeting_val.clone())
                        {
                            let ckey = confirmed.stable_key();
                            let sid = dto.id;
                            store.meeting_cards.update(|m| {
                                m.insert(ckey, card.clone());
                                m.insert(sid, card.clone());
                                if !optimistic_id.is_nil() {
                                    m.insert(optimistic_id, card);
                                }
                            });
                        }
                        if let Some(nb_val) = dto.body.get("notebook_card")
                            && let Ok(card) = serde_json::from_value::<
                                oarchat_protocol::notebook::NotebookCardDto,
                            >(nb_val.clone())
                        {
                            let ckey = confirmed.stable_key();
                            let sid = dto.id;
                            store.notebook_cards.update(|m| {
                                m.insert(ckey, card.clone());
                                m.insert(sid, card.clone());
                                if !optimistic_id.is_nil() {
                                    m.insert(optimistic_id, card);
                                }
                            });
                        }
                        if let Some(an_val) = dto.body.get("analytics_card")
                            && let Ok(card) = serde_json::from_value::<
                                oarchat_protocol::AnalyticsCardDto,
                            >(an_val.clone())
                        {
                            let ckey = confirmed.stable_key();
                            let sid = dto.id;
                            store.analytics_cards.update(|m| {
                                m.insert(ckey, card.clone());
                                m.insert(sid, card.clone());
                                if !optimistic_id.is_nil() {
                                    m.insert(optimistic_id, card);
                                }
                            });
                        }
                        if let Some(mon_val) = dto.body.get("monitor_card")
                            && let Ok(card) = serde_json::from_value::<
                                oarchat_protocol::MonitorCardDto,
                            >(mon_val.clone())
                        {
                            let ckey = confirmed.stable_key();
                            let sid = dto.id;
                            store.monitor_cards.update(|m| {
                                m.insert(ckey, card.clone());
                                m.insert(sid, card.clone());
                                if !optimistic_id.is_nil() {
                                    m.insert(optimistic_id, card);
                                }
                            });
                        }
                        if let Some(iss_val) = dto.body.get("issue_card")
                            && let Ok(card) = serde_json::from_value::<
                                oarchat_protocol::IssueCardDto,
                            >(iss_val.clone())
                        {
                            let effective = if store.is_workspace_guest_untracked()
                                && card.is_restricted_for_guest()
                            {
                                oarchat_protocol::IssueCardDto::redacted_placeholder()
                            } else {
                                card
                            };
                            let ckey = confirmed.stable_key();
                            let sid = dto.id;
                            store.issue_cards.update(|m| {
                                m.insert(ckey, effective.clone());
                                m.insert(sid, effective.clone());
                                if !optimistic_id.is_nil() {
                                    m.insert(optimistic_id, effective);
                                }
                            });
                        }
                        store.update_channel_preview_for_own_message(&confirmed);
                        store.reconcile_confirmed_message(optimistic_id, confirmed, None);
                    }
                }
                true
            }
            Err(err) if err.is_retryable() => {
                if current_session_generation() == sgen
                    && store.current_user_id.get() == user_id
                    && store.can_enqueue_retryable_send(ws_id, channel_id, req_seq)
                {
                    store.end_pending_outbox_grace(optimistic_id);
                    crate::local_cache::enqueue_outbox_entry(
                        user_id,
                        optimistic_id,
                        channel_id,
                        parent_id,
                        body_text,
                        attachments,
                        mention_user_ids,
                        reply_to_message_id,
                    );
                    if store.ws_connected.get_untracked() {
                        crate::local_cache::schedule_outbox_retry(store);
                    }
                    if store.active_workspace_id.get_untracked() == ws_id {
                        store.toast_warn("toastOutboxQueued");
                    }
                }
                false
            }
            Err(err) => {
                crate::local_cache::remove_outbox_entry(optimistic_id);
                store.end_pending_outbox_grace(optimistic_id);
                if current_session_generation() == sgen
                    && store.current_user_id.get() == user_id
                    && store.active_workspace_id.get_untracked() == ws_id
                {
                    batch(|| {
                        store.messages.update(|all| {
                            all.retain(|m| {
                                m.id != optimistic_id && m.client_key != Some(optimistic_id)
                            });
                            if let Some(pid) = parent_id
                                && let Some(root) = all.iter_mut().find(|m| m.id == pid)
                            {
                                root.reply_count = root.reply_count.saturating_sub(1);
                            }
                        });
                        if parent_id.is_none()
                            && let Some((opt_at, prev_at, prev_pv)) = prev_channel_preview.clone()
                        {
                            update_vec_item(store.channels, |c| c.id == channel_id, |ch| {
                                if ch.last_message_at == Some(opt_at)
                                    && ch.last_message_preview.as_ref().is_some_and(|p| {
                                        p.text == body_text && p.sender_id == user_id
                                    })
                                {
                                    ch.last_message_at = prev_at;
                                    ch.last_message_preview = prev_pv.clone();
                                }
                            });
                        }
                        if let Some(pid) = parent_id {
                            update_vec_item(store.threads_list, |m| m.id == pid, |root| {
                                root.reply_count = root.reply_count.saturating_sub(1);
                            });
                            store.threads_meta.update(|meta| {
                                if meta
                                    .get(&pid)
                                    .is_some_and(|e| e.last_reply_id == Some(optimistic_id))
                                {
                                    if let Some(prev) = prev_thread_meta.clone() {
                                        meta.insert(pid, prev);
                                    } else {
                                        meta.remove(&pid);
                                    }
                                }
                            });
                        }
                    });
                    if err.code == "not_channel_member" {
                        handle_not_channel_member_error(
                            store, sgen, user_id, ws_id, channel_id, req_seq,
                        );
                        toast_err(store, &err);
                    } else if store.is_channel_live_and_unpurged(channel_id, req_seq) {
                        toast_err(store, &err);
                    }
                }
                true
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn send_message_or_reply(
        store: ClientStore,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        optimistic_id: Uuid,
        body_text: String,
        attachments: Vec<AttachmentRequest>,
        mention_user_ids: Vec<Uuid>,
        reply_to_message_id: Option<Uuid>,
        prev_thread_meta: Option<ThreadSummaryMeta>,
        prev_channel_preview: Option<PrevChannelPreview>,
    ) {
        if !store.is_live_connected() {
            return;
        }
        let (sgen, user_id, ws_id, req_seq) = (
            current_session_generation(),
            store.current_user_id.get(),
            store.active_workspace_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        let key = (sgen, channel_id, parent_id);
        let fifo_busy = SEND_FIFO.with(|cell| cell.borrow().inflight.contains(&key));
        let has_older_durable_outbox = !fifo_busy
            && store.messages.with_untracked(|all| {
                let target_pos = all
                    .iter()
                    .position(|m| m.id == optimistic_id || m.client_key == Some(optimistic_id));
                let older_slice = match target_pos {
                    Some(idx) => &all[..idx],
                    None => all.as_slice(),
                };
                older_slice.iter().any(|m| {
                    m.channel_id == channel_id
                        && m.parent_id == parent_id
                        && m.pending_outbox
                        && m.id != optimistic_id
                        && m.client_key != Some(optimistic_id)
                })
            });
        if has_older_durable_outbox {
            // Earlier messages in this channel/thread are already queued in durable outbox:
            // append directly behind them instead of racing ahead out of order.
            if store.can_enqueue_retryable_send(ws_id, channel_id, req_seq) {
                store.end_pending_outbox_grace(optimistic_id);
                crate::local_cache::enqueue_outbox_entry(
                    user_id,
                    optimistic_id,
                    channel_id,
                    parent_id,
                    body_text,
                    attachments,
                    mention_user_ids,
                    reply_to_message_id,
                );
                if store.ws_connected.get_untracked() {
                    crate::local_cache::schedule_outbox_retry(store);
                }
            }
            return;
        }
        let job = PendingSendJob {
            sgen,
            user_id,
            ws_id,
            req_seq,
            channel_id,
            parent_id,
            optimistic_id,
            body_text,
            attachments,
            mention_user_ids,
            reply_to_message_id,
            prev_thread_meta,
            prev_channel_preview,
        };
        let should_spawn = SEND_FIFO.with(|cell| {
            let mut st = cell.borrow_mut();
            st.queues.entry(key).or_default().push_back(job);
            st.inflight.insert(key)
        });
        if !should_spawn {
            return;
        }
        spawn_app(async move {
            loop {
                let next_job = SEND_FIFO.with(|cell| {
                    let mut st = cell.borrow_mut();
                    let next = st.queues.get_mut(&key).and_then(|q| q.pop_front());
                    if next.is_none() {
                        st.queues.remove(&key);
                        st.inflight.remove(&key);
                    }
                    next
                });
                let Some(job) = next_job else {
                    break;
                };
                if !execute_single_send_job(store, job).await {
                    // Retryable failure or session change: keep remaining jobs in durable
                    // outbox in exact FIFO order without letting later sends race ahead.
                    let deferred: Vec<PendingSendJob> = SEND_FIFO.with(|cell| {
                        let mut st = cell.borrow_mut();
                        st.inflight.remove(&key);
                        st.queues
                            .remove(&key)
                            .map(|q| q.into_iter().collect())
                            .unwrap_or_default()
                    });
                    for rem in deferred {
                        if current_session_generation() == rem.sgen
                            && store.current_user_id.get_untracked() == rem.user_id
                            && store.can_enqueue_retryable_send(
                                rem.ws_id,
                                rem.channel_id,
                                rem.req_seq,
                            )
                        {
                            store.end_pending_outbox_grace(rem.optimistic_id);
                            crate::local_cache::enqueue_outbox_entry(
                                rem.user_id,
                                rem.optimistic_id,
                                rem.channel_id,
                                rem.parent_id,
                                rem.body_text,
                                rem.attachments,
                                rem.mention_user_ids,
                                rem.reply_to_message_id,
                            );
                        }
                    }
                    break;
                }
            }
        });
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_live_message_with_prev_preview(
        store: ClientStore,
        channel_id: Uuid,
        optimistic_id: Uuid,
        body_text: String,
        attachments: Vec<AttachmentRequest>,
        mention_user_ids: Vec<Uuid>,
        reply_to_message_id: Option<Uuid>,
        prev_channel_preview: Option<PrevChannelPreview>,
    ) {
        send_message_or_reply(
            store,
            channel_id,
            None,
            optimistic_id,
            body_text,
            attachments,
            mention_user_ids,
            reply_to_message_id,
            None,
            prev_channel_preview,
        );
    }
    pub fn send_live_message(
        store: ClientStore, channel_id: Uuid, optimistic_id: Uuid, body_text: String,
        attachments: Vec<AttachmentRequest>, mention_user_ids: Vec<Uuid>, reply_to_message_id: Option<Uuid>,
    ) {
        send_message_or_reply(store, channel_id, None, optimistic_id, body_text, attachments, mention_user_ids, reply_to_message_id, None, None);
    }
    #[allow(clippy::too_many_arguments)]
    pub fn send_live_reply(
        store: ClientStore,
        root_id: Uuid,
        channel_id: Uuid,
        optimistic_id: Uuid,
        body_text: String,
        attachments: Vec<AttachmentRequest>,
        mention_user_ids: Vec<Uuid>,
        prev_thread_meta: Option<ThreadSummaryMeta>,
    ) {
        send_message_or_reply(store, channel_id, Some(root_id), optimistic_id, body_text, attachments, mention_user_ids, None, prev_thread_meta, None);
    }
    pub fn edit_live_message(
        store: ClientStore,
        msg_id: Uuid,
        new_text: String,
        rollback: Option<crate::state::MessageEditSnapshot>,
        edit_ver: u64,
    ) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let mut mention_ids = Vec::new();
        store.append_body_mention_ids(&new_text, &mut mention_ids);
        let mention_all = crate::composer::contains_broadcast_mention(&new_text);
        let req = EditMessageRequest {
            text: new_text,
            mention_user_ids: Some(mention_ids),
            mention_all: Some(mention_all),
        };
        let (sgen, me_id, req_seq) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        spawn_app(async move {
            match authed_request_typed::<MessageDto>(
                store,
                "PATCH",
                &format!("/v1/messages/{msg_id}"),
                to_val(&req),
            )
            .await
            {
                Ok(dto) => {
                    let confirmed_body = dto
                        .body
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id
                        && store.confirm_message_edit_version(
                            msg_id,
                            edit_ver,
                            confirmed_body,
                            dto.edited_at.is_some(),
                            dto.edited_at,
                        )
                    {
                        let ch_id = dto.channel_id;
                        if store.is_channel_live_and_unpurged(ch_id, req_seq) {
                            let confirmed_item =
                                message_from_dto(&dto, store.locale.get_untracked());
                            crate::local_cache::upsert_confirmed_message_in_cache(
                                ch_id,
                                dto,
                                confirmed_item,
                                req_seq,
                            );
                        }
                    }
                }
                Err(e) => {
                    if current_session_generation() != sgen
                        || store.current_user_id.get_untracked() != me_id
                    {
                        return;
                    }
                    if store.rollback_local_message_edit_if_latest(msg_id, edit_ver, rollback) {
                        crate::live_api_ext::toast_err(store, &e);
                    }
                }
            }
        });
    }
    pub fn delete_live_message(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Option<Uuid>,
        deleted_keys: Vec<Uuid>,
    ) {
        delete_live_message_with_parent(store, msg_id, channel_id, None, deleted_keys);
    }
    pub(crate) fn delete_live_message_with_parent(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Option<Uuid>,
        parent_id: Option<Uuid>,
        deleted_keys: Vec<Uuid>,
    ) {
        if !store.is_live_connected() {
            return;
        }
        let (sgen, wgen, me_id) = (
            current_session_generation(),
            store.workspace_generation.with(|g| *g),
            store.current_user_id.get_untracked(),
        );
        spawn_app(async move {
            match authed_request(store, "DELETE", &format!("/v1/messages/{msg_id}"), None).await {
                Ok(_) => {
                    if current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id
                    {
                        crate::local_cache::delete_cached_message(msg_id);
                    }
                }
                Err(e) => {
                    if current_session_generation() != sgen
                        || store.current_user_id.get_untracked() != me_id
                    {
                        return;
                    }
                    // Roll back the optimistic in-memory tombstone and resync the channel/thread so a
                    // rejected/failed DELETE never hides the message permanently on this device.
                    store.recently_deleted_message_ids.with(|d| {
                        d.remove(&msg_id);
                        for id in &deleted_keys {
                            d.remove(id);
                        }
                    });
                    crate::live_api_ext::toast_err(store, &e);
                    if store.workspace_generation.with(|g| *g == wgen) {
                        if let Some(pid) = parent_id {
                            fetch_thread_replies(store, pid, channel_id.unwrap_or_else(Uuid::nil));
                        }
                        if let Some(cid) = channel_id && !cid.is_nil() {
                            fetch_channel_messages(store, cid, None);
                        }
                    }
                }
            }
        });
    }
    pub fn toggle_live_reaction(store: ClientStore, msg_id: Uuid, emoji: String) {
        if !store.is_live_connected() { return; }
        let optimistic_added = store.messages.with_untracked(|all| {
            all.iter()
                .find(|m| m.id == msg_id)
                .is_some_and(|m| m.reactions.iter().any(|r| r.emoji == emoji && r.mine))
        });
        let (sgen, me_id, emoji_rb, req) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            emoji.clone(),
            ReactionRequest { emoji },
        );
        spawn_app(async move {
            match authed_request_typed::<ReactionResponse>(
                store,
                "POST",
                &format!("/v1/messages/{msg_id}/reactions"),
                to_val(&req),
            )
            .await
            {
                Ok(resp)
                    if current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    let mapped: Vec<ReactionItem> = resp
                        .reactions
                        .into_iter()
                        .map(|r| ReactionItem {
                            emoji: r.emoji,
                            count: r.count.max(0) as u32,
                            mine: r.mine,
                        })
                        .collect();
                    if store.messages.with_untracked(|all| {
                        all.iter()
                            .find(|m| m.id == resp.message_id)
                            .is_some_and(|m| m.reactions != mapped)
                    }) {
                        update_vec_item(store.messages, |m| m.id == resp.message_id, |m| {
                            m.reactions = mapped.clone();
                        });
                    }
                }
                Err(e)
                    if current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id =>
                {
                    update_vec_item(store.messages, |m| m.id == msg_id, |m| {
                        if optimistic_added {
                            if let Some(rx) = m.reactions.iter_mut().find(|r| r.emoji == emoji_rb)
                                && rx.mine
                            {
                                rx.mine = false;
                                rx.count = rx.count.saturating_sub(1);
                            }
                            m.reactions.retain(|r| r.count > 0);
                        } else if let Some(rx) = m.reactions.iter_mut().find(|r| r.emoji == emoji_rb) {
                            if !rx.mine {
                                rx.mine = true;
                                rx.count = rx.count.saturating_add(1);
                            }
                        } else {
                            m.reactions.push(ReactionItem {
                                emoji: emoji_rb.clone(),
                                count: 1,
                                mine: true,
                            });
                        }
                    });
                    toast_err(store, &e);
                }
                _ => {}
            }
        });
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum PinReconcileAction {
        Ignored,
        SendFollowUp { pinned: bool, op_gen: u64 },
        Settled { refresh_pinned_list: bool },
        RolledBack { target_pinned: bool, refresh_pinned_list: bool },
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_serialized_pin_op(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Uuid,
        next_pinned: bool,
        baseline_pinned: bool,
        prev_item: Option<ChatMessageItem>,
        prev_meta: Option<crate::state::PinnedMeta>,
        op_gen: u64,
    ) -> bool {
        let mut should_spawn = false;
        store.pin_sync.with(|map| {
            match map.get_mut(&msg_id) {
                Some(entry) if entry.in_flight => {
                    entry.latest_gen = op_gen;
                    entry.desired = Some(next_pinned);
                }
                _ => {
                    map.insert(
                        msg_id,
                        crate::state::PinSyncState {
                            channel_id,
                            in_flight: true,
                            in_flight_gen: op_gen,
                            latest_gen: op_gen,
                            desired: None,
                            server_observed: None,
                            baseline_pinned,
                            baseline_item: prev_item,
                            baseline_meta: prev_meta,
                        },
                    );
                    should_spawn = true;
                }
            }
        });
        should_spawn
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconcile_live_pin_outcome(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Uuid,
        attempted_pinned: bool,
        op_gen: u64,
        sgen: u64,
        ws_id: Uuid,
        req_seq: u64,
        outcome: Result<(), &ApiClientError>,
    ) -> PinReconcileAction {
        if current_session_generation() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return PinReconcileAction::Ignored;
        }
        let channel_alive = !channel_id.is_nil()
            && !store.is_workspace_revoked_since(ws_id, req_seq)
            && store.is_channel_live_and_unpurged(channel_id, req_seq);
        let msg_deleted = store.recently_deleted_message_ids.with(|d| d.contains(&msg_id));
        if !channel_alive || msg_deleted {
            store.pin_sync.with(|map| {
                map.remove(&msg_id);
            });
            return PinReconcileAction::Ignored;
        }

        let current_entry = store.pin_sync.with(|map| {
            let entry = map.get(&msg_id)?;
            (entry.in_flight && entry.in_flight_gen == op_gen).then(|| entry.clone())
        });
        let Some(entry) = current_entry else {
            return PinReconcileAction::Ignored;
        };

        let active_ch_matches = store.active_channel_id.get_untracked() == channel_id;
        match outcome {
            Ok(()) => {
                let queued_next = entry.desired.filter(|&d| d != attempted_pinned);
                if let Some(next_desired) = queued_next {
                    let next_gen = entry.latest_gen;
                    store.pin_sync.with(|map| {
                        if let Some(slot) = map.get_mut(&msg_id) {
                            slot.in_flight = true;
                            slot.in_flight_gen = next_gen;
                            slot.desired = None;
                            slot.server_observed = Some(attempted_pinned);
                            slot.baseline_pinned = attempted_pinned;
                        }
                    });
                    return PinReconcileAction::SendFollowUp {
                        pinned: next_desired,
                        op_gen: next_gen,
                    };
                }
                store.pin_sync.with(|map| {
                    map.remove(&msg_id);
                });
                PinReconcileAction::Settled {
                    refresh_pinned_list: active_ch_matches,
                }
            }
            Err(e) => {
                let show_err = || {
                    let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                        store.tr("errPinFailed")
                    } else {
                        api_error_text(
                            store.locale.get_untracked(),
                            &e.code,
                            (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                        )
                    };
                    store.show_toast(msg, OpsToastTone::Error);
                };

                if e.code == "not_channel_member" {
                    store.pin_sync.with(|map| {
                        map.remove(&msg_id);
                    });
                    handle_not_channel_member_error(
                        store,
                        sgen,
                        store.current_user_id.get_untracked(),
                        ws_id,
                        channel_id,
                        req_seq,
                    );
                    show_err();
                    return PinReconcileAction::Ignored;
                }
                if e.status == 404 || e.code == "message_not_found" {
                    store.pin_sync.with(|map| {
                        map.remove(&msg_id);
                    });
                    // Never resurrect a server-missing message into `pinned_items`.
                    store.apply_message_pin_state_local(msg_id, channel_id, false, None, None);
                    show_err();
                    return PinReconcileAction::Settled {
                        refresh_pinned_list: active_ch_matches,
                    };
                }

                // If a newer local toggle superseded this failed request, serialize it
                // next rather than rolling back over the newer intent.
                if let Some(next_desired) = entry.desired.filter(|&d| d != attempted_pinned) {
                    let next_gen = entry.latest_gen;
                    store.pin_sync.with(|map| {
                        if let Some(slot) = map.get_mut(&msg_id) {
                            slot.in_flight = true;
                            slot.in_flight_gen = next_gen;
                            slot.desired = None;
                        }
                    });
                    return PinReconcileAction::SendFollowUp {
                        pinned: next_desired,
                        op_gen: next_gen,
                    };
                }

                store.pin_sync.with(|map| {
                    map.remove(&msg_id);
                });
                let target_pinned = entry.server_observed.unwrap_or(entry.baseline_pinned);
                store.apply_message_pin_state_local(
                    msg_id,
                    channel_id,
                    target_pinned,
                    target_pinned.then_some(entry.baseline_item).flatten(),
                    target_pinned.then_some(entry.baseline_meta).flatten(),
                );
                show_err();
                PinReconcileAction::RolledBack {
                    target_pinned,
                    refresh_pinned_list: active_ch_matches,
                }
            }
        }
    }
    fn spawn_serialized_pin_request(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Uuid,
        pinned: bool,
        op_gen: u64,
        sgen: u64,
        ws_id: Uuid,
    ) {
        let req_seq = crate::local_cache::next_cache_op_seq();
        let method = if pinned { "POST" } else { "DELETE" };
        let path = format!("/v1/messages/{msg_id}/pin");
        spawn_app(async move {
            let res = authed_request(store, method, &path, None).await;
            let action = reconcile_live_pin_outcome(
                store,
                msg_id,
                channel_id,
                pinned,
                op_gen,
                sgen,
                ws_id,
                req_seq,
                res.as_ref().map(|_| ()),
            );
            match action {
                PinReconcileAction::SendFollowUp {
                    pinned: next_pinned,
                    op_gen: next_gen,
                } => {
                    spawn_serialized_pin_request(
                        store,
                        msg_id,
                        channel_id,
                        next_pinned,
                        next_gen,
                        sgen,
                        ws_id,
                    );
                }
                PinReconcileAction::Settled {
                    refresh_pinned_list: true,
                }
                | PinReconcileAction::RolledBack {
                    refresh_pinned_list: true,
                    ..
                } => {
                    crate::live_api_ext::fetch_channel_pinned(store, channel_id);
                }
                _ => {}
            }
        });
    }
    #[allow(clippy::too_many_arguments)]
    pub fn toggle_live_pin(
        store: ClientStore,
        msg_id: Uuid,
        channel_id: Uuid,
        pinned: bool,
        baseline_pinned: bool,
        prev_item: Option<ChatMessageItem>,
        prev_meta: Option<crate::state::PinnedMeta>,
        op_gen: u64,
    ) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        if begin_serialized_pin_op(
            store,
            msg_id,
            channel_id,
            pinned,
            baseline_pinned,
            prev_item,
            prev_meta,
            op_gen,
        ) {
            spawn_serialized_pin_request(store, msg_id, channel_id, pinned, op_gen, sgen, ws_id);
        }
    }
    pub fn build_saved_query_path(workspace_id: Uuid) -> String {
        format!("/v1/saved?workspace_id={workspace_id}")
    }
    fn dto_deleted_or_cleared(
        store: ClientStore,
        cleared_floors: &HashMap<Uuid, i64>,
        dto: &MessageDto,
    ) -> bool {
        let cleared_before = cleared_floors.get(&dto.channel_id).copied().unwrap_or(0);
        if cleared_before > 0 && dto.seq <= cleared_before {
            return true;
        }
        store.recently_deleted_message_ids.with(|d| {
            d.contains(&dto.id)
                || dto.parent_id.is_some_and(|p| d.contains(&p))
                || (!dto.client_msg_id.is_nil() && d.contains(&dto.client_msg_id))
        })
    }
    pub(crate) fn apply_saved_dtos(
        store: ClientStore,
        dtos: Vec<SavedItemDto>,
        locale: Locale,
        now: DateTime<Utc>,
    ) {
        let (allowed_ch, cleared_floors): (HashSet<Uuid>, HashMap<Uuid, i64>) = store
            .channels
            .with_untracked(|chs| {
                (
                    chs.iter().map(|c| c.id).collect(),
                    chs.iter().map(|c| (c.id, c.cleared_before_seq)).collect(),
                )
            });
        let filter_channels = !allowed_ch.is_empty();
        let mut ids = HashSet::with_capacity(dtos.len());
        let mut items = Vec::with_capacity(dtos.len());
        let mut meta = HashMap::with_capacity(dtos.len());
        for dto in dtos {
            if store.is_channel_purged_untracked(dto.message.channel_id)
                || (filter_channels && !allowed_ch.contains(&dto.message.channel_id))
                || dto_deleted_or_cleared(store, &cleared_floors, &dto.message)
            {
                continue;
            }
            let mut msg = message_from_dto_at(&dto.message, locale, now);
            msg.saved = true;
            ids.insert(msg.id);
            meta.insert(
                msg.id,
                SavedMeta {
                    channel_name: dto.channel_name,
                    saved_at: dto.saved_at,
                },
            );
            items.push(msg);
        }
        prefetch_messages_media(store, &items);
        batch(|| {
            store.saved_ids.set(ids);
            store.saved_meta.set(meta);
            store.saved_items.set(items);
        });
    }
    pub fn fetch_saved_items(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.saved_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.saved_loading.set(false);
            return;
        }
        let seq = store.saved_fetch_seq.get_untracked().wrapping_add(1);
        store.saved_fetch_seq.set(seq);
        let sgen = current_session_generation();
        let path = build_saved_query_path(ws_id);
        let was_empty = store.saved_items.with_untracked(Vec::is_empty);
        if was_empty {
            store.saved_loading.set(true);
        }
        spawn_app(async move {
            let res = authed_request_typed::<Vec<SavedItemDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.saved_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let locale = store.locale.get_untracked();
                    let now = Utc::now();
                    batch(|| {
                        apply_saved_dtos(store, dtos, locale, now);
                        store.saved_loading.set(false);
                    });
                }
                Err(e) => {
                    store.saved_loading.set(false);
                    if store.saved_items.with_untracked(Vec::is_empty) {
                        let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                            store.tr("errSaveFailed")
                        } else {
                            api_error_text(
                                store.locale.get_untracked(),
                                &e.code,
                                (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                            )
                        };
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
            }
        });
    }
    pub fn toggle_live_saved(
        store: ClientStore,
        msg_id: Uuid,
        saved: bool,
        prev_item: Option<ChatMessageItem>,
        prev_meta: Option<SavedMeta>,
    ) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let method = if saved { "POST" } else { "DELETE" };
        let path = format!("/v1/messages/{msg_id}/save");
        spawn_app(async move {
            let res = authed_request(store, method, &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            if let Err(e) = res {
                batch(|| {
                    if saved {
                        store.saved_ids.update(|ids| { ids.remove(&msg_id); });
                        store.saved_items.update(|items| items.retain(|m| m.id != msg_id));
                        store.saved_meta.update(|meta| { meta.remove(&msg_id); });
                        update_vec_item(store.messages, |m| m.id == msg_id, |m| { m.saved = false; });
                    } else {
                        store.saved_ids.update(|ids| { ids.insert(msg_id); });
                        update_vec_item(store.messages, |m| m.id == msg_id, |m| { m.saved = true; });
                        if let Some(mut item) = prev_item {
                            item.saved = true;
                            store.saved_items.update(|items| {
                                if !items.iter().any(|x| x.id == msg_id) {
                                    items.insert(0, item);
                                }
                            });
                        }
                        if let Some(m) = prev_meta {
                            store.saved_meta.update(|meta| { meta.insert(msg_id, m); });
                        }
                    }
                });
                let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                    store.tr("errSaveFailed")
                } else {
                    api_error_text(
                        store.locale.get_untracked(),
                        &e.code,
                        (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                    )
                };
                store.show_toast(msg, OpsToastTone::Error);
            } else if store.rail_view.get_untracked() == RailView::Saved {
                fetch_saved_items(store);
            }
        });
    }
    pub fn build_threads_query_path(workspace_id: Uuid) -> String {
        format!("/v1/threads?workspace_id={workspace_id}")
    }
    pub(crate) fn apply_thread_summary_dtos(
        store: ClientStore,
        dtos: Vec<ThreadSummaryDto>,
        locale: Locale,
        now: DateTime<Utc>,
    ) {
        let (allowed_ch, cleared_floors): (HashSet<Uuid>, HashMap<Uuid, i64>) = store
            .channels
            .with_untracked(|chs| {
                (
                    chs.iter().map(|c| c.id).collect(),
                    chs.iter().map(|c| (c.id, c.cleared_before_seq)).collect(),
                )
            });
        let filter_channels = !allowed_ch.is_empty();
        let mut unread = store.thread_unread_counts.get_untracked();
        let mut followed = store.followed_thread_ids.get_untracked();
        let mut meta = store.threads_meta.get_untracked();
        let mut by_id: HashMap<Uuid, ChatMessageItem> = store
            .threads_list
            .with_untracked(|existing| existing.iter().cloned().map(|m| (m.id, m)).collect());

        let mut disallowed_ids: HashSet<Uuid> = HashSet::new();
        if filter_channels {
            for (id, m) in &by_id {
                if !allowed_ch.contains(&m.channel_id) {
                    disallowed_ids.insert(*id);
                }
            }
            store.messages.with_untracked(|msgs| {
                for m in msgs {
                    if m.parent_id.is_none() && !allowed_ch.contains(&m.channel_id) {
                        disallowed_ids.insert(m.id);
                    }
                }
            });
        }

        let active_rid = store.active_thread_root_id.get_untracked();
        let viewing_active_thread_tail = active_rid.is_some()
            && nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active
            && store.desktop_window_focused.get_untracked()
            && !store.settings_open.get_untracked()
            && !store.thread_show_scroll_to_bottom.get_untracked()
            && (store.right_panel.get_untracked() == RightPanel::Thread
                || store.rail_view.get_untracked() == RailView::Threads);
        let mut threads_to_mark_read: Vec<Uuid> = Vec::new();
        let mut returned_ids: HashSet<Uuid> = HashSet::with_capacity(dtos.len());
        for dto in dtos {
            let rid = dto.parent.id;
            if store.is_channel_purged_untracked(dto.parent.channel_id)
                || (filter_channels && !allowed_ch.contains(&dto.parent.channel_id))
                || dto_deleted_or_cleared(store, &cleared_floors, &dto.parent)
            {
                disallowed_ids.insert(rid);
                continue;
            }
            returned_ids.insert(rid);
            let root = message_from_dto_at(&dto.parent, locale, now);
            let uc = u32::try_from(dto.unread_reply_count.max(0)).unwrap_or(u32::MAX);
            let covered_by_sync = store.thread_read_sync.with(|sync| {
                sync.get(&rid).is_some_and(|st| {
                    let eff = st.confirmed_seq.max(st.inflight_seq);
                    dto.last_reply_seq > 0 && eff >= dto.last_reply_seq
                })
            });
            if uc > 0 && !covered_by_sync {
                if viewing_active_thread_tail && active_rid == Some(rid) {
                    unread.remove(&rid);
                    threads_to_mark_read.push(rid);
                } else {
                    unread.insert(rid, uc);
                }
            } else {
                unread.remove(&rid);
                if uc == 0 && dto.last_reply_seq > 0 {
                    store.thread_read_sync.with(|sync| {
                        let e = sync.entry(rid).or_default();
                        e.confirmed_seq = e.confirmed_seq.max(dto.last_reply_seq);
                        if e.inflight_seq <= e.confirmed_seq {
                            e.inflight_seq = 0;
                        }
                        if e.failed_seq <= e.confirmed_seq {
                            e.failed_seq = 0;
                        }
                    });
                }
            }
            if dto.following {
                followed.insert(rid);
            } else {
                followed.remove(&rid);
            }
            meta.insert(
                rid,
                ThreadSummaryMeta {
                    channel_name: dto.channel_name,
                    last_reply_text: dto.last_reply_text,
                    last_reply_sender_name: dto.last_reply_sender_name,
                    last_reply_sender_id: dto.last_reply_sender_id,
                    last_reply_attachment_kind: dto.last_reply_attachment_kind,
                    last_reply_seq: dto.last_reply_seq,
                    last_reply_id: dto.last_reply_id,
                    last_reply_at: dto.last_reply_at,
                    following: dto.following,
                    participant_ids: dto.participant_ids,
                    participant_names: dto.participant_names,
                },
            );
            by_id.insert(rid, root);
        }

        for bad_id in &disallowed_ids {
            unread.remove(bad_id);
            followed.remove(bad_id);
            meta.remove(bad_id);
            by_id.remove(bad_id);
        }
        // Scrub stale ghost keys from `thread_unread_counts` that are neither returned by
        // `/v1/threads` nor an active followed thread preserved in `threads_list`.
        unread.retain(|id, _| returned_ids.contains(id) || (by_id.contains_key(id) && followed.contains(id)));

        let mut list: Vec<ChatMessageItem> = by_id.into_values().collect();
        list.sort_by(|a, b| {
            let ta = meta.get(&a.id).map(|m| m.last_reply_at).unwrap_or(a.created_at);
            let tb = meta.get(&b.id).map(|m| m.last_reply_at).unwrap_or(b.created_at);
            tb.cmp(&ta)
                .then_with(|| b.seq.cmp(&a.seq))
                .then_with(|| a.id.cmp(&b.id))
        });

        prefetch_messages_media(store, &list);
        batch(|| {
            store.thread_unread_counts.set(unread);
            store.followed_thread_ids.set(followed);
            store.threads_meta.set(meta);
            store.threads_list.set(list);
            if let Some(rid) = active_rid {
                store.thread_following.set(store.is_thread_followed_untracked(rid));
            }
        });
        for rid in threads_to_mark_read {
            crate::live_api_ext::mark_thread_read(store, rid);
        }
    }
    pub fn fetch_threads(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.threads_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.threads_loading.set(false);
            return;
        }
        let seq = store.threads_fetch_seq.get_untracked().wrapping_add(1);
        store.threads_fetch_seq.set(seq);
        let sgen = current_session_generation();
        let path = build_threads_query_path(ws_id);
        let was_empty = store.threads_list.with_untracked(Vec::is_empty);
        if was_empty {
            store.threads_loading.set(true);
        }
        spawn_app(async move {
            let res = authed_request_typed::<Vec<ThreadSummaryDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.threads_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let locale = store.locale.get_untracked();
                    let now = Utc::now();
                    batch(|| {
                        apply_thread_summary_dtos(store, dtos, locale, now);
                        store.threads_loading.set(false);
                    });
                }
                Err(e) => {
                    store.threads_loading.set(false);
                    let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                        store.tr("errThreadsLoadFailed")
                    } else {
                        api_error_text(
                            store.locale.get_untracked(),
                            &e.code,
                            (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                        )
                    };
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        });
    }
    pub fn build_later_query_path(workspace_id: Uuid) -> String {
        format!("/v1/later?workspace_id={workspace_id}")
    }
    pub(crate) fn apply_later_dtos(
        store: ClientStore,
        dtos: Vec<LaterItemDto>,
        locale: Locale,
        now: DateTime<Utc>,
    ) {
        let (allowed_ch, cleared_floors): (HashSet<Uuid>, HashMap<Uuid, i64>) = store
            .channels
            .with_untracked(|chs| {
                (
                    chs.iter().map(|c| c.id).collect(),
                    chs.iter().map(|c| (c.id, c.cleared_before_seq)).collect(),
                )
            });
        let filter_channels = !allowed_ch.is_empty();
        let mut ids = HashSet::with_capacity(dtos.len());
        let mut items = Vec::with_capacity(dtos.len());
        let mut meta = HashMap::with_capacity(dtos.len());
        for dto in dtos {
            if store.is_channel_purged_untracked(dto.message.channel_id)
                || (filter_channels && !allowed_ch.contains(&dto.message.channel_id))
                || dto_deleted_or_cleared(store, &cleared_floors, &dto.message)
            {
                continue;
            }
            let msg = message_from_dto_at(&dto.message, locale, now);
            ids.insert(msg.id);
            meta.insert(
                msg.id,
                LaterMeta {
                    channel_name: dto.channel_name,
                    saved_at: dto.saved_at,
                },
            );
            items.push(msg);
        }
        prefetch_messages_media(store, &items);
        batch(|| {
            store.later_ids.set(ids);
            store.later_meta.set(meta);
            store.later_items.set(items);
        });
    }
    pub fn fetch_later_items(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.later_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.later_loading.set(false);
            return;
        }
        let seq = store.later_fetch_seq.get_untracked().wrapping_add(1);
        store.later_fetch_seq.set(seq);
        let sgen = current_session_generation();
        let path = build_later_query_path(ws_id);
        let was_empty = store.later_items.with_untracked(Vec::is_empty);
        if was_empty {
            store.later_loading.set(true);
        }
        spawn_app(async move {
            let res = authed_request_typed::<Vec<LaterItemDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.later_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let locale = store.locale.get_untracked();
                    let now = Utc::now();
                    batch(|| {
                        apply_later_dtos(store, dtos, locale, now);
                        store.later_loading.set(false);
                    });
                }
                Err(e) => {
                    store.later_loading.set(false);
                    if store.later_items.with_untracked(Vec::is_empty) {
                        let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                            store.tr("errLaterSaveFailed")
                        } else {
                            api_error_text(
                                store.locale.get_untracked(),
                                &e.code,
                                (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                            )
                        };
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
            }
        });
    }
    pub const FILES_PAGE_SIZE: usize = 200;

    pub fn build_files_query_path(
        ws_id: Uuid,
        channel_id: Option<Uuid>,
        uploader_id: Option<Uuid>,
        query: Option<&str>,
        limit: Option<usize>,
        cursor: Option<(chrono::DateTime<Utc>, Uuid)>,
    ) -> String {
        let mut path = format!("/v1/files?workspace_id={ws_id}");
        if let Some(cid) = channel_id
            && !cid.is_nil()
        {
            path.push_str(&format!("&channel_id={cid}"));
        }
        if let Some(uid) = uploader_id
            && !uid.is_nil()
        {
            path.push_str(&format!("&uploader_id={uid}"));
        }
        if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
            path.push_str("&q=");
            path.push_str(&url_encode(q));
        }
        if let Some(lim) = limit {
            path.push_str(&format!("&limit={lim}"));
        }
        if let Some((created_at, cursor_id)) = cursor {
            path.push_str("&cursor_created_at=");
            path.push_str(&url_encode(&created_at.to_rfc3339()));
            path.push_str(&format!("&cursor_id={cursor_id}"));
        }
        path
    }

    pub fn workspace_file_from_dto(dto: FileDto) -> WorkspaceFileItem {
        WorkspaceFileItem {
            id: dto.id,
            name: dto.name,
            mime: dto.mime,
            size_bytes: dto.size.max(0) as u64,
            created_at: dto.created_at,
            uploader_id: Some(dto.uploader_id),
            uploader: dto.uploader_name,
            uploader_avatar_url: dto.uploader_avatar_file_id.map(|fid| format!("file:{fid}")),
            channel_id: dto.channel_id,
            channel_kind: dto.channel_kind,
            channel_name: dto.channel_name.unwrap_or_default(),
            message_id: dto.message_id,
            parent_id: dto.parent_id,
        }
    }

    pub fn apply_file_dtos(store: ClientStore, dtos: Vec<FileDto>, append: bool) {
        let raw_len = dtos.len();
        let last_cursor = dtos.last().map(|f| (f.created_at, f.id));
        let allowed_ch: HashSet<Uuid> = store
            .channels
            .with_untracked(|chs| chs.iter().map(|c| c.id).collect());
        let filter_channels = !allowed_ch.is_empty();
        let filtered_dtos: Vec<FileDto> = dtos
            .into_iter()
            .filter(|f| {
                f.channel_id.is_none_or(|cid| {
                    !store.is_channel_purged_untracked(cid)
                        && (!filter_channels || allowed_ch.contains(&cid))
                })
            })
            .collect();
        let mut thumbhashes = Vec::new();
        let mut dims = Vec::new();
        for f in &filtered_dtos {
            if let Some(ref th) = f.thumbhash
                && !th.is_empty()
            {
                thumbhashes.push((f.id, th.clone()));
            }
            if let (Some(w), Some(h)) = (f.width, f.height)
                && w > 0
                && h > 0
            {
                dims.push((f.id, w as u32, h as u32));
            }
        }
        let mapped: Vec<WorkspaceFileItem> = filtered_dtos
            .into_iter()
            .map(workspace_file_from_dto)
            .collect();
        batch(|| {
            for (fid, w, h) in dims {
                store.insert_media_dimensions(fid, w, h);
            }
            if append {
                store.workspace_files.update(|existing| {
                    let seen: HashSet<Uuid> = existing.iter().map(|f| f.id).collect();
                    for item in mapped {
                        if !seen.contains(&item.id) {
                            existing.push(item);
                        }
                    }
                });
            } else {
                store.workspace_files.set(mapped);
            }
            if let Some((ts, id)) = last_cursor {
                store.files_cursor_created_at.set(Some(ts));
                store.files_cursor_id.set(Some(id));
            } else if !append {
                store.files_cursor_created_at.set(None);
                store.files_cursor_id.set(None);
            }
            store.files_has_more.set(raw_len >= FILES_PAGE_SIZE);
        });
        for (fid, th) in thumbhashes {
            decode_thumbhash_async(store, fid, th);
        }
    }

    pub fn fetch_workspace_files(
        store: ClientStore,
        channel_id: Option<Uuid>,
        only_mine: bool,
        clear_existing: bool,
    ) {
        if !store.is_live_connected_untracked() {
            store.files_loading.set(false);
            store.files_loading_more.set(false);
            store.files_has_more.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.files_loading.set(false);
            store.files_loading_more.set(false);
            return;
        }
        let seq = store.files_fetch_seq.get_untracked().wrapping_add(1);
        store.files_fetch_seq.set(seq);
        let sgen = current_session_generation();
        let uploader_id = only_mine
            .then(|| store.effective_current_user_id_untracked())
            .flatten();
        let active_query = store.files_search_query.get_untracked();
        let path = build_files_query_path(
            ws_id,
            channel_id,
            uploader_id,
            None,
            Some(FILES_PAGE_SIZE),
            None,
        );
        batch(|| {
            store.files_loading.set(true);
            store.files_loading_more.set(false);
            store.files_load_error.set(None);
            if clear_existing {
                store.workspace_files.set(Vec::new());
                store.files_cursor_created_at.set(None);
                store.files_cursor_id.set(None);
                store.files_has_more.set(false);
            }
        });
        spawn_app(async move {
            let res = authed_request_typed::<Vec<FileDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.files_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    batch(|| {
                        apply_file_dtos(store, dtos, false);
                        store.files_loading.set(false);
                        store.files_load_error.set(None);
                    });
                    if !active_query.trim().is_empty() {
                        search_workspace_files_remote(store, active_query);
                    }
                }
                Err(e) => {
                    let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                        store.tr("filesLoadFailedToast")
                    } else {
                        api_error_text(
                            store.locale.get_untracked(),
                            &e.code,
                            (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                        )
                    };
                    batch(|| {
                        store.files_loading.set(false);
                        store.files_load_error.set(Some(msg.clone()));
                    });
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        });
    }

    pub fn load_more_workspace_files(store: ClientStore) {
        if !store.is_live_connected_untracked()
            || store.files_loading.get_untracked()
            || store.files_loading_more.get_untracked()
            || !store.files_has_more.get_untracked()
        {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            return;
        }
        let (cursor_ts, cursor_id) = match (
            store.files_cursor_created_at.get_untracked(),
            store.files_cursor_id.get_untracked(),
        ) {
            (Some(ts), Some(id)) => (ts, id),
            _ => {
                store.files_has_more.set(false);
                return;
            }
        };
        let channel_id = store.files_channel_filter.get_untracked();
        let only_mine = store.files_only_mine.get_untracked();
        let uploader_id = only_mine
            .then(|| store.effective_current_user_id_untracked())
            .flatten();
        let seq = store.files_fetch_seq.get_untracked();
        let sgen = current_session_generation();
        let path = build_files_query_path(
            ws_id,
            channel_id,
            uploader_id,
            None,
            Some(FILES_PAGE_SIZE),
            Some((cursor_ts, cursor_id)),
        );
        batch(|| {
            store.files_loading_more.set(true);
            store.files_load_error.set(None);
        });
        spawn_app(async move {
            let res = authed_request_typed::<Vec<FileDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.files_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    batch(|| {
                        apply_file_dtos(store, dtos, true);
                        store.files_loading_more.set(false);
                        store.files_load_error.set(None);
                    });
                }
                Err(e) => {
                    store.files_loading_more.set(false);
                    toast_err(store, &e);
                }
            }
        });
    }

    pub fn search_workspace_files_remote(store: ClientStore, query: String) {
        let trimmed = query.trim().to_string();
        let next_search_seq = store.files_search_seq.get_untracked().wrapping_add(1);
        store.files_search_seq.set(next_search_seq);
        if trimmed.is_empty() || !store.is_live_connected_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            return;
        }
        let channel_id = store.files_channel_filter.get_untracked();
        let only_mine = store.files_only_mine.get_untracked();
        let uploader_id = only_mine
            .then(|| store.effective_current_user_id_untracked())
            .flatten();
        let fetch_seq = store.files_fetch_seq.get_untracked();
        let sgen = current_session_generation();
        spawn_app(async move {
            timer(Duration::from_millis(320)).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.files_search_seq.get_untracked() != next_search_seq
                || store.files_fetch_seq.get_untracked() != fetch_seq
                || store.files_channel_filter.get_untracked() != channel_id
                || store.files_only_mine.get_untracked() != only_mine
            {
                return;
            }
            let path = build_files_query_path(
                ws_id,
                channel_id,
                uploader_id,
                Some(&trimmed),
                Some(FILES_PAGE_SIZE),
                None,
            );
            let Ok(matches) = authed_request_typed::<Vec<FileDto>>(store, "GET", &path, None).await
            else {
                return;
            };
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.files_fetch_seq.get_untracked() != fetch_seq
                || store.files_channel_filter.get_untracked() != channel_id
                || store.files_only_mine.get_untracked() != only_mine
            {
                return;
            }
            let existing: HashSet<Uuid> = store
                .workspace_files
                .with_untracked(|fs| fs.iter().map(|f| f.id).collect());
            let additions: Vec<WorkspaceFileItem> = matches
                .into_iter()
                .filter(|f| !existing.contains(&f.id))
                .map(workspace_file_from_dto)
                .collect();
            if additions.is_empty() {
                return;
            }
            store.workspace_files.update(|fs| {
                let mut next = Vec::with_capacity(additions.len() + fs.len());
                next.extend(additions);
                next.append(fs);
                *fs = next;
            });
        });
    }

    pub fn delete_workspace_file(store: ClientStore, file_id: Uuid) {
        if file_id.is_nil() {
            return;
        }
        let target_opt = store
            .workspace_files
            .with_untracked(|fs| fs.iter().find(|f| f.id == file_id).cloned());
        if let Some(ref f) = target_opt
            && (f.message_id.is_some() || f.parent_id.is_some())
        {
            store.toast_info("filesDeleteReferencedToast");
            return;
        }
        let deleted_size = target_opt
            .as_ref()
            .map(|f| i64::try_from(f.size_bytes).unwrap_or(0))
            .unwrap_or(0);
        if !store.is_live_connected_untracked() {
            store.remove_workspace_file_local(file_id);
            if deleted_size > 0 {
                store.adjust_local_storage_used_bytes(-deleted_size);
            }
            store.toast_ok("filesDeletedToast");
            return;
        }
        if store.files_deleting_ids.with_untracked(|s| s.contains(&file_id)) {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        store.files_deleting_ids.update(|s| {
            s.insert(file_id);
        });
        spawn_app(async move {
            let res = authed_request(store, "DELETE", &format!("/v1/files/{file_id}"), None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            store.files_deleting_ids.update(|s| {
                s.remove(&file_id);
            });
            match res {
                Ok(_) => {
                    store.remove_workspace_file_local(file_id);
                    if deleted_size > 0 {
                        store.adjust_local_storage_used_bytes(-deleted_size);
                    }
                    store.toast_ok("filesDeletedToast");
                }
                Err(e) => {
                    if e.code == "file_referenced" {
                        store.toast_info("filesDeleteReferencedToast");
                    } else {
                        let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                            store.tr("filesDeleteFailedToast")
                        } else {
                            api_error_text(
                                store.locale.get_untracked(),
                                &e.code,
                                (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                            )
                        };
                        store.show_toast(msg, OpsToastTone::Error);
                    }
                }
            }
        });
    }

    pub fn toggle_live_later(
        store: ClientStore,
        msg_id: Uuid,
        later: bool,
        prev_item: Option<ChatMessageItem>,
        prev_meta: Option<LaterMeta>,
    ) {
        if !store.is_live_connected_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let method = if later { "POST" } else { "DELETE" };
        let path = format!("/v1/messages/{msg_id}/later");
        spawn_app(async move {
            let res = authed_request(store, method, &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            if let Err(e) = res {
                batch(|| {
                    if later {
                        store.later_ids.update(|ids| { ids.remove(&msg_id); });
                        store.later_items.update(|items| items.retain(|m| m.id != msg_id));
                        store.later_meta.update(|meta| { meta.remove(&msg_id); });
                    } else {
                        store.later_ids.update(|ids| { ids.insert(msg_id); });
                        if let Some(item) = prev_item {
                            store.later_items.update(|items| {
                                if !items.iter().any(|x| x.id == msg_id) {
                                    items.insert(0, item);
                                }
                            });
                        }
                        if let Some(m) = prev_meta {
                            store.later_meta.update(|meta| { meta.insert(msg_id, m); });
                        }
                    }
                });
                let fallback_key = if later {
                    "errLaterSaveFailed"
                } else {
                    "errLaterRemoveFailed"
                };
                let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                    store.tr(fallback_key)
                } else {
                    api_error_text(
                        store.locale.get_untracked(),
                        &e.code,
                        (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                    )
                };
                store.show_toast(msg, OpsToastTone::Error);
            } else if later && store.rail_view.get_untracked() == crate::state::RailView::Later {
                fetch_later_items(store);
            }
        });
    }

    pub(crate) fn apply_created_live_channel(
        store: ClientStore,
        expected_ws_id: Uuid,
        expected_wgen: u64,
        ch_dto: ChannelDto,
        me_id: Option<Uuid>,
        target_category_id: Option<Uuid>,
        req_seq: u64,
    ) -> bool {
        if expected_ws_id.is_nil()
            || ch_dto.workspace_id != expected_ws_id
            || store.workspace_revoke_seq.with(|m| m.get(&expected_ws_id).copied().unwrap_or(0) > req_seq)
            || store.channel_purge_seq.with(|m| m.get(&ch_dto.id).copied().unwrap_or(0) > req_seq)
            || store.active_workspace_id.get_untracked() != expected_ws_id
            || store.workspace_generation.with(|g| *g) != expected_wgen
        {
            return false;
        }
        let is_latest_nav = store.claim_latest_channel_nav_intent(req_seq);
        let seq = crate::local_cache::next_cache_op_seq();
        store.mark_workspace_channels_sync(expected_ws_id, seq);
        let ch = channel_from_dto(&ch_dto, me_id);
        let cid = ch.id;
        store.mark_channel_rejoined(cid, seq);
        store.record_known_workspace_channel(expected_ws_id, cid);
        store.channels.update(|list| { list.retain(|c| c.id != cid); list.push(ch); });
        if is_latest_nav {
            store.select_channel_auto(cid);
            store.mobile_chat_open.set(true);
        }
        if let Some(cat_id) = target_category_id
            && !crate::state::is_local_placeholder_category_id(cat_id)
            && store.channel_categories.with_untracked(|cats| cats.iter().any(|c| c.id == cat_id && c.kind == "custom"))
        {
            crate::live_api_ext::assign_channel_to_category(store, cat_id, cid);
        } else {
            crate::live_api_ext::fetch_channel_categories(store);
        }
        store.toast_ok("toastChannelCreated");
        true
    }
    pub fn create_live_channel(
        store: ClientStore,
        name: String,
        topic: String,
        kind: String,
        target_category_id: Option<Uuid>,
        member_ids: Vec<Uuid>,
    ) {
        if !store.is_live_connected() { return; }
        let (ws_id, wgen, me_id, req_seq) = (
            store.active_workspace_id.get_untracked(),
            store.workspace_generation.with(|g| *g),
            store.current_user_id.get_untracked(),
            crate::local_cache::next_cache_op_seq(),
        );
        if ws_id.is_nil() { return; }
        store.mark_latest_channel_nav_req(req_seq);
        let req = CreateChannelRequest {
            name,
            topic: (!topic.trim().is_empty()).then_some(topic),
            kind: Some(kind),
            member_ids,
        };
        spawn_authed_typed_ok::<ChannelDto>(store, "POST", format!("/v1/workspaces/{ws_id}/channels"), to_val(&req), move |ch_dto| {
            apply_created_live_channel(store, ws_id, wgen, ch_dto, me_id, target_category_id, req_seq);
        });
    }
    pub fn run_live_search(store: ClientStore, query: String, channel_id: Option<Uuid>, sender_id: Option<Uuid>, immediate: bool) {
        let q = query.trim().to_string();
        let seq = store.search_seq.get().wrapping_add(1);
        store.search_seq.set(seq);
        let ws_id = store.active_workspace_id.get();
        if !store.is_live_connected() || ws_id.is_nil() || (q.is_empty() && channel_id.is_none() && sender_id.is_none()) {
            store.command_search_loading.set(false);
            store.search_results.set(Vec::new());
            return;
        }
        store.command_search_loading.set(true);
        let sgen = current_session_generation();
        spawn_app(async move {
            if !immediate { timer(Duration::from_millis(200)).await; }
            let still_active = || current_session_generation() == sgen && store.active_workspace_id.get() == ws_id && store.search_seq.get() == seq;
            if !still_active() { return; }
            let mut path = format!("/v1/search?workspace_id={ws_id}&q={}&limit=25", url_encode(&q));
            if let Some(cid) = channel_id { path.push_str(&format!("&channel_id={cid}")); }
            if let Some(sid) = sender_id { path.push_str(&format!("&sender_id={sid}")); }
            let res = authed_request_typed::<SearchResponse>(store, "GET", &path, None).await;
            if !still_active() { return; }
            let locale = store.locale.get();
            let hits: Vec<ChatMessageItem> = match res {
                Ok(r) => r.messages.iter().map(|m| message_from_dto(m, locale)).collect(),
                Err(_) => Vec::new(),
            };
            prefetch_messages_media(store, &hits);
            store.search_results.set(hits);
            store.command_search_loading.set(false);
        });
    }
    pub fn build_mentions_query_path(workspace_id: Uuid, unread_only: bool) -> String {
        let mut path = format!("/v1/mentions?workspace_id={workspace_id}");
        if unread_only {
            path.push_str("&unread_only=true");
        }
        path
    }
    pub(crate) fn apply_mention_dtos(
        store: ClientStore,
        dtos: Vec<MentionDto>,
        locale: Locale,
        now: DateTime<Utc>,
    ) {
        let (allowed_ch, cleared_floors): (HashSet<Uuid>, HashMap<Uuid, i64>) = store
            .channels
            .with_untracked(|chs| {
                (
                    chs.iter().map(|c| c.id).collect(),
                    chs.iter().map(|c| (c.id, c.cleared_before_seq)).collect(),
                )
            });
        let filter_channels = !allowed_ch.is_empty();
        let mut items = Vec::with_capacity(dtos.len());
        let mut meta = HashMap::with_capacity(dtos.len());
        for dto in dtos {
            if store.is_channel_purged_untracked(dto.message.channel_id)
                || (filter_channels && !allowed_ch.contains(&dto.message.channel_id))
                || dto_deleted_or_cleared(store, &cleared_floors, &dto.message)
            {
                continue;
            }
            let msg = message_from_dto_at(&dto.message, locale, now);
            meta.insert(
                msg.id,
                MentionMeta {
                    channel_name: dto.channel_name,
                    unread: dto.unread,
                },
            );
            items.push(msg);
        }
        prefetch_messages_media(store, &items);
        batch(|| {
            store.mentions_meta.set(meta);
            store.mentions_list.set(items);
        });
    }
    pub fn fetch_mentions(store: ClientStore, unread_only_override: Option<bool>) {
        let unread_only = unread_only_override.unwrap_or_else(|| store.mentions_unread_only.get_untracked());
        let filter_changed = unread_only != store.mentions_unread_only.get_untracked();
        if filter_changed {
            store.mentions_unread_only.set(unread_only);
        }
        if !store.is_live_connected_untracked() {
            store.mentions_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.mentions_loading.set(false);
            return;
        }
        let seq = store.mentions_fetch_seq.get_untracked().wrapping_add(1);
        store.mentions_fetch_seq.set(seq);
        let sgen = current_session_generation();
        let path = build_mentions_query_path(ws_id, unread_only);
        batch(|| {
            store.mentions_loading.set(true);
            if filter_changed {
                store.mentions_list.set(Vec::new());
            }
        });
        spawn_app(async move {
            let res = authed_request_typed::<Vec<MentionDto>>(store, "GET", &path, None).await;
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.mentions_fetch_seq.get_untracked() != seq
            {
                return;
            }
            match res {
                Ok(dtos) => {
                    let locale = store.locale.get_untracked();
                    let now = Utc::now();
                    batch(|| {
                        apply_mention_dtos(store, dtos, locale, now);
                        store.mentions_loading.set(false);
                    });
                }
                Err(e) => {
                    store.mentions_loading.set(false);
                    let msg = if e.code.trim().is_empty() && e.message.trim().is_empty() {
                        store.tr("errMentionsLoadFailed")
                    } else {
                        api_error_text(
                            store.locale.get_untracked(),
                            &e.code,
                            (!e.message.trim().is_empty()).then_some(e.message.as_str()),
                        )
                    };
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        });
    }
    pub fn set_mentions_unread_only(store: ClientStore, unread_only: bool) {
        if store.mentions_unread_only.get_untracked() == unread_only {
            return;
        }
        if store.is_live_connected_untracked() {
            fetch_mentions(store, Some(unread_only));
        } else {
            store.mentions_unread_only.set(unread_only);
        }
    }
    pub fn fetch_workspace_invites(store: ClientStore) {
        if !store.is_live_connected_untracked() {
            store.invites_loading.set(false);
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            store.invites_loading.set(false);
            return;
        }
        let sgen = current_session_generation();
        batch(|| {
            store.invites_loading.set(true);
            store.invite_link_error.set(None);
        });
        spawn_app(async move {
            let res = authed_request_typed::<Vec<WorkspaceInviteDto>>(store, "GET", &format!("/v1/workspaces/{ws_id}/invites"), None).await;
            if current_session_generation() != sgen || store.active_workspace_id.get_untracked() != ws_id { return; }
            match res {
                Ok(dtos) => {
                    let locale = store.locale.get_untracked();
                    let invites = dtos.into_iter().map(|inv| WorkspaceInviteItem::from_dto(inv, locale)).collect();
                    batch(|| {
                        store.workspace_invites.set(invites);
                        store.invites_loading.set(false);
                        store.invite_link_error.set(None);
                    });
                }
                Err(err) => {
                    let msg = err.localized(store.locale.get_untracked());
                    batch(|| {
                        store.invites_loading.set(false);
                        store.invite_link_error.set(Some(msg));
                    });
                }
            }
        });
    }
    pub(crate) fn apply_created_live_invite(
        store: ClientStore,
        expected_ws_id: Uuid,
        submitted_note: &str,
        was_options_open: bool,
        item: WorkspaceInviteItem,
    ) -> bool {
        if !expected_ws_id.is_nil() && store.active_workspace_id.get_untracked() != expected_ws_id {
            return false;
        }
        store.workspace_invites.update(|l| l.insert(0, item));
        if store.invite_link_note_input.get_untracked() == submitted_note {
            if !submitted_note.is_empty() {
                store.invite_link_note_input.set(String::new());
            }
            if was_options_open {
                store.invite_show_link_options.set(false);
            }
        }
        store.invite_link_error.set(None);
        store.toast_ok("inviteLinkCreatedToast");
        true
    }
    pub fn create_live_invite(store: ClientStore) { create_live_invite_with_options(store, "member".into(), 7, 20, None); }
    pub fn create_live_invite_with_options(store: ClientStore, role: String, ttl_days: i64, max_uses: i64, note: Option<String>) {
        if store.invites_creating_quick.get_untracked() {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let submitted_note = store.invite_link_note_input.get_untracked();
        let was_options_open = store.invite_show_link_options.get_untracked();
        let clean_note = note.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if !store.is_live_connected_untracked() {
            let mut item = make_offline_invite(role, ttl_days, max_uses, store.locale.get_untracked());
            item.note = clean_note;
            let me_name = store.current_user_name.get_untracked();
            if !me_name.trim().is_empty() {
                item.creator_name = Some(me_name);
            }
            apply_created_live_invite(store, ws_id, &submitted_note, was_options_open, item);
            return;
        }
        if ws_id.is_nil() { return; }
        let sgen = current_session_generation();
        batch(|| {
            store.invites_creating_quick.set(true);
            store.invite_link_error.set(None);
        });
        let req = CreateWorkspaceInviteRequest {
            role: Some(role), ttl_days: Some(ttl_days.max(1)),
            max_uses: Some(max_uses.clamp(1, i32::MAX as i64) as i32),
            note: clean_note,
        };
        spawn_app(async move {
            let res = authed_request_typed::<CreatedWorkspaceInviteDto>(store, "POST", &format!("/v1/workspaces/{ws_id}/invites"), to_val(&req)).await;
            if current_session_generation() != sgen || store.active_workspace_id.get_untracked() != ws_id {
                return;
            }
            store.invites_creating_quick.set(false);
            match res {
                Ok(created) => {
                    let item = created_invite_to_item(created, store.locale.get_untracked());
                    apply_created_live_invite(store, ws_id, &submitted_note, was_options_open, item);
                }
                Err(err) => {
                    let msg = err.localized(store.locale.get_untracked());
                    store.invite_link_error.set(Some(msg.clone()));
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        });
    }
    pub fn update_live_display_name(store: ClientStore, raw: String) {
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            store.profile_edit_error.set(Some(store.tr("settingsAccountNameEmpty")));
            return;
        }
        if trimmed.chars().count() > 40 {
            store.profile_edit_error.set(Some(store.tr("settingsAccountNameLength")));
            return;
        }
        if !store.is_live_connected_untracked() {
            let me_id = store.current_user_id.get_untracked();
            let prev_name = store.current_user_name.get_untracked();
            batch(|| {
                store.current_user_name.set(trimmed.clone());
                update_vec_item(store.members, |m| me_id.map_or(m.display_name == prev_name, |id| m.id == id), |m| m.display_name = trimmed.clone());
                store.profile_edit_busy.set(false);
                store.profile_edit_error.set(None);
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::EditProfileName));
            });
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let req = PatchMeRequest { display_name: Some(trimmed), avatar_file_id: None, title: None };
        batch(|| {
            store.profile_edit_busy.set(true);
            store.profile_edit_error.set(None);
        });
        spawn_app(async move {
            match authed_request_typed::<UserEnvelopeResponse>(store, "PATCH", "/v1/me", to_val(&req)).await {
                Ok(resp) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.apply_user_dto(&resp.user);
                        store.profile_edit_busy.set(false);
                        store.profile_edit_error.set(None);
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::EditProfileName));
                    });
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.profile_edit_busy.set(false);
                        store.profile_edit_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    pub fn normalize_profile_title(raw: &str) -> String {
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    pub fn update_live_title(store: ClientStore, raw: String) {
        let normalized = normalize_profile_title(&raw);
        if normalized.chars().count() > 32 {
            store.profile_edit_error.set(Some(oarchat_i18n::api_error_text::api_error_text(
                store.locale.get_untracked(),
                "title_length",
                None,
            )));
            return;
        }
        let cleared = normalized.is_empty();
        let toast_key = if cleared { "settingsAccountTitleCleared" } else { "settingsAccountTitleSaved" };
        if !store.is_live_connected_untracked() {
            let me_id = store.current_user_id.get_untracked();
            let me_name = store.current_user_name.get_untracked();
            batch(|| {
                store.current_user_title.set(normalized.clone());
                update_vec_item(store.members, |m| me_id.map_or(m.display_name == me_name, |id| m.id == id), |m| m.title = normalized.clone());
                store.profile_edit_busy.set(false);
                store.profile_edit_error.set(None);
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::EditProfileTitle));
            });
            store.toast_ok(toast_key);
            return;
        }
        let (me_id, sgen) = (store.current_user_id.get_untracked(), current_session_generation());
        let req = PatchMeRequest {
            display_name: None,
            avatar_file_id: None,
            title: Some((!cleared).then_some(normalized)),
        };
        batch(|| {
            store.profile_edit_busy.set(true);
            store.profile_edit_error.set(None);
        });
        spawn_app(async move {
            match authed_request_typed::<UserEnvelopeResponse>(store, "PATCH", "/v1/me", to_val(&req)).await {
                Ok(resp) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.apply_user_dto(&resp.user);
                        store.profile_edit_busy.set(false);
                        store.profile_edit_error.set(None);
                        store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::EditProfileTitle));
                    });
                    store.toast_ok(toast_key);
                }
                Err(e) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    batch(|| {
                        store.profile_edit_busy.set(false);
                        store.profile_edit_error.set(Some(e.localized(store.locale.get_untracked())));
                    });
                }
                _ => {}
            }
        });
    }
    pub fn update_live_profile(store: ClientStore, display_name: String, title: String) {
        if !store.is_live_connected() { return; }
        let me_id = store.current_user_id.get();
        let norm_title = normalize_profile_title(&title);
        let req = PatchMeRequest {
            display_name: (!display_name.trim().is_empty()).then(|| display_name.trim().to_string()),
            avatar_file_id: None,
            title: Some((!norm_title.is_empty()).then_some(norm_title)),
        };
        spawn_authed_typed_ok::<UserEnvelopeResponse>(store, "PATCH", "/v1/me".into(), to_val(&req), move |resp| {
            if store.current_user_id.get() == me_id { store.apply_user_dto(&resp.user); }
        });
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub(crate) enum ChannelNotifyStep {
        SendNext(String),
        Done,
        Rollback { confirmed_level: String, seq: u64 },
    }
    pub(crate) fn channel_notify_enqueue(
        map: &mut HashMap<Uuid, crate::state::ChannelNotifySyncState>,
        seq_counter: &mut u64,
        channel_id: Uuid,
        desired_level: String,
        prev_level: String,
    ) -> Option<String> {
        *seq_counter = seq_counter.wrapping_add(1);
        let next_seq = *seq_counter;
        if let Some(entry) = map.get_mut(&channel_id)
            && entry.in_flight
        {
            entry.pending_level = Some(desired_level);
            entry.seq = next_seq;
            return None;
        }
        map.insert(
            channel_id,
            crate::state::ChannelNotifySyncState {
                in_flight: true,
                pending_level: None,
                confirmed_level: prev_level,
                seq: next_seq,
            },
        );
        Some(desired_level)
    }
    pub(crate) fn channel_notify_on_put_finished(
        map: &mut HashMap<Uuid, crate::state::ChannelNotifySyncState>,
        channel_id: Uuid,
        sent_level: &str,
        succeeded: bool,
    ) -> ChannelNotifyStep {
        let Some(entry) = map.get_mut(&channel_id) else {
            return ChannelNotifyStep::Done;
        };
        if succeeded {
            entry.confirmed_level = sent_level.to_string();
        }
        if let Some(next_level) = entry.pending_level.take() {
            if next_level == entry.confirmed_level {
                map.remove(&channel_id);
                return ChannelNotifyStep::Done;
            }
            return ChannelNotifyStep::SendNext(next_level);
        }
        let confirmed_level = entry.confirmed_level.clone();
        let seq = entry.seq;
        map.remove(&channel_id);
        if succeeded {
            ChannelNotifyStep::Done
        } else {
            ChannelNotifyStep::Rollback { confirmed_level, seq }
        }
    }
    fn reconcile_channel_notification_preference(
        store: ClientStore,
        ws_id: Uuid,
        channel_id: Uuid,
        sgen: u64,
        seq: u64,
    ) {
        spawn_app(async move {
            let Ok(prefs) = authed_request_typed::<Vec<oarchat_protocol::models::ChannelNotificationPreferenceDto>>(
                store,
                "GET",
                &format!("/v1/me/channel_notification_preferences?workspace_id={ws_id}"),
                None,
            ).await else {
                return;
            };
            if current_session_generation() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || store.channel_notify_sync.with(|m| m.contains_key(&channel_id))
                || store.channel_notify_inflight_token.with(|m| m.get(&channel_id).copied().unwrap_or(0) > seq)
            {
                return;
            }
            let server_level = prefs
                .into_iter()
                .find(|p| p.channel_id == channel_id)
                .map_or_else(|| "inherit".to_string(), |p| p.notify_level);
            let ch_is_dm = store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).is_some_and(|c| c.kind == "dm"));
            update_vec_item(
                store.channels,
                |c| c.id == channel_id && c.notify_level != server_level,
                |c| {
                    c.notify_level = server_level.clone();
                },
            );
            store.record_channel_notify_level(channel_id, server_level, ch_is_dm);
        });
    }
    pub fn update_channel_notification_preference(
        store: ClientStore,
        channel_id: Uuid,
        level: String,
        prev_level: String,
    ) {
        if !store.is_live_connected_untracked() { return; }
        let ws_id = store.active_workspace_id.get_untracked();
        let sgen = current_session_generation();
        let ch_is_dm = store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).is_some_and(|c| c.kind == "dm"));
        store.record_channel_notify_level(channel_id, level.clone(), ch_is_dm);
        let first_level = store.channel_notify_sync.with(|map| {
            store.channel_notify_mut_seq.with(|seq| {
                let next = channel_notify_enqueue(map, seq, channel_id, level, prev_level);
                store.channel_notify_inflight_token.with(|toks| {
                    toks.insert(channel_id, *seq);
                });
                next
            })
        });
        let Some(mut current_level) = first_level else { return };
        spawn_app(async move {
            loop {
                let req = SetChannelNotificationLevelRequest { level: current_level.clone() };
                let res = authed_request(
                    store,
                    "PUT",
                    &format!("/v1/channels/{channel_id}/notification_preference"),
                    to_val(&req),
                ).await;
                if current_session_generation() != sgen
                    || store.active_workspace_id.get_untracked() != ws_id
                {
                    return;
                }
                let step = store.channel_notify_sync.with(|map| {
                    channel_notify_on_put_finished(map, channel_id, &current_level, res.is_ok())
                });
                match step {
                    ChannelNotifyStep::SendNext(next_level) => {
                        current_level = next_level;
                    }
                    ChannelNotifyStep::Done => break,
                    ChannelNotifyStep::Rollback { confirmed_level, seq } => {
                        let ch_is_dm = store.channels.with_untracked(|chs| {
                            chs.iter().find(|c| c.id == channel_id).is_some_and(|c| c.kind == "dm")
                        });
                        store.record_channel_notify_level(channel_id, confirmed_level.clone(), ch_is_dm);
                        update_vec_item(
                            store.channels,
                            |c| c.id == channel_id,
                            |c| c.notify_level = confirmed_level.clone(),
                        );
                        if let Err(ref e) = res {
                            toast_err(store, e);
                            if e.is_retryable() && !ws_id.is_nil() {
                                reconcile_channel_notification_preference(store, ws_id, channel_id, sgen, seq);
                            }
                        }
                        break;
                    }
                }
            }
        });
    }
    pub fn rename_live_workspace(store: ClientStore, raw_name: String) {
        if store.rename_workspace_busy.get_untracked() {
            return;
        }
        let locale = store.locale.get_untracked();
        if crate::state::has_invalid_workspace_name_control_chars(&raw_name) {
            store.rename_workspace_error.set(Some(store.tr("errWorkspaceNameInvalid")));
            return;
        }
        let normalized = crate::state::normalize_workspace_name_input(&raw_name);
        if normalized.is_empty() {
            store.rename_workspace_error.set(Some(store.tr("errWorkspaceNameEmpty")));
            return;
        }
        if normalized.chars().count() > crate::state::MAX_WORKSPACE_NAME_LEN {
            store.rename_workspace_error.set(Some(store.tr("errWorkspaceNameLength")));
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        let cur_ws = store.workspaces.with_untracked(|ws| ws.iter().find(|w| w.id == ws_id).cloned());
        let Some(cur_ws) = cur_ws else {
            store.rename_workspace_error.set(Some(oarchat_i18n::api_error_text::api_error_text(locale, "not_found", None)));
            return;
        };
        let my_role = store.current_user_id.get_untracked().and_then(|id| {
            store.member_index_memo.with_untracked(|idx| idx.by_id(id).map(|m| m.role.clone()))
        }).unwrap_or_else(|| cur_ws.role.clone());
        if !matches!(my_role.as_str(), "owner" | "admin") {
            store.rename_workspace_error.set(Some(oarchat_i18n::api_error_text::api_error_text(locale, "forbidden", None)));
            return;
        }
        if normalized == cur_ws.name {
            return;
        }
        if !store.is_live_connected_untracked() {
            batch(|| {
                update_vec_item(store.workspaces, |w| w.id == ws_id, |w| w.name = normalized.clone());
                store.rename_workspace_input.set(normalized);
                store.rename_workspace_error.set(None);
                store.rename_workspace_busy.set(false);
                store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::WorkspaceRename));
            });
            store.toast_ok("settingsWorkspaceRenameSaved");
            return;
        }
        batch(|| {
            store.rename_workspace_busy.set(true);
            store.rename_workspace_error.set(None);
        });
        let (sgen, me_id, req) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            PatchWorkspaceRequest { name: Some(normalized.clone()) },
        );
        spawn_app(async move {
            match authed_request_typed::<WorkspaceDto>(store, "PATCH", &format!("/v1/workspaces/{ws_id}"), to_val(&req)).await {
                Ok(dto) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    let still_active = store.active_workspace_id.get_untracked() == ws_id;
                    batch(|| {
                        update_vec_item(store.workspaces, |w| w.id == ws_id, |w| {
                            w.name = dto.name.clone();
                            if !dto.slug.is_empty() { w.slug = dto.slug.clone(); }
                        });
                        if still_active {
                            store.rename_workspace_input.set(dto.name);
                            store.rename_workspace_busy.set(false);
                            store.rename_workspace_error.set(None);
                            store.close_overlay_if(|ov| matches!(ov, ActiveOverlay::WorkspaceRename));
                        }
                    });
                    if still_active {
                        store.toast_ok("settingsWorkspaceRenameSaved");
                    }
                }
                Err(err) if current_session_generation() == sgen && store.current_user_id.get_untracked() == me_id => {
                    if store.active_workspace_id.get_untracked() == ws_id {
                        let msg = err.localized(store.locale.get_untracked());
                        batch(|| {
                            store.rename_workspace_busy.set(false);
                            store.rename_workspace_error.set(Some(msg));
                        });
                    }
                }
                _ => {
                    if current_session_generation() == sgen
                        && store.current_user_id.get_untracked() == me_id
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        store.rename_workspace_busy.set(false);
                    }
                }
            }
        });
    }
    pub fn live_logout(store: ClientStore) {
        if store.local_demo_active.get_untracked() {
            store.exit_local_demo();
            return;
        }
        let (token, refresh, base_url, is_live) = (
            store.access_token.get_untracked(),
            store.refresh_token.get_untracked(),
            store.api_base_url.get_untracked(),
            store.is_live_connected_untracked(),
        );
        clear_ws_outbound_tx();
        crate::live_api_ext::clear_synced_fcm_registration_cache();
        crate::live_api_ext::clear_synced_apns_registration_cache();
        let fcm_token_for_unregister =
            oarchat_nshm::current_android_fcm_registration().map(|r| r.token);
        let apns_token_for_unregister =
            oarchat_nshm::current_ios_apns_registration().map(|r| r.token);
        let has_server_session = is_live
            && (token.is_some()
                || refresh.is_some()
                || cfg!(target_arch = "wasm32"));
        // Clear the local session FIRST (synchronously) so the UI leaves the authenticated
        // state immediately and a quit during slow server revocation can never resurrect
        // the session on next launch. Server revocation then runs in the background with
        // the captured tokens (M5, L33).
        crate::state::mark_boot_signed_out();
        store.clear_persisted_session();
        store.auth_stage.set(crate::state::AuthStage::SignIn);
        let sgen = current_session_generation();
        spawn_app(async move {
            // Await keychain removal on both offline and online logout paths.
            let _ = crate::local_cache::clear_credentials_and_wait(sgen).await;
            let mut server_ok = true;
            if has_server_session {
                if let (Some(tok), Some(fcm_tok)) =
                    (token.as_deref(), fcm_token_for_unregister.as_deref())
                {
                    let _ = api_request(
                        &base_url,
                        "POST",
                        "/v1/me/push_devices/unregister",
                        Some(tok),
                        to_val(&oarchat_protocol::models::UnregisterPushDeviceRequest {
                            provider: "fcm".into(),
                            token: fcm_tok.to_string(),
                        }),
                    )
                    .await;
                }
                if let (Some(tok), Some(apns_tok)) =
                    (token.as_deref(), apns_token_for_unregister.as_deref())
                {
                    let _ = api_request(
                        &base_url,
                        "POST",
                        "/v1/me/push_devices/unregister",
                        Some(tok),
                        to_val(&oarchat_protocol::models::UnregisterPushDeviceRequest {
                            provider: "apns".into(),
                            token: apns_tok.to_string(),
                        }),
                    )
                    .await;
                }
                let call_logout = || {
                    let base = base_url.clone();
                    let tok = token.clone();
                    let rt = refresh.clone();
                    async move {
                        let logout_fut = async {
                            if tok.is_some() || rt.is_some() {
                                api_request(
                                    &base,
                                    "POST",
                                    "/v1/auth/logout",
                                    tok.as_deref(),
                                    to_val(&LogoutRequest { refresh_token: rt }),
                                )
                                .await
                            } else {
                                Ok(json!({ "ok": true }))
                            }
                        };
                        #[cfg(target_arch = "wasm32")]
                        {
                            let (r1, r2) = join2(
                                logout_fut,
                                api_request_raw(
                                    &base,
                                    "POST",
                                    "/v1/auth/web-logout",
                                    None,
                                    &[("X-OarChat-Web", "1")],
                                    None,
                                ),
                            )
                            .await;
                            let ok1 = r1.is_ok()
                                || matches!(&r1, Err(e) if e.status == 401 || e.status == 404);
                            let ok2 = r2.is_ok()
                                || matches!(&r2, Err(e) if e.status == 401 || e.status == 404);
                            ok1 && ok2
                        }
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            let r1 = logout_fut.await;
                            r1.is_ok() || matches!(&r1, Err(e) if e.status == 401 || e.status == 404)
                        }
                    }
                };
                // Retry once on transient network/5xx error before giving up on server revocation (M5).
                server_ok = call_logout().await || call_logout().await;
            }
            // Only surface the warning if no new session started meanwhile.
            if !server_ok && current_session_generation() == sgen {
                store.show_toast(
                    store.tr("toastLogoutServerWarning"),
                    OpsToastTone::Warning,
                );
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    static WS_OUTBOUND_TX: std::sync::Mutex<Option<(u64, tokio::sync::mpsc::UnboundedSender<String>)>> = std::sync::Mutex::new(None);
    #[cfg(target_arch = "wasm32")]
    thread_local! {
        static WEB_WS_ACTIVE: std::cell::RefCell<Option<web_sys::WebSocket>> = const { std::cell::RefCell::new(None) };
    }
    pub fn clear_ws_outbound_tx() {
        #[cfg(not(target_arch = "wasm32"))]
        { *WS_OUTBOUND_TX.lock().unwrap_or_else(|e| e.into_inner()) = None; }
        #[cfg(target_arch = "wasm32")]
        WEB_WS_ACTIVE.with(|cell| { if let Some(ws) = cell.borrow_mut().take() { let _ = ws.close(); } });
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn clear_ws_outbound_tx_if_gen(generation: u64) {
        let mut guard = WS_OUTBOUND_TX.lock().unwrap_or_else(|e| e.into_inner());
        if guard.as_ref().is_some_and(|(g, _)| *g == generation) { *guard = None; }
    }
    pub fn send_typing_throttled(store: ClientStore) {
        if !store.is_live_connected_untracked() || !store.ws_connected.get_untracked() || !store.privacy_typing_indicators.get_untracked() { return; }
        let cid = store.active_channel_id.get_untracked();
        if cid.is_nil() { return; }
        let now_ms = Utc::now().timestamp_millis();
        let send = store.composer_typing_last.with(|(last_cid, last_ms)| {
            if *last_cid == cid && now_ms - *last_ms < 3_000 { false } else { *last_cid = cid; *last_ms = now_ms; true }
        });
        if send && let Ok(frame) = serde_json::to_string(&WsClientMessage::TypingStart { channel_id: cid }) {
            send_ws_raw_frame(frame);
        }
    }
    pub fn send_ws_raw_frame(frame: String) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Ok(guard) = WS_OUTBOUND_TX.lock() && let Some((_, ref tx)) = *guard { let _ = tx.send(frame); }
        #[cfg(target_arch = "wasm32")]
        WEB_WS_ACTIVE.with(|cell| {
            if let Some(ref ws) = *cell.borrow() && ws.ready_state() == web_sys::WebSocket::OPEN { let _ = ws.send_with_str(&frame); }
        });
    }

    enum WsAttemptPrep { Abort, Backoff, Ready(String, String) }
    async fn ws_prepare_attempt(store: ClientStore, generation: u64, needs_refresh: &mut bool) -> WsAttemptPrep {
        if store.ws_generation.get() != generation
            || store.access_token.get().is_none()
            || !store.session_identity_verified.get_untracked()
        {
            return WsAttemptPrep::Abort;
        }
        let token_near_expiry = store
            .access_token
            .get_untracked()
            .as_deref()
            .is_some_and(|t| jwt_access_token_needs_refresh(t, 120));
        if *needs_refresh || token_near_expiry {
            match crate::live_api_ext::refresh_session_single_flight(store).await {
                Ok(_) => {
                    *needs_refresh = false;
                }
                Err((401, _)) => {
                    if store.ws_generation.get() == generation {
                        handle_auth_refresh_401(store);
                    }
                    return WsAttemptPrep::Abort;
                }
                Err(_) => return if store.ws_generation.get() != generation || store.access_token.get().is_none() {
                    WsAttemptPrep::Abort
                } else { WsAttemptPrep::Backoff },
            }
        }
        if store.ws_generation.get() != generation { return WsAttemptPrep::Abort; }
        let Some(token) = store.access_token.get() else { return WsAttemptPrep::Abort };
        let ws_base = ws_base_from_http(&store.api_base_url.get());
        WsAttemptPrep::Ready(token, format!("{}/v1/ws?v=2", ws_base.trim_end_matches('/')))
    }
    fn ws_on_connected(store: ClientStore, connected_once: &mut bool) {
        store.ws_last_rx_ms.replace(Utc::now().timestamp_millis());
        store.ws_probe_gen.with(|g| *g = g.wrapping_add(1));
        batch(|| {
            store.ws_connecting.set(false);
            store.ws_connected.set(true);
            store.ws_consecutive_failures.set(0);
            store.clear_connection_grace_window();
            store.end_reconnect_sync_indicator(0);
            crate::live_api_ext::retry_failed_orphan_file_deletes(store);
        });
        crate::local_cache::flush_pending_credential_save_if_needed();
        store.clear_media_negative_cache();
        replay_pending_live_media_resolutions(store);
        store.bump_media_retry_epoch();
        crate::notebook_api::flush_pending_offline_saves(store);
        if *connected_once {
            let sync_gen = store.begin_reconnect_sync_indicator();
            // Re-sync workspace members so teammate avatar/profile changes made while offline
            // are picked up immediately on reconnect.
            let ws_id = store.active_workspace_id.get_untracked();
            if !ws_id.is_nil() {
                refresh_workspace_members_and_presence(store, ws_id);
        crate::integrations_api::load_scheduled_messages(store);
        crate::integrations_api::load_custom_slash_commands(store);
                fetch_threads(store);
                fetch_mentions(store, None);
                crate::notebook_api::catch_up_notebook_after_reconnect(store, ws_id);
                if store.issues.hydrated_workspace_id.get_untracked() == Some(ws_id)
                    || store.right_panel.get_untracked() == crate::state::RightPanel::ChannelIssues
                    || store.issues.mobile_channel_issues_id.get_untracked().is_some()
                    || (store.rail_view.get_untracked() == crate::state::RailView::Apps
                        && store.active_workspace_app.get_untracked()
                            == Some(crate::state::WorkspaceAppId::Issues))
                {
                    crate::issues_api::hydrate_issues(store, true);
                }
            }
            let active_ch = store.active_channel_id.get_untracked();
            // Evict inactive cached channels from RAM so switching back re-fetches fresh state
            // instead of showing stale pre-disconnect message gaps or missed edits/deletions.
            store.evict_inactive_channels_from_memory(active_ch);
            catch_up_channel_messages_after_seq_inner(store, active_ch, Some(sync_gen));
            if let Some(root_id) = store.active_thread_root_id.get_untracked() {
                let root_ch = store
                    .messages
                    .with_untracked(|all| all.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
                    .unwrap_or(active_ch);
                fetch_thread_replies(store, root_id, root_ch);
            }
        }
        *connected_once = true;
        crate::local_cache::flush_offline_outbox(store);
    }
    fn ws_commit_batch(store: ClientStore, ev_batch: Vec<WsServerEvent>, backoff_secs: &mut u64, consecutive_expired: &mut u32) {
        if ev_batch.iter().any(|ev| !matches!(ev, WsServerEvent::Hello { .. } | WsServerEvent::SessionRevoked { .. })) {
            *consecutive_expired = 0;
            *backoff_secs = 1;
        }
        store.apply_ws_events_batch(ev_batch);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn ws_tls_connector() -> Option<tokio_tungstenite::Connector> {
        static CFG: std::sync::OnceLock<Option<std::sync::Arc<rustls::ClientConfig>>> =
            std::sync::OnceLock::new();
        CFG.get_or_init(|| {
            use rustls_platform_verifier::BuilderVerifierExt as _;
            #[allow(deprecated)]
            let provider = rustls::crypto::CryptoProvider::get_default()
                .cloned()
                .unwrap_or_else(|| std::sync::Arc::new(rustls::crypto::ring::default_provider()));
            let builder = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .ok()?;
            let cfg = builder
                .with_platform_verifier()
                .ok()?
                .with_no_client_auth();
            Some(std::sync::Arc::new(cfg))
        })
        .clone()
        .map(tokio_tungstenite::Connector::Rustls)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn parse_ws_host_port(ws_url: &str) -> Option<(bool, String, u16)> {
        let trimmed = ws_url.trim();
        let (is_tls, rest) = if let Some(r) = trimmed.strip_prefix("wss://").or_else(|| {
            trimmed
                .get(..6)
                .is_some_and(|p| p.eq_ignore_ascii_case("wss://"))
                .then(|| &trimmed[6..])
        }) {
            (true, r)
        } else {
            let r = trimmed.strip_prefix("ws://").or_else(|| {
                trimmed
                    .get(..5)
                    .is_some_and(|p| p.eq_ignore_ascii_case("ws://"))
                    .then(|| &trimmed[5..])
            })?;
            (false, r)
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() {
            return None;
        }
        let default_port = if is_tls { 443 } else { 80 };
        if let Some(v6) = authority.strip_prefix('[') {
            let (host, tail) = v6.split_once(']')?;
            let port = if let Some(p) = tail.strip_prefix(':') {
                p.parse::<u16>().ok()?
            } else if tail.is_empty() {
                default_port
            } else {
                return None;
            };
            Some((is_tls, host.to_string(), port))
        } else if let Some((h, p)) = authority.rsplit_once(':') {
            let port = p.parse::<u16>().ok()?;
            (!h.is_empty()).then(|| (is_tls, h.to_string(), port))
        } else {
            Some((is_tls, authority.to_string(), default_port))
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ws_no_proxy_matches(host: &str, no_proxy: &str) -> bool {
        let h = host.trim().trim_matches(&['[', ']'][..]).to_ascii_lowercase();
        if h.is_empty() {
            return false;
        }
        for raw in no_proxy.split(',') {
            let pat = raw.trim().to_ascii_lowercase();
            if pat.is_empty() {
                continue;
            }
            if pat == "*" {
                return true;
            }
            let pat_host = if let Some(v6) = pat.strip_prefix('[') {
                v6.split(']').next().unwrap_or("")
            } else if pat.bytes().filter(|&b| b == b':').count() > 1 {
                pat.as_str()
            } else {
                pat.split(':').next().unwrap_or("")
            };
            let trimmed = pat_host.trim_start_matches('.');
            if trimmed.is_empty() {
                continue;
            }
            if h == trimmed || (h.len() > trimmed.len() && h.ends_with(trimmed) && h.as_bytes()[h.len() - trimmed.len() - 1] == b'.') {
                return true;
            }
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn is_ws_loopback_host(host: &str) -> bool {
        let h = host.trim().trim_matches(&['[', ']'][..]);
        if h.eq_ignore_ascii_case("localhost") || h.eq_ignore_ascii_case("localhost.") {
            return true;
        }
        if let Ok(v4) = h.parse::<std::net::Ipv4Addr>() {
            return v4.is_loopback();
        }
        if let Ok(v6) = h.parse::<std::net::Ipv6Addr>() {
            return v6.is_loopback();
        }
        false
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn resolve_ws_proxy_from_env(
        ws_url: &str,
        get_env: impl Fn(&str) -> Option<String>,
    ) -> Option<String> {
        let (is_tls, host, _) = parse_ws_host_port(ws_url)?;
        if is_ws_loopback_host(&host) {
            return None;
        }
        if let Some(np) = get_env("NO_PROXY").or_else(|| get_env("no_proxy"))
            && ws_no_proxy_matches(&host, &np)
        {
            return None;
        }
        let keys: &[&str] = if is_tls {
            &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        } else {
            &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
        };
        for k in keys {
            if let Some(v) = get_env(k).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                return Some(v);
            }
        }
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn percent_decode_lossy(raw: &str) -> String {
        fn hex_val(b: u8) -> Option<u8> {
            match b {
                b'0'..=b'9' => Some(b - b'0'),
                b'a'..=b'f' => Some(b - b'a' + 10),
                b'A'..=b'F' => Some(b - b'A' + 10),
                _ => None,
            }
        }
        let bytes = raw.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%'
                && i + 2 < bytes.len()
                && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
            {
                out.push((hi << 4) | lo);
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::type_complexity)]
    fn parse_proxy_url(raw: &str) -> Option<(String, Option<(String, String)>, String, u16)> {
        let trimmed = raw.trim();
        let (scheme, rest) = if let Some((s, r)) = trimmed.split_once("://") {
            (s.to_ascii_lowercase(), r)
        } else {
            ("http".to_string(), trimmed)
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() {
            return None;
        }
        let (creds, hostport) = match authority.rsplit_once('@') {
            Some((u, hp)) => {
                let (user, pass) = u.split_once(':').unwrap_or((u, ""));
                (
                    Some((percent_decode_lossy(user), percent_decode_lossy(pass))),
                    hp,
                )
            }
            None => (None, authority),
        };
        let default_port = match scheme.as_str() {
            "socks5" | "socks5h" => 1080,
            "https" => 443,
            _ => 8080,
        };
        let (host, port) = if let Some(v6) = hostport.strip_prefix('[') {
            let (h, tail) = v6.split_once(']')?;
            let p = if let Some(ps) = tail.strip_prefix(':') {
                ps.parse::<u16>().ok()?
            } else if tail.is_empty() {
                default_port
            } else {
                return None;
            };
            (h.to_string(), p)
        } else if let Some((h, ps)) = hostport.rsplit_once(':') {
            (h.to_string(), ps.parse::<u16>().ok()?)
        } else {
            (hostport.to_string(), default_port)
        };
        (!host.is_empty()).then_some((scheme, creds, host, port))
    }

    #[cfg(not(target_arch = "wasm32"))]
    async fn connect_ws_tcp_with_proxy(
        ws_url: &str,
        proxy_url: Option<&str>,
    ) -> std::io::Result<tokio::net::TcpStream> {
        use base64::Engine as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let (_, target_host, target_port) = parse_ws_host_port(ws_url).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid ws url")
        })?;
        let Some(proxy_raw) = proxy_url else {
            return tokio::net::TcpStream::connect((target_host.as_str(), target_port)).await;
        };
        let (scheme, creds, proxy_host, proxy_port) = parse_proxy_url(proxy_raw).ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid proxy url")
        })?;
        let mut stream = tokio::net::TcpStream::connect((proxy_host.as_str(), proxy_port)).await?;
        match scheme.as_str() {
            "http" => {
                let target_authority = if target_host.contains(':') {
                    format!("[{target_host}]:{target_port}")
                } else {
                    format!("{target_host}:{target_port}")
                };
                let mut req = format!(
                    "CONNECT {target_authority} HTTP/1.1\r\nHost: {target_authority}\r\nProxy-Connection: Keep-Alive\r\n"
                );
                if let Some((user, pass)) = creds {
                    let encoded = base64::engine::general_purpose::STANDARD
                        .encode(format!("{user}:{pass}"));
                    req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
                }
                req.push_str("\r\n");
                stream.write_all(req.as_bytes()).await?;
                let mut buf = Vec::with_capacity(256);
                let mut byte = [0u8; 1];
                while buf.len() < 8192 {
                    let n = stream.read(&mut byte).await?;
                    if n == 0 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            "proxy closed during CONNECT",
                        ));
                    }
                    buf.push(byte[0]);
                    if buf.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                if !buf.ends_with(b"\r\n\r\n") {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "proxy CONNECT response headers too large",
                    ));
                }
                let head = String::from_utf8_lossy(&buf);
                let first = head.lines().next().unwrap_or("");
                let code = first
                    .split_whitespace()
                    .nth(1)
                    .and_then(|c| c.parse::<u16>().ok())
                    .unwrap_or(0);
                if !(200..300).contains(&code) {
                    return Err(std::io::Error::other(format!(
                        "proxy CONNECT rejected ({code})"
                    )));
                }
                Ok(stream)
            }
            "socks5" | "socks5h" => {
                let auth_methods: &[u8] = if creds.is_some() {
                    &[0x05, 0x02, 0x00, 0x02]
                } else {
                    &[0x05, 0x01, 0x00]
                };
                stream.write_all(auth_methods).await?;
                let mut sel = [0u8; 2];
                stream.read_exact(&mut sel).await?;
                if sel[0] != 0x05 {
                    return Err(std::io::Error::other("invalid SOCKS5 version"));
                }
                if sel[1] == 0x02 {
                    let (user, pass) = creds.ok_or_else(|| {
                        std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "SOCKS5 proxy requires credentials",
                        )
                    })?;
                    let ub = user.as_bytes();
                    let pb = pass.as_bytes();
                    if ub.len() > 255 || pb.len() > 255 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "SOCKS5 credentials too long",
                        ));
                    }
                    let mut auth = Vec::with_capacity(3 + ub.len() + pb.len());
                    auth.push(0x01);
                    auth.push(ub.len() as u8);
                    auth.extend_from_slice(ub);
                    auth.push(pb.len() as u8);
                    auth.extend_from_slice(pb);
                    stream.write_all(&auth).await?;
                    let mut aresp = [0u8; 2];
                    stream.read_exact(&mut aresp).await?;
                    if aresp[1] != 0x00 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "SOCKS5 auth failed",
                        ));
                    }
                } else if sel[1] != 0x00 {
                    return Err(std::io::Error::other("SOCKS5 unsupported auth method"));
                }
                let mut cmd = Vec::with_capacity(7 + target_host.len());
                cmd.extend_from_slice(&[0x05, 0x01, 0x00]);
                if let Ok(v4) = target_host.parse::<std::net::Ipv4Addr>() {
                    cmd.push(0x01);
                    cmd.extend_from_slice(&v4.octets());
                } else if let Ok(v6) = target_host.parse::<std::net::Ipv6Addr>() {
                    cmd.push(0x04);
                    cmd.extend_from_slice(&v6.octets());
                } else {
                    let hb = target_host.as_bytes();
                    if hb.len() > 255 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidInput,
                            "SOCKS5 host too long",
                        ));
                    }
                    cmd.push(0x03);
                    cmd.push(hb.len() as u8);
                    cmd.extend_from_slice(hb);
                }
                cmd.extend_from_slice(&target_port.to_be_bytes());
                stream.write_all(&cmd).await?;
                let mut rep = [0u8; 4];
                stream.read_exact(&mut rep).await?;
                if rep[0] != 0x05 || rep[1] != 0x00 {
                    return Err(std::io::Error::other(format!(
                        "SOCKS5 connect failed (rep={})",
                        rep[1]
                    )));
                }
                let addr_len = match rep[3] {
                    0x01 => 4usize,
                    0x04 => 16usize,
                    0x03 => {
                        let mut l = [0u8; 1];
                        stream.read_exact(&mut l).await?;
                        l[0] as usize
                    }
                    _ => return Err(std::io::Error::other("SOCKS5 invalid atyp")),
                };
                let mut drain = vec![0u8; addr_len + 2];
                stream.read_exact(&mut drain).await?;
                Ok(stream)
            }
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "unsupported WS proxy scheme",
            )),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn_native_ws_io(
        ws_url: String, token: String, tx: tokio::sync::mpsc::Sender<WsIncoming>,
        mut out_rx: tokio::sync::mpsc::UnboundedReceiver<String>,
    ) {
        nsh_core::prelude::background(async move {
            use futures_util::{SinkExt, StreamExt};
            use tokio_tungstenite::tungstenite::{Message as WsMsg, client::IntoClientRequest};
            let Ok(mut req) = ws_url.as_str().into_client_request() else {
                let _ = tx.send(WsIncoming::Disconnected).await;
                return;
            };
            if let Ok(hv) = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(&format!("Bearer {token}")) {
                req.headers_mut().insert("Authorization", hv);
            }
            let proxy_url = resolve_ws_proxy_from_env(&ws_url, |k| std::env::var(k).ok());
            let is_tls = parse_ws_host_port(&ws_url).is_some_and(|(tls, _, _)| tls);
            let connector = if is_tls {
                ws_tls_connector()
            } else {
                Some(tokio_tungstenite::Connector::Plain)
            };
            let connect_res = tokio::time::timeout(Duration::from_secs(12), async {
                let tcp = connect_ws_tcp_with_proxy(&ws_url, proxy_url.as_deref())
                    .await
                    .map_err(tokio_tungstenite::tungstenite::Error::Io)?;
                let _ = tcp.set_nodelay(true);
                tokio_tungstenite::client_async_tls_with_config(req, tcp, None, connector).await
            })
            .await;
            match connect_res {
                Ok(Ok((mut stream, _))) => {
                    if tx.send(WsIncoming::Connected).await.is_err() { return; }
                    let mut hb = tokio::time::interval(Duration::from_secs(25));
                    let mut last_rx = std::time::Instant::now();
                    loop {
                        tokio::select! {
                            _ = hb.tick() => {
                                if last_rx.elapsed() > Duration::from_secs(65) { break; }
                                let ping = serde_json::to_string(&WsClientMessage::Ping).unwrap_or_else(|_| r#"{"type":"ping"}"#.into());
                                if stream.send(WsMsg::Text(ping.into())).await.is_err() { break; }
                            }
                            out = out_rx.recv() => match out {
                                Some(m) => { if stream.send(WsMsg::Text(m.into())).await.is_err() { break; } }
                                None => break,
                            },
                            frame = stream.next() => match frame {
                                Some(Ok(WsMsg::Text(txt))) => {
                                    last_rx = std::time::Instant::now();
                                    if let Ok(ev) = serde_json::from_str::<WsServerEvent>(&txt) && tx.send(WsIncoming::Event(ev)).await.is_err() { return; }
                                }
                                Some(Ok(WsMsg::Ping(_) | WsMsg::Pong(_))) => {
                                    last_rx = std::time::Instant::now();
                                    let _ = tx.try_send(WsIncoming::Activity);
                                }
                                Some(Ok(WsMsg::Close(_))) | None | Some(Err(_)) => break,
                                _ => {}
                            }
                        }
                    }
                }
                Ok(Err(tokio_tungstenite::tungstenite::Error::Http(resp)))
                    if resp.status().as_u16() == 401 =>
                {
                    let _ = tx.send(WsIncoming::AuthRejected).await;
                    return;
                }
                Ok(Err(_)) | Err(_) => {}
            }
            let _ = tx.send(WsIncoming::Disconnected).await;
        });
    }

    pub fn start_live_websocket(store: ClientStore) {
        start_live_websocket_inner(store, true);
    }

    fn start_live_websocket_inner(store: ClientStore, arm_grace: bool) {
        let generation = store.ws_generation.get().wrapping_add(1);
        batch(|| {
            store.ws_generation.set(generation);
            store.ws_connected.set(false);
            store.ws_connecting.set(true);
        });
        if arm_grace
            && store.ws_consecutive_failures.get_untracked() == 0
            && store.os_network_online()
            && !store.os_cellular_restricted()
            && !store.connection_grace_active.get_untracked()
        {
            store.arm_connection_grace_window(crate::state::CONNECTION_GRACE_MS);
        }
        #[cfg(not(target_arch = "wasm32"))]
        spawn_app(async move {
            let (mut backoff_secs, mut connected_once, mut needs_refresh, mut consec_exp, mut consec_unopened) = (1u64, false, false, 0u32, 0u32);
            loop {
                if !store.os_network_online() || store.os_cellular_restricted() {
                    if store.ws_generation.get_untracked() == generation {
                        store.ws_connecting.set(false);
                    }
                    timer(Duration::from_secs(15)).await;
                    if store.ws_generation.get_untracked() != generation {
                        return;
                    }
                    continue;
                }
                let (token, ws_url) = match ws_prepare_attempt(store, generation, &mut needs_refresh).await {
                    WsAttemptPrep::Abort => {
                        clear_ws_outbound_tx_if_gen(generation);
                        if store.ws_generation.get_untracked() == generation {
                            store.ws_connecting.set(false);
                        }
                        return;
                    }
                    WsAttemptPrep::Backoff => {
                        if store.ws_generation.get_untracked() == generation {
                            store.ws_connecting.set(true);
                            store
                                .ws_consecutive_failures
                                .update(|n| *n = n.saturating_add(1));
                        }
                        timer(Duration::from_secs(backoff_secs)).await;
                        backoff_secs = (backoff_secs * 2).min(15);
                        continue;
                    }
                    WsAttemptPrep::Ready(t, u) => (t, u),
                };
                if store.ws_generation.get_untracked() == generation {
                    store.ws_connecting.set(true);
                }
                let (tx, mut rx) = tokio::sync::mpsc::channel::<WsIncoming>(512);
                let (out_tx, out_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
                if let Ok(mut guard) = WS_OUTBOUND_TX.lock() { *guard = Some((generation, out_tx)); }
                spawn_native_ws_io(ws_url, token, tx, out_rx);
                let (mut immediate_refresh, mut connected_at, mut pending) = (false, None, None);
                loop {
                    let msg = match pending.take() {
                        Some(m) => m,
                        None => match rx.recv().await { Some(m) => m, None => break },
                    };
                    if store.ws_generation.get_untracked() != generation || store.access_token.get_untracked().is_none() {
                        clear_ws_outbound_tx_if_gen(generation);
                        return;
                    }
                    match msg {
                        WsIncoming::Connected => {
                            consec_unopened = 0;
                            connected_at = Some(std::time::Instant::now());
                            ws_on_connected(store, &mut connected_once);
                        }
                        WsIncoming::Activity => {
                            store.ws_last_rx_ms.replace(Utc::now().timestamp_millis());
                        }
                        WsIncoming::AuthRejected => {
                            batch(|| {
                                store.ws_connected.set(false);
                                store.ws_connecting.set(true);
                            });
                            clear_ws_outbound_tx_if_gen(generation);
                            needs_refresh = true;
                            consec_exp = consec_exp.saturating_add(1);
                            immediate_refresh = consec_exp == 1;
                            break;
                        }
                        WsIncoming::Disconnected => {
                            let stable_drop = connected_at
                                .is_some_and(|t: std::time::Instant| t.elapsed() >= Duration::from_secs(10));
                            batch(|| {
                                store.ws_connected.set(false);
                                store.ws_connecting.set(true);
                                if stable_drop {
                                    store.ws_consecutive_failures.set(1);
                                } else {
                                    store
                                        .ws_consecutive_failures
                                        .update(|n| *n = n.saturating_add(1));
                                }
                            });
                            if stable_drop {
                                backoff_secs = 1;
                                consec_exp = 0;
                                consec_unopened = 0;
                                if store.os_network_online() && !store.os_cellular_restricted() {
                                    store.arm_connection_grace_window(
                                        crate::state::CONNECTION_GRACE_MS,
                                    );
                                }
                            } else if connected_at.is_none() {
                                consec_unopened = consec_unopened.saturating_add(1);
                                if consec_unopened >= 3 {
                                    consec_unopened = 0;
                                    needs_refresh = true;
                                }
                            }
                            break;
                        }
                        WsIncoming::Event(WsServerEvent::SessionRevoked { ref reason, .. }) if reason == "session_expired" => {
                            batch(|| {
                                store.ws_connected.set(false);
                                store.ws_connecting.set(true);
                            });
                            clear_ws_outbound_tx_if_gen(generation);
                            needs_refresh = true;
                            if connected_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(10)) { consec_exp = 0; backoff_secs = 1; }
                            consec_exp = consec_exp.saturating_add(1);
                            immediate_refresh = consec_exp == 1;
                            break;
                        }
                        WsIncoming::Event(WsServerEvent::SessionRevoked { ref reason, .. }) if reason == "ip_blocked" => {
                            // IP blacklist disconnects WS without revoking the server session:
                            // NEVER clear persisted credentials, outbox, or drafts.
                            batch(|| {
                                store.ws_connected.set(false);
                                store.ws_connecting.set(true);
                                store.ws_consecutive_failures.set(2);
                            });
                            clear_ws_outbound_tx_if_gen(generation);
                            if backoff_secs <= 1 {
                                store.toast_warn("toastIpBlocked");
                            }
                            backoff_secs = backoff_secs.max(5);
                            break;
                        }
                        WsIncoming::Event(first_ev) => {
                            store.ws_last_rx_ms.replace(Utc::now().timestamp_millis());
                            let mut ev_batch = vec![first_ev];
                            while ev_batch.len() < 64 {
                                match rx.try_recv() {
                                    Ok(WsIncoming::Event(ev)) => {
                                        if matches!(&ev, WsServerEvent::SessionRevoked { reason, .. } if reason == "session_expired" || reason == "ip_blocked") {
                                            pending = Some(WsIncoming::Event(ev));
                                            break;
                                        }
                                        ev_batch.push(ev);
                                    }
                                    Ok(WsIncoming::Activity) => {}
                                    Ok(ctrl) => { pending = Some(ctrl); break; }
                                    Err(_) => break,
                                }
                            }
                            ws_commit_batch(store, ev_batch, &mut backoff_secs, &mut consec_exp);
                        }
                    }
                }
                if !immediate_refresh { timer(Duration::from_secs(backoff_secs)).await; backoff_secs = (backoff_secs * 2).min(15); }
            }
        });

        #[cfg(target_arch = "wasm32")]
        {
            use std::cell::RefCell;
            use std::rc::Rc;
            use wasm_bindgen::{JsCast, closure::Closure};
            struct NextMsg(Rc<RefCell<WebWsQueueState>>);
            impl Future for NextMsg {
                type Output = Option<WebWsMsg>;
                fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                    let mut st = self.0.borrow_mut();
                    if let Some(item) = st.pop_front() { Poll::Ready(Some(item)) }
                    else if st.closed { Poll::Ready(None) }
                    else { st.waker = Some(cx.waker().clone()); Poll::Pending }
                }
            }
            spawn_app(async move {
                let (mut backoff_secs, mut connected_once, mut needs_refresh, mut consec_exp, mut consec_unopened) = (1u64, false, false, 0u32, 0u32);
                loop {
                    if !store.os_network_online() {
                        if store.ws_generation.get_untracked() == generation {
                            store.ws_connecting.set(false);
                        }
                        timer(Duration::from_secs(15)).await;
                        if store.ws_generation.get_untracked() != generation {
                            return;
                        }
                        continue;
                    }
                    let (token, ws_url) = match ws_prepare_attempt(store, generation, &mut needs_refresh).await {
                        WsAttemptPrep::Abort => {
                            if store.ws_generation.get_untracked() == generation {
                                store.ws_connecting.set(false);
                            }
                            return;
                        }
                        WsAttemptPrep::Backoff => {
                            if store.ws_generation.get_untracked() == generation {
                                store.ws_connecting.set(true);
                                store
                                    .ws_consecutive_failures
                                    .update(|n| *n = n.saturating_add(1));
                            }
                            timer(Duration::from_secs(backoff_secs)).await;
                            backoff_secs = (backoff_secs * 2).min(15);
                            continue;
                        }
                        WsAttemptPrep::Ready(t, u) => (t, u),
                    };
                    if store.ws_generation.get_untracked() == generation {
                        store.ws_connecting.set(true);
                    }
                    let protocols = js_sys::Array::new();
                    protocols.push(&wasm_bindgen::JsValue::from_str("oarchat.v2"));
                    protocols.push(&wasm_bindgen::JsValue::from_str(&format!("oarchat-bearer.{token}")));
                    let Ok(ws) = web_sys::WebSocket::new_with_str_sequence(&ws_url, &protocols) else {
                        batch(|| {
                            store.ws_connected.set(false);
                            store
                                .ws_consecutive_failures
                                .update(|n| *n = n.saturating_add(1));
                        });
                        timer(Duration::from_secs(backoff_secs)).await;
                        backoff_secs = (backoff_secs * 2).min(15);
                        continue;
                    };
                    let queue = Rc::new(RefCell::new(WebWsQueueState::new()));
                    WEB_WS_ACTIVE.with(|cell| { if let Some(old) = cell.borrow_mut().replace(ws.clone()) { let _ = old.close(); } });
                    let last_rx_ms = Rc::new(RefCell::new(js_sys::Date::now()));
                    let (q_open, rx_open) = (queue.clone(), last_rx_ms.clone());
                    let onopen = Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
                        *rx_open.borrow_mut() = js_sys::Date::now();
                        let _ = q_open.borrow_mut().push(WebWsMsg::Connected, false);
                    });
                    ws.set_onopen(Some(onopen.as_ref().unchecked_ref()));
                    let (q_msg, rx_msg, ws_msg) = (queue.clone(), last_rx_ms.clone(), ws.clone());
                    let onmessage = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
                        *rx_msg.borrow_mut() = js_sys::Date::now();
                        if let Some(txt) = ev.data().as_string()
                            && !q_msg.borrow_mut().push(WebWsMsg::RawText(txt), false)
                        {
                            // Frame or inbound queue exceeded cap: close socket immediately
                            // to enforce backpressure and reconnect cleanly (F-debdc58b3b).
                            let _ = ws_msg.close();
                        }
                    });
                    ws.set_onmessage(Some(onmessage.as_ref().unchecked_ref()));
                    let q_close = queue.clone();
                    let onclose = Closure::<dyn FnMut(web_sys::CloseEvent)>::new(move |_: web_sys::CloseEvent| {
                        let _ = q_close.borrow_mut().push(WebWsMsg::Disconnected, true);
                    });
                    ws.set_onclose(Some(onclose.as_ref().unchecked_ref()));
                    let (ws_hb, rx_hb) = (ws.clone(), last_rx_ms.clone());
                    spawn_app(async move {
                        loop {
                            timer(Duration::from_secs(25)).await;
                            if store.ws_generation.get_untracked() != generation || ws_hb.ready_state() != web_sys::WebSocket::OPEN { break; }
                            let ping = serde_json::to_string(&WsClientMessage::Ping).unwrap_or_else(|_| r#"{"type":"ping"}"#.into());
                            if js_sys::Date::now() - *rx_hb.borrow() > 65_000.0 || ws_hb.send_with_str(&ping).is_err() { let _ = ws_hb.close(); break; }
                        }
                    });
                    let (mut immediate_refresh, mut connected_at_ms) = (false, None);
                    while let Some(msg) = NextMsg(queue.clone()).await {
                        if store.ws_generation.get_untracked() != generation || store.access_token.get_untracked().is_none() {
                            let _ = ws.close();
                            ws.set_onopen(None); ws.set_onmessage(None); ws.set_onclose(None);
                            return;
                        }
                        match msg {
                            WebWsMsg::Connected => {
                                consec_unopened = 0;
                                connected_at_ms = Some(js_sys::Date::now());
                                ws_on_connected(store, &mut connected_once);
                            }
                            WebWsMsg::Disconnected => {
                                let stable_drop = connected_at_ms
                                    .is_some_and(|t| js_sys::Date::now() - t >= 10_000.0);
                                batch(|| {
                                    store.ws_connected.set(false);
                                    store.ws_connecting.set(true);
                                    if stable_drop {
                                        store.ws_consecutive_failures.set(1);
                                    } else {
                                        store
                                            .ws_consecutive_failures
                                            .update(|n| *n = n.saturating_add(1));
                                    }
                                });
                                if stable_drop {
                                    backoff_secs = 1;
                                    consec_exp = 0;
                                    consec_unopened = 0;
                                    if store.os_network_online() {
                                        store.arm_connection_grace_window(
                                            crate::state::CONNECTION_GRACE_MS,
                                        );
                                    }
                                } else if connected_at_ms.is_none() {
                                    consec_unopened = consec_unopened.saturating_add(1);
                                    if consec_unopened >= 2 {
                                        consec_unopened = 0;
                                        needs_refresh = true;
                                    }
                                }
                                break;
                            }
                            WebWsMsg::RawText(first_txt) => {
                                store.ws_last_rx_ms.replace(Utc::now().timestamp_millis());
                                let perf = web_sys::window().and_then(|w| w.performance());
                                let t0 = perf.as_ref().map_or(0.0, |p| p.now());
                                let (mut ev_batch, mut expired, mut ip_blocked) = (Vec::with_capacity(12), false, false);
                                fn push_ws_raw(raw: &str, expired: &mut bool, ip_blocked: &mut bool, ev_batch: &mut Vec<WsServerEvent>) {
                                    if let Ok(ev) = serde_json::from_str::<WsServerEvent>(raw) {
                                        if matches!(&ev, WsServerEvent::SessionRevoked { reason, .. } if reason == "session_expired") { *expired = true; }
                                        else if matches!(&ev, WsServerEvent::SessionRevoked { reason, .. } if reason == "ip_blocked") { *ip_blocked = true; }
                                        else { ev_batch.push(ev); }
                                    }
                                }
                                push_ws_raw(&first_txt, &mut expired, &mut ip_blocked, &mut ev_batch);
                                while !expired && !ip_blocked && ev_batch.len() < 12 {
                                    if perf.as_ref().is_some_and(|p| p.now() - t0 >= 3.0) { break; }
                                    let next_raw = queue.borrow_mut().pop_front_raw_text();
                                    let Some(raw) = next_raw else { break };
                                    push_ws_raw(&raw, &mut expired, &mut ip_blocked, &mut ev_batch);
                                }
                                if !ev_batch.is_empty() { ws_commit_batch(store, ev_batch, &mut backoff_secs, &mut consec_exp); }
                                if ip_blocked {
                                    batch(|| {
                                        store.ws_connected.set(false);
                                        store.ws_connecting.set(true);
                                        store.ws_consecutive_failures.set(2);
                                    });
                                    let _ = ws.close();
                                    if backoff_secs <= 1 {
                                        store.toast_warn("toastIpBlocked");
                                    }
                                    backoff_secs = backoff_secs.max(5);
                                    break;
                                }
                                if expired {
                                    batch(|| {
                                        store.ws_connected.set(false);
                                        store.ws_connecting.set(true);
                                    });
                                    let _ = ws.close();
                                    needs_refresh = true;
                                    if connected_at_ms.is_some_and(|t| js_sys::Date::now() - t >= 10_000.0) { consec_exp = 0; backoff_secs = 1; }
                                    consec_exp = consec_exp.saturating_add(1);
                                    immediate_refresh = consec_exp == 1;
                                    break;
                                }
                                if perf.as_ref().is_some_and(|p| p.now() - t0 >= 3.0) && !queue.borrow().items.is_empty() {
                                    nsh_core::prelude::next_frame().await;
                                }
                            }
                        }
                    }
                    ws.set_onopen(None); ws.set_onmessage(None); ws.set_onclose(None);
                    drop((onopen, onmessage, onclose));
                    if !immediate_refresh { timer(Duration::from_secs(backoff_secs)).await; backoff_secs = (backoff_secs * 2).min(15); }
                }
            });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reconcile_reconnect_tail_messages(
        all: &mut Vec<ChatMessageItem>,
        channel_id: Uuid,
        pre_tail_max_seq: i64,
        tail_has_more: bool,
        mut tail_items: Vec<ChatMessageItem>,
        dto_clients: &HashMap<Uuid, Uuid>,
        tail_clients: &HashSet<Uuid>,
        active_thread_root: Option<Uuid>,
    ) {
        let tail_ids: HashSet<Uuid> = tail_items.iter().map(|m| m.id).collect();
        let max_tail_seq = tail_items.iter().map(|m| m.seq).max().unwrap_or(0);
        let reconcile_upper_seq = max_tail_seq.max(pre_tail_max_seq);
        let _ = tail_has_more;
        preserve_client_keys(all, &mut tail_items, dto_clients);
        // 1. Keep other channels untouched, and keep unconfirmed outbox messages.
        // 2. Keep any realtime WS message strictly newer than the HTTP snapshot window
        //    (`seq > reconcile_upper_seq`) so in-flight tail fetches never clobber fresh WS frames.
        // 3. Evict pre-disconnect root messages (`seq <= reconcile_upper_seq`) — both deleted
        //    messages within the tail and older un-reconciled pages beyond the 50-msg window
        //    (which scroll-up re-fetches cleanly via `has_more_history`) — except the currently
        //    open thread root and its replies (refreshed independently by `fetch_thread_replies`).
        all.retain(|e| {
            if e.channel_id != channel_id {
                return true;
            }
            if e.pending_outbox {
                return !tail_clients.contains(&e.id)
                    && !e.client_key.is_some_and(|ck| tail_clients.contains(&ck));
            }
            if tail_ids.contains(&e.id) {
                return false;
            }
            if e.seq > reconcile_upper_seq {
                return true;
            }
            if active_thread_root.is_some_and(|root| e.id == root || e.parent_id == Some(root)) {
                return true;
            }
            if e.parent_id.is_none() {
                return false;
            }
            // Keep replies whose parent root survives in `tail_ids` or arrived after the window.
            e.parent_id.is_some_and(|pid| tail_ids.contains(&pid))
        });
        all.extend(tail_items);
        sort_channel_messages(all);
    }

    pub(crate) fn ws_base_from_http(base_url: &str) -> String {
        if let Some(prefix) = base_url.get(..8)
            && prefix.eq_ignore_ascii_case("https://")
        {
            format!("wss://{}", &base_url[8..])
        } else if let Some(prefix) = base_url.get(..7)
            && prefix.eq_ignore_ascii_case("http://")
        {
            format!("ws://{}", &base_url[7..])
        } else {
            base_url.to_string()
        }
    }
    pub(crate) fn url_encode(input: &str) -> String {
        const HEX: &[u8; 16] = b"0123456789ABCDEF";
        let mut out = String::with_capacity(input.len());
        for b in input.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(b as char); }
            else { out.push('%'); out.push(HEX[(b >> 4) as usize] as char); out.push(HEX[(b & 0x0F) as usize] as char); }
        }
        out
    }
    #[cfg(not(target_arch = "wasm32"))]
    enum WsIncoming { Connected, Activity, AuthRejected, Disconnected, Event(WsServerEvent) }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_core::prelude::*;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[test]
    fn v5_reconciled_channel_messages_unchanged_preserves_newer_inflight_ws_messages() {
        let ch = Uuid::new_v4();
        let now = Utc::now();
        let mk = |seq: i64, text: &str| {
            let mut m = ChatMessageItem::new_base(
                Uuid::new_v4(),
                ch,
                Some(Uuid::new_v4()),
                "Alice",
                text,
                now,
                "Today",
            );
            m.seq = seq;
            m
        };
        let m10 = mk(10, "msg-10");
        let m11 = mk(11, "msg-11");
        let m12_ws = mk(12, "inflight-ws-12");
        let existing = vec![m10.clone(), m11.clone(), m12_ws];
        let mut fetched = vec![m10, m11];
        let fetched_ids: HashSet<Uuid> = fetched.iter().map(|m| m.id).collect();
        let client_ids: HashSet<Uuid> = HashSet::new();
        let deleted = crate::state::FifoSet::new(16);

        assert!(
            reconciled_channel_messages_unchanged(
                &existing,
                ch,
                &fetched,
                &fetched_ids,
                &client_ids,
                0,
                10,
                false,
                &deleted,
            ),
            "newer in-flight WS message (seq > max_seq) must not cause false mismatch or eviction"
        );

        fetched[1].body = "msg-11-edited".into();
        assert!(
            !reconciled_channel_messages_unchanged(
                &existing,
                ch,
                &fetched,
                &fetched_ids,
                &client_ids,
                0,
                10,
                false,
                &deleted,
            ),
            "edited message inside fetched window must still trigger reconciliation"
        );
    }

    #[component]
    fn ThreadSummaryGhostScrubFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        let ch_id = store.active_channel_id.get_untracked();
        let now = Utc::now();
        let ghost_tid = Uuid::new_v4();
        let returned_tid = Uuid::new_v4();
        store.thread_unread_counts.update(|m| {
            m.insert(ghost_tid, 4);
        });
        let dto = ThreadSummaryDto {
            parent: MessageDto {
                id: returned_tid,
                channel_id: ch_id,
                parent_id: None,
                sender_id: Uuid::new_v4(),
                sender_name: "Alice".into(),
                webhook: false,
                seq: 30,
                body: json!({"text": "Active thread"}),
                client_msg_id: returned_tid,
                created_at: now,
                edited_at: None,
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 2,
                rank: None,
                pinned: false,
                saved: false,
            },
            channel_name: "general".into(),
            last_reply_text: "reply".into(),
            last_reply_sender_name: "Bob".into(),
            last_reply_sender_id: None,
            last_reply_attachment_kind: None,
            last_reply_seq: 32,
            last_reply_id: None,
            last_reply_at: now,
            unread_reply_count: 2,
            following: true,
            participant_ids: Vec::new(),
            participant_names: Vec::new(),
        };
        apply_thread_summary_dtos(store, vec![dto], Locale::En, now);
        assert_eq!(
            store
                .thread_unread_counts
                .with_untracked(|m| m.get(&ghost_tid).copied()),
            None,
            "V8: stale ghost key must be scrubbed from thread_unread_counts"
        );
        assert_eq!(
            store
                .thread_unread_counts
                .with_untracked(|m| m.get(&returned_tid).copied()),
            Some(2)
        );
        view().child(text("v8-ghost-scrub-ok"))
    }

    #[test]
    fn v8_apply_thread_summary_dtos_scrubs_ghost_unread_keys() {
        let mut cfg = EngineConfig::new(windowed_root::<ThreadSummaryGhostScrubFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start ThreadSummaryGhostScrubFixture");
        app.wait_for("v8-ghost-scrub-ok")
            .expect("ghost thread unread key scrubbed");
    }

    #[test]
    fn native_bounded_http_omits_content_length_on_bodyless_requests() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let server = std::thread::spawn(move || {
            let mut captured = Vec::new();
            for _ in 0..5 {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(std::time::Duration::from_secs(2)))
                    .ok();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                loop {
                    let n = stream.read(&mut tmp).expect("read request");
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(hdr_end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let hdr_str = String::from_utf8_lossy(&buf[..hdr_end]).to_string();
                        let expected_body: usize = hdr_str
                            .lines()
                            .find_map(|l| {
                                let (k, v) = l.split_once(':')?;
                                k.trim()
                                    .eq_ignore_ascii_case("content-length")
                                    .then(|| v.trim().parse::<usize>().ok())
                                    .flatten()
                            })
                            .unwrap_or(0);
                        if buf.len() >= hdr_end + 4 + expected_body {
                            break;
                        }
                    }
                }
                captured.push(String::from_utf8_lossy(&buf).into_owned());
                let resp = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                stream.write_all(resp).expect("write response");
            }
            captured
        });

        let url = format!("http://{addr}/v1/test");
        let (st_get, body_get) = send_json_http_native_bounded(
            &url,
            "GET",
            &[("Accept".into(), "application/json".into())],
            None,
            1024,
        )
        .expect("GET request");
        assert_eq!(st_get, 200);
        assert_eq!(body_get, b"{}");

        let (st_del, body_del) = send_json_http_native_bounded(
            &url,
            "DELETE",
            &[("Accept".into(), "application/json".into())],
            None,
            1024,
        )
        .expect("DELETE request");
        assert_eq!(st_del, 200);
        assert_eq!(body_del, b"{}");

        let (st_post_empty, body_post_empty) = send_json_http_native_bounded(
            &url,
            "POST",
            &[("Accept".into(), "application/json".into())],
            None,
            1024,
        )
        .expect("bodyless POST request");
        assert_eq!(st_post_empty, 200);
        assert_eq!(body_post_empty, b"{}");

        let (st_put_empty, body_put_empty) = send_json_http_native_bounded(
            &url,
            "PUT",
            &[("Accept".into(), "application/json".into())],
            None,
            1024,
        )
        .expect("bodyless PUT request");
        assert_eq!(st_put_empty, 200);
        assert_eq!(body_put_empty, b"{}");

        let (st_post, body_post) = send_json_http_native_bounded(
            &url,
            "POST",
            &[("Content-Type".into(), "application/json".into())],
            Some(b"{\"a\":1}".to_vec()),
            1024,
        )
        .expect("POST request");
        assert_eq!(st_post, 200);
        assert_eq!(body_post, b"{}");

        let reqs = server.join().expect("server thread");
        let header_block = |raw: &str| {
            raw.split("\r\n\r\n")
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
        };
        let get_headers = header_block(&reqs[0]);
        assert!(
            !get_headers.contains("content-length"),
            "bodyless GET must not emit Content-Length header, got:\n{}",
            reqs[0]
        );
        let del_headers = header_block(&reqs[1]);
        assert!(
            !del_headers.contains("content-length"),
            "bodyless DELETE must not emit Content-Length header, got:\n{}",
            reqs[1]
        );
        let post_empty_headers = header_block(&reqs[2]);
        assert!(
            post_empty_headers.contains("content-length: 0"),
            "bodyless POST must emit Content-Length: 0, got:\n{}",
            reqs[2]
        );
        let put_empty_headers = header_block(&reqs[3]);
        assert!(
            put_empty_headers.contains("content-length: 0"),
            "bodyless PUT must emit Content-Length: 0, got:\n{}",
            reqs[3]
        );
        let post_headers = header_block(&reqs[4]);
        assert!(
            post_headers.contains("content-length: 7"),
            "POST with body must emit exact Content-Length header, got:\n{}",
            reqs[4]
        );
    }

    #[test]
    fn ws_proxy_resolution_and_no_proxy_matching_work() {
        assert_eq!(
            parse_ws_host_port("wss://api.oarchat.com/v1/ws?v=2"),
            Some((true, "api.oarchat.com".into(), 443))
        );
        assert_eq!(
            parse_ws_host_port("ws://127.0.0.1:8091/v1/ws?v=2"),
            Some((false, "127.0.0.1".into(), 8091))
        );
        assert_eq!(
            parse_ws_host_port("wss://[::1]:8443/v1/ws"),
            Some((true, "::1".into(), 8443))
        );
        assert!(ws_no_proxy_matches("127.0.0.1", "localhost,127.0.0.1"));
        assert!(ws_no_proxy_matches("chat.corp.internal", ".corp.internal"));
        assert!(!ws_no_proxy_matches("evilcorp.internal", ".corp.internal"));
        assert!(ws_no_proxy_matches("anything.example", "*"));
        assert!(ws_no_proxy_matches("::1", "::1"));
        assert!(ws_no_proxy_matches("fd00::10", "localhost,fd00::10"));
        assert!(!ws_no_proxy_matches("api.fd00", "fd00::10"));

        let env_map = |k: &str| match k {
            "HTTPS_PROXY" => Some("http://proxy.local:7890".into()),
            "HTTP_PROXY" => Some("socks5h://127.0.0.1:1080".into()),
            "NO_PROXY" => Some("localhost,127.0.0.1,.corp.internal".into()),
            _ => None,
        };
        assert_eq!(
            resolve_ws_proxy_from_env("wss://api.oarchat.com/v1/ws", env_map).as_deref(),
            Some("http://proxy.local:7890")
        );
        assert_eq!(
            resolve_ws_proxy_from_env("ws://team.example/v1/ws", env_map).as_deref(),
            Some("socks5h://127.0.0.1:1080")
        );
        assert_eq!(
            resolve_ws_proxy_from_env("ws://127.0.0.1:8091/v1/ws", env_map),
            None
        );
        // Loopback must ALWAYS bypass env proxies even when NO_PROXY is unset.
        let env_no_bypass = |k: &str| match k {
            "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY" => Some("http://127.0.0.1:7890".into()),
            _ => None,
        };
        assert_eq!(
            resolve_ws_proxy_from_env("ws://127.0.0.1:8091/v1/ws", env_no_bypass),
            None
        );
        assert_eq!(
            resolve_ws_proxy_from_env("ws://localhost:8091/v1/ws", env_no_bypass),
            None
        );
        assert_eq!(
            resolve_ws_proxy_from_env("ws://[::1]:8091/v1/ws", env_no_bypass),
            None
        );
        assert_eq!(
            resolve_ws_proxy_from_env("wss://chat.corp.internal/v1/ws", env_map),
            None
        );
    }

    #[test]
    fn ws_tcp_connect_through_http_connect_and_socks5_proxies_works() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        rt.block_on(async {
            // 1. Mock HTTP CONNECT proxy with Basic auth.
            let http_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind http proxy");
            let http_addr = http_listener.local_addr().expect("http proxy addr");
            let http_task = tokio::spawn(async move {
                let (mut s, _) = http_listener.accept().await.expect("accept http proxy");
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.expect("read connect header");
                    req.push(b[0]);
                }
                let txt = String::from_utf8_lossy(&req).into_owned();
                assert!(txt.starts_with("CONNECT api.oarchat.test:443 HTTP/1.1\r\n"));
                assert!(txt.contains("Proxy-Authorization: Basic "));
                s.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .expect("write 200");
                let mut ping = [0u8; 4];
                s.read_exact(&mut ping).await.expect("read tunneled ping");
                assert_eq!(&ping, b"PING");
                s.write_all(b"PONG").await.expect("write tunneled pong");
            });
            let proxy_url = format!("http://alice:secret@{http_addr}");
            let mut client =
                connect_ws_tcp_with_proxy("wss://api.oarchat.test/v1/ws", Some(&proxy_url))
                    .await
                    .expect("HTTP CONNECT tunnel succeeds");
            client.write_all(b"PING").await.expect("send ping");
            let mut pong = [0u8; 4];
            client.read_exact(&mut pong).await.expect("read pong");
            assert_eq!(&pong, b"PONG");
            http_task.await.expect("http proxy task");

            // 2. Mock SOCKS5h proxy with RFC 1929 username/password auth.
            let socks_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind socks5 proxy");
            let socks_addr = socks_listener.local_addr().expect("socks5 proxy addr");
            let socks_task = tokio::spawn(async move {
                let (mut s, _) = socks_listener.accept().await.expect("accept socks5");
                let mut greet = [0u8; 4];
                s.read_exact(&mut greet).await.expect("read greet");
                assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
                s.write_all(&[0x05, 0x02]).await.expect("select user/pass");
                let mut ahdr = [0u8; 2];
                s.read_exact(&mut ahdr).await.expect("read auth hdr");
                assert_eq!(ahdr[0], 0x01);
                let mut ubuf = vec![0u8; ahdr[1] as usize];
                s.read_exact(&mut ubuf).await.expect("read user");
                let mut plen = [0u8; 1];
                s.read_exact(&mut plen).await.expect("read pass len");
                let mut pbuf = vec![0u8; plen[0] as usize];
                s.read_exact(&mut pbuf).await.expect("read pass");
                assert_eq!(
                    (ubuf.as_slice(), pbuf.as_slice()),
                    (&b"bob"[..], &b"pw"[..])
                );
                s.write_all(&[0x01, 0x00]).await.expect("auth ok");
                let mut chdr = [0u8; 5];
                s.read_exact(&mut chdr).await.expect("read connect hdr");
                assert_eq!(&chdr[..4], &[0x05, 0x01, 0x00, 0x03]);
                let mut host = vec![0u8; chdr[4] as usize];
                s.read_exact(&mut host).await.expect("read host");
                let mut port = [0u8; 2];
                s.read_exact(&mut port).await.expect("read port");
                assert_eq!(host, b"api.oarchat.test");
                assert_eq!(u16::from_be_bytes(port), 443);
                s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .expect("connect ok");
                let mut hi = [0u8; 2];
                s.read_exact(&mut hi).await.expect("read hi");
                assert_eq!(&hi, b"HI");
                s.write_all(b"OK").await.expect("write ok");
            });
            let socks_url = format!("socks5h://bob:pw@{socks_addr}");
            let mut sclient =
                connect_ws_tcp_with_proxy("wss://api.oarchat.test/v1/ws", Some(&socks_url))
                    .await
                    .expect("SOCKS5h tunnel succeeds");
            sclient.write_all(b"HI").await.expect("send hi");
            let mut ok = [0u8; 2];
            sclient.read_exact(&mut ok).await.expect("read ok");
            assert_eq!(&ok, b"OK");
            socks_task.await.expect("socks5 proxy task");
        });
    }

    #[test]
    fn ws_tcp_connect_percent_decodes_proxy_creds_and_rejects_oversized_connect_headers() {
        use base64::Engine as _;
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        assert_eq!(
            percent_decode_lossy("alice%40corp:p%3Ass%40123%25%ZZ%2"),
            "alice@corp:p:ss@123%%ZZ%2"
        );

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("build tokio runtime");
        rt.block_on(async {
            // 1. Percent-encoded proxy credentials over HTTP CONNECT Basic auth.
            let expected_basic =
                base64::engine::general_purpose::STANDARD.encode("alice@corp:p:ss@123%");
            let expected_auth_line = format!("Proxy-Authorization: Basic {expected_basic}\r\n");
            let http_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind http proxy");
            let http_addr = http_listener.local_addr().expect("http proxy addr");
            let http_task = tokio::spawn(async move {
                let (mut s, _) = http_listener.accept().await.expect("accept http proxy");
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.expect("read connect header");
                    req.push(b[0]);
                }
                let txt = String::from_utf8_lossy(&req).into_owned();
                assert!(
                    txt.contains(&expected_auth_line),
                    "expected decoded Basic auth header {expected_auth_line:?}, got:\n{txt}"
                );
                s.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    .await
                    .expect("write 200");
            });
            let http_proxy_url = format!("http://alice%40corp:p%3Ass%40123%25@{http_addr}");
            let _client =
                connect_ws_tcp_with_proxy("wss://api.oarchat.test/v1/ws", Some(&http_proxy_url))
                    .await
                    .expect("HTTP CONNECT with percent-encoded creds succeeds");
            http_task.await.expect("http proxy task");

            // 2. Percent-encoded proxy credentials over SOCKS5h RFC 1929 auth.
            let socks_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind socks5 proxy");
            let socks_addr = socks_listener.local_addr().expect("socks5 proxy addr");
            let socks_task = tokio::spawn(async move {
                let (mut s, _) = socks_listener.accept().await.expect("accept socks5");
                let mut greet = [0u8; 4];
                s.read_exact(&mut greet).await.expect("read greet");
                assert_eq!(greet, [0x05, 0x02, 0x00, 0x02]);
                s.write_all(&[0x05, 0x02]).await.expect("select user/pass");
                let mut ahdr = [0u8; 2];
                s.read_exact(&mut ahdr).await.expect("read auth hdr");
                assert_eq!(ahdr[0], 0x01);
                let mut ubuf = vec![0u8; ahdr[1] as usize];
                s.read_exact(&mut ubuf).await.expect("read user");
                let mut plen = [0u8; 1];
                s.read_exact(&mut plen).await.expect("read pass len");
                let mut pbuf = vec![0u8; plen[0] as usize];
                s.read_exact(&mut pbuf).await.expect("read pass");
                assert_eq!(
                    (ubuf.as_slice(), pbuf.as_slice()),
                    (&b"bob@corp"[..], &b"p:w#1"[..])
                );
                s.write_all(&[0x01, 0x00]).await.expect("auth ok");
                let mut chdr = [0u8; 5];
                s.read_exact(&mut chdr).await.expect("read connect hdr");
                let mut host = vec![0u8; chdr[4] as usize];
                s.read_exact(&mut host).await.expect("read host");
                let mut port = [0u8; 2];
                s.read_exact(&mut port).await.expect("read port");
                s.write_all(&[0x05, 0x00, 0x00, 0x01, 127, 0, 0, 1, 0, 0])
                    .await
                    .expect("connect ok");
            });
            let socks_url = format!("socks5h://bob%40corp:p%3Aw%231@{socks_addr}");
            let _sclient =
                connect_ws_tcp_with_proxy("wss://api.oarchat.test/v1/ws", Some(&socks_url))
                    .await
                    .expect("SOCKS5h with percent-encoded creds succeeds");
            socks_task.await.expect("socks5 proxy task");

            // 3. Oversized (>8 KiB) HTTP CONNECT 200 header block without \r\n\r\n terminator.
            let over_listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind oversized http proxy");
            let over_addr = over_listener.local_addr().expect("oversized proxy addr");
            let over_task = tokio::spawn(async move {
                let (mut s, _) = over_listener
                    .accept()
                    .await
                    .expect("accept oversized http proxy");
                let mut req = Vec::new();
                let mut b = [0u8; 1];
                while !req.ends_with(b"\r\n\r\n") {
                    s.read_exact(&mut b).await.expect("read connect header");
                    req.push(b[0]);
                }
                let mut resp = b"HTTP/1.1 200 Connection Established\r\nX-Pad: ".to_vec();
                resp.extend_from_slice(&[b'a'; 8200]);
                resp.extend_from_slice(b"\r\n");
                let _ = s.write_all(&resp).await;
                let _ = s.read(&mut b).await;
            });
            let over_proxy_url = format!("http://{over_addr}");
            let err =
                connect_ws_tcp_with_proxy("wss://api.oarchat.test/v1/ws", Some(&over_proxy_url))
                    .await
                    .expect_err("oversized HTTP CONNECT headers without CRLFCRLF must fail");
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            over_task.await.expect("oversized proxy task");
        });
    }

    #[test]
    fn idempotent_get_retries_once_on_transport_reset_while_non_idempotent_post_does_not() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_srv = hits.clone();
        let srv = std::thread::spawn(move || {
            // Connection 1 (GET): abrupt EOF (simulates stale keep-alive reset after sleep)
            // Connection 2 (GET silent retry): 200 OK
            // Connection 3 (POST /v1/messages): abrupt EOF -> must NOT auto-retry!
            for idx in 0..3 {
                let (mut stream, _) = listener.accept().expect("accept");
                hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut tmp = [0u8; 512];
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.read(&mut tmp);
                if idx == 1 {
                    let resp =
                        b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}";
                    stream.write_all(resp).expect("write 200");
                }
                drop(stream);
            }
        });

        #[component]
        fn IdempotentRetryFixture() -> impl IntoElement {
            let status = signal(String::new());
            let base = std::env::var("OARCHAT_TEST_RETRY_BASE").unwrap_or_default();
            spawn_app(async move {
                let g = api_request_raw(&base, "GET", "/v1/me", None, &[], None).await;
                let p = api_request_raw(
                    &base,
                    "POST",
                    "/v1/messages",
                    None,
                    &[],
                    Some(json!({"body": "hi"})),
                )
                .await;
                status.set(format!(
                    "get_ok={}|post_err={}",
                    g.ok().and_then(|v| v.get("ok").and_then(Value::as_bool)) == Some(true),
                    p.is_err()
                ));
            });
            view().child(text(move || status.get()))
        }

        // Pass ephemeral loopback URL via thread-local/env for the fixture component.
        unsafe { std::env::set_var("OARCHAT_TEST_RETRY_BASE", format!("http://{addr}")) };
        let mut cfg = EngineConfig::new(windowed_root::<IdempotentRetryFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start IdempotentRetryFixture");
        app.wait_for("text:get_ok=true|post_err=true")
            .expect("GET retried silently once while non-idempotent POST did not");
        srv.join().expect("server thread");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            3,
            "expected exactly 2 hits for GET retry + 1 hit for POST"
        );
    }

    #[test]
    fn three_state_connection_grace_window_os_offline_and_cellular_restricted() {
        use nsh_core::platform::{CellularData, Network, NetworkKind};

        #[component]
        fn ConnStateFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.live_mode.set(true);
            store.ws_connected.set(false);
            store.ws_connecting.set(false);
            store.session_identity_verified.set(false);
            store.session_restoring.set(true);
            store.arm_connection_grace_window(60_000);

            let expire_grace = oarchat_ui::ui_pressable("cs-expire-grace", move || {
                store.clear_connection_grace_window();
            })
            .w(px(20.0))
            .h(px(20.0));
            let trigger_backoff1 = oarchat_ui::ui_pressable("cs-backoff-1", move || {
                store.session_restoring.set(false);
                store.session_restore_backoff_pending.set(true);
                store.ws_consecutive_failures.set(1);
            })
            .w(px(20.0))
            .h(px(20.0));
            let trigger_fail2 = oarchat_ui::ui_pressable("cs-fail-2", move || {
                store.ws_consecutive_failures.set(2);
            })
            .w(px(20.0))
            .h(px(20.0));
            let mark_ws_connected = oarchat_ui::ui_pressable("cs-ws-up", move || {
                store.ws_connected.set(true);
                store.ws_connecting.set(false);
                store.session_restoring.set(false);
                store.ws_consecutive_failures.set(0);
                store.clear_connection_grace_window();
            })
            .w(px(20.0))
            .h(px(20.0));
            let try_early_react = oarchat_ui::ui_pressable("cs-early-react", move || {
                let mid = store.messages.with_untracked(|ms| ms[0].id);
                store.toggle_reaction(mid, "👍");
            })
            .w(px(20.0))
            .h(px(20.0));
            let check_retry_plan = oarchat_ui::ui_pressable("cs-plan-retry", move || {
                store.auth_stage.set(AuthStage::Restoring);
                let sgen = crate::local_cache::current_session_generation();
                let exp = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
                let plan = plan_session_restore_retry(store, sgen, &exp);
                assert_eq!(plan, SessionRestoreRetryPlan::Ignored);
                assert_eq!(store.auth_stage.get_untracked(), AuthStage::Restoring);
                assert!(store.session_restore_retry_actions_visible.get_untracked());
            })
            .w(px(20.0))
            .h(px(20.0));

            let probe = text(move || {
                let st = store.connection_ui_state();
                format!("cs={st:?}|online={}", store.is_connection_online())
            });
            let toast_probe = text(move || store.toast.get().map(|t| t.0).unwrap_or_default());

            view()
                .size_full()
                .flex_col()
                .child(crate::workspace_chrome::channel_island_header(store))
                .child(
                    view()
                        .flex_row()
                        .child(expire_grace)
                        .child(trigger_backoff1)
                        .child(trigger_fail2)
                        .child(mark_ws_connected)
                        .child(try_early_react)
                        .child(check_retry_plan),
                )
                .child(probe)
                .child(toast_probe)
        }

        let mut cfg = EngineConfig::new(windowed_root::<ConnStateFixture>());
        cfg.viewport = Size::new(Points(1024.0), Points(640.0));
        cfg.environment.network = Network::new(NetworkKind::Wifi);
        let mut app = Headless::start(cfg).expect("start ConnStateFixture");

        // 1. Inside grace window while restoring -> ConnectingQuiet, header pill hidden (no 离线 flash!)
        app.wait_for("text:cs=ConnectingQuiet|online=true")
            .expect("quiet connecting during grace window");
        assert!(
            app.screen()
                .layout("id:channel-connection-pill")
                .unwrap()
                .is_none(),
            "channel header must NOT flash offline pill during quiet grace window"
        );

        // 1b. OS explicitly reports NetworkKind::None -> 0ms immediate Offline even during grace!
        app.set_environment("os-offline", |env| {
            env.network = Network::new(NetworkKind::None);
        })
        .expect("set os offline");
        app.wait_for("text:cs=Offline|online=false")
            .expect("OS offline must bypass grace immediately");
        app.wait_for("id:channel-connection-pill")
            .expect("offline pill shown immediately on OS offline");
        app.set_environment("os-wifi-back", |env| {
            env.network = Network::new(NetworkKind::Wifi);
        })
        .expect("restore os wifi");
        app.wait_for("text:cs=ConnectingQuiet|online=true")
            .expect("returns to ConnectingQuiet when wifi restored inside grace");

        // 2. Early reaction while restoring & OS online -> calm "正在连接服务器，请稍候" toast (NOT 离线!)
        app.press("id:cs-early-react").expect("early react");
        app.wait_for("正在连接服务器，请稍候")
            .expect("restoring action shows connecting toast instead of offline");

        // 3. Grace expires while still connecting -> ConnectingVisible ("连接中")
        app.press("id:cs-expire-grace").expect("expire grace");
        app.wait_for("text:cs=ConnectingVisible|online=false")
            .expect("transitions to ConnectingVisible after grace");
        app.wait_for("id:channel-connection-pill")
            .expect("connecting pill rendered after grace");
        app.wait_for("连接中…")
            .expect("connecting label rendered after grace");

        // 3b. Restore attempt 0 fails and enters 2s backoff -> stays steadily ConnectingVisible (no flicker to Offline!)
        app.press("id:cs-backoff-1").expect("enter backoff 1");
        app.wait_for("text:cs=ConnectingVisible|online=false")
            .expect("backoff sleep must stay ConnectingVisible without oscillating to Offline");

        // 4. Consecutive failures >= 2 -> Offline ("离线")
        app.press("id:cs-fail-2").expect("bump failures");
        app.wait_for("text:cs=Offline|online=false")
            .expect("offline state after repeated failures");
        app.wait_for("离线 · 重试")
            .expect("offline label after repeated failures");

        // 5. Connected -> Online, pill hides
        app.press("id:cs-ws-up").expect("mark ws connected");
        app.wait_for("text:cs=Online|online=true")
            .expect("back to Online");
        assert!(
            app.screen()
                .layout("id:channel-connection-pill")
                .unwrap()
                .is_none()
        );

        // 5b. Airplane Mode while WS was connected -> 0ms immediate Offline (does not wait 65s!)
        app.set_environment("airplane-while-ws-connected", |env| {
            env.network = Network::new(NetworkKind::None);
        })
        .expect("set airplane mode while ws connected");
        app.wait_for("text:cs=Offline|online=false").expect(
            "Airplane Mode must immediately flip to Offline even while ws_connected was true",
        );
        app.wait_for("id:channel-connection-pill")
            .expect("offline pill shown immediately in Airplane Mode");

        // 6. OS reports CellularData::Restricted -> plan_session_restore_retry pauses without kicking to SignIn
        app.set_environment("cellular-restricted", |env| {
            env.network =
                Network::new(NetworkKind::Cellular).cellular_data(CellularData::Restricted);
        })
        .expect("set cellular restricted");
        app.press("id:cs-plan-retry")
            .expect("check cellular restricted retry pause");
    }

    #[test]
    fn scheme_a_connection_headers_cover_desktop_mobile_syncing_custom_status_and_retry() {
        use nsh_core::platform::{Network, NetworkKind};

        #[component]
        fn SchemeAConnectionFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.live_mode.set(true);
            store.access_token.set(Some("test-access-token".into()));
            store.session_identity_verified.set(true);
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 393.0,
                is_touch: true,
                ..store.viewport.get_untracked()
            });
            // Active custom status must NEVER swallow Connecting / Syncing / Offline on Mobile Home Hub.
            store.current_user_status.set("🍵 休假中".into());
            store.current_user_status_emoji.set("🍵".into());
            store.current_user_status_text.set("休假中".into());
            store.ws_connected.set(false);
            store.ws_connecting.set(true);
            store.connection_grace_active.set(false);
            store.ws_consecutive_failures.set(0);

            let tab_sig = signal(0u8); // 0=desktop_hdr, 1=mobile_chat, 2=mobile_home, 3=mobile_msgs, 4=mobile_threads
            let set_tab = |id: &'static str, idx: u8| {
                oarchat_ui::ui_pressable(id, move || tab_sig.set(idx))
                    .w(px(16.0))
                    .h(px(16.0))
            };
            let to_syncing = oarchat_ui::ui_pressable("sa-syncing", move || {
                batch(|| {
                    store.ws_connecting.set(false);
                    store.ws_connected.set(true);
                    store.ws_syncing_visible.set(true);
                });
            })
            .w(px(16.0))
            .h(px(16.0));
            let to_offline = oarchat_ui::ui_pressable("sa-offline", move || {
                batch(|| {
                    store.ws_syncing_visible.set(false);
                    store.ws_connected.set(false);
                    store.ws_connecting.set(false);
                    store.ws_consecutive_failures.set(2);
                });
            })
            .w(px(16.0))
            .h(px(16.0));
            let to_online = oarchat_ui::ui_pressable("sa-online", move || {
                batch(|| {
                    store.ws_syncing_visible.set(false);
                    store.ws_connecting.set(false);
                    store.ws_consecutive_failures.set(0);
                    store.ws_connected.set(true);
                });
            })
            .w(px(16.0))
            .h(px(16.0));
            let to_connecting = oarchat_ui::ui_pressable("sa-connecting", move || {
                batch(|| {
                    store.ws_syncing_visible.set(false);
                    store.ws_connected.set(false);
                    store.ws_consecutive_failures.set(0);
                    store.connection_grace_active.set(false);
                    store.ws_connecting.set(true);
                });
            })
            .w(px(16.0))
            .h(px(16.0));

            let probe = text(move || {
                format!(
                    "state={:?}|online={}",
                    store.connection_ui_state(),
                    store.is_connection_online()
                )
            });

            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_row()
                        .child(set_tab("sa-tab-desktop", 0))
                        .child(set_tab("sa-tab-chat", 1))
                        .child(set_tab("sa-tab-home", 2))
                        .child(set_tab("sa-tab-msgs", 3))
                        .child(set_tab("sa-tab-threads", 4))
                        .child(to_connecting)
                        .child(to_syncing)
                        .child(to_offline)
                        .child(to_online),
                )
                .child(probe)
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(dynamic(move || match tab_sig.get() {
                            0 => crate::workspace_chrome::channel_island_header(store),
                            1 => crate::workspace_chrome::mobile_channel_chat_page_view(store),
                            2 => crate::workspace_chrome::mobile_home_hub_view(store),
                            3 => crate::workspace_chrome::mobile_dms_list_view(store),
                            _ => crate::workspace_chrome::mobile_threads_list_view(store),
                        })),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<SchemeAConnectionFixture>());
        cfg.viewport = Size::new(Points(393.0), Points(852.0));
        cfg.environment.network = Network::new(NetworkKind::Wifi);
        let mut app = Headless::start(cfg).expect("start SchemeAConnectionFixture");

        // 1. Desktop Channel Header: Connecting -> Syncing -> Offline -> tap retry -> Online
        app.wait_for("id:channel-connection-pill")
            .expect("desktop connecting pill");
        app.wait_for("连接中…")
            .expect("desktop connecting ellipsis");
        app.press("id:sa-syncing").expect("switch to syncing");
        app.wait_for("text:state=SyncingVisible|online=true")
            .expect("SyncingVisible must report online=true");
        app.wait_for("同步中…").expect("desktop syncing label");
        app.press("id:sa-offline").expect("switch to offline");
        app.wait_for("离线 · 重试")
            .expect("desktop offline retry label");
        app.press("id:channel-connection-pill")
            .expect("tap desktop offline retry pill");
        app.wait_for("text:state=ConnectingVisible|online=false")
            .expect("tapping desktop offline pill must trigger reconnect immediately");

        // 2. Mobile Channel Chat: preserves channel title + inline subtitle Connecting/Syncing/Offline
        app.press("id:sa-tab-chat").expect("open mobile chat");
        app.wait_for("id:mobile-chat-connection-status")
            .expect("mobile chat inline connecting subtitle");
        app.wait_for("连接中…")
            .expect("mobile chat connecting label");
        app.press("id:sa-syncing").expect("chat syncing");
        app.wait_for("同步消息中…")
            .expect("mobile chat syncing messages label");
        app.press("id:sa-offline").expect("chat offline");
        app.wait_for("离线 · 点击重试")
            .expect("mobile chat offline tap-to-retry");
        app.press("id:mobile-channel-title-btn")
            .expect("tap mobile chat 44pt header while offline must trigger reconnect");
        app.wait_for("text:state=ConnectingVisible|online=false")
            .expect("tapping mobile chat offline header must trigger immediate ConnectingVisible without grace vanish");
        app.press("id:sa-online").expect("chat online");
        app.wait_for("text:state=Online|online=true")
            .expect("chat online state");
        assert!(
            app.screen()
                .layout("id:mobile-chat-connection-status")
                .unwrap()
                .is_none(),
            "mobile chat connection subtitle must hide when online"
        );

        // 3. Mobile Home Hub: active custom status ("休假中") must NOT swallow Connecting/Offline!
        app.press("id:sa-tab-home").expect("open mobile home");
        app.wait_for("🍵 休假中 · 5 条未读")
            .expect("custom status visible when online");
        app.press("id:sa-connecting").expect("home connecting");
        app.wait_for("id:mobile-home-connection-status")
            .expect("mobile home must show connection status above custom status");
        app.wait_for("连接中…")
            .expect("mobile home connecting label");
        app.press("id:sa-offline").expect("home offline");
        app.wait_for("离线 · 点击重试")
            .expect("mobile home offline retry label");

        // 4. Mobile Messages Tab & Threads Tab inline pills beside titles
        app.press("id:sa-tab-msgs").expect("open mobile messages");
        app.wait_for("id:mobile-messages-connection-pill")
            .expect("mobile messages inline connection pill");
        app.press("id:sa-tab-threads").expect("open mobile threads");
        app.wait_for("id:mobile-threads-connection-pill")
            .expect("mobile threads inline connection pill");
        app.press("id:sa-online").expect("threads online");
        app.wait_for("text:state=Online|online=true")
            .expect("online");
        assert!(
            app.screen()
                .layout("id:mobile-threads-connection-pill")
                .unwrap()
                .is_none(),
            "mobile threads pill must hide when online"
        );
    }

    #[test]
    fn native_ws_io_connects_over_loopback_and_handles_ping_pong_and_activity() {
        use futures_util::{SinkExt as _, StreamExt as _};
        use tokio_tungstenite::tungstenite::Message as WsMsg;

        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("build tokio runtime");
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("bind ws loopback");
            let addr = listener.local_addr().expect("ws loopback addr");
            let srv = tokio::spawn(async move {
                let (tcp, _) = listener.accept().await.expect("accept tcp");
                let mut ws = tokio_tungstenite::accept_async(tcp)
                    .await
                    .expect("accept ws handshake");
                // Send protocol-level Ping -> client should refresh Activity
                ws.send(WsMsg::Ping(b"hb".to_vec().into()))
                    .await
                    .expect("send protocol ping");
                // Wait for client JSON Ping -> reply JSON Pong
                while let Some(Ok(frame)) = ws.next().await {
                    if let WsMsg::Text(txt) = frame
                        && txt.contains("\"ping\"")
                    {
                        ws.send(WsMsg::Text(r#"{"type":"pong"}"#.into()))
                            .await
                            .expect("send json pong");
                        break;
                    }
                }
                let _ = ws.close(None).await;
            });

            let ws_url = format!("ws://{addr}/v1/ws?v=2");
            let req =
                tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(
                    ws_url.as_str(),
                )
                .expect("build ws req");
            let tcp = connect_ws_tcp_with_proxy(&ws_url, None)
                .await
                .expect("connect direct tcp");
            let (mut stream, _) = tokio_tungstenite::client_async_tls_with_config(
                req,
                tcp,
                None,
                Some(tokio_tungstenite::Connector::Plain),
            )
            .await
            .expect("ws handshake over Plain connector");

            let mut saw_ping = false;
            let mut saw_pong = false;
            stream
                .send(WsMsg::Text(r#"{"type":"ping"}"#.into()))
                .await
                .expect("send client ping");
            while let Some(Ok(msg)) = stream.next().await {
                match msg {
                    WsMsg::Ping(_) => saw_ping = true,
                    WsMsg::Text(txt) => {
                        if matches!(
                            serde_json::from_str::<WsServerEvent>(&txt),
                            Ok(WsServerEvent::Pong)
                        ) {
                            saw_pong = true;
                            break;
                        }
                    }
                    WsMsg::Close(_) => break,
                    _ => {}
                }
            }
            assert!(saw_ping, "expected protocol Ping frame from server");
            assert!(saw_pong, "expected JSON WsServerEvent::Pong from server");
            srv.await.expect("ws server task");
        });
    }
}
