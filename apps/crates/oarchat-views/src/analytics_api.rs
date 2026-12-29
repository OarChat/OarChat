//! Async API client actions for OarChat Pulse native web analytics.
//! Connects cleanly to `/v1/workspaces/{ws}/analytics/*` and `/v1/analytics/sites/{id}/*`
//! when `store.live_mode` is true, and operates instantaneously on fixture state otherwise.
//!
//! Concurrency & isolation guarantees (High #27 & Item #50):
//! - Every `spawn_app` task verifies `current_session_generation()`, `workspace_generation`,
//!   `active_workspace_id`, `active_site_id`, and a monotonic sequence counter before applying
//!   any state mutation (preventing cross-workspace leaks and out-of-order overwrites).
//! - Overview fetches run concurrently across all 6 endpoints and surface errors to `an.error_msg`.

use crate::analytics_state::{AnalyticsBreakdownSlot, AnalyticsModal, AnalyticsSection};
use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_protocol::{
    AddAnalyticsBlocklistRequest, AnalyticsAdguardResponse, AnalyticsAiReportDto,
    AnalyticsApiTokenDto, AnalyticsBlocklistEntryDto, AnalyticsBreakdownResponse,
    AnalyticsFunnelDto, AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput,
    AnalyticsMultiSiteRankingResponse, AnalyticsOverviewResponse, AnalyticsPublicShareResponse,
    AnalyticsQualityResponse, AnalyticsSelfCheckResponse, AnalyticsSiteDto,
    AnalyticsSiteListResponse, AnalyticsSiteSettingsDto, AnalyticsVisitorDetailResponse,
    AnalyticsVisitorsResponse, AnalyticsVitalsResponse, CreateAnalyticsApiTokenRequest,
    CreateAnalyticsSiteRequest, CreateAnalyticsSiteResponse, CreatedAnalyticsApiTokenResponse,
    MessageDto, RotateProxySecretResponse, SaveAnalyticsFunnelRequest, ShareAnalyticsCardRequest,
    UpdateAnalyticsSiteRequest,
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

const HYDRATE_STALE_TTL_MS: i64 = 60_000;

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
    let now_ms = chrono::Utc::now().timestamp_millis();
    let is_fresh = an.hydrated_workspace_id.get_untracked() == Some(ws_id)
        && now_ms.saturating_sub(an.hydrated_at_ms.get_untracked()) < HYDRATE_STALE_TTL_MS;
    if !force && (is_fresh || an.hydrating_workspace_id.get_untracked() == Some(ws_id)) {
        return;
    }
    if !store.live_mode.get_untracked() {
        an.seed_demo_data(ws_id);
        return;
    }
    if !store.is_live_connected_untracked() {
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
                    an.hydrated_at_ms.set(chrono::Utc::now().timestamp_millis());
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
            // Fire all 5 Overview requests concurrently (`overview` + 4 `breakdown` cards).
            // Never tie `/settings` into Overview refresh so a transient `/settings` failure
            // cannot clobber an already-loaded Overview dashboard!
            next_seq(an.source_sub_dim_seq);
            next_seq(an.geo_sub_dim_seq);
            next_seq(an.device_sub_dim_seq);
            let pending = Arc::new(AtomicUsize::new(5));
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

            let src_dim = an.source_sub_dim.get_untracked().api_dim();
            let geo_dim = an.geo_sub_dim.get_untracked().api_dim();
            let dev_dim = an.device_sub_dim.get_untracked().api_dim();
            for (dim, lim, target) in [
                ("page", 8, an.pages_breakdown),
                (src_dim, 8, an.sources_breakdown),
                (geo_dim, 6, an.countries_breakdown),
                (dev_dim, 6, an.devices_breakdown),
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
                let path = format!(
                    "/v1/analytics/sites/{site_id}/adguard?period={}",
                    encode_query_component(&period)
                );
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
                let list_path = format!("/v1/analytics/sites/{site_id}/funnels");
                let list_res =
                    authed_request_typed::<Vec<AnalyticsFunnelDto>>(store, "GET", &list_path, None)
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
                let saved_funnels = match list_res {
                    Ok(list) => list,
                    Err(err) => {
                        batch(|| {
                            an.error_msg
                                .set(Some(err.localized(store.locale.get_untracked())));
                            an.loading.set(false);
                        });
                        return;
                    }
                };
                let cur_fid = an.active_funnel_id.get_untracked();
                let picked_funnel = cur_fid
                    .and_then(|id| saved_funnels.iter().find(|f| f.id == id))
                    .or_else(|| saved_funnels.first())
                    .cloned();
                let steps = picked_funnel
                    .as_ref()
                    .filter(|f| !f.steps.is_empty())
                    .map(|f| f.steps.clone())
                    .unwrap_or_else(|| {
                        vec![
                            AnalyticsFunnelStepInput {
                                step_type: "page".into(),
                                value: "/".into(),
                            },
                            AnalyticsFunnelStepInput {
                                step_type: "page".into(),
                                value: "/pricing".into(),
                            },
                            AnalyticsFunnelStepInput {
                                step_type: "event".into(),
                                value: "signup_complete".into(),
                            },
                        ]
                    });
                let next_fid = picked_funnel.map(|f| f.id);

                let eval_path = format!("/v1/analytics/sites/{site_id}/funnels/evaluate");
                let body = json!({
                    "period": period,
                    "steps": steps,
                });
                let res = authed_request_typed::<AnalyticsFunnelEvaluateResponse>(
                    store,
                    "POST",
                    &eval_path,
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
                    an.funnels.set(saved_funnels);
                    an.active_funnel_id.set(next_fid);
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
                let path = format!(
                    "/v1/analytics/sites/{site_id}/visitors?limit=40&period={}",
                    encode_query_component(&period)
                );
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
            let need_settings = resolve_ai_report_lang_override(
                an.customized_ai_lang.get_untracked(),
                an.site_settings.get_untracked().as_ref(),
                &site_id,
            )
            .is_none();
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/ai-reports");
                let res =
                    authed_request_typed::<Vec<AnalyticsAiReportDto>>(store, "GET", &path, None)
                        .await;
                let fetched_settings = if need_settings {
                    let st_path = format!("/v1/analytics/sites/{site_id}/settings");
                    authed_request_typed::<AnalyticsSiteSettingsDto>(store, "GET", &st_path, None)
                        .await
                        .ok()
                } else {
                    None
                };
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
                    if let Some(st) = fetched_settings {
                        let lang = st.ai_lang.trim().to_ascii_lowercase();
                        an.site_settings.set(Some(st));
                        if lang == "en" || lang == "zh" {
                            an.customized_ai_lang.set(Some(lang));
                        }
                    }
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
            let lang = if store.locale.get_untracked() == oarchat_i18n::Locale::En {
                "en"
            } else {
                "zh"
            };
            spawn_app(async move {
                let path = format!("/v1/analytics/sites/{site_id}/self-check?lang={lang}");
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

/// Refreshes a single breakdown card after switching its card-level sub-dimension tab
/// (e.g., Source -> Channel -> UTM, Country -> City, Device -> Browser -> OS).
/// Each card has its own sequence counter (`source_sub_dim_seq`, `geo_sub_dim_seq`,
/// `device_sub_dim_seq`) AND checks `section_seq`, so switching two cards rapidly never drops
/// either response and stale dimension rows never linger under the newly selected tab!
pub fn refresh_breakdown_slot(store: ClientStore, slot: AnalyticsBreakdownSlot) {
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
    let sec_seq = an.section_seq.get_untracked();
    let _ = next_seq(an.sub_dim_seq);
    let period = an.period.get_untracked();
    let filters = an.cross_filters.get_untracked();
    let qs = build_filter_qs(&period, &filters);
    let (dim, lim, target, slot_seq_sig) = match slot {
        AnalyticsBreakdownSlot::Source => (
            an.source_sub_dim.get_untracked().api_dim(),
            8,
            an.sources_breakdown,
            an.source_sub_dim_seq,
        ),
        AnalyticsBreakdownSlot::Geo => (
            an.geo_sub_dim.get_untracked().api_dim(),
            6,
            an.countries_breakdown,
            an.geo_sub_dim_seq,
        ),
        AnalyticsBreakdownSlot::Device => (
            an.device_sub_dim.get_untracked().api_dim(),
            6,
            an.devices_breakdown,
            an.device_sub_dim_seq,
        ),
    };
    let seq = next_seq(slot_seq_sig);
    // Clear previous dimension's rows immediately so e.g. `US`/`CN` never displays under `Cities`.
    target.set(None);
    spawn_app(async move {
        let path =
            format!("/v1/analytics/sites/{site_id}/breakdown?dimension={dim}&limit={lim}&{qs}");
        match authed_request_typed::<AnalyticsBreakdownResponse>(store, "GET", &path, None).await {
            Ok(bd) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id)
                    && an.section_seq.get_untracked() == sec_seq
                    && slot_seq_sig.get_untracked() == seq
                {
                    target.set(Some(bd));
                }
            }
            Err(err) => {
                if same_site_context(store, sgen, wgen, ws_id, &site_id)
                    && an.section_seq.get_untracked() == sec_seq
                    && slot_seq_sig.get_untracked() == seq
                {
                    target.set(None);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

fn parse_funnel_steps_input(raw: &str) -> Vec<AnalyticsFunnelStepInput> {
    let mut out = Vec::new();
    for part in raw.split(['\n', ',', ';']) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (step_type, val) = if let Some(rest) = trimmed
            .strip_prefix("event:")
            .or_else(|| trimmed.strip_prefix("ev:"))
        {
            ("event", rest.trim())
        } else if let Some(rest) = trimmed.strip_prefix("page:") {
            ("page", rest.trim())
        } else if trimmed.starts_with('/') {
            ("page", trimmed)
        } else {
            ("event", trimmed)
        };
        if !val.is_empty() {
            out.push(AnalyticsFunnelStepInput {
                step_type: step_type.to_string(),
                value: val.to_string(),
            });
        }
    }
    out
}

pub fn select_funnel(store: ClientStore, funnel_id: Option<Uuid>) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    an.active_funnel_id.set(funnel_id);
    if !store.live_mode.get_untracked() {
        an.refresh_demo_for_active_site();
        return;
    }
    refresh_active_section(store);
}

pub fn create_funnel(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.funnel_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let name = an.funnel_name_in.get_untracked().trim().to_string();
    let steps = parse_funnel_steps_input(&an.funnel_steps_in.get_untracked());
    if name.is_empty() || steps.len() < 2 || steps.len() > 10 {
        let msg = oarchat_i18n::api_error_text::api_error_text(
            store.locale.get_untracked(),
            "invalid_funnel",
            None,
        );
        store.show_toast(msg, OpsToastTone::Warning);
        return;
    }
    if !store.live_mode.get_untracked() {
        let fid = Uuid::new_v4();
        let dto = AnalyticsFunnelDto {
            id: fid,
            site_id,
            name,
            steps,
            created_at: chrono::Utc::now(),
        };
        batch(|| {
            an.funnels.update(|list| list.push(dto));
            an.active_funnel_id.set(Some(fid));
            an.funnel_name_in.set(String::new());
            an.funnel_steps_in.set(String::new());
            an.modal.set(AnalyticsModal::None);
            an.refresh_demo_for_active_site();
        });
        return;
    }

    let req = SaveAnalyticsFunnelRequest { name, steps };
    let seq = next_seq(an.funnels_seq);
    an.funnel_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/funnels");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsFunnelDto>(store, "POST", &path, body).await {
            Ok(created) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.funnels_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.funnel_busy.set(false);
                    return;
                }
                let fid = created.id;
                batch(|| {
                    an.funnel_busy.set(false);
                    an.funnels.update(|list| list.push(created));
                    an.active_funnel_id.set(Some(fid));
                    an.funnel_name_in.set(String::new());
                    an.funnel_steps_in.set(String::new());
                    if an.modal.get_untracked() == AnalyticsModal::CreateFunnel {
                        an.modal.set(AnalyticsModal::None);
                    }
                });
                refresh_active_section(store);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.funnels_seq.get_untracked() == seq
                {
                    an.funnel_busy.set(false);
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

pub fn delete_funnel(store: ClientStore, funnel_id: Uuid) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.funnel_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        batch(|| {
            an.funnels.update(|list| list.retain(|f| f.id != funnel_id));
            if an.active_funnel_id.get_untracked() == Some(funnel_id) {
                let next = an.funnels.with_untracked(|list| list.first().map(|f| f.id));
                an.active_funnel_id.set(next);
            }
            an.modal.set(AnalyticsModal::None);
            an.refresh_demo_for_active_site();
        });
        return;
    }
    let seq = next_seq(an.funnels_seq);
    an.funnel_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/funnels/{funnel_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.funnels_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.funnel_busy.set(false);
                    return;
                }
                batch(|| {
                    an.funnel_busy.set(false);
                    an.funnels.update(|list| list.retain(|f| f.id != funnel_id));
                    if an.active_funnel_id.get_untracked() == Some(funnel_id) {
                        let next = an.funnels.with_untracked(|list| list.first().map(|f| f.id));
                        an.active_funnel_id.set(next);
                    }
                    if an.modal.get_untracked() == AnalyticsModal::ConfirmDeleteFunnel(funnel_id) {
                        an.modal.set(AnalyticsModal::None);
                    }
                });
                refresh_active_section(store);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.funnels_seq.get_untracked() == seq
                {
                    an.funnel_busy.set(false);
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

pub fn open_visitor_detail(store: ClientStore, visitor_id: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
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
    let period = an.period.get_untracked();
    let seq = next_seq(an.visitor_seq);
    an.modal.set(AnalyticsModal::VisitorDetail);
    spawn_app(async move {
        let path = format!(
            "/v1/analytics/sites/{site_id}/visitors/{}?period={}",
            encode_query_component(&visitor_id),
            encode_query_component(&period)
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.create_site_busy.get_untracked() {
        return;
    }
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
    let valid_channels = store.ordered_regular_channels();
    let linked_channel_id = an
        .create_linked_channel_id
        .get_untracked()
        .filter(|cid| valid_channels.iter().any(|c| c.id == *cid));
    let push_alerts_enabled = an.create_push_alerts.get_untracked();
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
            linked_channel_id,
            push_alerts_enabled,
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
            an.create_linked_channel_id.set(None);
            an.create_push_alerts.set(true);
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
        linked_channel_id,
        push_alerts_enabled,
    };
    let lang = if store.locale.get_untracked() == oarchat_i18n::Locale::En {
        "en"
    } else {
        "zh"
    };
    let seq = next_seq(an.create_site_seq);
    an.create_site_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/sites?lang={lang}");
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
                    an.customized_ai_lang.set(Some(lang.to_string()));
                    if still_in_create {
                        an.last_created_proxy_secret
                            .set(Some((id, resp.proxy_secret)));
                        an.modal.set(AnalyticsModal::Embed);
                    }
                    an.create_name.set(String::new());
                    an.create_domains.set(String::new());
                    an.create_linked_channel_id.set(None);
                    an.create_push_alerts.set(true);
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.save_settings_busy.get_untracked() {
        return;
    }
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
    let timezone = an.settings_timezone_in.get_untracked().trim().to_string();
    let adclient = an.settings_adclient_in.get_untracked().trim().to_string();
    let raw_retain_days = an
        .settings_retain_days_in
        .get_untracked()
        .trim()
        .parse::<i32>()
        .ok()
        .map(|d| d.clamp(7, 365));
    let adguard_timeout_ms = an
        .settings_adguard_timeout_in
        .get_untracked()
        .trim()
        .parse::<i32>()
        .ok()
        .map(|ms| ms.clamp(100, 2000));
    let consent_free = an.settings_consent_free_in.get_untracked();
    let honeypot_enabled = an.settings_honeypot_in.get_untracked();
    let valid_channels = store.ordered_regular_channels();
    let linked_channel_id = an
        .settings_linked_channel_id_in
        .get_untracked()
        .filter(|cid| valid_channels.iter().any(|c| c.id == *cid));
    let push_alerts_enabled = an.settings_push_alerts_in.get_untracked();
    let ai_provider = {
        let p = an.settings_ai_provider_in.get_untracked();
        if p.trim().eq_ignore_ascii_case("anthropic") {
            "anthropic".to_string()
        } else {
            "openai".to_string()
        }
    };
    let ai_lang = {
        let l = an.settings_ai_lang_in.get_untracked();
        if l.trim().eq_ignore_ascii_case("en") {
            "en".to_string()
        } else {
            "zh".to_string()
        }
    };
    let ai_base_url = an.settings_ai_base_in.get_untracked().trim().to_string();
    let ai_model = an.settings_ai_model_in.get_untracked().trim().to_string();
    let ai_api_key = an.settings_ai_key_in.get_untracked().trim().to_string();
    let clear_ai_key = an.settings_clear_ai_key_in.get_untracked();

    if !store.live_mode.get_untracked() {
        an.sites.update(|list| {
            if let Some(s) = list.iter_mut().find(|x| x.id == site_id) {
                if !name.is_empty() {
                    s.name = name.clone();
                }
                if !domains.is_empty() {
                    s.allowed_domains = domains.clone();
                }
                if !timezone.is_empty() {
                    s.timezone = timezone.clone();
                }
                s.adclient = (!adclient.is_empty()).then(|| adclient.clone());
                s.consent_free = consent_free;
                s.linked_channel_id = linked_channel_id;
                s.push_alerts_enabled = push_alerts_enabled;
            }
        });
        // Refresh demo projections FIRST, then persist updated `site_settings` so the refresh
        // does not overwrite the user's edited Settings fields (Round-3 Low #9).
        batch(|| {
            an.refresh_demo_for_active_site();
            an.site_settings.update(|st| {
                if let Some(s) = st.as_mut() {
                    s.honeypot_enabled = honeypot_enabled;
                    if let Some(days) = raw_retain_days {
                        s.raw_retain_days = days;
                    }
                    if let Some(ms) = adguard_timeout_ms {
                        s.adguard_timeout_ms = ms;
                    }
                    s.ai_provider = ai_provider.clone();
                    s.ai_lang = ai_lang.clone();
                    if !ai_base_url.is_empty() {
                        s.ai_base_url = ai_base_url.clone();
                    }
                    if !ai_model.is_empty() {
                        s.ai_model = ai_model.clone();
                    }
                    if !ai_api_key.is_empty() {
                        s.ai_has_api_key = true;
                    } else if clear_ai_key {
                        s.ai_has_api_key = false;
                    }
                }
            });
            an.customized_ai_lang.set(Some(ai_lang.clone()));
            an.settings_ai_key_in.set(String::new());
            an.settings_clear_ai_key_in.set(false);
            an.settings_draft_loaded_site_id.set(None);
            an.modal.set(AnalyticsModal::None);
        });
        return;
    }

    let ai_api_key_payload = if !ai_api_key.is_empty() {
        Some(ai_api_key)
    } else if clear_ai_key {
        Some(String::new())
    } else {
        None
    };

    let req = UpdateAnalyticsSiteRequest {
        name: (!name.is_empty()).then_some(name),
        allowed_domains: (!domains.is_empty()).then_some(domains),
        timezone: (!timezone.is_empty()).then_some(timezone),
        adclient: Some(adclient),
        raw_retain_days,
        adguard_timeout_ms,
        consent_free: Some(consent_free),
        linked_channel_id: Some(linked_channel_id),
        push_alerts_enabled: Some(push_alerts_enabled),
        honeypot_enabled: Some(honeypot_enabled),
        ai_provider: Some(ai_provider),
        ai_lang: Some(ai_lang.clone()),
        ai_base_url: (!ai_base_url.is_empty()).then_some(ai_base_url),
        ai_model: (!ai_model.is_empty()).then_some(ai_model),
        ai_api_key: ai_api_key_payload,
        ..Default::default()
    };
    let seq = next_seq(an.save_settings_seq);
    an.save_settings_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsSiteDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.save_settings_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    an.save_settings_busy.set(false);
                    return;
                }
                batch(|| {
                    an.save_settings_busy.set(false);
                    an.sites.update(|list| {
                        if let Some(s) = list.iter_mut().find(|x| x.id == updated.id) {
                            *s = updated;
                        }
                    });
                    if an.active_site_id.get_untracked().as_deref() == Some(site_id.as_str()) {
                        // Invalidate any stale in-flight `load_site_settings_for_modal` response (Round-3 Medium #5).
                        next_seq(an.settings_seq);
                        an.customized_ai_lang.set(Some(ai_lang));
                        an.settings_ai_key_in.set(String::new());
                        an.settings_clear_ai_key_in.set(false);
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
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.save_settings_seq.get_untracked() == seq
                {
                    an.save_settings_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

pub fn update_adguard_mode(store: ClientStore, mode: &str, end_shadow: bool) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.adguard_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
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
    let seq = next_seq(an.adguard_seq);
    an.adguard_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsSiteDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.adguard_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    an.adguard_busy.set(false);
                    return;
                }
                batch(|| {
                    an.adguard_busy.set(false);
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
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.adguard_seq.get_untracked() == seq
                {
                    an.adguard_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

pub fn delete_active_site(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.delete_site_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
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
    let seq = next_seq(an.delete_site_seq);
    an.delete_site_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.delete_site_seq.get_untracked() != seq
                {
                    return;
                }
                if !same_ws_context(store, sgen, wgen, ws_id) {
                    an.delete_site_busy.set(false);
                    return;
                }
                an.delete_site_busy.set(false);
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
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.delete_site_seq.get_untracked() == seq
                {
                    an.delete_site_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

pub fn rotate_proxy_secret(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.proxy_secret_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        batch(|| {
            an.last_created_proxy_secret.set(Some((
                site_id,
                "prx_rotated_32byte_demo_secret".to_string(),
            )));
            an.modal.set(AnalyticsModal::Embed);
        });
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
                // Only write one-time plaintext proxy secret while Embed or ConfirmRotateProxySecret modal is still open on the same site.
                batch(|| {
                    an.proxy_secret_busy.set(false);
                    let cur_modal = an.modal.get_untracked();
                    if matches!(
                        cur_modal,
                        AnalyticsModal::Embed | AnalyticsModal::ConfirmRotateProxySecret
                    ) {
                        an.last_created_proxy_secret
                            .set(Some((site_id, resp.proxy_secret)));
                        an.modal.set(AnalyticsModal::Embed);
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.public_share_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        if matches!(
            an.modal.get_untracked(),
            AnalyticsModal::ConfirmRotatePublicShare | AnalyticsModal::ConfirmDisablePublicShare
        ) {
            an.modal.set(AnalyticsModal::PublicShare);
        }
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
                    if matches!(
                        an.modal.get_untracked(),
                        AnalyticsModal::ConfirmRotatePublicShare
                            | AnalyticsModal::ConfirmDisablePublicShare
                    ) {
                        an.modal.set(AnalyticsModal::PublicShare);
                    }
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.blocklist_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id.clone();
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
    let seq = next_seq(an.blocklist_seq);
    an.blocklist_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/blocklist");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<AnalyticsBlocklistEntryDto>(store, "POST", &path, body).await {
            Ok(entry) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || an.blocklist_seq.get_untracked() != seq
                {
                    return;
                }
                an.blocklist_busy.set(false);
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
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.blocklist_seq.get_untracked() == seq
                {
                    an.blocklist_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

pub fn remove_blocklist_entry(store: ClientStore, entry_id: Uuid) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.remove_blocklist_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        an.blocklist
            .update(|list| list.retain(|e| e.id != entry_id));
        return;
    }
    let seq = next_seq(an.remove_blocklist_seq);
    an.remove_blocklist_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/analytics/sites/{site_id}/blocklist/{entry_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.remove_blocklist_seq.get_untracked() == seq
                {
                    an.remove_blocklist_busy.set(false);
                    if same_site_context(store, sgen, wgen, ws_id, &site_id) {
                        an.blocklist
                            .update(|list| list.retain(|e| e.id != entry_id));
                    }
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.remove_blocklist_seq.get_untracked() == seq
                {
                    an.remove_blocklist_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

pub fn load_api_tokens(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.create_token_busy.get_untracked() {
        return;
    }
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.revoke_token_busy.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    if !store.live_mode.get_untracked() {
        batch(|| {
            an.api_tokens.update(|v| v.retain(|t| t.id != token_id));
            if an.modal.get_untracked() == AnalyticsModal::ConfirmRevokeToken(token_id) {
                an.modal.set(AnalyticsModal::ApiTokens);
            }
        });
        return;
    }
    let seq = next_seq(an.revoke_token_seq);
    an.revoke_token_busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/analytics/tokens/{token_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.revoke_token_seq.get_untracked() == seq
                {
                    an.revoke_token_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
                        // Invalidate any older in-flight `GET /tokens` so it cannot resurrect the revoked token.
                        next_seq(an.tokens_seq);
                        batch(|| {
                            an.api_tokens.update(|v| v.retain(|t| t.id != token_id));
                            if an.modal.get_untracked()
                                == AnalyticsModal::ConfirmRevokeToken(token_id)
                            {
                                an.modal.set(AnalyticsModal::ApiTokens);
                            }
                        });
                    }
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && an.revoke_token_seq.get_untracked() == seq
                {
                    an.revoke_token_busy.set(false);
                    if same_ws_context(store, sgen, wgen, ws_id) {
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

fn resolve_ai_report_lang_override(
    customized_ai_lang: Option<String>,
    site_settings: Option<&AnalyticsSiteSettingsDto>,
    site_id: &str,
) -> Option<String> {
    customized_ai_lang
        .or_else(|| {
            site_settings
                .filter(|s| s.site_id == site_id)
                .map(|s| s.ai_lang.clone())
        })
        .map(|l| l.trim().to_ascii_lowercase())
        .filter(|l| l == "en" || l == "zh")
}

pub fn generate_ai_report(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    // Prevent duplicate concurrent paid LLM calls (Item #50).
    if an.ai_generating.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
    let site_id = site.id;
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
    let mut req_lang = resolve_ai_report_lang_override(
        an.customized_ai_lang.get_untracked(),
        an.site_settings.get_untracked().as_ref(),
        &site_id,
    );
    let seq = next_seq(an.ai_seq);
    an.ai_generating.set(true);
    spawn_app(async move {
        if req_lang.is_none() {
            let st_path = format!("/v1/analytics/sites/{site_id}/settings");
            if let Ok(st) =
                authed_request_typed::<AnalyticsSiteSettingsDto>(store, "GET", &st_path, None).await
            {
                if !same_ws_session(store, sgen, wgen, ws_id) || an.ai_seq.get_untracked() != seq {
                    return;
                }
                if !same_site_context(store, sgen, wgen, ws_id, &site_id) {
                    an.ai_generating.set(false);
                    return;
                }
                let lang = st.ai_lang.trim().to_ascii_lowercase();
                batch(|| {
                    an.site_settings.set(Some(st));
                    if lang == "en" || lang == "zh" {
                        an.customized_ai_lang.set(Some(lang.clone()));
                    }
                });
                if lang == "en" || lang == "zh" {
                    req_lang = Some(lang);
                }
            }
        }
        let path = format!("/v1/analytics/sites/{site_id}/ai-reports");
        let body = Some(match req_lang {
            Some(lang) => json!({ "period": period, "lang": lang }),
            None => json!({ "period": period }),
        });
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let an = store.analytics;
    if an.share_card_busy.get_untracked() {
        return;
    }
    let Some(site) = an.active_site_untracked() else {
        return;
    };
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
    let lang = if store.locale.get_untracked() == oarchat_i18n::Locale::En {
        "en".to_string()
    } else {
        "zh".to_string()
    };
    let req = ShareAnalyticsCardRequest {
        channel_id,
        card_kind,
        visitor_id,
        note: (!note.is_empty()).then_some(note),
        period: Some(period),
        lang: Some(lang),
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_settings(site_id: &str, ai_lang: &str) -> AnalyticsSiteSettingsDto {
        AnalyticsSiteSettingsDto {
            site_id: site_id.to_string(),
            honeypot_enabled: true,
            android_sensors_enabled: true,
            env_corroboration_enabled: true,
            clean_max_score: 29,
            suspect_max_score: 59,
            invalid_alert_pct: 15.0,
            dc_alert_pct: 20.0,
            fake_search_alert_pct: 10.0,
            adguard_timeout_ms: 350,
            raw_retain_days: 90,
            estimated_rows_7d: 0,
            estimated_rows_total: 0,
            ai_provider: "openai".to_string(),
            ai_model: "gpt-4o-mini".to_string(),
            ai_base_url: "https://api.openai.com/v1".to_string(),
            ai_has_api_key: false,
            ai_lang: ai_lang.to_string(),
        }
    }

    #[test]
    fn resolve_ai_report_lang_preserves_saved_or_loaded_site_lang_and_avoids_locale_override() {
        // Saved `zh` in live mode persists even after `site_settings` is invalidated to `None`.
        assert_eq!(
            resolve_ai_report_lang_override(Some("zh".to_string()), None, "site-a"),
            Some("zh".to_string())
        );
        // Loaded site settings with `zh` are preserved (never overridden by English UI locale).
        let st_zh = sample_settings("site-a", "zh");
        assert_eq!(
            resolve_ai_report_lang_override(None, Some(&st_zh), "site-a"),
            Some("zh".to_string())
        );
        // Loaded site settings with `en` are preserved.
        let st_en = sample_settings("site-a", "en");
        assert_eq!(
            resolve_ai_report_lang_override(None, Some(&st_en), "site-a"),
            Some("en".to_string())
        );
        // Mismatched site settings or unloaded state omits `lang` so server `stored_ai_lang` wins.
        assert_eq!(
            resolve_ai_report_lang_override(None, Some(&st_en), "site-b"),
            None
        );
        assert_eq!(resolve_ai_report_lang_override(None, None, "site-a"), None);
    }
}
