//! Live Support HTTP API, authenticated attachment uploads/downloads & realtime WS sync.

use crate::live_api::spawn_app;
use crate::live_api_ext::{
    authed_request_typed, fetch_authed_bytes_bounded_with_refresh, is_same_api_origin,
    refresh_auth_token_on_401, save_downloaded_bytes,
};
use crate::local_cache::current_session_generation;
use crate::state::{ClientStore, RailView};
use crate::support_state::SupportComposerMode;
use nsh_core::platform::HttpCache;
use nsh_core::prelude::*;
use oarchat_i18n::api_error_text::api_error_text;
use oarchat_protocol::support::{
    SendSupportMessageRequest, SetSupportAgentRequest, SupportAttachmentDto, SupportConfigDto,
    SupportMessageDto, SupportMessagesResponse, SupportSessionDto, SupportSessionStatus,
    SupportSessionsResponse, UpdateSupportConfigRequest, UpdateSupportDutyRequest,
    UpdateSupportSessionRequest,
};
use oarchat_theme::OpsToastTone;
use uuid::Uuid;

const MAX_SUPPORT_ATTACHMENT_BYTES: u64 = 10 * 1024 * 1024;
const MAX_PENDING_SUPPORT_ATTACHMENTS: usize = 6;
const MAX_CACHED_SUPPORT_SESSIONS: usize = 24;
const MAX_CACHED_ATTACHMENT_IMAGES: usize = 64;
#[cfg(not(target_arch = "wasm32"))]
const MAX_CACHED_ATTACHMENT_IMAGE_BYTES: usize = 24 * 1024 * 1024;

fn has_live_session(store: ClientStore) -> bool {
    store.live_mode.get_untracked()
        && store
            .access_token
            .with_untracked(|t| t.as_ref().is_some_and(|s| !s.is_empty()))
}

fn active_ws(store: ClientStore) -> Option<Uuid> {
    let wid = store.active_workspace_id.get_untracked();
    (!wid.is_nil()).then_some(wid)
}

fn is_still_current(store: ClientStore, sgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen && store.active_workspace_id.get_untracked() == ws_id
}

