use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Read-only channel card payload embedded ONLY by the server via
/// `POST /v1/analytics/sites/{site_id}/share-card` or automated alert jobs.
///
/// Security invariant:
/// - MUST NEVER appear on `SendMessageRequest`.
/// - MUST be redacted (replaced by `redacted = true` with all metrics/details
///   stripped) before sending to any `Guest` connection over HTTP, search,
///   exports, or WebSocket (`project_event_for_ws_client`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalyticsCardDto {
    #[serde(default)]
    pub redacted: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site_name: Option<String>,
    /// `"alert" | "snapshot" | "visitor_evidence"` (also accepts legacy `"ai_report"` for historical messages)
    pub card_kind: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visitor_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_section: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub period: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uv: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_pv: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pv: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub online_now: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_ratio_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk_ratio_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounce_pct: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dc_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fake_search_count: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generated_at: Option<DateTime<Utc>>,
}

impl AnalyticsCardDto {
    pub fn redacted_placeholder() -> Self {
        Self {
            redacted: true,
            site_id: None,
            site_name: None,
            card_kind: "redacted".to_string(),
            title: String::new(),
            badge: None,
            summary: String::new(),
            visitor_id: None,
            target_section: None,
            period: None,
            uv: None,
            clean_pv: None,
            pv: None,
            online_now: None,
            clean_ratio_pct: None,
            risk_ratio_pct: None,
            bounce_pct: None,
            dc_count: None,
            fake_search_count: None,
            generated_at: None,
        }
    }
}

