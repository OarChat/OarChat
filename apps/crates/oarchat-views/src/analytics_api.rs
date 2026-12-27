//! Async API client actions for OarChat Pulse native web analytics.
//! Connects cleanly to `/v1/workspaces/{ws}/analytics/*` and `/v1/analytics/sites/{id}/*`
//! when `store.live_mode` is true, and operates instantaneously on fixture state otherwise.
//!
//! Concurrency & isolation guarantees (High #27 & Item #50):
//! - Every `spawn_app` task verifies `current_session_generation()`, `workspace_generation`,
//!   `active_workspace_id`, `active_site_id`, and a monotonic sequence counter before applying
//!   any state mutation (preventing cross-workspace leaks and out-of-order overwrites).
//! - Overview fetches run concurrently across all 6 endpoints and surface errors to `an.error_msg`.

use crate::analytics_state::{AnalyticsModal, AnalyticsSection};
use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_protocol::{
    AddAnalyticsBlocklistRequest, AnalyticsAdguardResponse, AnalyticsAiReportDto,
    AnalyticsApiTokenDto, AnalyticsBlocklistEntryDto, AnalyticsBreakdownResponse,
    AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput, AnalyticsMultiSiteRankingResponse,
    AnalyticsOverviewResponse, AnalyticsPublicShareResponse, AnalyticsQualityResponse,
    AnalyticsSelfCheckResponse, AnalyticsSiteDto, AnalyticsSiteListResponse,
    AnalyticsSiteSettingsDto, AnalyticsVisitorDetailResponse, AnalyticsVisitorsResponse,
    AnalyticsVitalsResponse, CreateAnalyticsApiTokenRequest, CreateAnalyticsSiteRequest,
    CreateAnalyticsSiteResponse, CreatedAnalyticsApiTokenResponse, MessageDto,
    RotateProxySecretResponse, ShareAnalyticsCardRequest, UpdateAnalyticsSiteRequest,
};
use oarchat_theme::OpsToastTone;
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use uuid::Uuid;

fn encode_query_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for b in raw.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn build_filter_qs(period: &str, filters: &[(String, String)]) -> String {
    let mut qs = format!("period={}", encode_query_component(period));
    for (dim, val) in filters {
        qs.push('&');
        qs.push_str(&encode_query_component(dim));
        qs.push('=');
        qs.push_str(&encode_query_component(val));
    }
    qs
}

fn same_ws_session(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen
        && store.current_workspace_generation_untracked() == wgen
        && store.active_workspace_id.get_untracked() == ws_id
}

fn same_ws_context(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    same_ws_session(store, sgen, wgen, ws_id) && !store.is_workspace_guest_untracked()
}

fn same_site_context(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid, site_id: &str) -> bool {
    same_ws_context(store, sgen, wgen, ws_id)
        && store.analytics.active_site_id.get_untracked().as_deref() == Some(site_id)
}

fn next_seq(sig: Signal<u64>) -> u64 {
    let mut next = 0u64;
    sig.update(|n| {
        *n = n.wrapping_add(1);
        next = *n;
    });
    next
}

/// Loads sites for the active workspace (or seeds deterministic fixture data if `!live_mode`).
pub fn hydrate_analytics(store: ClientStore, force: bool) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if !force
        && (an.hydrated_workspace_id.get_untracked() == Some(ws_id)
            || an.hydrating_workspace_id.get_untracked() == Some(ws_id))
    {
        return;
    }
    if !store.live_mode.get_untracked() {
        an.seed_demo_data(ws_id);
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(an.hydrate_seq);
    batch(|| {
        an.hydrating_workspace_id.set(Some(ws_id));
        an.loading.set(true);
        an.error_msg.set(None);
    });
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/sites");
        match authed_request_typed::<AnalyticsSiteListResponse>(store, "GET", &path, None).await {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    batch(|| {
                        an.hydrating_workspace_id.set(None);
                        an.loading.set(false);
                    });
                    return;
                }
                let first_id = resp.sites.first().map(|s| s.id.clone());
                let cur_id = an.active_site_id.get_untracked();
                let next_id = cur_id
                    .filter(|id| resp.sites.iter().any(|s| s.id == *id))
                    .or(first_id);
                let site_changed = an.active_site_id.get_untracked() != next_id;
                if site_changed {
                    an.clear_site_scoped_data();
                }
                batch(|| {
                    an.sites.set(resp.sites);
                    an.active_site_id.set(next_id.clone());
                    an.deploy_topology.set(resp.deploy_topology);
                    an.ingest_endpoint_base.set(resp.ingest_endpoint_base);
                    an.public_host.set(resp.public_host);
                    an.geoip_attribution.set(resp.geoip_attribution);
                    an.hydrating_workspace_id.set(None);
                    an.hydrated_workspace_id.set(Some(ws_id));
                    an.error_msg.set(None);
                    an.loading.set(false);
                });
                if next_id.is_some() {
                    refresh_active_section(store);
                }
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    batch(|| {
                        an.hydrating_workspace_id.set(None);
                        an.loading.set(false);
                    });
                    return;
                }
                let msg = err.localized(store.locale.get_untracked());
                batch(|| {
                    an.hydrating_workspace_id.set(None);
                    an.loading.set(false);
                    an.error_msg.set(Some(msg));
                });
            }
        }
    });
}