fn percent_encode_query(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write as _;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn resolve_same_origin_support_attachment_url(
    store: ClientStore,
    rel_url: &str,
) -> Option<(String, String)> {
    let trimmed = rel_url.trim();
    if !trimmed.starts_with("/v1/support/sessions/") {
        return None;
    }
    let base = store.api_base_url.get_untracked();
    let origin = base.trim_end_matches('/');
    let full = format!("{origin}{trimmed}");
    if !is_same_api_origin(&base, &full) {
        return None;
    }
    Some((base, full))
}

fn evict_excess_cached_sessions(
    map: &mut std::collections::HashMap<Uuid, Vec<SupportMessageDto>>,
    keep_active: Option<Uuid>,
) {
    if map.len() <= MAX_CACHED_SUPPORT_SESSIONS {
        return;
    }
    let remove_keys: Vec<Uuid> = map
        .keys()
        .copied()
        .filter(|k| Some(*k) != keep_active)
        .take(map.len() - MAX_CACHED_SUPPORT_SESSIONS)
        .collect();
    for k in remove_keys {
        map.remove(&k);
    }
}

pub fn hydrate_support_config(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    sup.loading_config.set(true);
    let path = format!("/v1/workspaces/{ws_id}/support/config");
    spawn_app(async move {
        let res = authed_request_typed::<SupportConfigDto>(store, "GET", &path, None).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        sup.loading_config.set(false);
        if let Ok(cfg) = res {
            let entry_visible = cfg.enabled && (cfg.is_agent || cfg.has_mentioned_sessions);
            sup.apply_config(cfg, false);
            if !entry_visible && store.rail_view.get_untracked() == RailView::Support {
                sup.mobile_chat_open.set(false);
                sup.dismiss_all_popovers();
                store.rail_view.set(RailView::Home);
            } else if entry_visible {
                let _ = store.consume_pending_support_deep_link_if_ready();
                let _ = store.consume_pending_notification_jump_if_ready();
            }
        }
    });
}

pub fn fetch_support_sessions(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    let seq = sup.sessions_fetch_seq.get_untracked().wrapping_add(1);
    sup.sessions_fetch_seq.set(seq);
    sup.loading_sessions.set(true);
    sup.sessions_error.set(None);
    let path = format!("/v1/workspaces/{ws_id}/support/sessions");
    spawn_app(async move {
        let res = authed_request_typed::<SupportSessionsResponse>(store, "GET", &path, None).await;
        if !is_still_current(store, sgen, ws_id) || sup.sessions_fetch_seq.get_untracked() != seq {
            return;
        }
        sup.loading_sessions.set(false);
        match res {
            Ok(resp) => {
                let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
                let mobile_chat_visible = sup.mobile_chat_open.get_untracked();
                let on_support_workbench = !store.settings_open.get_untracked()
                    && store.rail_view.get_untracked() == RailView::Support;
                let first_id = resp.sessions.first().map(|s| s.id);
                let cur_active = sup.active_session_id.get_untracked();

                // On compact mobile or while away from the Support workbench (e.g. in Settings),
                // NEVER auto-select the first conversation — avoids prematurely marking unread
                // messages read or selecting a session without fetching its history.
                let next_active = if !is_compact && on_support_workbench {
                    cur_active
                        .filter(|id| resp.sessions.iter().any(|s| s.id == *id))
                        .or(first_id)
                } else {
                    cur_active.filter(|id| resp.sessions.iter().any(|s| s.id == *id))
                };
                let can_reply_publicly = sup.can_reply_publicly_untracked();
                let should_fetch_messages = if on_support_workbench {
                    next_active.filter(|sid| {
                        let has_unread = can_reply_publicly
                            && resp
                                .sessions
                                .iter()
                                .any(|s| s.id == *sid && s.unread_count > 0);
                        let needs_load = cur_active != Some(*sid)
                            || has_unread
                            || !sup
                                .messages_by_session
                                .with_untracked(|m| m.contains_key(sid));
                        if is_compact {
                            mobile_chat_visible && needs_load
                        } else {
                            needs_load
                        }
                    })
                } else {
                    None
                };

                batch(|| {
                    sup.sessions_error.set(None);
                    sup.sessions.set(resp.sessions);
                    sup.config.update(|c| {
                        if let Some(cfg) = c.as_mut() {
                            cfg.open_unread_count = resp.open_unread_count;
                            cfg.unassigned_count = resp.unassigned_count;
                        }
                    });
                    if sup.active_session_id.get_untracked() != next_active {
                        sup.dismiss_all_popovers();
                        sup.active_session_id.set(next_active);
                    }
                    if is_compact && next_active.is_none() {
                        sup.mobile_chat_open.set(false);
                    }
                });
                if !store.consume_pending_notification_jump_if_ready()
                    && let Some(sid) = should_fetch_messages
                {
                    fetch_support_messages(store, sid);
                }
            }
            Err(err) => {
                let loc = store.locale.get_untracked();
                sup.sessions_error
                    .set(Some(api_error_text(loc, &err.code, Some(&err.message))));
            }
        }
    });
}

pub fn fetch_support_messages(store: ClientStore, session_id: Uuid) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    let seq = sup.messages_fetch_seq.get_untracked().wrapping_add(1);
    sup.messages_fetch_seq.set(seq);
    sup.loading_messages.set(true);
    sup.messages_error.set(None);
    let path = format!("/v1/workspaces/{ws_id}/support/sessions/{session_id}/messages");
    spawn_app(async move {
        let res = authed_request_typed::<SupportMessagesResponse>(store, "GET", &path, None).await;
        if !is_still_current(store, sgen, ws_id) || sup.messages_fetch_seq.get_untracked() != seq {
            return;
        }
        sup.loading_messages.set(false);
        match res {
            Ok(resp) => {
                let active_sid = sup.active_session_id.get_untracked();
                batch(|| {
                    sup.messages_error.set(None);
                    sup.messages_by_session.update(|map| {
                        map.insert(session_id, resp.messages);
                        evict_excess_cached_sessions(map, active_sid.or(Some(session_id)));
                    });
                    let mut sessions_loaded = false;
                    let mut open_unread = 0i64;
                    sup.sessions.update(|list| {
                        sessions_loaded = !list.is_empty();
                        if let Some(slot) = list.iter_mut().find(|s| s.id == session_id) {
                            *slot = resp.session.clone();
                        }
                        for item in list.iter() {
                            if item.status == SupportSessionStatus::Open {
                                open_unread += i64::from(item.unread_count.max(0));
                            }
                        }
                    });
                    // Only recompute total open unread from `sessions` when the list is already
                    // hydrated; never clobber `open_unread_count` to 0 on cold-start deep links.
                    if sessions_loaded {
                        sup.config.update(|c| {
                            if let Some(cfg) = c.as_mut() {
                                cfg.open_unread_count = open_unread;
                            }
                        });
                    }
                });
            }
            Err(err) => {
                let loc = store.locale.get_untracked();
                sup.messages_error
                    .set(Some(api_error_text(loc, &err.code, Some(&err.message))));
            }
        }
    });
}