dto! {
    struct AnalyticsSiteDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        name: String,
        allowed_domains: Vec<String>,
        timezone: String,
        engaged_threshold_sec: i32,
        adguard_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adclient: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shadow_until: Option<DateTime<Utc>>,
        shadow_days_remaining: i64,
        consent_free: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked_channel_id: Option<Uuid>,
        push_alerts_enabled: bool,
        public_share_enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        public_share_url: Option<String>,
        public_host_configured: bool,
        has_proxy_secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        proxy_token_preview: Option<String>,
        has_data: bool,
        online_now: i64,
        pv_today: i64,
        clean_ratio_today: f64,
        alert_count: i32,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    struct AnalyticsSiteListResponse [PartialEq] {
        sites: Vec<AnalyticsSiteDto>,
        quota_used: i64,
        quota_limit: i64,
        deploy_topology: String,
        ingest_endpoint_base: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        public_host: Option<String>,
        geoip_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        geoip_attribution: Option<String>,
    }

    struct CreateAnalyticsSiteRequest [Default, PartialEq, Eq] {
        name: String,
        allowed_domains: Vec<String>,
        #[serde(default)]
        timezone: String,
        #[serde(default)]
        adguard_mode: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adclient: Option<String>,
        #[serde(default)]
        consent_free: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        linked_channel_id: Option<Uuid>,
        #[serde(default)]
        push_alerts_enabled: bool,
    }

    struct CreateAnalyticsSiteResponse [PartialEq] {
        site: AnalyticsSiteDto,
        proxy_secret: String,
    }

    struct UpdateAnalyticsSiteRequest [Default, PartialEq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        allowed_domains: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timezone: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        engaged_threshold_sec: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adguard_mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adclient: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        end_shadow_mode: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        consent_free: Option<bool>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::deserialize_double_option"
        )]
        linked_channel_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        push_alerts_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        honeypot_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        android_sensors_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env_corroboration_enabled: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        clean_max_score: Option<i16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suspect_max_score: Option<i16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        invalid_alert_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dc_alert_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fake_search_alert_pct: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        adguard_timeout_ms: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw_retain_days: Option<i32>,
    }

    struct AnalyticsSiteSettingsDto [PartialEq] {
        site_id: String,
        honeypot_enabled: bool,
        android_sensors_enabled: bool,
        env_corroboration_enabled: bool,
        clean_max_score: i16,
        suspect_max_score: i16,
        invalid_alert_pct: f64,
        dc_alert_pct: f64,
        fake_search_alert_pct: f64,
        adguard_timeout_ms: i32,
        raw_retain_days: i32,
        estimated_rows_7d: i64,
        estimated_rows_total: i64,
    }

    struct RotateProxySecretResponse [PartialEq, Eq] {
        site_id: String,
        proxy_secret: String,
    }

    struct AnalyticsPublicShareResponse [PartialEq, Eq] {
        site_id: String,
        enabled: bool,
        public_host_configured: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        share_url: Option<String>,
    }

    struct AnalyticsSeriesPointDto [PartialEq] {
        label: String,
        bucket_start: DateTime<Utc>,
        pv: i64,
        clean_pv: i64,
        uv: i64,
        sessions: i64,
        risk_pv: i64,
        partial: bool,
        #[serde(default)]
        prev_pv: i64,
        #[serde(default)]
        prev_clean_pv: i64,
        #[serde(default)]
        prev_uv: i64,
        #[serde(default)]
        prev_sessions: i64,
        #[serde(default)]
        prev_risk_pv: i64,
    }

    struct AnalyticsOverviewPrevDto [PartialEq] {
        uv: i64,
        sessions: i64,
        pv: i64,
        clean_pv: i64,
        clean_ratio: f64,
        bounce_engaged_ratio: f64,
        avg_engaged_ms: i64,
    }

    struct AnalyticsOverviewResponse [PartialEq] {
        site_id: String,
        period: String,
        sampled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sample_rate_pct: Option<i32>,
        uv: i64,
        #[serde(default)]
        suspect_uv: i64,
        #[serde(default)]
        bot_uv: i64,
        #[serde(default)]
        crawler_uv: i64,
        sessions: i64,
        pv: i64,
        clean_pv: i64,
        suspect_pv: i64,
        bot_pv: i64,
        crawler_pv: i64,
        /// Strictly `clean_pv / uv` (never inflated by bots/crawlers).
        clean_pages_per_visitor: f64,
        clean_ratio: f64,
        risk_ratio: f64,
        bounce_engaged_ratio: f64,
        bounce_single_page_ratio: f64,
        avg_engaged_ms: i64,
        avg_visit_ms: i64,
        dc_count: i64,
        zero_interaction_count: i64,
        fake_search_count: i64,
        search_pv: i64,
        conversions: i64,
        revenue_cents: i64,
        online_now: i64,
        rt_pv_30m: i64,
        rt_spark: Vec<i64>,
        series: Vec<AnalyticsSeriesPointDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prev: Option<AnalyticsOverviewPrevDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        geoip_attribution: Option<String>,
    }

    struct AnalyticsBreakdownRowDto [PartialEq] {
        key: String,
        sessions: i64,
        pv: i64,
        clean_pv: i64,
        uv: i64,
        bounces: i64,
    }

    struct AnalyticsBreakdownResponse [PartialEq] {
        site_id: String,
        dimension: String,
        disabled_by_consent_free: bool,
        sampled: bool,
        rows: Vec<AnalyticsBreakdownRowDto>,
    }

    struct AnalyticsSignalCountDto [PartialEq, Eq] {
        key: String,
        name: String,
        stage: String,
        count: i64,
        skipped_behind_proxy: bool,
    }

    struct AnalyticsCrawlerBucketDto [PartialEq, Eq] {
        category: String,
        pv: i64,
        verified_by_ip: bool,
    }

    struct AnalyticsEdgeAgentDto [PartialEq, Eq] {
        user_agent: String,
        requests: i64,
    }

    struct AnalyticsQualityResponse [PartialEq] {
        site_id: String,
        period: String,
        pv: i64,
        clean_pv: i64,
        suspect_pv: i64,
        bot_pv: i64,
        crawler_pv: i64,
        dc_count: i64,
        zero_interaction_count: i64,
        fake_search_count: i64,
        invalid_alert_pct: f64,
        dc_alert_pct: f64,
        fake_search_alert_pct: f64,
        signals: Vec<AnalyticsSignalCountDto>,
        crawlers: Vec<AnalyticsCrawlerBucketDto>,
        edge_html_requests: i64,
        edge_browser_pv: i64,
        edge_gap: i64,
        edge_agents: Vec<AnalyticsEdgeAgentDto>,
    }

    struct AnalyticsAdguardTierEstimateDto [PartialEq] {
        tier: String,
        blocked_pv: i64,
        blocked_ratio: f64,
        estimated_false_positive_ratio: f64,
    }

    struct AnalyticsAdguardResponse [PartialEq] {
        site_id: String,
        current_mode: String,
        consent_free: bool,
        shadow_days_remaining: i64,
        timeout_ms: i32,
        cls_placeholder_snippet: String,
        tiers: Vec<AnalyticsAdguardTierEstimateDto>,
    }

    struct AnalyticsFunnelStepInput [PartialEq, Eq] {
        /// `"page" | "event"`
        step_type: String,
        value: String,
    }

    struct AnalyticsFunnelStepResultDto [PartialEq] {
        step_type: String,
        value: String,
        visitors: i64,
        conversion_pct: f64,
        drop_count: i64,
        drop_pct: f64,
        avg_engaged_sec: i64,
        avg_scroll_pct: i32,
        rage_click_pct: f64,
        dead_click_pct: f64,
        js_error_pct: f64,
    }

    struct AnalyticsFunnelDto [PartialEq] {
        id: Uuid,
        site_id: String,
        name: String,
        steps: Vec<AnalyticsFunnelStepInput>,
        created_at: DateTime<Utc>,
    }

    struct AnalyticsFunnelEvaluateResponse [PartialEq] {
        site_id: String,
        period: String,
        steps: Vec<AnalyticsFunnelStepResultDto>,
    }

    struct SaveAnalyticsFunnelRequest [PartialEq, Eq] {
        name: String,
        steps: Vec<AnalyticsFunnelStepInput>,
    }

    struct AnalyticsVitalMetricDto [PartialEq] {
        name: String,
        p75: f64,
        unit: String,
        rating: String,
        samples: i64,
    }

    struct AnalyticsSlowPageDto [PartialEq] {
        path: String,
        samples: i64,
        lcp_p75_ms: f64,
        rating: String,
    }

    struct AnalyticsVitalsResponse [PartialEq] {
        site_id: String,
        period: String,
        metrics: Vec<AnalyticsVitalMetricDto>,
        slow_pages: Vec<AnalyticsSlowPageDto>,
    }

    struct AnalyticsVisitorTimelineItemDto [PartialEq, Eq] {
        timestamp: DateTime<Utc>,
        kind: String,
        path: String,
        meta: String,
        tone: String,
    }

    struct AnalyticsVisitorSummaryDto [PartialEq, Eq] {
        visitor_id: String,
        verdict: String,
        bot_score: i16,
        stage: String,
        events: i64,
        sessions: i64,
        last_seen: DateTime<Utc>,
        country: String,
        asn_label: String,
        user_agent_summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ip_subnet_hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fp_hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subnet_kind: Option<String>,
        flags: Vec<String>,
        blocklisted: bool,
        can_blocklist: bool,
    }

    struct AnalyticsVisitorDetailResponse [PartialEq, Eq] {
        site_id: String,
        visitor: AnalyticsVisitorSummaryDto,
        timeline: Vec<AnalyticsVisitorTimelineItemDto>,
    }

    struct AnalyticsVisitorsResponse [PartialEq, Eq] {
        site_id: String,
        visitors: Vec<AnalyticsVisitorSummaryDto>,
    }

    struct AnalyticsBlocklistEntryDto [PartialEq, Eq] {
        id: Uuid,
        site_id: String,
        site_name: String,
        subnet_kind: String,
        ip_subnet_hash: String,
        fp_hash: String,
        reason: String,
        hits: i64,
        created_at: DateTime<Utc>,
        expires_at: DateTime<Utc>,
    }

    struct AddAnalyticsBlocklistRequest [PartialEq, Eq] {
        ip_subnet_hash: String,
        fp_hash: String,
        #[serde(default)]
        subnet_kind: String,
        reason: String,
        /// Strictly clamped by server to `1..=72` hours (no permanent bans).
        ttl_hours: i32,
    }

    struct AnalyticsApiTokenDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        token_prefix: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site_id: Option<String>,
        created_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_used_at: Option<DateTime<Utc>>,
    }

    struct CreateAnalyticsApiTokenRequest [PartialEq, Eq] {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site_id: Option<String>,
    }

    struct CreatedAnalyticsApiTokenResponse [PartialEq, Eq] {
        token: String,
        info: AnalyticsApiTokenDto,
    }

    struct AnalyticsSelfCheckStepDto [PartialEq, Eq] {
        step: i32,
        title: String,
        ok: bool,
        detail: String,
    }

    struct AnalyticsSelfCheckResponse [PartialEq, Eq] {
        site_id: String,
        all_ok: bool,
        deploy_topology: String,
        steps: Vec<AnalyticsSelfCheckStepDto>,
    }

    struct AnalyticsSiteRankRowDto [PartialEq] {
        site_id: String,
        site_name: String,
        external_clean_pv: i64,
        internal_mutual_pv: i64,
        total_clean_pv: i64,
        clean_ratio: f64,
        online_now: i64,
        has_data: bool,
    }

    struct AnalyticsMultiSiteRankingResponse [PartialEq] {
        period: String,
        rows: Vec<AnalyticsSiteRankRowDto>,
    }

    /// Server-controlled share-card endpoint payload (`POST /v1/analytics/sites/{id}/share-card`).
    /// Never accepted on `SendMessageRequest`.
    struct ShareAnalyticsCardRequest [PartialEq, Eq] {
        channel_id: Uuid,
        /// `"snapshot" | "alert" | "visitor_evidence"`
        card_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        visitor_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        period: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lang: Option<String>,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_site_request_double_option_linked_channel_roundtrips_null_vs_omitted() {
        let omitted: UpdateAnalyticsSiteRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(omitted.linked_channel_id, None);

        let cleared: UpdateAnalyticsSiteRequest =
            serde_json::from_str(r#"{"linked_channel_id":null}"#).unwrap();
        assert_eq!(cleared.linked_channel_id, Some(None));

        let cid = Uuid::new_v4();
        let set_json = format!(r#"{{"linked_channel_id":"{cid}"}}"#);
        let bound: UpdateAnalyticsSiteRequest = serde_json::from_str(&set_json).unwrap();
        assert_eq!(bound.linked_channel_id, Some(Some(cid)));
    }
}