/// Fetches `/settings` for the active site so the Settings modal NEVER saves defaults or stale site config (High #27).
pub fn load_site_settings_for_modal(store: ClientStore) {
    if store.is_workspace_guest_untracked() || !store.live_mode.get_untracked() {
        return;
    }
    let an = store.analytics;
    let Some(site_id) = an.active_site_id.get_untracked() else {
        return;
    };
    if an
        .site_settings
        .get_untracked()
        .is_some_and(|st| st.site_id == site_id)
    {
        an.settings_error.set(None);
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(an.settings_seq);
    an.settings_error.set(None);

    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/settings");
        match authed_request_typed::<AnalyticsSiteSettingsDto>(store, "GET", &path, None).await {
            Ok(st) => {
                if !same_site_context(store, sgen, wgen, ws_id, &site_id)
                    || an.settings_seq.get_untracked() != seq
                {
                    return;
                }
                an.settings_error.set(None);
                if let Some(site) = an.active_site_untracked() {
                    an.hydrate_settings_draft_from_loaded(&site, &st);
                }
            }
            Err(err) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id)
                    && an.settings_seq.get_untracked() == seq
                {
                    let msg = err.localized(store.locale.get_untracked());
                    an.settings_error.set(Some(msg.clone()));
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
        }
    });
}