pub fn select_support_session(store: ClientStore, session_id: Uuid, open_mobile_chat: bool) {
    let sup = store.support;
    let switching_session = sup.active_session_id.get_untracked() != Some(session_id);
    batch(|| {
        sup.active_session_id.set(Some(session_id));
        sup.canned_open.set(false);
        sup.emoji_picker_open.set(false);
        sup.adding_tag.set(false);
        sup.tag_draft.set(String::new());
        sup.mention_picker_open.set(false);
        sup.desktop_assignee_menu_open.set(false);
        if switching_session {
            sup.composer_draft.set(String::new());
            sup.pending_attachments.set(Vec::new());
            sup.pending_mention_ids.set(Vec::new());
            sup.messages_error.set(None);
        }
        if open_mobile_chat {
            sup.mobile_chat_open.set(true);
        }
    });
    fetch_support_messages(store, session_id);
}

pub fn toggle_support_enabled(store: ClientStore, next_enabled: bool) {
    save_support_config_patch(
        store,
        UpdateSupportConfigRequest {
            enabled: Some(next_enabled),
            ..Default::default()
        },
        false,
        None,
        false,
    );
}

pub fn rotate_support_hmac_secret(store: ClientStore) {
    save_support_config_patch(
        store,
        UpdateSupportConfigRequest {
            rotate_hmac_secret: true,
            ..Default::default()
        },
        false,
        Some("supportHmacSecretRotatedToast"),
        true,
    );
}

pub fn save_support_settings_form(store: ClientStore) {
    let sup = store.support;
    let domains: Vec<String> = sup
        .form_domains
        .get_untracked()
        .split([',', '\n', ';'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    save_support_config_patch(
        store,
        UpdateSupportConfigRequest {
            brand_name: Some(sup.form_brand_name.get_untracked()),
            greeting: Some(sup.form_greeting.get_untracked()),
            response_hint: Some(sup.form_response_hint.get_untracked()),
            position: Some(sup.form_position.get_untracked()),
            require_prechat: Some(sup.form_require_prechat.get_untracked()),
            custom_launcher: Some(sup.form_custom_launcher.get_untracked()),
            style_preset: Some(sup.form_style_preset.get_untracked()),
            custom_css: Some(sup.form_custom_css.get_untracked()),
            allowed_domains: Some(domains),
            routing_mode: Some(sup.form_routing_mode.get_untracked()),
            ..Default::default()
        },
        true,
        Some("supportConfigSavedToast"),
        false,
    );
}

pub fn save_support_config_patch(
    store: ClientStore,
    req: UpdateSupportConfigRequest,
    force_sync_form: bool,
    toast_key: Option<&'static str>,
    reveal_hmac_on_success: bool,
) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    sup.saving_config.set(true);
    let path = format!("/v1/workspaces/{ws_id}/support/config");
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let res = authed_request_typed::<SupportConfigDto>(store, "PUT", &path, body).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        sup.saving_config.set(false);
        match res {
            Ok(cfg) => {
                let entry_visible = cfg.enabled && (cfg.is_agent || cfg.has_mentioned_sessions);
                sup.apply_config(cfg, force_sync_form);
                if reveal_hmac_on_success {
                    sup.hmac_secret_revealed.set(true);
                }
                if !entry_visible && store.rail_view.get_untracked() == RailView::Support {
                    sup.mobile_chat_open.set(false);
                    sup.dismiss_all_popovers();
                    store.rail_view.set(RailView::Home);
                }
                if let Some(key) = toast_key {
                    store.toast_ok(key);
                }
            }
            Err(err) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &err.code, Some(&err.message)),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn set_support_agent_membership(store: ClientStore, target_user_id: Uuid, is_agent: bool) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    let path = format!("/v1/workspaces/{ws_id}/support/agents/{target_user_id}");
    let body = serde_json::to_value(SetSupportAgentRequest {
        is_agent,
        duty_online: is_agent.then_some(true),
    })
    .ok();
    spawn_app(async move {
        let res = authed_request_typed::<SupportConfigDto>(store, "PUT", &path, body).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        match res {
            Ok(cfg) => sup.apply_config(cfg, false),
            Err(err) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &err.code, Some(&err.message)),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn set_primary_support_agent(store: ClientStore, agent_id: Uuid) {
    save_support_config_patch(
        store,
        UpdateSupportConfigRequest {
            primary_agent_id: Some(Some(agent_id)),
            ..Default::default()
        },
        false,
        Some("supportPrimaryAgentUpdatedToast"),
        false,
    );
}

pub fn toggle_my_support_duty(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sup = store.support;
    if sup.toggling_duty.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let next = !sup
        .config
        .with_untracked(|c| c.as_ref().is_some_and(|x| x.my_duty_online));
    let path = format!("/v1/workspaces/{ws_id}/support/duty");
    let body = serde_json::to_value(UpdateSupportDutyRequest { duty_online: next }).ok();
    sup.toggling_duty.set(true);
    spawn_app(async move {
        let res = authed_request_typed::<SupportConfigDto>(store, "PATCH", &path, body).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        sup.toggling_duty.set(false);
        match res {
            Ok(cfg) => sup.apply_config(cfg, false),
            Err(err) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &err.code, Some(&err.message)),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

enum UploadRawError {
    Unauthorized,
    Api {
        code: String,
        message: Option<String>,
    },
    Failed,
}

fn parse_upload_api_error(body: &str) -> UploadRawError {
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(body)
        && let Some(code) = v.get("code").and_then(|c| c.as_str())
    {
        let message = v
            .get("message")
            .and_then(|m| m.as_str())
            .map(str::to_string);
        return UploadRawError::Api {
            code: code.to_string(),
            message,
        };
    }
    UploadRawError::Failed
}

#[cfg(not(target_arch = "wasm32"))]
async fn upload_support_attachment_raw(
    url: String,
    token: String,
    content_type: String,
    bytes: Vec<u8>,
) -> Result<SupportAttachmentDto, UploadRawError> {
    background(async move {
        tokio::task::spawn_blocking(move || {
            let mut builder = ureq::Agent::config_builder()
                .tls_config(
                    ureq::tls::TlsConfig::builder()
                        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                        .build(),
                )
                .max_redirects(0)
                .http_status_as_error(false)
                .timeout_global(Some(std::time::Duration::from_secs(60)));
            if let Some(proxy) = ureq::Proxy::try_from_env() {
                builder = builder.proxy(Some(proxy));
            }
            let agent: ureq::Agent = builder.build().into();
            let mut resp = agent
                .post(&url)
                .header("Authorization", &format!("Bearer {token}"))
                .header("Content-Type", &content_type)
                .send(&bytes)
                .map_err(|_| UploadRawError::Failed)?;
            let status = resp.status().as_u16();
            if status == 401 {
                return Err(UploadRawError::Unauthorized);
            }
            let text = resp
                .body_mut()
                .read_to_string()
                .map_err(|_| UploadRawError::Failed)?;
            if !(200..300).contains(&status) {
                return Err(parse_upload_api_error(&text));
            }
            serde_json::from_str::<SupportAttachmentDto>(&text).map_err(|_| UploadRawError::Failed)
        })
        .await
        .map_err(|_| UploadRawError::Failed)?
    })
    .await
    .map_err(|_| UploadRawError::Failed)?
}

#[cfg(target_arch = "wasm32")]
async fn upload_support_attachment_raw(
    url: String,
    token: String,
    content_type: String,
    bytes: Vec<u8>,
) -> Result<SupportAttachmentDto, UploadRawError> {
    use wasm_bindgen::JsCast as _;

    let win = web_sys::window().ok_or(UploadRawError::Failed)?;
    let init = web_sys::RequestInit::new();
    init.set_method("POST");
    init.set_redirect(web_sys::RequestRedirect::Error);
    let headers = web_sys::Headers::new().map_err(|_| UploadRawError::Failed)?;
    let _ = headers.append("Authorization", &format!("Bearer {token}"));
    let _ = headers.append("Content-Type", &content_type);
    init.set_headers(&headers);
    let arr = js_sys::Uint8Array::from(bytes.as_slice());
    init.set_body(&arr.into());
    let resp_val = crate::media::await_js_promise(win.fetch_with_str_and_init(&url, &init))
        .await
        .map_err(|_| UploadRawError::Failed)?;
    let resp: web_sys::Response = resp_val.dyn_into().map_err(|_| UploadRawError::Failed)?;
    if resp.status() == 401 {
        return Err(UploadRawError::Unauthorized);
    }
    let text_promise = resp.text().map_err(|_| UploadRawError::Failed)?;
    let text_val = crate::media::await_js_promise(text_promise)
        .await
        .map_err(|_| UploadRawError::Failed)?;
    let text = text_val.as_string().unwrap_or_default();
    if !resp.ok() {
        return Err(parse_upload_api_error(&text));
    }
    serde_json::from_str::<SupportAttachmentDto>(&text).map_err(|_| UploadRawError::Failed)
}

pub fn upload_support_attachment_bytes(
    store: ClientStore,
    file_name: String,
    content_type: String,
    bytes: Vec<u8>,
) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sup = store.support;
    let Some(session_id) = sup.active_session_id.get_untracked() else {
        return;
    };
    if bytes.is_empty() {
        return;
    }
    if bytes.len() as u64 > MAX_SUPPORT_ATTACHMENT_BYTES {
        store.show_toast(store.tr("supportAttachmentTooLarge"), OpsToastTone::Error);
        return;
    }
    let cur_pending_plus_inflight = sup.pending_attachments.with_untracked(Vec::len)
        + sup.uploading_attachments.get_untracked();
    if cur_pending_plus_inflight >= MAX_PENDING_SUPPORT_ATTACHMENTS {
        store.show_toast(
            store.tr("supportAttachmentUploadFailed"),
            OpsToastTone::Warning,
        );
        return;
    }
    let Some(token) = store.access_token.get_untracked() else {
        return;
    };
    let sgen = current_session_generation();
    let base = store.api_base_url.get_untracked();
    let origin = base.trim_end_matches('/');
    let url = format!(
        "{origin}/v1/workspaces/{ws_id}/support/sessions/{session_id}/attachments?file_name={}&content_type={}",
        percent_encode_query(&file_name),
        percent_encode_query(&content_type),
    );
    sup.uploading_attachments
        .set(sup.uploading_attachments.get_untracked().saturating_add(1));
    spawn_app(async move {
        let mut res = upload_support_attachment_raw(
            url.clone(),
            token.clone(),
            content_type.clone(),
            bytes.clone(),
        )
        .await;
        if matches!(res, Err(UploadRawError::Unauthorized))
            && let Some(fresh) = refresh_auth_token_on_401(store, sgen, &base, &Some(token)).await
        {
            res = upload_support_attachment_raw(url, fresh, content_type, bytes).await;
        }
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        sup.uploading_attachments
            .set(sup.uploading_attachments.get_untracked().saturating_sub(1));
        if sup.active_session_id.get_untracked() != Some(session_id) {
            return;
        }
        match res {
            Ok(att) => {
                sup.pending_attachments.update(|list| {
                    if list.len() < MAX_PENDING_SUPPORT_ATTACHMENTS {
                        list.push(att);
                    }
                });
            }
            Err(UploadRawError::Api { code, message }) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &code, message.as_deref()),
                    OpsToastTone::Error,
                );
            }
            Err(UploadRawError::Unauthorized | UploadRawError::Failed) => {
                store.show_toast(
                    store.tr("supportAttachmentUploadFailed"),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn pick_and_upload_support_attachment(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let sup = store.support;
    let remaining = MAX_PENDING_SUPPORT_ATTACHMENTS.saturating_sub(
        sup.pending_attachments.with_untracked(Vec::len)
            + sup.uploading_attachments.get_untracked(),
    );
    if remaining == 0 {
        store.show_toast(
            store.tr("supportAttachmentUploadFailed"),
            OpsToastTone::Warning,
        );
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let Some(session_id) = sup.active_session_id.get_untracked() else {
        return;
    };
    let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
        return;
    };
    nsh_core::prelude::dismiss_keyboard();
    let sgen = current_session_generation();
    let req = nsh_core::picker::FilePickRequest::new(false, remaining.min(4) as u32)
        .max_size(MAX_SUPPORT_ATTACHMENT_BYTES);
    let pick_handle = crate::media_staging::GuardedFilePick::start(req);
    spawn_app(async move {
        let picked = pick_handle.finish().await;
        drop(picker_guard);
        if !is_still_current(store, sgen, ws_id)
            || sup.active_session_id.get_untracked() != Some(session_id)
        {
            return;
        }
        for f in picked {
            match f.status {
                nsh_core::picker::PickedStatus::TooLarge => {
                    store.show_toast(store.tr("supportAttachmentTooLarge"), OpsToastTone::Error);
                }
                nsh_core::picker::PickedStatus::Read => {
                    let raw_len = f.len.max(f.data.bytes().len() as u64);
                    if raw_len > MAX_SUPPORT_ATTACHMENT_BYTES {
                        store
                            .show_toast(store.tr("supportAttachmentTooLarge"), OpsToastTone::Error);
                        continue;
                    }
                    if f.data.bytes().is_empty() {
                        continue;
                    }
                    let mime = if f.mime.trim().is_empty() {
                        "application/octet-stream".to_string()
                    } else {
                        f.mime
                    };
                    let name = f.name;
                    #[cfg(not(target_arch = "wasm32"))]
                    let bytes = {
                        let data = f.data;
                        match nsh_core::prelude::blocking(move || data.bytes().to_vec()).await {
                            Ok(b) => b,
                            Err(_) => continue,
                        }
                    };
                    #[cfg(target_arch = "wasm32")]
                    let bytes = f.data.bytes().to_vec();
                    if !is_still_current(store, sgen, ws_id)
                        || sup.active_session_id.get_untracked() != Some(session_id)
                    {
                        return;
                    }
                    upload_support_attachment_bytes(store, name, mime, bytes);
                }
                _ => {}
            }
        }
    });
}

/// Lazily fetches an authenticated inline image preview using `Authorization: Bearer`
/// (zero JWT in URL) and caches a data/blob URI inside `store.support.attachment_image_uris`.
pub fn ensure_support_attachment_image_uri(store: ClientStore, att: SupportAttachmentDto) {
    if !att.is_image || !has_live_session(store) {
        return;
    }
    let sup = store.support;
    if sup
        .attachment_image_uris
        .with_untracked(|m| m.get(&att.id).is_some_and(|u| !u.is_empty()))
    {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let Some((base, full_url)) = resolve_same_origin_support_attachment_url(store, &att.url) else {
        return;
    };
    // Deduplicate concurrent fetches via non-reactive `Stored<HashSet<Uuid>>` so calling this
    // helper inside `dynamic` render closures never mutates a reactive `Signal`.
    if !sup.in_flight_attachment_images.with(|s| s.insert(att.id)) {
        return;
    }
    let sgen = current_session_generation();
    spawn_app(async move {
        let Ok(bytes) = fetch_authed_bytes_bounded_with_refresh(
            store,
            &base,
            full_url,
            HttpCache::NoStore,
            MAX_SUPPORT_ATTACHMENT_BYTES as usize,
        )
        .await
        else {
            if is_still_current(store, sgen, ws_id) {
                sup.in_flight_attachment_images.with(|s| {
                    s.remove(&att.id);
                });
            }
            return;
        };
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        let Some(safe_mime) = oarchat_ui::detect_safe_raster_image_mime(&bytes) else {
            sup.in_flight_attachment_images.with(|s| {
                s.remove(&att.id);
            });
            return;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let uri_opt: Option<String> = nsh_core::prelude::blocking(move || {
            use base64::Engine as _;
            let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
            Some(format!("data:{safe_mime};base64,{b64}"))
        })
        .await
        .ok()
        .flatten();
        #[cfg(target_arch = "wasm32")]
        let uri_opt: Option<String> = crate::live_api::bytes_to_blob_object_url(safe_mime, &bytes);

        if !is_still_current(store, sgen, ws_id) {
            #[cfg(target_arch = "wasm32")]
            if let Some(u) = uri_opt
                && u.starts_with("blob:")
            {
                let _ = web_sys::Url::revoke_object_url(&u);
            }
            return;
        }
        sup.in_flight_attachment_images.with(|s| {
            s.remove(&att.id);
        });
        if let Some(uri) = uri_opt {
            let new_uri = SharedString::from(uri);
            sup.attachment_image_uris.update(|m| {
                sup.attachment_image_uri_order.update(|order| {
                    order.retain(|k| *k != att.id);
                    #[cfg(not(target_arch = "wasm32"))]
                    let mut total_bytes: usize = m
                        .iter()
                        .filter(|(k, _)| **k != att.id)
                        .map(|(_, v)| v.len())
                        .sum();
                    while m.len() >= MAX_CACHED_ATTACHMENT_IMAGES || {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                            !m.is_empty()
                                && total_bytes.saturating_add(new_uri.len())
                                    > MAX_CACHED_ATTACHMENT_IMAGE_BYTES
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                            false
                        }
                    } {
                        let Some(evict_id) = order.pop_front() else {
                            break;
                        };
                        if evict_id == att.id {
                            continue;
                        }
                        if let Some(old_u) = m.remove(&evict_id) {
                            #[cfg(not(target_arch = "wasm32"))]
                            {
                                total_bytes = total_bytes.saturating_sub(old_u.len());
                            }
                            #[cfg(target_arch = "wasm32")]
                            if old_u.starts_with("blob:") {
                                let _ = web_sys::Url::revoke_object_url(&old_u);
                            }
                        }
                    }
                    order.push_back(att.id);
                });
                m.insert(att.id, new_uri);
            });
        }
    });
}

/// Downloads a support attachment using authenticated `Authorization: Bearer` fetch (zero JWT in URL)
/// and triggers the platform-native save/download flow.
pub fn download_support_attachment(store: ClientStore, att: SupportAttachmentDto) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let Some((base, full_url)) = resolve_same_origin_support_attachment_url(store, &att.url) else {
        store.show_toast(store.tr("downloadFailed"), OpsToastTone::Error);
        return;
    };
    let sgen = current_session_generation();
    let fname = att.file_name.clone();
    spawn_app(async move {
        let Ok(bytes) = fetch_authed_bytes_bounded_with_refresh(
            store,
            &base,
            full_url,
            HttpCache::NoStore,
            MAX_SUPPORT_ATTACHMENT_BYTES as usize,
        )
        .await
        else {
            if is_still_current(store, sgen, ws_id) {
                store.show_toast(store.tr("downloadFailed"), OpsToastTone::Error);
            }
            return;
        };
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        // Align with `save_downloaded_bytes` contract (`live_api_ext.rs`): `false` covers user
        // cancellation / iOS & Android share sheets while real write errors toast internally.
        let saved =
            save_downloaded_bytes(store, fname.clone(), att.id, &att.content_type, bytes).await;
        if saved && is_still_current(store, sgen, ws_id) {
            let msg = store.tr_args("downloaded", &[("name", &fname)]);
            store.show_toast(msg, OpsToastTone::Success);
        }
    });
}

pub fn send_active_support_reply(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sup = store.support;
    let Some(session_id) = sup.active_session_id.get_untracked() else {
        return;
    };
    let body_text = sup.composer_draft.get_untracked().trim().to_string();
    let attachments = sup.pending_attachments.get_untracked();
    if (body_text.is_empty() && attachments.is_empty())
        || sup.sending_message.get_untracked()
        || sup.is_uploading_attachment_untracked()
    {
        return;
    }
    let sgen = current_session_generation();
    let can_public = sup.can_reply_publicly_untracked();
    let is_internal =
        !can_public || sup.composer_mode.get_untracked() == SupportComposerMode::Internal;
    // Reconcile `pending_mention_ids` against `@<display_name>` tokens still present in the draft.
    let mentioned_user_ids = if is_internal && can_public {
        let body_lower = body_text.to_lowercase();
        let raw_ids = sup.pending_mention_ids.get_untracked();
        store.members.with_untracked(|members| {
            raw_ids
                .into_iter()
                .filter(|uid| {
                    members.iter().any(|m| {
                        m.id == *uid
                            && !m.deactivated
                            && m.role != "guest"
                            && !m.display_name.trim().is_empty()
                            && body_lower
                                .contains(&format!("@{}", m.display_name.trim().to_lowercase()))
                    })
                })
                .collect()
        })
    } else {
        Vec::new()
    };
    let sent_body = body_text.clone();
    let sent_att_ids: Vec<Uuid> = attachments.iter().map(|a| a.id).collect();
    sup.sending_message.set(true);
    let path = format!("/v1/workspaces/{ws_id}/support/sessions/{session_id}/messages");
    let body = serde_json::to_value(SendSupportMessageRequest {
        body: body_text,
        is_internal,
        attachments,
        mentioned_user_ids,
    })
    .ok();
    spawn_app(async move {
        let res = authed_request_typed::<SupportMessageDto>(store, "POST", &path, body).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        sup.sending_message.set(false);
        match res {
            Ok(msg) => {
                let still_same_session = sup.active_session_id.get_untracked() == Some(session_id);
                batch(|| {
                    if still_same_session {
                        if sup.composer_draft.get_untracked().trim() == sent_body {
                            sup.composer_draft.set(String::new());
                            sup.pending_mention_ids.set(Vec::new());
                        }
                        if !sent_att_ids.is_empty() {
                            sup.pending_attachments.update(|list| {
                                list.retain(|a| !sent_att_ids.contains(&a.id));
                            });
                        }
                        sup.canned_open.set(false);
                        sup.mention_picker_open.set(false);
                    }
                    // Only append into already-hydrated session caches so an unhydrated session
                    // never ends up with a 1-message stub that suppresses history loading.
                    sup.messages_by_session.update(|map| {
                        if let Some(list) = map.get_mut(&session_id)
                            && !list.iter().any(|m| m.id == msg.id)
                        {
                            list.push(msg.clone());
                        }
                        evict_excess_cached_sessions(map, sup.active_session_id.get_untracked());
                    });
                });
                if is_internal {
                    store.toast_info("supportInternalNoteAddedToast");
                }
                fetch_support_sessions(store);
            }
            Err(err) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &err.code, Some(&err.message)),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn update_support_session(
    store: ClientStore,
    session_id: Uuid,
    req: UpdateSupportSessionRequest,
    toast_key: Option<&'static str>,
) {
    if !has_live_session(store) {
        return;
    }
    let Some(ws_id) = active_ws(store) else {
        return;
    };
    let sgen = current_session_generation();
    let sup = store.support;
    let path = format!("/v1/workspaces/{ws_id}/support/sessions/{session_id}");
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let res = authed_request_typed::<SupportSessionDto>(store, "PATCH", &path, body).await;
        if !is_still_current(store, sgen, ws_id) {
            return;
        }
        match res {
            Ok(updated) => {
                sup.sessions.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|s| s.id == updated.id) {
                        *slot = updated;
                    }
                });
                if let Some(key) = toast_key {
                    store.toast_ok(key);
                }
                fetch_support_sessions(store);
            }
            Err(err) => {
                let loc = store.locale.get_untracked();
                store.show_toast(
                    api_error_text(loc, &err.code, Some(&err.message)),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn build_embed_snippet(store: ClientStore) -> String {
    let base = store.api_base_url.get();
    let origin = base.trim_end_matches('/');
    let sup = store.support;
    let site_key = sup
        .config
        .with(|c| c.as_ref().map(|x| x.site_key.clone()).unwrap_or_default());
    let pos_attr =
        if sup.form_position.get() == oarchat_protocol::support::SupportWidgetPosition::Left {
            " data-position=\"left\""
        } else {
            ""
        };
    let launcher_attr = if sup.form_custom_launcher.get() {
        " data-launcher=\"custom\""
    } else {
        ""
    };
    format!(
        "<script async src=\"{origin}/widget.js\" data-oarchat-key=\"{site_key}\"{pos_attr}{launcher_attr}></script>"
    )
}

pub fn handle_ws_support_config_updated(store: ClientStore, workspace_id: Uuid, enabled: bool) {
    if store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    let sup = store.support;
    if !enabled {
        sup.config.update(|c| {
            if let Some(cfg) = c.as_mut() {
                cfg.enabled = false;
            }
        });
        if store.rail_view.get_untracked() == RailView::Support {
            sup.mobile_chat_open.set(false);
            sup.dismiss_all_popovers();
            store.rail_view.set(RailView::Home);
        }
    }
    hydrate_support_config(store);
}

pub fn handle_ws_support_session_upserted(
    store: ClientStore,
    workspace_id: Uuid,
    _session_id: Uuid,
) {
    if store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    hydrate_support_config(store);
    if store.rail_view.get_untracked() == RailView::Support {
        fetch_support_sessions(store);
    }
}

pub fn handle_ws_support_message_created(
    store: ClientStore,
    workspace_id: Uuid,
    session_id: Uuid,
    msg: SupportMessageDto,
) {
    if store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    let sup = store.support;
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    let is_actively_reading = !store.settings_open.get_untracked()
        && store.rail_view.get_untracked() == RailView::Support
        && sup.active_session_id.get_untracked() == Some(session_id)
        && (!is_compact || sup.mobile_chat_open.get_untracked());

    // Only append incremental WS messages to sessions whose full history has already been fetched.
    let active_sid = sup.active_session_id.get_untracked();
    sup.messages_by_session.update(|map| {
        if let Some(list) = map.get_mut(&session_id)
            && !list.iter().any(|m| m.id == msg.id)
        {
            list.push(msg);
        }
        evict_excess_cached_sessions(map, active_sid);
    });

    if is_actively_reading {
        fetch_support_messages(store, session_id);
    } else {
        hydrate_support_config(store);
        if store.rail_view.get_untracked() == RailView::Support {
            fetch_support_sessions(store);
        }
    }
}