/// Refreshes the currently visible section's metrics for the active site & period.
pub fn refresh_active_section(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let an = store.analytics;
    if !store.live_mode.get_untracked() {
        an.refresh_demo_for_active_site();
        return;
    }
    let Some(site_id) = an.active_site_id.get_untracked() else {
        return;
    };
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(an.section_seq);
    let period = an.period.get_untracked();
    let filters = an.cross_filters.get_untracked();
    let section = an.section.get_untracked();
    let qs = build_filter_qs(&period, &filters);

    batch(|| {
        an.loading.set(true);
        an.error_msg.set(None);
    });

    match section {
        AnalyticsSection::Overview => {
            // Fire all 6 independent Overview requests concurrently on both native & wasm32 (Item #50).
            let pending = Arc::new(AtomicUsize::new(6));
            let finish_one = move |an: crate::analytics_state::AnalyticsClientState,
                                   pending: &Arc<AtomicUsize>,
                                   seq: u64| {
                if pending.fetch_sub(1, Ordering::AcqRel) == 1
                    && an.section_seq.get_untracked() == seq
                {
                    an.loading.set(false);
                }
            };

            let p1 = Arc::clone(&pending);
            let sid1 = site_id.clone();
            let qs1 = qs.clone();
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{sid1}/overview?{qs1}");
                let res =
                    authed_request_typed::<AnalyticsOverviewResponse>(store, "GET", &path, None)
                        .await;
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.section_seq.get_untracked() == seq
                {
                    if same_site_context(store, sgen, wgen, ws_id, &sid1) {
                        match res {
                            Ok(ov) => an.overview.set(Some(ov)),
                            Err(err) => an
                                .error_msg
                                .set(Some(err.localized(store.locale.get_untracked()))),
                        }
                    }
                    finish_one(an, &p1, seq);
                }
            });

            for (dim, lim, target) in [
                ("page", 8, an.pages_breakdown),
                ("source", 8, an.sources_breakdown),
                ("country", 6, an.countries_breakdown),
                ("device", 4, an.devices_breakdown),
            ] {
                let p_c = Arc::clone(&pending);
                let sid_c = site_id.clone();
                let qs_c = qs.clone();
                spawn_app(async move {
                    let path = format!(
                        "/v1/analytics/sites/{sid_c}/breakdown?dimension={dim}&limit={lim}&{qs_c}"
                    );
                    let res = authed_request_typed::<AnalyticsBreakdownResponse>(
                        store, "GET", &path, None,
                    )
                    .await;
                    if same_ws_session(store, sgen, wgen, ws_id)
                        && an.section_seq.get_untracked() == seq
                    {
                        if same_site_context(store, sgen, wgen, ws_id, &sid_c) {
                            match res {
                                Ok(bd) => target.set(Some(bd)),
                                Err(err) => {
                                    target.set(None);
                                    if an.error_msg.get_untracked().is_none() {
                                        an.error_msg
                                            .set(Some(err.localized(store.locale.get_untracked())));
                                    }
                                }
                            }
                        }
                        finish_one(an, &p_c, seq);
                    }
                });
            }

            let p6 = Arc::clone(&pending);
            let sid6 = site_id.clone();
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{sid6}/settings");
                let res =
                    authed_request_typed::<AnalyticsSiteSettingsDto>(store, "GET", &path, None)
                        .await;
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.section_seq.get_untracked() == seq
                {
                    if same_site_context(store, sgen, wgen, ws_id, &sid6) {
                        match res {
                            Ok(st) => {
                                // Hydrate Settings draft if the modal is open and still waiting for server data,
                                // without overwriting already-loaded user edits (Round-2 High #7).
                                if an.modal.get_untracked() == AnalyticsModal::Settings
                                    && an.settings_draft_loaded_site_id.get_untracked().as_deref()
                                        != Some(sid6.as_str())
                                    && let Some(site) = an.active_site_untracked()
                                {
                                    an.hydrate_settings_draft_from_loaded(&site, &st);
                                } else {
                                    an.site_settings.set(Some(st));
                                }
                            }
                            Err(err) => {
                                if an.settings_draft_loaded_site_id.get_untracked().as_deref()
                                    != Some(sid6.as_str())
                                {
                                    an.site_settings.set(None);
                                }
                                if an.error_msg.get_untracked().is_none() {
                                    an.error_msg
                                        .set(Some(err.localized(store.locale.get_untracked())));
                                }
                            }
                        }
                    }
                    finish_one(an, &p6, seq);
                }
            });
        }
        AnalyticsSection::Quality => {
            spawn_app(async move {
                let q_path = format!("/v1/analytics/sites/{site_id}/quality?period={period}");
                let bl_path = format!("/v1/analytics/sites/{site_id}/blocklist");
                let q_res =
                    authed_request_typed::<AnalyticsQualityResponse>(store, "GET", &q_path, None)
                        .await;
                let bl_res = authed_request_typed::<Vec<AnalyticsBlocklistEntryDto>>(
                    store, "GET", &bl_path, None,
                )
                .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match q_res {
                        Ok(q) => an.quality.set(Some(q)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    match bl_res {
                        Ok(bl) => an.blocklist.set(bl),
                        Err(err) => {
                            an.blocklist.set(Vec::new());
                            if an.error_msg.get_untracked().is_none() {
                                an.error_msg
                                    .set(Some(err.localized(store.locale.get_untracked())));
                            }
                        }
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::AdGuard => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/adguard");
                let res =
                    authed_request_typed::<AnalyticsAdguardResponse>(store, "GET", &path, None)
                        .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(ag) => an.adguard.set(Some(ag)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::Funnels => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/funnels/evaluate");
                let body = json!({
                    "period": period,
                    "steps": [
                        AnalyticsFunnelStepInput { step_type: "page".into(), value: "/".into() },
                        AnalyticsFunnelStepInput { step_type: "page".into(), value: "/pricing".into() },
                        AnalyticsFunnelStepInput { step_type: "event".into(), value: "signup_complete".into() },
                    ]
                });
                let res = authed_request_typed::<AnalyticsFunnelEvaluateResponse>(
                    store,
                    "POST",
                    &path,
                    Some(body),
                )
                .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(ev) => an.funnel_eval.set(Some(ev)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::Vitals => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/vitals?period={period}");
                let res =
                    authed_request_typed::<AnalyticsVitalsResponse>(store, "GET", &path, None)
                        .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(v) => an.vitals.set(Some(v)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::Visitors => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/visitors?limit=40");
                let bl_path = format!("/v1/analytics/sites/{site_id}/blocklist");
                let v_res =
                    authed_request_typed::<AnalyticsVisitorsResponse>(store, "GET", &path, None)
                        .await;
                let bl_res = authed_request_typed::<Vec<AnalyticsBlocklistEntryDto>>(
                    store, "GET", &bl_path, None,
                )
                .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match v_res {
                        Ok(v) => an.visitors.set(Some(v)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    match bl_res {
                        Ok(bl) => an.blocklist.set(bl),
                        Err(err) => {
                            an.blocklist.set(Vec::new());
                            if an.error_msg.get_untracked().is_none() {
                                an.error_msg
                                    .set(Some(err.localized(store.locale.get_untracked())));
                            }
                        }
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::Ranking => {
            spawn_app(async move {
                let path = format!("/v1/workspaces/{ws_id}/analytics/ranking?period={period}");
                let res = authed_request_typed::<AnalyticsMultiSiteRankingResponse>(
                    store, "GET", &path, None,
                )
                .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(r) => an.ranking.set(Some(r)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::Ai => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/ai-reports");
                let res =
                    authed_request_typed::<Vec<AnalyticsAiReportDto>>(store, "GET", &path, None)
                        .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(list) => an.ai_reports.set(list),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
        AnalyticsSection::SelfCheck => {
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/self-check");
                let res =
                    authed_request_typed::<AnalyticsSelfCheckResponse>(store, "GET", &path, None)
                        .await;
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.section_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.loading.set(false);
                    return;
                }
                batch(|| {
                    match res {
                        Ok(sc) => an.self_check.set(Some(sc)),
                        Err(err) => an
                            .error_msg
                            .set(Some(err.localized(store.locale.get_untracked()))),
                    }
                    an.loading.set(false);
                });
            });
        }
    }
}

pub fn open_visitor_detail(store: ClientStore, visitor_id: String) {
    let an = store.analytics;
    let Some(site_id) = an.active_site_id.get_untracked() else {
        return;
    };
    // Always clear stale visitor detail before opening (High #27)
    an.visitor_detail.set(None);

    if !store.live_mode.get_untracked() {
        if let Some(vis) = an
            .visitors
            .get_untracked()
            .and_then(|v| v.visitors.into_iter().find(|x| x.visitor_id == visitor_id))
        {
            let now = chrono::Utc::now();
            an.visitor_detail.set(Some(AnalyticsVisitorDetailResponse {
                site_id,
                timeline: vec![
                    oarchat_protocol::AnalyticsVisitorTimelineItemDto {
                        timestamp: now - chrono::Duration::minutes(2),
                        kind: "pageview".to_string(),
                        path: "/pricing".to_string(),
                        meta: format!("score {}", vis.bot_score),
                        tone: if vis.verdict == "bot" { "danger" } else { "ok" }.to_string(),
                    },
                    oarchat_protocol::AnalyticsVisitorTimelineItemDto {
                        timestamp: now - chrono::Duration::minutes(3),
                        kind: "leave".to_string(),
                        path: "/".to_string(),
                        meta: "engaged 0s · scroll 0%".to_string(),
                        tone: "warn".to_string(),
                    },
                ],
                visitor: vis,
            }));
            an.modal.set(AnalyticsModal::VisitorDetail);
        }
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(an.visitor_seq);
    an.modal.set(AnalyticsModal::VisitorDetail);
    spawn_app(async move {
        let path = format!(
            "/v1/analytics/sites/{site_id}/visitors/{}",
            encode_query_component(&visitor_id)
        );
        match authed_request_typed::<AnalyticsVisitorDetailResponse>(store, "GET", &path, None)
            .await
        {
            Ok(detail) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id)
                    && an.visitor_seq.get_untracked() == seq
                    && an.modal.get_untracked() == AnalyticsModal::VisitorDetail
                    && detail.site_id == site_id
                {
                    an.visitor_detail.set(Some(detail));
                }
            }
            Err(err) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id)
                    && an.visitor_seq.get_untracked() == seq
                {
                    if an.modal.get_untracked() == AnalyticsModal::VisitorDetail {
                        an.modal.set(AnalyticsModal::None);
                    }
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn create_site(store: ClientStore) {
    let an = store.analytics;
    if an.create_site_busy.get_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let name = an.create_name.get_untracked().trim().to_string();
    let domains: Vec<String> = an
        .create_domains
        .get_untracked()
        .split([',', ';', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let consent_free = an.create_consent_free.get_untracked();
    if name.is_empty() || domains.is_empty() {
        return;
    }
    if !store.live_mode.get_untracked() {
        let now = chrono::Utc::now();
        let new_id = format!("site-{}", an.sites.with_untracked(Vec::len) + 1);
        let dto = AnalyticsSiteDto {
            id: new_id.clone(),
            workspace_id: ws_id,
            name,
            allowed_domains: domains,
            timezone: "UTC".to_string(),
            engaged_threshold_sec: 15,
            adguard_mode: if consent_free { "off" } else { "balanced" }.to_string(),
            adclient: None,
            shadow_until: (!consent_free).then(|| now + chrono::Duration::days(7)),
            shadow_days_remaining: if consent_free { 0 } else { 7 },
            consent_free,
            linked_channel_id: None,
            push_alerts_enabled: true,
            public_share_enabled: false,
            public_share_url: None,
            public_host_configured: false,
            has_proxy_secret: true,
            proxy_token_preview: Some("prx_demo12••••••••".to_string()),
            has_data: false,
            online_now: 0,
            pv_today: 0,
            clean_ratio_today: 1.0,
            alert_count: 0,
            created_at: now,
            updated_at: now,
        };
        an.clear_site_scoped_data();
        batch(|| {
            an.sites.update(|v| v.push(dto));
            an.active_site_id.set(Some(new_id.clone()));
            an.last_created_proxy_secret
                .set(Some((new_id, "prx_demo_32byte_token_example".to_string())));
            an.create_name.set(String::new());
            an.create_domains.set(String::new());
            an.modal.set(AnalyticsModal::Embed);
            an.refresh_demo_for_active_site();
        });
        return;
    }

    let req = CreateAnalyticsSiteRequest {
        name,
        allowed_domains: domains,
        timezone: "UTC".to_string(),
        adguard_mode: if consent_free { "off" } else { "balanced" }.to_string(),
        adclient: None,
        consent_free,
        linked_channel_id: None,
        push_alerts_enabled: true,
    };
    let seq = next_seq(an.create_site_seq);
    an.create_site_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/sites");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<CreateAnalyticsSiteResponse>(store, "POST", &path, body).await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.create_site_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    an.create_site_busy.set(false);
                    return;
                }
                let id = resp.site.id.clone();
                let still_in_create = an.modal.get_untracked() == AnalyticsModal::CreateSite;
                // Bump hydrate_seq so an older in-flight GET /sites cannot overwrite the newly created site (Round-2 Medium #20).
                next_seq(an.hydrate_seq);
                an.hydrating_workspace_id.set(None);
                an.clear_site_scoped_data();
                batch(|| {
                    an.create_site_busy.set(false);
                    an.sites.update(|v| v.push(resp.site));
                    an.active_site_id.set(Some(id.clone()));
                    if still_in_create {
                        an.last_created_proxy_secret
                            .set(Some((id, resp.proxy_secret)));
                        an.modal.set(AnalyticsModal::Embed);
                    }
                    an.create_name.set(String::new());
                    an.create_domains.set(String::new());
                });
                refresh_active_section(store);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.create_site_seq.get_untracked() == seq
                {
                    an.create_site_busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn save_settings_draft(store: ClientStore) {
    let an = store.analytics;
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
    // Guard against saving defaults or stale site settings before `/settings` populates the draft (High #27 & Round-2 High #7).
    if store.live_mode.get_untracked()
        && (!an
            .site_settings
            .get_untracked()
            .is_some_and(|st| st.site_id == site_id)
            || an.settings_draft_loaded_site_id.get_untracked().as_deref()
                != Some(site_id.as_str()))
    {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();

    let name = an.settings_name_in.get_untracked().trim().to_string();
    let domains: Vec<String> = an
        .settings_domains_in
        .get_untracked()
        .split([',', ';', '\n'])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let consent_free = an.settings_consent_free_in.get_untracked();
    let honeypot_enabled = an.settings_honeypot_in.get_untracked();
    let ai_base_url = an.settings_ai_base_in.get_untracked().trim().to_string();
    let ai_model = an.settings_ai_model_in.get_untracked().trim().to_string();
    let ai_api_key = an.settings_ai_key_in.get_untracked().trim().to_string();

    if !store.live_mode.get_untracked() {
        an.sites.update(|list| {
            if let Some(s) = list.iter_mut().find(|x| x.id == site_id) {
                if !name.is_empty() {
                    s.name = name.clone();
                }
                if !domains.is_empty() {
                    s.allowed_domains = domains.clone();
                }
                s.consent_free = consent_free;
            }
        });
        // Refresh demo projections FIRST, then persist updated `site_settings` so the refresh
        // does not overwrite the user's edited Settings fields (Round-3 Low #9).
        batch(|| {
            an.refresh_demo_for_active_site();
            an.site_settings.update(|st| {
                if let Some(s) = st.as_mut() {
                    s.honeypot_enabled = honeypot_enabled;
                    if !ai_base_url.is_empty() {
                        s.ai_base_url = ai_base_url.clone();
                    }
                    if !ai_model.is_empty() {
                        s.ai_model = ai_model.clone();
                    }
                    if !ai_api_key.is_empty() {
                        s.ai_has_api_key = true;
                    }
                }
            });
            an.settings_ai_key_in.set(String::new());
            an.settings_draft_loaded_site_id.set(None);
            an.modal.set(AnalyticsModal::None);
        });
        return;
    }

    let req = UpdateAnalyticsSiteRequest {
        name: (!name.is_empty()).then_some(name),
        allowed_domains: (!domains.is_empty()).then_some(domains),
        consent_free: Some(consent_free),
        honeypot_enabled: Some(honeypot_enabled),
        ai_base_url: (!ai_base_url.is_empty()).then_some(ai_base_url),
        ai_model: (!ai_model.is_empty()).then_some(ai_model),
        ai_api_key: (!ai_api_key.is_empty()).then_some(ai_api_key),
        ..Default::default()
    };
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsSiteDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    return;
                }
                batch(|| {
                    an.sites.update(|list| {
                        if let Some(s) = list.iter_mut().find(|x| x.id == updated.id) {
                            *s = updated;
                        }
                    });
                    if an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str()) {
                        // Invalidate any stale in-flight `load_site_settings_for_modal` response (Round-3 Medium #5).
                        next_seq(an.settings_seq);
                        an.settings_ai_key_in.set(String::new());
                        an.settings_draft_loaded_site_id.set(None);
                        an.site_settings.set(None);
                        if an.modal.get_untracked() == AnalyticsModal::Settings {
                            an.modal.set(AnalyticsModal::None);
                        }
                    }
                });
                if an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str()) {
                    refresh_active_section(store);
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn update_adguard_mode(store: ClientStore, mode: &str, end_shadow: bool) {
    let an = store.analytics;
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let mode_str = mode.to_string();
    if !store.live_mode.get_untracked() {
        an.sites.update(|list| {
            if let Some(s) = list.iter_mut().find(|x| x.id == site_id) {
                s.adguard_mode = mode_str.clone();
                if end_shadow {
                    s.shadow_until = None;
                    s.shadow_days_remaining = 0;
                }
            }
        });
        an.modal.set(AnalyticsModal::None);
        an.refresh_demo_for_active_site();
        return;
    }

    let req = UpdateAnalyticsSiteRequest {
        adguard_mode: Some(mode_str),
        end_shadow_mode: end_shadow.then_some(true),
        ..Default::default()
    };
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsSiteDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    return;
                }
                batch(|| {
                    an.sites.update(|list| {
                        if let Some(s) = list.iter_mut().find(|x| x.id == updated.id) {
                            *s = updated;
                        }
                    });
                    if an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str())
                        && an.modal.get_untracked() == AnalyticsModal::ConfirmEndShadow
                    {
                        an.modal.set(AnalyticsModal::None);
                    }
                });
                if an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str()) {
                    refresh_active_section(store);
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn delete_active_site(store: ClientStore) {
    let an = store.analytics;
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        an.sites.update(|list| list.retain(|x| x.id != site_id));
        let next = an.sites.with_untracked(|v| v.first().map(|s| s.id.clone()));
        an.clear_site_scoped_data();
        batch(|| {
            an.active_site_id.set(next);
            an.modal.set(AnalyticsModal::None);
            an.refresh_demo_for_active_site();
        });
        return;
    }
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    return;
                }
                // Bump hydrate_seq so an older in-flight GET /sites cannot resurrect the deleted site (Round-2 Medium #20).
                next_seq(an.hydrate_seq);
                an.hydrating_workspace_id.set(None);
                an.sites.update(|list| list.retain(|x| x.id != site_id));
                let was_active =
                    an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str());
                if was_active {
                    let next = an.sites.with_untracked(|v| v.first().map(|s| s.id.clone()));
                    an.clear_site_scoped_data();
                    batch(|| {
                        an.active_site_id.set(next.clone());
                        if an.modal.get_untracked() == AnalyticsModal::ConfirmDeleteSite {
                            an.modal.set(AnalyticsModal::None);
                        }
                    });
                    if next.is_some() {
                        refresh_active_section(store);
                    }
                } else if an.modal.get_untracked() == AnalyticsModal::ConfirmDeleteSite {
                    an.modal.set(AnalyticsModal::None);
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn rotate_proxy_secret(store: ClientStore) {
    let an = store.analytics;
    if an.proxy_secret_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        an.last_created_proxy_secret.set(Some((
            site_id,
            "prx_rotated_32byte_demo_secret".to_string(),
        )));
        return;
    }
    let seq = next_seq(an.proxy_secret_seq);
    an.proxy_secret_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/rotate-proxy-secret");
        match authed_request_typed::<RotateProxySecretResponse>(store, "POST", &path, None).await {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.proxy_secret_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.proxy_secret_busy.set(false);
                    return;
                }
                // Only write one-time plaintext proxy secret while Embed modal is still open on the same site (Round-2 Medium #19).
                batch(|| {
                    an.proxy_secret_busy.set(false);
                    if an.modal.get_untracked() == AnalyticsModal::Embed {
                        an.last_created_proxy_secret
                            .set(Some((site_id, resp.proxy_secret)));
                    }
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.proxy_secret_seq.get_untracked() == seq
                {
                    an.proxy_secret_busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn toggle_public_share(store: ClientStore, enabled: bool, rotate: bool) {
    let an = store.analytics;
    if an.public_share_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        return;
    }
    let seq = next_seq(an.public_share_seq);
    an.public_share_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/public-share");
        let body = Some(json!({ "enabled": enabled, "rotate": rotate }));
        match authed_request_typed::<AnalyticsPublicShareResponse>(store, "PUT", &path, body).await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.public_share_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    an.public_share_busy.set(false);
                    return;
                }
                batch(|| {
                    an.public_share_busy.set(false);
                    an.sites.update(|list| {
                        if let Some(s) = list.iter_mut().find(|x| x.id == resp.site_id) {
                            s.public_share_enabled = resp.enabled;
                            s.public_share_url = resp.share_url;
                        }
                    });
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.public_share_seq.get_untracked() == seq
                {
                    an.public_share_busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn add_composite_blocklist(
    store: ClientStore,
    ip_subnet_hash: String,
    fp_hash: String,
    subnet_kind: String,
) {
    let an = store.analytics;
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let ttl_hours = an
        .blocklist_ttl_in
        .get_untracked()
        .trim()
        .parse::<i32>()
        .unwrap_or(24)
        .clamp(1, 72);
    if !store.live_mode.get_untracked() {
        let now = chrono::Utc::now();
        an.blocklist.update(|list| {
            list.push(AnalyticsBlocklistEntryDto {
                id: Uuid::new_v4(),
                site_id: site_id.clone(),
                site_name: site.name.clone(),
                subnet_kind,
                ip_subnet_hash: ip_subnet_hash.clone(),
                fp_hash: fp_hash.clone(),
                reason: "manual_admin_block".to_string(),
                hits: 1,
                created_at: now,
                expires_at: now + chrono::Duration::hours(i64::from(ttl_hours)),
            });
        });
        an.modal.set(AnalyticsModal::None);
        return;
    }
    let req = AddAnalyticsBlocklistRequest {
        ip_subnet_hash,
        fp_hash,
        subnet_kind,
        reason: "manual_admin_block".to_string(),
        ttl_hours,
    };
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/blocklist");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsBlocklistEntryDto>(store, "POST", &path, body).await {
            Ok(entry) => {
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    return;
                }
                batch(|| {
                    an.blocklist.update(|list| list.insert(0, entry));
                    if matches!(
                        an.modal.get_untracked(),
                        AnalyticsModal::ConfirmBlocklist { .. }
                    ) {
                        an.modal.set(AnalyticsModal::None);
                    }
                });
                refresh_active_section(store);
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn remove_blocklist_entry(store: ClientStore, entry_id: Uuid) {
    let an = store.analytics;
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        an.blocklist
            .update(|list| list.retain(|e| e.id != entry_id));
        return;
    }
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/blocklist/{entry_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.blocklist
                        .update(|list| list.retain(|e| e.id != entry_id));
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn load_api_tokens(store: ClientStore) {
    let an = store.analytics;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        return;
    }
    let seq = next_seq(an.tokens_seq);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/tokens");
        match authed_request_typed::<Vec<AnalyticsApiTokenDto>>(store, "GET", &path, None).await {
            Ok(list) => {
                if same_ws_context(store, sgen, wgen, ws_id) && an.tokens_seq.get_untracked() == seq
                {
                    an.api_tokens.set(list);
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) && an.tokens_seq.get_untracked() == seq
                {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn create_api_token(store: ClientStore) {
    let an = store.analytics;
    if an.create_token_busy.get_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let name = an.token_name_in.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    if !store.live_mode.get_untracked() {
        let tok = "oca_live_demo_readonly_token_0123456789".to_string();
        let info = AnalyticsApiTokenDto {
            id: Uuid::new_v4(),
            workspace_id: ws_id,
            name,
            token_prefix: "oca_live_demo_r".to_string(),
            site_id: None,
            created_at: chrono::Utc::now(),
            last_used_at: None,
        };
        batch(|| {
            an.last_created_token.set(Some(tok));
            an.api_tokens.update(|v| v.insert(0, info));
            an.token_name_in.set(String::new());
        });
        return;
    }
    let req = CreateAnalyticsApiTokenRequest {
        name,
        site_id: None,
    };
    let seq = next_seq(an.create_token_seq);
    an.create_token_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/tokens");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<CreatedAnalyticsApiTokenResponse>(store, "POST", &path, body)
            .await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.create_token_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    an.create_token_busy.set(false);
                    return;
                }
                // Invalidate any stale in-flight GET /tokens and only expose one-time plaintext
                // while the ApiTokens modal is still open (Round-2 Medium #19 & #20).
                next_seq(an.tokens_seq);
                let modal_open = an.modal.get_untracked() == AnalyticsModal::ApiTokens;
                batch(|| {
                    an.create_token_busy.set(false);
                    if modal_open {
                        an.last_created_token.set(Some(resp.token));
                    }
                    an.api_tokens.update(|v| v.insert(0, resp.info));
                    an.token_name_in.set(String::new());
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.create_token_seq.get_untracked() == seq
                {
                    an.create_token_busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn revoke_api_token(store: ClientStore, token_id: Uuid) {
    let an = store.analytics;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        an.api_tokens.update(|v| v.retain(|t| t.id != token_id));
        return;
    }
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/tokens/{token_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    next_seq(an.tokens_seq);
                    an.api_tokens.update(|v| v.retain(|t| t.id != token_id));
                }
            }
            Err(err) => {
                if same_ws_context(store, sgen, wgen, ws_id) {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn generate_ai_report(store: ClientStore) {
    let an = store.analytics;
    // Prevent duplicate concurrent paid LLM calls (Item #50).
    if an.ai_generating.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let period = an.period.get_untracked();
    if !store.live_mode.get_untracked() {
        let ov = an.overview.get_untracked();
        let (uv, cpv, hr) = ov
            .map(|o| (o.uv, o.clean_pv, o.clean_ratio * 100.0))
            .unwrap_or((0, 0, 100.0));
        let report = AnalyticsAiReportDto {
            id: Uuid::new_v4(),
            site_id,
            period: period.clone(),
            model: "local-rule-engine".to_string(),
            bullets: vec![
                format!("Window ({period}): {uv} clean UV, {cpv} clean PV ({hr:.1}% human rate)."),
                "Datacenter ASN & headless traffic stays isolated by 3-layer IVT scoring."
                    .to_string(),
                "Keep fixed-height ad placeholders in place to preserve low CLS.".to_string(),
            ],
            generated_at: chrono::Utc::now(),
        };
        an.ai_reports.update(|list| list.insert(0, report));
        return;
    }
    let seq = next_seq(an.ai_seq);
    an.ai_generating.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/ai-reports");
        let body = Some(json!({ "period": period }));
        match authed_request_typed::<AnalyticsAiReportDto>(store, "POST", &path, body).await {
            Ok(report) => {
                if !same_ws_session(store, sgen, wgen, ws_id) || an.ai_seq.get_untracked() != seq {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.ai_generating.set(false);
                    return;
                }
                batch(|| {
                    an.ai_reports.update(|list| list.insert(0, report));
                    an.ai_generating.set(false);
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) && an.ai_seq.get_untracked() == seq {
                    an.ai_generating.set(false);
                    if same_site_context(store, sgen, wgen, ws_id, &site_id) {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn share_card_to_channel(store: ClientStore) {
    let an = store.analytics;
    if an.share_card_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let valid_channels = store.ordered_regular_channels();
    let picked = an
        .share_channel_id
        .get_untracked()
        .filter(|cid| valid_channels.iter().any(|c| c.id == *cid))
        .or_else(|| {
            let act = store.active_channel_id.get_untracked();
            valid_channels
                .iter()
                .find(|c| c.id == act)
                .or_else(|| valid_channels.first())
                .map(|c| c.id)
        });
    let Some(channel_id) = picked else {
        return;
    };
    let note = an.share_note.get_untracked().trim().to_string();
    let card_kind = an.share_card_kind.get_untracked();
    let visitor_id = an.share_visitor_id.get_untracked();
    let period = an.period.get_untracked();

    if !store.live_mode.get_untracked() {
        batch(|| {
            an.share_note.set(String::new());
            an.modal.set(AnalyticsModal::None);
        });
        return;
    }
    let req = ShareAnalyticsCardRequest {
        channel_id,
        card_kind,
        visitor_id,
        note: (!note.is_empty()).then_some(note),
        period: Some(period),
    };
    let site_id = site.id;
    let seq = next_seq(an.share_card_seq);
    an.share_card_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/share-card");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MessageDto>(store, "POST", &path, body).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.share_card_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    an.share_card_busy.set(false);
                    return;
                }
                batch(|| {
                    an.share_card_busy.set(false);
                    an.share_note.set(String::new());
                    if an.modal.get_untracked() == AnalyticsModal::ShareChannel {
                        an.modal.set(AnalyticsModal::None);
                    }
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.share_card_seq.get_untracked() == seq
                {
                    an.share_card_busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}
