//! Reactive client state for OarChat Pulse native web analytics (100% Pure Rust NSH).
//!
//! Enforces:
//! - Rollback-safe `AnalyticsSettingsDraft` (toggling/editing in Settings dialog never
//!   mutates live site state until explicitly saved; Cancel discards cleanly).
//! - Clean mathematical demo fixtures (`clean_pv + suspect_pv + bot_pv + crawler_pv == pv`,
//!   `clean_pages_per_visitor == clean_pv / uv`, zero CJK leakage in English mode).

use chrono::{Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    AnalyticsAdguardResponse, AnalyticsAdguardTierEstimateDto, AnalyticsAiReportDto,
    AnalyticsApiTokenDto, AnalyticsBlocklistEntryDto, AnalyticsBreakdownResponse,
    AnalyticsBreakdownRowDto, AnalyticsCrawlerBucketDto, AnalyticsEdgeAgentDto, AnalyticsFunnelDto,
    AnalyticsFunnelEvaluateResponse, AnalyticsFunnelStepInput, AnalyticsFunnelStepResultDto,
    AnalyticsMultiSiteRankingResponse, AnalyticsOverviewPrevDto, AnalyticsOverviewResponse,
    AnalyticsQualityResponse, AnalyticsSelfCheckResponse, AnalyticsSelfCheckStepDto,
    AnalyticsSeriesPointDto, AnalyticsSignalCountDto, AnalyticsSiteDto, AnalyticsSiteRankRowDto,
    AnalyticsSiteSettingsDto, AnalyticsSlowPageDto, AnalyticsVisitorDetailResponse,
    AnalyticsVisitorSummaryDto, AnalyticsVisitorTimelineItemDto, AnalyticsVisitorsResponse,
    AnalyticsVitalMetricDto, AnalyticsVitalsResponse,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsSection {
    Overview,
    Quality,
    AdGuard,
    Funnels,
    Vitals,
    Visitors,
    Ranking,
    Ai,
    SelfCheck,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsChartMetric {
    Uv,
    Sessions,
    CleanPv,
    RiskPv,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsChartStyle {
    Area,
    Bar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsChartCompare {
    Prev,
    Total,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsSourceSubDim {
    Source,
    Channel,
    Utm,
}

impl AnalyticsSourceSubDim {
    pub const fn api_dim(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Channel => "channel",
            Self::Utm => "utm_campaign",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsGeoSubDim {
    Country,
    City,
}

impl AnalyticsGeoSubDim {
    pub const fn api_dim(self) -> &'static str {
        match self {
            Self::Country => "country",
            Self::City => "city",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsDeviceSubDim {
    Device,
    Browser,
    Os,
}

impl AnalyticsDeviceSubDim {
    pub const fn api_dim(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Browser => "browser",
            Self::Os => "os",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsMobileBdTab {
    Page,
    Source,
    Country,
    Device,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AnalyticsBreakdownSlot {
    Source,
    Geo,
    Device,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnalyticsModal {
    None,
    CreateSite,
    CreateFunnel,
    Settings,
    Embed,
    ShareChannel,
    PublicShare,
    ApiTokens,
    ConfirmEndShadow,
    ConfirmDeleteSite,
    ConfirmRotateProxySecret,
    ConfirmRevokeToken(Uuid),
    ConfirmRotatePublicShare,
    ConfirmDisablePublicShare,
    ConfirmDeleteFunnel(Uuid),
    ConfirmBlocklist {
        ip_subnet_hash: String,
        fp_hash: String,
        subnet_kind: String,
    },
    VisitorDetail,
}

/// Rollback-safe draft for the Site Settings modal (P2-2).
/// Mutations occur ONLY on this draft; clicking Cancel drops it cleanly without side effects.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AnalyticsSettingsDraft {
    pub site_id: String,
    pub name: String,
    pub domains_csv: String,
    pub timezone: String,
    pub adclient: String,
    pub raw_retain_days: String,
    pub adguard_timeout_ms: String,
    pub consent_free: bool,
    pub honeypot_enabled: bool,
    pub linked_channel_id: Option<Uuid>,
    pub push_alerts_enabled: bool,
    pub ai_provider: String,
    pub ai_lang: String,
    pub ai_base_url: String,
    pub ai_model: String,
    pub ai_api_key: String,
}

#[derive(Clone, Copy)]
pub struct AnalyticsClientState {
    pub sites: Signal<Vec<AnalyticsSiteDto>>,
    pub active_site_id: Signal<Option<String>>,
    pub period: Signal<String>,
    pub section: Signal<AnalyticsSection>,
    pub chart_metric: Signal<AnalyticsChartMetric>,
    pub chart_style: Signal<AnalyticsChartStyle>,
    pub chart_compare: Signal<AnalyticsChartCompare>,
    pub chart_hover_idx: Signal<Option<usize>>,
    pub pages_show_crawlers: Signal<bool>,
    pub source_sub_dim: Signal<AnalyticsSourceSubDim>,
    pub geo_sub_dim: Signal<AnalyticsGeoSubDim>,
    pub device_sub_dim: Signal<AnalyticsDeviceSubDim>,
    pub mobile_bd_tab: Signal<AnalyticsMobileBdTab>,
    pub cross_filters: Signal<Vec<(String, String)>>,
    pub overview: Signal<Option<AnalyticsOverviewResponse>>,
    pub pages_breakdown: Signal<Option<AnalyticsBreakdownResponse>>,
    pub sources_breakdown: Signal<Option<AnalyticsBreakdownResponse>>,
    pub countries_breakdown: Signal<Option<AnalyticsBreakdownResponse>>,
    pub devices_breakdown: Signal<Option<AnalyticsBreakdownResponse>>,
    pub quality: Signal<Option<AnalyticsQualityResponse>>,
    pub adguard: Signal<Option<AnalyticsAdguardResponse>>,
    pub vitals: Signal<Option<AnalyticsVitalsResponse>>,
    pub visitors: Signal<Option<AnalyticsVisitorsResponse>>,
    pub visitor_detail: Signal<Option<AnalyticsVisitorDetailResponse>>,
    pub blocklist: Signal<Vec<AnalyticsBlocklistEntryDto>>,
    pub funnels: Signal<Vec<AnalyticsFunnelDto>>,
    pub active_funnel_id: Signal<Option<Uuid>>,
    pub funnel_eval: Signal<Option<AnalyticsFunnelEvaluateResponse>>,
    pub ranking: Signal<Option<AnalyticsMultiSiteRankingResponse>>,
    pub ai_reports: Signal<Vec<AnalyticsAiReportDto>>,
    pub self_check: Signal<Option<AnalyticsSelfCheckResponse>>,
    pub api_tokens: Signal<Vec<AnalyticsApiTokenDto>>,
    pub site_settings: Signal<Option<AnalyticsSiteSettingsDto>>,
    pub deploy_topology: Signal<String>,
    pub ingest_endpoint_base: Signal<String>,
    pub public_host: Signal<Option<String>>,
    pub geoip_attribution: Signal<Option<String>>,
    pub loading: Signal<bool>,
    pub ai_generating: Signal<bool>,
    pub error_msg: Signal<Option<String>>,
    pub settings_error: Signal<Option<String>>,
    pub more_menu_open: Signal<bool>,
    pub site_menu_open: Signal<bool>,
    pub realtime_popover_open: Signal<bool>,
    pub modal: Signal<AnalyticsModal>,
    pub last_created_token: Signal<Option<String>>,
    /// Bound `(site_id, proxy_secret)` so one-time rotated/created proxy secret can NEVER leak
    /// across sites or persist after Embed close / site switch / workspace reset (High #27).
    pub last_created_proxy_secret: Signal<Option<(String, String)>>,
    // Monotonic async request generation guards (prevent stale out-of-order overwrites, High #27 & Round-2 High #8/Medium #20)
    pub hydrate_seq: Signal<u64>,
    pub section_seq: Signal<u64>,
    pub visitor_seq: Signal<u64>,
    pub settings_seq: Signal<u64>,
    pub ai_seq: Signal<u64>,
    pub tokens_seq: Signal<u64>,
    pub revoke_token_seq: Signal<u64>,
    pub proxy_secret_seq: Signal<u64>,
    pub public_share_seq: Signal<u64>,
    pub create_site_seq: Signal<u64>,
    pub create_token_seq: Signal<u64>,
    pub share_card_seq: Signal<u64>,
    pub sub_dim_seq: Signal<u64>,
    pub source_sub_dim_seq: Signal<u64>,
    pub geo_sub_dim_seq: Signal<u64>,
    pub device_sub_dim_seq: Signal<u64>,
    pub funnels_seq: Signal<u64>,
    pub save_settings_seq: Signal<u64>,
    pub adguard_seq: Signal<u64>,
    pub delete_site_seq: Signal<u64>,
    pub blocklist_seq: Signal<u64>,
    pub remove_blocklist_seq: Signal<u64>,
    // In-flight mutation guards (1-to-1 paired with their own sequence counter so concurrent
    // overlapping writes can NEVER strand another action's `*_busy` flag!)
    pub proxy_secret_busy: Signal<bool>,
    pub public_share_busy: Signal<bool>,
    pub create_site_busy: Signal<bool>,
    pub create_token_busy: Signal<bool>,
    pub share_card_busy: Signal<bool>,
    pub save_settings_busy: Signal<bool>,
    pub adguard_busy: Signal<bool>,
    pub delete_site_busy: Signal<bool>,
    pub blocklist_busy: Signal<bool>,
    pub remove_blocklist_busy: Signal<bool>,
    pub revoke_token_busy: Signal<bool>,
    pub funnel_busy: Signal<bool>,
    /// Site ID whose Settings draft inputs have been populated from matching server `/settings`
    /// (prevents concurrent Overview `/settings` from unlocking Save while inputs hold defaults — Round-2 High #7).
    pub settings_draft_loaded_site_id: Signal<Option<String>>,
    /// Persisted site `ai_lang` (`"en"` / `"zh"`) from `/settings` fetch or `PATCH` save so
    /// generating an AI report honors the site's saved language even when `site_settings` is invalidated.
    pub customized_ai_lang: Signal<Option<String>>,
    // Modal form signals (isolated from live site state until submitted)
    pub create_name: Signal<String>,
    pub create_domains: Signal<String>,
    pub create_consent_free: Signal<bool>,
    pub create_linked_channel_id: Signal<Option<Uuid>>,
    pub create_push_alerts: Signal<bool>,
    pub funnel_name_in: Signal<String>,
    pub funnel_steps_in: Signal<String>,
    pub embed_spa_enabled: Signal<bool>,
    pub settings_draft: Signal<AnalyticsSettingsDraft>,
    pub settings_name_in: Signal<String>,
    pub settings_domains_in: Signal<String>,
    pub settings_timezone_in: Signal<String>,
    pub settings_adclient_in: Signal<String>,
    pub settings_retain_days_in: Signal<String>,
    pub settings_adguard_timeout_in: Signal<String>,
    pub settings_consent_free_in: Signal<bool>,
    pub settings_honeypot_in: Signal<bool>,
    pub settings_linked_channel_id_in: Signal<Option<Uuid>>,
    pub settings_push_alerts_in: Signal<bool>,
    pub settings_ai_provider_in: Signal<String>,
    pub settings_ai_lang_in: Signal<String>,
    pub settings_ai_base_in: Signal<String>,
    pub settings_ai_model_in: Signal<String>,
    pub settings_ai_key_in: Signal<String>,
    pub settings_clear_ai_key_in: Signal<bool>,
    pub share_channel_id: Signal<Option<Uuid>>,
    pub share_note: Signal<String>,
    pub share_card_kind: Signal<String>,
    pub share_visitor_id: Signal<Option<String>>,
    pub token_name_in: Signal<String>,
    pub blocklist_ttl_in: Signal<String>,
    pub hydrated_workspace_id: Signal<Option<Uuid>>,
    pub hydrating_workspace_id: Signal<Option<Uuid>>,
    pub hydrated_at_ms: Signal<i64>,
    guest_scrubbed_seqs: Signal<[u64; 22]>,
}

impl AnalyticsClientState {
    pub fn new() -> Self {
        Self {
            sites: signal(Vec::new()),
            active_site_id: signal(None),
            period: signal("7d".to_string()),
            section: signal(AnalyticsSection::Overview),
            chart_metric: signal(AnalyticsChartMetric::Uv),
            chart_style: signal(AnalyticsChartStyle::Area),
            chart_compare: signal(AnalyticsChartCompare::Prev),
            chart_hover_idx: signal(None),
            pages_show_crawlers: signal(false),
            source_sub_dim: signal(AnalyticsSourceSubDim::Source),
            geo_sub_dim: signal(AnalyticsGeoSubDim::Country),
            device_sub_dim: signal(AnalyticsDeviceSubDim::Device),
            mobile_bd_tab: signal(AnalyticsMobileBdTab::Page),
            cross_filters: signal(Vec::new()),
            overview: signal(None),
            pages_breakdown: signal(None),
            sources_breakdown: signal(None),
            countries_breakdown: signal(None),
            devices_breakdown: signal(None),
            quality: signal(None),
            adguard: signal(None),
            vitals: signal(None),
            visitors: signal(None),
            visitor_detail: signal(None),
            blocklist: signal(Vec::new()),
            funnels: signal(Vec::new()),
            active_funnel_id: signal(None),
            funnel_eval: signal(None),
            ranking: signal(None),
            ai_reports: signal(Vec::new()),
            self_check: signal(None),
            api_tokens: signal(Vec::new()),
            site_settings: signal(None),
            deploy_topology: signal("single_port_subrouter".to_string()),
            ingest_endpoint_base: signal("https://app.oarchat.com/_pulse".to_string()),
            public_host: signal(None),
            geoip_attribution: signal(None),
            loading: signal(false),
            ai_generating: signal(false),
            error_msg: signal(None),
            settings_error: signal(None),
            more_menu_open: signal(false),
            site_menu_open: signal(false),
            realtime_popover_open: signal(false),
            modal: signal(AnalyticsModal::None),
            last_created_token: signal(None),
            last_created_proxy_secret: signal(None),
            hydrate_seq: signal(0),
            section_seq: signal(0),
            visitor_seq: signal(0),
            settings_seq: signal(0),
            ai_seq: signal(0),
            tokens_seq: signal(0),
            revoke_token_seq: signal(0),
            proxy_secret_seq: signal(0),
            public_share_seq: signal(0),
            create_site_seq: signal(0),
            create_token_seq: signal(0),
            share_card_seq: signal(0),
            sub_dim_seq: signal(0),
            source_sub_dim_seq: signal(0),
            geo_sub_dim_seq: signal(0),
            device_sub_dim_seq: signal(0),
            funnels_seq: signal(0),
            save_settings_seq: signal(0),
            adguard_seq: signal(0),
            delete_site_seq: signal(0),
            blocklist_seq: signal(0),
            remove_blocklist_seq: signal(0),
            proxy_secret_busy: signal(false),
            public_share_busy: signal(false),
            create_site_busy: signal(false),
            create_token_busy: signal(false),
            share_card_busy: signal(false),
            save_settings_busy: signal(false),
            adguard_busy: signal(false),
            delete_site_busy: signal(false),
            blocklist_busy: signal(false),
            remove_blocklist_busy: signal(false),
            revoke_token_busy: signal(false),
            funnel_busy: signal(false),
            settings_draft_loaded_site_id: signal(None),
            customized_ai_lang: signal(None),
            create_name: signal(String::new()),
            create_domains: signal(String::new()),
            create_consent_free: signal(false),
            create_linked_channel_id: signal(None),
            create_push_alerts: signal(true),
            funnel_name_in: signal(String::new()),
            funnel_steps_in: signal(String::new()),
            embed_spa_enabled: signal(false),
            settings_draft: signal(AnalyticsSettingsDraft::default()),
            settings_name_in: signal(String::new()),
            settings_domains_in: signal(String::new()),
            settings_timezone_in: signal("UTC".to_string()),
            settings_adclient_in: signal(String::new()),
            settings_retain_days_in: signal("90".to_string()),
            settings_adguard_timeout_in: signal("350".to_string()),
            settings_consent_free_in: signal(false),
            settings_honeypot_in: signal(true),
            settings_linked_channel_id_in: signal(None),
            settings_push_alerts_in: signal(true),
            settings_ai_provider_in: signal("openai".to_string()),
            settings_ai_lang_in: signal("zh".to_string()),
            settings_ai_base_in: signal("https://api.openai.com/v1".to_string()),
            settings_ai_model_in: signal("gpt-4o-mini".to_string()),
            settings_ai_key_in: signal(String::new()),
            settings_clear_ai_key_in: signal(false),
            share_channel_id: signal(None),
            share_note: signal(String::new()),
            share_card_kind: signal("snapshot".to_string()),
            share_visitor_id: signal(None),
            token_name_in: signal(String::new()),
            blocklist_ttl_in: signal("24".to_string()),
            hydrated_workspace_id: signal(None),
            hydrating_workspace_id: signal(None),
            hydrated_at_ms: signal(0),
            guest_scrubbed_seqs: signal([0; 22]),
        }
    }

    pub fn dismiss_popovers(self) {
        batch(|| {
            if self.more_menu_open.get_untracked() {
                self.more_menu_open.set(false);
            }
            if self.site_menu_open.get_untracked() {
                self.site_menu_open.set(false);
            }
            if self.realtime_popover_open.get_untracked() {
                self.realtime_popover_open.set(false);
            }
        });
    }

    pub fn has_open_popover(self) -> bool {
        self.more_menu_open.get() || self.site_menu_open.get() || self.realtime_popover_open.get()
    }

    pub fn has_open_popover_untracked(self) -> bool {
        self.more_menu_open.get_untracked()
            || self.site_menu_open.get_untracked()
            || self.realtime_popover_open.get_untracked()
    }

    fn seq_snapshot_untracked(self) -> [u64; 22] {
        [
            self.hydrate_seq.get_untracked(),
            self.section_seq.get_untracked(),
            self.visitor_seq.get_untracked(),
            self.settings_seq.get_untracked(),
            self.ai_seq.get_untracked(),
            self.tokens_seq.get_untracked(),
            self.revoke_token_seq.get_untracked(),
            self.proxy_secret_seq.get_untracked(),
            self.public_share_seq.get_untracked(),
            self.create_site_seq.get_untracked(),
            self.create_token_seq.get_untracked(),
            self.share_card_seq.get_untracked(),
            self.sub_dim_seq.get_untracked(),
            self.source_sub_dim_seq.get_untracked(),
            self.geo_sub_dim_seq.get_untracked(),
            self.device_sub_dim_seq.get_untracked(),
            self.funnels_seq.get_untracked(),
            self.save_settings_seq.get_untracked(),
            self.adguard_seq.get_untracked(),
            self.delete_site_seq.get_untracked(),
            self.blocklist_seq.get_untracked(),
            self.remove_blocklist_seq.get_untracked(),
        ]
    }

    pub fn active_site(self) -> Option<AnalyticsSiteDto> {
        let id = self.active_site_id.get()?;
        self.sites
            .with(|list| list.iter().find(|s| s.id == id).cloned())
    }

    pub fn active_site_untracked(self) -> Option<AnalyticsSiteDto> {
        let id = self.active_site_id.get_untracked()?;
        self.sites
            .with_untracked(|list| list.iter().find(|s| s.id == id).cloned())
    }

    /// Clears all site-scoped cached responses, in-flight flags, ephemeral secrets, and site-scoped
    /// modals (preserving workspace-level `CreateSite` & `ApiTokens`) when switching or deleting a
    /// site (High #27, Round-2 High #7/#8 & Round-3 High #3).
    pub fn clear_site_scoped_data(self) {
        batch(|| {
            self.section_seq.update(|n| *n = n.wrapping_add(1));
            self.visitor_seq.update(|n| *n = n.wrapping_add(1));
            self.settings_seq.update(|n| *n = n.wrapping_add(1));
            self.ai_seq.update(|n| *n = n.wrapping_add(1));
            self.proxy_secret_seq.update(|n| *n = n.wrapping_add(1));
            self.public_share_seq.update(|n| *n = n.wrapping_add(1));
            self.share_card_seq.update(|n| *n = n.wrapping_add(1));
            self.sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.source_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.geo_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.device_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.funnels_seq.update(|n| *n = n.wrapping_add(1));
            self.save_settings_seq.update(|n| *n = n.wrapping_add(1));
            self.adguard_seq.update(|n| *n = n.wrapping_add(1));
            self.delete_site_seq.update(|n| *n = n.wrapping_add(1));
            self.blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.remove_blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.loading.set(false);
            self.more_menu_open.set(false);
            self.site_menu_open.set(false);
            self.realtime_popover_open.set(false);
            self.ai_generating.set(false);
            self.proxy_secret_busy.set(false);
            self.public_share_busy.set(false);
            self.share_card_busy.set(false);
            self.save_settings_busy.set(false);
            self.adguard_busy.set(false);
            self.delete_site_busy.set(false);
            self.blocklist_busy.set(false);
            self.remove_blocklist_busy.set(false);
            self.funnel_busy.set(false);
            self.settings_error.set(None);
            self.settings_ai_key_in.set(String::new());
            self.settings_clear_ai_key_in.set(false);
            self.settings_draft_loaded_site_id.set(None);
            self.customized_ai_lang.set(None);
            self.settings_draft.set(AnalyticsSettingsDraft::default());
            self.embed_spa_enabled.set(false);
            self.funnel_name_in.set(String::new());
            self.funnel_steps_in.set(String::new());
            if matches!(
                self.modal.get_untracked(),
                AnalyticsModal::CreateFunnel
                    | AnalyticsModal::Settings
                    | AnalyticsModal::Embed
                    | AnalyticsModal::ShareChannel
                    | AnalyticsModal::PublicShare
                    | AnalyticsModal::ConfirmEndShadow
                    | AnalyticsModal::ConfirmDeleteSite
                    | AnalyticsModal::ConfirmRotateProxySecret
                    | AnalyticsModal::ConfirmRotatePublicShare
                    | AnalyticsModal::ConfirmDisablePublicShare
                    | AnalyticsModal::ConfirmDeleteFunnel(_)
                    | AnalyticsModal::ConfirmBlocklist { .. }
                    | AnalyticsModal::VisitorDetail
            ) {
                self.modal.set(AnalyticsModal::None);
            }
            self.cross_filters.set(Vec::new());
            self.chart_hover_idx.set(None);
            self.overview.set(None);
            self.pages_breakdown.set(None);
            self.sources_breakdown.set(None);
            self.countries_breakdown.set(None);
            self.devices_breakdown.set(None);
            self.quality.set(None);
            self.adguard.set(None);
            self.vitals.set(None);
            self.visitors.set(None);
            self.visitor_detail.set(None);
            self.blocklist.set(Vec::new());
            self.funnels.set(Vec::new());
            self.active_funnel_id.set(None);
            self.funnel_eval.set(None);
            self.ai_reports.set(Vec::new());
            self.self_check.set(None);
            self.site_settings.set(None);
            self.last_created_proxy_secret.set(None);
            self.error_msg.set(None);
        });
    }

    /// Loads the current site + matching site settings into the isolated Settings draft signals so
    /// editing NEVER mutates live state until Save is pressed (Cancel cleanly discards).
    /// Marks `settings_draft_loaded_site_id` ONLY when matching `/settings` data is present (Round-2 High #7).
    pub fn open_settings_draft(self) {
        let Some(site) = self.active_site_untracked() else {
            return;
        };
        let matching_st = self
            .site_settings
            .get_untracked()
            .filter(|x| x.site_id == site.id);
        let loaded_id = matching_st.as_ref().map(|_| site.id.clone());
        let draft = AnalyticsSettingsDraft {
            site_id: site.id.clone(),
            name: site.name.clone(),
            domains_csv: site.allowed_domains.join(", "),
            timezone: site.timezone.clone(),
            adclient: site.adclient.clone().unwrap_or_default(),
            raw_retain_days: matching_st
                .as_ref()
                .map_or_else(|| "90".to_string(), |x| x.raw_retain_days.to_string()),
            adguard_timeout_ms: matching_st
                .as_ref()
                .map_or_else(|| "350".to_string(), |x| x.adguard_timeout_ms.to_string()),
            consent_free: site.consent_free,
            honeypot_enabled: matching_st.as_ref().is_none_or(|x| x.honeypot_enabled),
            linked_channel_id: site.linked_channel_id,
            push_alerts_enabled: site.push_alerts_enabled,
            ai_provider: matching_st
                .as_ref()
                .map_or_else(|| "openai".to_string(), |x| x.ai_provider.clone()),
            ai_lang: matching_st.as_ref().map_or_else(
                || {
                    self.customized_ai_lang
                        .get_untracked()
                        .filter(|l| l == "en" || l == "zh")
                        .unwrap_or_else(|| "zh".to_string())
                },
                |x| x.ai_lang.clone(),
            ),
            ai_base_url: matching_st.as_ref().map_or_else(
                || "https://api.openai.com/v1".to_string(),
                |x| x.ai_base_url.clone(),
            ),
            ai_model: matching_st
                .as_ref()
                .map_or_else(|| "gpt-4o-mini".to_string(), |x| x.ai_model.clone()),
            ai_api_key: String::new(),
        };
        batch(|| {
            if matching_st.is_none() {
                self.site_settings.set(None);
            }
            self.settings_error.set(None);
            self.settings_draft_loaded_site_id.set(loaded_id);
            self.settings_name_in.set(draft.name.clone());
            self.settings_domains_in.set(draft.domains_csv.clone());
            self.settings_timezone_in.set(draft.timezone.clone());
            self.settings_adclient_in.set(draft.adclient.clone());
            self.settings_retain_days_in
                .set(draft.raw_retain_days.clone());
            self.settings_adguard_timeout_in
                .set(draft.adguard_timeout_ms.clone());
            self.settings_consent_free_in.set(draft.consent_free);
            self.settings_honeypot_in.set(draft.honeypot_enabled);
            self.settings_linked_channel_id_in
                .set(draft.linked_channel_id);
            self.settings_push_alerts_in.set(draft.push_alerts_enabled);
            self.settings_ai_provider_in.set(draft.ai_provider.clone());
            self.settings_ai_lang_in.set(draft.ai_lang.clone());
            self.settings_ai_base_in.set(draft.ai_base_url.clone());
            self.settings_ai_model_in.set(draft.ai_model.clone());
            self.settings_ai_key_in.set(String::new());
            self.settings_clear_ai_key_in.set(false);
            self.settings_draft.set(draft);
            self.more_menu_open.set(false);
            self.site_menu_open.set(false);
            self.realtime_popover_open.set(false);
            self.modal.set(AnalyticsModal::Settings);
        });
    }

    /// Applies freshly fetched `/settings` into the open Settings draft for `site_id` ONLY if the
    /// open Settings draft belongs to `site.id` and has not yet been hydrated from the server
    /// (never overwrites active user edits or cross-site drafts — Round-2 High #7 & Round-3 High #3).
    pub fn hydrate_settings_draft_from_loaded(
        self,
        site: &AnalyticsSiteDto,
        st: &AnalyticsSiteSettingsDto,
    ) {
        if st.site_id != site.id {
            return;
        }
        let already_loaded = self
            .settings_draft_loaded_site_id
            .get_untracked()
            .as_deref()
            == Some(site.id.as_str());
        let draft_matches_site = self.settings_draft.with_untracked(|d| d.site_id == site.id);
        batch(|| {
            // Invalidate any concurrent in-flight `load_site_settings_for_modal` error response
            // so it cannot clobber already-loaded settings in the open modal.
            self.settings_seq.update(|n| *n = n.wrapping_add(1));
            self.settings_error.set(None);
            self.site_settings.set(Some(st.clone()));
            self.customized_ai_lang.set(Some(st.ai_lang.clone()));
            if self.modal.get_untracked() == AnalyticsModal::Settings
                && draft_matches_site
                && !already_loaded
            {
                let draft = AnalyticsSettingsDraft {
                    site_id: site.id.clone(),
                    name: site.name.clone(),
                    domains_csv: site.allowed_domains.join(", "),
                    timezone: site.timezone.clone(),
                    adclient: site.adclient.clone().unwrap_or_default(),
                    raw_retain_days: st.raw_retain_days.to_string(),
                    adguard_timeout_ms: st.adguard_timeout_ms.to_string(),
                    consent_free: site.consent_free,
                    honeypot_enabled: st.honeypot_enabled,
                    linked_channel_id: site.linked_channel_id,
                    push_alerts_enabled: site.push_alerts_enabled,
                    ai_provider: st.ai_provider.clone(),
                    ai_lang: st.ai_lang.clone(),
                    ai_base_url: st.ai_base_url.clone(),
                    ai_model: st.ai_model.clone(),
                    ai_api_key: String::new(),
                };
                self.settings_retain_days_in
                    .set(draft.raw_retain_days.clone());
                self.settings_adguard_timeout_in
                    .set(draft.adguard_timeout_ms.clone());
                self.settings_honeypot_in.set(draft.honeypot_enabled);
                self.settings_ai_provider_in.set(draft.ai_provider.clone());
                self.settings_ai_lang_in.set(draft.ai_lang.clone());
                self.settings_ai_base_in.set(draft.ai_base_url.clone());
                self.settings_ai_model_in.set(draft.ai_model.clone());
                self.settings_clear_ai_key_in.set(false);
                self.settings_draft.set(draft);
                self.settings_draft_loaded_site_id
                    .set(Some(site.id.clone()));
            }
        });
    }

    pub fn cancel_settings_draft(self) {
        self.close_modal();
    }

    /// Closes open modals/popovers, clears hydration/loading/busy flags, invalidates in-flight
    /// requests via sequence bumps, and scrubs one-time plaintext secrets (`oca_live_*`,
    /// `proxy_secret`, AI API key drafts, `public_share_url`, `proxy_token_preview`)
    /// when the user is downgraded to an external Guest (idempotent; converges without loops).
    pub fn clear_for_guest_downgrade(self) {
        let cur_seqs = self.seq_snapshot_untracked();
        let has_unscrubbed_seqs = cur_seqs != self.guest_scrubbed_seqs.get_untracked();
        let has_site_secrets = self.sites.with_untracked(|list| {
            list.iter()
                .any(|s| s.public_share_url.is_some() || s.proxy_token_preview.is_some())
        });
        let needs_clear = self.modal.get_untracked() != AnalyticsModal::None
            || self.more_menu_open.get_untracked()
            || self.site_menu_open.get_untracked()
            || self.realtime_popover_open.get_untracked()
            || self.last_created_token.get_untracked().is_some()
            || self.last_created_proxy_secret.get_untracked().is_some()
            || !self.settings_ai_key_in.get_untracked().is_empty()
            || self
                .settings_draft
                .with_untracked(|d| !d.ai_api_key.is_empty())
            || self.settings_draft_loaded_site_id.get_untracked().is_some()
            || self.settings_error.get_untracked().is_some()
            || self.visitor_detail.get_untracked().is_some()
            || self.hydrating_workspace_id.get_untracked().is_some()
            || self.loading.get_untracked()
            || self.ai_generating.get_untracked()
            || self.proxy_secret_busy.get_untracked()
            || self.public_share_busy.get_untracked()
            || self.create_site_busy.get_untracked()
            || self.create_token_busy.get_untracked()
            || self.share_card_busy.get_untracked()
            || self.save_settings_busy.get_untracked()
            || self.adguard_busy.get_untracked()
            || self.delete_site_busy.get_untracked()
            || self.blocklist_busy.get_untracked()
            || self.remove_blocklist_busy.get_untracked()
            || self.revoke_token_busy.get_untracked()
            || self.funnel_busy.get_untracked()
            || has_site_secrets
            || has_unscrubbed_seqs;
        if !needs_clear {
            return;
        }
        batch(|| {
            if self.modal.get_untracked() != AnalyticsModal::None {
                self.modal.set(AnalyticsModal::None);
            }
            if self.more_menu_open.get_untracked() {
                self.more_menu_open.set(false);
            }
            if self.site_menu_open.get_untracked() {
                self.site_menu_open.set(false);
            }
            if self.realtime_popover_open.get_untracked() {
                self.realtime_popover_open.set(false);
            }
            if self.last_created_token.get_untracked().is_some() {
                self.last_created_token.set(None);
            }
            if self.last_created_proxy_secret.get_untracked().is_some() {
                self.last_created_proxy_secret.set(None);
            }
            if !self.settings_ai_key_in.get_untracked().is_empty() {
                self.settings_ai_key_in.set(String::new());
            }
            if self
                .settings_draft
                .with_untracked(|d| !d.ai_api_key.is_empty())
            {
                self.settings_draft.update(|d| d.ai_api_key.clear());
            }
            if self.settings_draft_loaded_site_id.get_untracked().is_some() {
                self.settings_draft_loaded_site_id.set(None);
            }
            if self.settings_error.get_untracked().is_some() {
                self.settings_error.set(None);
            }
            if self.visitor_detail.get_untracked().is_some() {
                self.visitor_detail.set(None);
            }
            if self.hydrating_workspace_id.get_untracked().is_some() {
                self.hydrating_workspace_id.set(None);
            }
            if self.loading.get_untracked() {
                self.loading.set(false);
            }
            if self.ai_generating.get_untracked() {
                self.ai_generating.set(false);
            }
            if self.proxy_secret_busy.get_untracked() {
                self.proxy_secret_busy.set(false);
            }
            if self.public_share_busy.get_untracked() {
                self.public_share_busy.set(false);
            }
            if self.create_site_busy.get_untracked() {
                self.create_site_busy.set(false);
            }
            if self.create_token_busy.get_untracked() {
                self.create_token_busy.set(false);
            }
            if self.share_card_busy.get_untracked() {
                self.share_card_busy.set(false);
            }
            if self.save_settings_busy.get_untracked() {
                self.save_settings_busy.set(false);
            }
            if self.adguard_busy.get_untracked() {
                self.adguard_busy.set(false);
            }
            if self.delete_site_busy.get_untracked() {
                self.delete_site_busy.set(false);
            }
            if self.blocklist_busy.get_untracked() {
                self.blocklist_busy.set(false);
            }
            if self.remove_blocklist_busy.get_untracked() {
                self.remove_blocklist_busy.set(false);
            }
            if self.revoke_token_busy.get_untracked() {
                self.revoke_token_busy.set(false);
            }
            if self.funnel_busy.get_untracked() {
                self.funnel_busy.set(false);
            }
            if self.settings_clear_ai_key_in.get_untracked() {
                self.settings_clear_ai_key_in.set(false);
            }
            if has_site_secrets {
                self.sites.update(|list| {
                    for s in list.iter_mut() {
                        s.public_share_url = None;
                        s.proxy_token_preview = None;
                    }
                });
            }
            self.hydrate_seq.update(|n| *n = n.wrapping_add(1));
            self.section_seq.update(|n| *n = n.wrapping_add(1));
            self.visitor_seq.update(|n| *n = n.wrapping_add(1));
            self.settings_seq.update(|n| *n = n.wrapping_add(1));
            self.ai_seq.update(|n| *n = n.wrapping_add(1));
            self.tokens_seq.update(|n| *n = n.wrapping_add(1));
            self.revoke_token_seq.update(|n| *n = n.wrapping_add(1));
            self.proxy_secret_seq.update(|n| *n = n.wrapping_add(1));
            self.public_share_seq.update(|n| *n = n.wrapping_add(1));
            self.create_site_seq.update(|n| *n = n.wrapping_add(1));
            self.create_token_seq.update(|n| *n = n.wrapping_add(1));
            self.share_card_seq.update(|n| *n = n.wrapping_add(1));
            self.sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.source_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.geo_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.device_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.funnels_seq.update(|n| *n = n.wrapping_add(1));
            self.save_settings_seq.update(|n| *n = n.wrapping_add(1));
            self.adguard_seq.update(|n| *n = n.wrapping_add(1));
            self.delete_site_seq.update(|n| *n = n.wrapping_add(1));
            self.blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.remove_blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.guest_scrubbed_seqs.set(self.seq_snapshot_untracked());
        });
    }

    /// Unconditionally closes any open Pulse modal (including nested confirmation dialogs) and
    /// scrubs all ephemeral secrets, settings draft state, and pending visitor detail fetches.
    ///
    /// Use `close_modal()` for route transitions and full modal teardown; keep
    /// `dismiss_active_modal()` for single-step Cancel / Escape navigation inside dialogs.
    pub fn close_modal(self) {
        batch(|| {
            self.modal.set(AnalyticsModal::None);
            self.last_created_proxy_secret.set(None);
            self.last_created_token.set(None);
            self.settings_ai_key_in.set(String::new());
            self.settings_clear_ai_key_in.set(false);
            self.settings_draft.update(|d| d.ai_api_key.clear());
            self.settings_draft_loaded_site_id.set(None);
            self.settings_error.set(None);
            self.visitor_detail.set(None);
            self.visitor_seq.update(|n| *n = n.wrapping_add(1));
        });
    }

    /// Unified single-step modal dismissal (used by Cancel buttons and Escape key — Round-2 Low #21):
    /// steps back to the parent modal for the 4 nested confirmation dialogs and delegates all other
    /// modals to [`Self::close_modal`] so ephemeral secrets and pending fetches are always scrubbed.
    pub fn dismiss_active_modal(self) -> bool {
        let cur = self.modal.get_untracked();
        if cur == AnalyticsModal::None {
            return false;
        }
        match cur {
            AnalyticsModal::ConfirmRotateProxySecret => {
                self.modal.set(AnalyticsModal::Embed);
            }
            AnalyticsModal::ConfirmRevokeToken(_) => {
                self.modal.set(AnalyticsModal::ApiTokens);
            }
            AnalyticsModal::ConfirmRotatePublicShare
            | AnalyticsModal::ConfirmDisablePublicShare => {
                self.modal.set(AnalyticsModal::PublicShare);
            }
            _ => {
                self.close_modal();
            }
        }
        true
    }

    /// Resets ALL workspace-scoped analytics data, secrets, form drafts, and server-origin metadata
    /// when switching workspaces, revoking a workspace, or signing out (High #27).
    pub fn reset(self) {
        batch(|| {
            self.hydrate_seq.update(|n| *n = n.wrapping_add(1));
            self.section_seq.update(|n| *n = n.wrapping_add(1));
            self.visitor_seq.update(|n| *n = n.wrapping_add(1));
            self.settings_seq.update(|n| *n = n.wrapping_add(1));
            self.ai_seq.update(|n| *n = n.wrapping_add(1));
            self.tokens_seq.update(|n| *n = n.wrapping_add(1));
            self.revoke_token_seq.update(|n| *n = n.wrapping_add(1));
            self.proxy_secret_seq.update(|n| *n = n.wrapping_add(1));
            self.public_share_seq.update(|n| *n = n.wrapping_add(1));
            self.create_site_seq.update(|n| *n = n.wrapping_add(1));
            self.create_token_seq.update(|n| *n = n.wrapping_add(1));
            self.share_card_seq.update(|n| *n = n.wrapping_add(1));
            self.sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.source_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.geo_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.device_sub_dim_seq.update(|n| *n = n.wrapping_add(1));
            self.funnels_seq.update(|n| *n = n.wrapping_add(1));
            self.save_settings_seq.update(|n| *n = n.wrapping_add(1));
            self.adguard_seq.update(|n| *n = n.wrapping_add(1));
            self.delete_site_seq.update(|n| *n = n.wrapping_add(1));
            self.blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.remove_blocklist_seq.update(|n| *n = n.wrapping_add(1));
            self.guest_scrubbed_seqs.set(self.seq_snapshot_untracked());
            self.proxy_secret_busy.set(false);
            self.public_share_busy.set(false);
            self.create_site_busy.set(false);
            self.create_token_busy.set(false);
            self.share_card_busy.set(false);
            self.save_settings_busy.set(false);
            self.adguard_busy.set(false);
            self.delete_site_busy.set(false);
            self.blocklist_busy.set(false);
            self.remove_blocklist_busy.set(false);
            self.revoke_token_busy.set(false);
            self.funnel_busy.set(false);
            self.settings_error.set(None);
            self.settings_draft_loaded_site_id.set(None);
            self.customized_ai_lang.set(None);
            self.sites.set(Vec::new());
            self.active_site_id.set(None);
            self.chart_hover_idx.set(None);
            self.cross_filters.set(Vec::new());
            self.overview.set(None);
            self.pages_breakdown.set(None);
            self.sources_breakdown.set(None);
            self.countries_breakdown.set(None);
            self.devices_breakdown.set(None);
            self.quality.set(None);
            self.adguard.set(None);
            self.vitals.set(None);
            self.visitors.set(None);
            self.visitor_detail.set(None);
            self.blocklist.set(Vec::new());
            self.funnels.set(Vec::new());
            self.active_funnel_id.set(None);
            self.funnel_eval.set(None);
            self.ranking.set(None);
            self.ai_reports.set(Vec::new());
            self.self_check.set(None);
            self.api_tokens.set(Vec::new());
            self.site_settings.set(None);
            self.deploy_topology
                .set("single_port_subrouter".to_string());
            self.ingest_endpoint_base
                .set("https://app.oarchat.com/_pulse".to_string());
            self.public_host.set(None);
            self.geoip_attribution.set(None);
            self.loading.set(false);
            self.ai_generating.set(false);
            self.error_msg.set(None);
            self.modal.set(AnalyticsModal::None);
            self.more_menu_open.set(false);
            self.site_menu_open.set(false);
            self.realtime_popover_open.set(false);
            self.last_created_token.set(None);
            self.last_created_proxy_secret.set(None);
            self.create_name.set(String::new());
            self.create_domains.set(String::new());
            self.create_consent_free.set(false);
            self.create_linked_channel_id.set(None);
            self.create_push_alerts.set(true);
            self.funnel_name_in.set(String::new());
            self.funnel_steps_in.set(String::new());
            self.embed_spa_enabled.set(false);
            self.settings_draft.set(AnalyticsSettingsDraft::default());
            self.settings_name_in.set(String::new());
            self.settings_domains_in.set(String::new());
            self.settings_timezone_in.set("UTC".to_string());
            self.settings_adclient_in.set(String::new());
            self.settings_retain_days_in.set("90".to_string());
            self.settings_adguard_timeout_in.set("350".to_string());
            self.settings_consent_free_in.set(false);
            self.settings_honeypot_in.set(true);
            self.settings_linked_channel_id_in.set(None);
            self.settings_push_alerts_in.set(true);
            self.settings_ai_provider_in.set("openai".to_string());
            self.settings_ai_lang_in.set("zh".to_string());
            self.settings_ai_base_in
                .set("https://api.openai.com/v1".to_string());
            self.settings_ai_model_in.set("gpt-4o-mini".to_string());
            self.settings_ai_key_in.set(String::new());
            self.settings_clear_ai_key_in.set(false);
            self.share_channel_id.set(None);
            self.share_note.set(String::new());
            self.share_card_kind.set("snapshot".to_string());
            self.share_visitor_id.set(None);
            self.token_name_in.set(String::new());
            self.blocklist_ttl_in.set("24".to_string());
            self.hydrated_workspace_id.set(None);
            self.hydrating_workspace_id.set(None);
            self.hydrated_at_ms.set(0);
        });
    }

    /// Toggles a normalized cross-filter (`source`, `page`, `country`, `device`).
    pub fn toggle_filter(self, dim: &str, value: &str) {
        let norm_dim = match dim {
            "sources" => "source",
            "pages" => "page",
            "countries" => "country",
            "devices" => "device",
            other => other,
        }
        .to_string();
        let val = value.to_string();
        self.cross_filters.update(|list| {
            if let Some(pos) = list.iter().position(|(d, v)| *d == norm_dim && *v == val) {
                list.remove(pos);
            } else {
                list.retain(|(d, _)| *d != norm_dim);
                list.push((norm_dim, val));
            }
        });
    }

    /// Populates deterministic, mathematically consistent demo fixture data when running
    /// in offline fixture/visual-check mode (`!store.live_mode`).
    pub fn seed_demo_data(self, workspace_id: Uuid) {
        let now = Utc::now();
        let sites = vec![
            AnalyticsSiteDto {
                id: "oarchat-web".to_string(),
                workspace_id,
                name: "oarchat.com".to_string(),
                allowed_domains: vec!["oarchat.com".to_string(), "www.oarchat.com".to_string()],
                timezone: "UTC".to_string(),
                engaged_threshold_sec: 15,
                adguard_mode: "balanced".to_string(),
                adclient: Some("ca-pub-0000000000000000".to_string()),
                shadow_until: Some(now + Duration::days(5)),
                shadow_days_remaining: 5,
                consent_free: false,
                linked_channel_id: None,
                push_alerts_enabled: true,
                public_share_enabled: false,
                public_share_url: None,
                public_host_configured: false,
                has_proxy_secret: true,
                proxy_token_preview: Some("prx_9a8f12••••••••".to_string()),
                has_data: true,
                online_now: 42,
                pv_today: 14_680,
                clean_ratio_today: 12_200.0 / 14_680.0,
                alert_count: 1,
                created_at: now - Duration::days(30),
                updated_at: now,
            },
            AnalyticsSiteDto {
                id: "oarchat-docs".to_string(),
                workspace_id,
                name: "docs.oarchat.com".to_string(),
                allowed_domains: vec!["docs.oarchat.com".to_string()],
                timezone: "UTC".to_string(),
                engaged_threshold_sec: 15,
                adguard_mode: "off".to_string(),
                adclient: None,
                shadow_until: None,
                shadow_days_remaining: 0,
                consent_free: true,
                linked_channel_id: None,
                push_alerts_enabled: false,
                public_share_enabled: false,
                public_share_url: None,
                public_host_configured: false,
                has_proxy_secret: true,
                proxy_token_preview: Some("prx_4c7e21••••••••".to_string()),
                has_data: true,
                online_now: 18,
                pv_today: 6_400,
                clean_ratio_today: 6_110.0 / 6_400.0,
                alert_count: 0,
                created_at: now - Duration::days(20),
                updated_at: now,
            },
            AnalyticsSiteDto {
                id: "oarchat-app".to_string(),
                workspace_id,
                name: "app.oarchat.com".to_string(),
                allowed_domains: vec!["app.oarchat.com".to_string()],
                timezone: "UTC".to_string(),
                engaged_threshold_sec: 15,
                adguard_mode: "loose".to_string(),
                adclient: None,
                shadow_until: None,
                shadow_days_remaining: 0,
                consent_free: false,
                linked_channel_id: None,
                push_alerts_enabled: true,
                public_share_enabled: false,
                public_share_url: None,
                public_host_configured: false,
                has_proxy_secret: true,
                proxy_token_preview: Some("prx_7d20b5••••••••".to_string()),
                has_data: true,
                online_now: 94,
                pv_today: 24_900,
                clean_ratio_today: 24_750.0 / 24_900.0,
                alert_count: 0,
                created_at: now - Duration::days(60),
                updated_at: now,
            },
        ];
        let cur_id = self.active_site_id.get_untracked();
        let next_id = cur_id
            .filter(|id| sites.iter().any(|s| s.id == *id))
            .or_else(|| sites.first().map(|s| s.id.clone()));
        batch(|| {
            self.sites.set(sites);
            self.active_site_id.set(next_id);
            self.hydrated_workspace_id.set(Some(workspace_id));
            self.hydrating_workspace_id.set(None);
            self.hydrated_at_ms.set(now.timestamp_millis());
            self.refresh_demo_for_active_site();
        });
    }

    /// Recomputes mathematically exact fixture datasets for the currently selected site & period.
    pub fn refresh_demo_for_active_site(self) {
        let Some(site) = self.active_site_untracked() else {
            return;
        };
        let period = self.period.get_untracked();
        let mult: i64 = match period.as_str() {
            "today" | "24h" => 1,
            "30d" => 26,
            "90d" => 72,
            _ => 6,
        };
        let (base_clean, base_suspect, base_bot, base_crawler, base_uv, base_dc) =
            match site.id.as_str() {
                "oarchat-docs" => (6_110, 90, 60, 140, 2_280, 75),
                "oarchat-app" => (24_750, 80, 40, 30, 6_420, 48),
                _ => (12_200, 980, 920, 580, 4_120, 1_380),
            };
        let clean_pv = base_clean * mult;
        let suspect_pv = base_suspect * mult;
        let bot_pv = base_bot * mult;
        let crawler_pv = base_crawler * mult;
        let pv = clean_pv + suspect_pv + bot_pv + crawler_pv;
        let uv = base_uv * mult;
        let sessions = ((uv as f64) * 1.24).round() as i64;
        let clean_depth = if uv > 0 {
            (clean_pv as f64) / (uv as f64)
        } else {
            0.0
        };
        let prev_uv = ((uv as f64) * 0.91).round() as i64;
        let prev_sessions = ((sessions as f64) * 0.89).round() as i64;
        let prev_clean_pv = ((clean_pv as f64) * 0.88).round() as i64;
        let prev_suspect_pv = ((suspect_pv as f64) * 0.95).round() as i64;
        let prev_bot_pv = ((bot_pv as f64) * 0.95).round() as i64;
        let prev_crawler_pv = ((crawler_pv as f64) * 0.92).round() as i64;
        let prev_pv = prev_clean_pv + prev_suspect_pv + prev_bot_pv + prev_crawler_pv;
        let suspect_uv = ((suspect_pv as f64) * 0.45).round() as i64;
        let bot_uv = ((bot_pv as f64) * 0.35).round() as i64;
        let crawler_uv = ((crawler_pv as f64) * 0.50).round() as i64;
        let now = Utc::now();
        let buckets = 7usize;
        let mut series = Vec::with_capacity(buckets);
        let weights = [0.12, 0.14, 0.13, 0.16, 0.17, 0.15, 0.13];
        let prev_weights = [0.13, 0.14, 0.15, 0.14, 0.15, 0.15, 0.14];
        for (i, (&w, &pw)) in weights.iter().zip(prev_weights.iter()).enumerate() {
            let b_ts = now - Duration::days((buckets - 1 - i) as i64);
            let b_clean = ((clean_pv as f64) * w).round() as i64;
            let b_risk = (((suspect_pv + bot_pv) as f64) * w).round() as i64;
            let b_crawl = ((crawler_pv as f64) * w).round() as i64;
            let b_uv = ((uv as f64) * w * 1.15).round() as i64;
            let pb_clean = ((prev_clean_pv as f64) * pw).round() as i64;
            let pb_suspect = ((prev_suspect_pv as f64) * pw).round() as i64;
            let pb_bot = ((prev_bot_pv as f64) * pw).round() as i64;
            let pb_risk = pb_suspect + pb_bot;
            let pb_crawl = ((prev_crawler_pv as f64) * pw).round() as i64;
            let pb_pv = pb_clean + pb_risk + pb_crawl;
            let pb_uv = ((prev_uv as f64) * pw * 1.15).round() as i64;
            series.push(AnalyticsSeriesPointDto {
                label: b_ts.format("%m-%d").to_string(),
                bucket_start: b_ts,
                pv: b_clean + b_risk + b_crawl,
                clean_pv: b_clean,
                uv: b_uv,
                sessions: ((b_uv as f64) * 1.2).round() as i64,
                risk_pv: b_risk,
                partial: i == buckets - 1,
                prev_pv: pb_pv,
                prev_clean_pv: pb_clean,
                prev_uv: pb_uv,
                prev_sessions: ((pb_uv as f64) * 1.2).round() as i64,
                prev_risk_pv: pb_risk,
            });
        }

        let overview = AnalyticsOverviewResponse {
            site_id: site.id.clone(),
            period: period.clone(),
            sampled: false,
            sample_rate_pct: None,
            uv,
            suspect_uv,
            bot_uv,
            crawler_uv,
            sessions,
            pv,
            clean_pv,
            suspect_pv,
            bot_pv,
            crawler_pv,
            clean_pages_per_visitor: clean_depth,
            clean_ratio: (clean_pv as f64) / (pv.max(1) as f64),
            risk_ratio: ((suspect_pv + bot_pv) as f64) / (pv.max(1) as f64),
            bounce_engaged_ratio: 0.342,
            bounce_single_page_ratio: 0.418,
            avg_engaged_ms: 84_000,
            avg_visit_ms: 92_000,
            dc_count: base_dc * mult,
            zero_interaction_count: (base_bot * mult * 8) / 10,
            fake_search_count: (base_bot * mult) / 5,
            search_pv: (clean_pv * 36) / 100,
            conversions: (uv * 4) / 100,
            revenue_cents: (uv * 4 / 100) * 1900,
            online_now: site.online_now,
            rt_pv_30m: site.online_now * 4,
            rt_spark: vec![4, 6, 5, 8, 9, 7, 11, 10, 8, 12],
            series,
            prev: Some(AnalyticsOverviewPrevDto {
                uv: prev_uv,
                sessions: prev_sessions,
                pv: prev_pv,
                clean_pv: prev_clean_pv,
                clean_ratio: (prev_clean_pv as f64) / (prev_pv.max(1) as f64),
                bounce_engaged_ratio: 0.371,
                avg_engaged_ms: 76_000,
            }),
            geoip_attribution: None,
        };

        let pages = AnalyticsBreakdownResponse {
            site_id: site.id.clone(),
            dimension: "page".to_string(),
            disabled_by_consent_free: false,
            sampled: false,
            rows: vec![
                AnalyticsBreakdownRowDto {
                    key: "/".to_string(),
                    sessions: sessions * 42 / 100,
                    pv: pv * 38 / 100,
                    clean_pv: clean_pv * 40 / 100,
                    uv: uv * 48 / 100,
                    bounces: 0,
                },
                AnalyticsBreakdownRowDto {
                    key: "/pricing".to_string(),
                    sessions: sessions * 22 / 100,
                    pv: pv * 21 / 100,
                    clean_pv: clean_pv * 22 / 100,
                    uv: uv * 24 / 100,
                    bounces: 0,
                },
                AnalyticsBreakdownRowDto {
                    key: "/docs/quickstart".to_string(),
                    sessions: sessions * 18 / 100,
                    pv: pv * 19 / 100,
                    clean_pv: clean_pv * 20 / 100,
                    uv: uv * 19 / 100,
                    bounces: 0,
                },
                AnalyticsBreakdownRowDto {
                    key: "/download".to_string(),
                    sessions: sessions * 12 / 100,
                    pv: pv * 12 / 100,
                    clean_pv: clean_pv * 12 / 100,
                    uv: uv * 13 / 100,
                    bounces: 0,
                },
            ],
        };

        let source_dim = self.source_sub_dim.get_untracked();
        let sources = AnalyticsBreakdownResponse {
            site_id: site.id.clone(),
            dimension: source_dim.api_dim().to_string(),
            disabled_by_consent_free: false,
            sampled: false,
            rows: match source_dim {
                AnalyticsSourceSubDim::Source => vec![
                    AnalyticsBreakdownRowDto {
                        key: "google.com".to_string(),
                        sessions: sessions * 34 / 100,
                        pv: pv * 33 / 100,
                        clean_pv: clean_pv * 35 / 100,
                        uv: uv * 36 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Direct".to_string(),
                        sessions: sessions * 28 / 100,
                        pv: pv * 29 / 100,
                        clean_pv: clean_pv * 27 / 100,
                        uv: uv * 28 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "github.com".to_string(),
                        sessions: sessions * 18 / 100,
                        pv: pv * 18 / 100,
                        clean_pv: clean_pv * 19 / 100,
                        uv: uv * 19 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "chatgpt.com".to_string(),
                        sessions: sessions * 12 / 100,
                        pv: pv * 12 / 100,
                        clean_pv: clean_pv * 13 / 100,
                        uv: uv * 13 / 100,
                        bounces: 0,
                    },
                ],
                AnalyticsSourceSubDim::Channel => vec![
                    AnalyticsBreakdownRowDto {
                        key: "Organic Search".to_string(),
                        sessions: sessions * 38 / 100,
                        pv: pv * 38 / 100,
                        clean_pv: clean_pv * 39 / 100,
                        uv: uv * 39 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Direct".to_string(),
                        sessions: sessions * 28 / 100,
                        pv: pv * 29 / 100,
                        clean_pv: clean_pv * 27 / 100,
                        uv: uv * 28 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Referral".to_string(),
                        sessions: sessions * 20 / 100,
                        pv: pv * 20 / 100,
                        clean_pv: clean_pv * 21 / 100,
                        uv: uv * 20 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "AI Search".to_string(),
                        sessions: sessions * 14 / 100,
                        pv: pv * 13 / 100,
                        clean_pv: clean_pv * 13 / 100,
                        uv: uv * 13 / 100,
                        bounces: 0,
                    },
                ],
                AnalyticsSourceSubDim::Utm => vec![
                    AnalyticsBreakdownRowDto {
                        key: "launch_v108".to_string(),
                        sessions: sessions * 24 / 100,
                        pv: pv * 24 / 100,
                        clean_pv: clean_pv * 25 / 100,
                        uv: uv * 24 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "github_readme".to_string(),
                        sessions: sessions * 15 / 100,
                        pv: pv * 15 / 100,
                        clean_pv: clean_pv * 16 / 100,
                        uv: uv * 16 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "(none)".to_string(),
                        sessions: sessions * 61 / 100,
                        pv: pv * 61 / 100,
                        clean_pv: clean_pv * 59 / 100,
                        uv: uv * 60 / 100,
                        bounces: 0,
                    },
                ],
            },
        };

        let geo_dim = self.geo_sub_dim.get_untracked();
        let countries = AnalyticsBreakdownResponse {
            site_id: site.id.clone(),
            dimension: geo_dim.api_dim().to_string(),
            disabled_by_consent_free: false,
            sampled: false,
            rows: match geo_dim {
                AnalyticsGeoSubDim::Country => vec![
                    AnalyticsBreakdownRowDto {
                        key: "US".to_string(),
                        sessions: sessions * 36 / 100,
                        pv: pv * 36 / 100,
                        clean_pv: clean_pv * 38 / 100,
                        uv: uv * 37 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "CN".to_string(),
                        sessions: sessions * 24 / 100,
                        pv: pv * 24 / 100,
                        clean_pv: clean_pv * 25 / 100,
                        uv: uv * 25 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "DE".to_string(),
                        sessions: sessions * 14 / 100,
                        pv: pv * 14 / 100,
                        clean_pv: clean_pv * 15 / 100,
                        uv: uv * 15 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "JP".to_string(),
                        sessions: sessions * 11 / 100,
                        pv: pv * 11 / 100,
                        clean_pv: clean_pv * 11 / 100,
                        uv: uv * 11 / 100,
                        bounces: 0,
                    },
                ],
                AnalyticsGeoSubDim::City => vec![
                    AnalyticsBreakdownRowDto {
                        key: "San Francisco".to_string(),
                        sessions: sessions * 18 / 100,
                        pv: pv * 18 / 100,
                        clean_pv: clean_pv * 19 / 100,
                        uv: uv * 18 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Shanghai".to_string(),
                        sessions: sessions * 15 / 100,
                        pv: pv * 15 / 100,
                        clean_pv: clean_pv * 16 / 100,
                        uv: uv * 16 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Singapore".to_string(),
                        sessions: sessions * 12 / 100,
                        pv: pv * 12 / 100,
                        clean_pv: clean_pv * 12 / 100,
                        uv: uv * 12 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Tokyo".to_string(),
                        sessions: sessions * 11 / 100,
                        pv: pv * 11 / 100,
                        clean_pv: clean_pv * 11 / 100,
                        uv: uv * 11 / 100,
                        bounces: 0,
                    },
                ],
            },
        };

        let dev_dim = self.device_sub_dim.get_untracked();
        let devices = AnalyticsBreakdownResponse {
            site_id: site.id.clone(),
            dimension: dev_dim.api_dim().to_string(),
            disabled_by_consent_free: false,
            sampled: false,
            rows: match dev_dim {
                AnalyticsDeviceSubDim::Device => vec![
                    AnalyticsBreakdownRowDto {
                        key: "Desktop".to_string(),
                        sessions: sessions * 66 / 100,
                        pv: pv * 65 / 100,
                        clean_pv: clean_pv * 68 / 100,
                        uv: uv * 67 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Mobile".to_string(),
                        sessions: sessions * 29 / 100,
                        pv: pv * 30 / 100,
                        clean_pv: clean_pv * 28 / 100,
                        uv: uv * 28 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Tablet".to_string(),
                        sessions: sessions * 5 / 100,
                        pv: pv * 5 / 100,
                        clean_pv: clean_pv * 4 / 100,
                        uv: uv * 5 / 100,
                        bounces: 0,
                    },
                ],
                AnalyticsDeviceSubDim::Browser => vec![
                    AnalyticsBreakdownRowDto {
                        key: "Chrome".to_string(),
                        sessions: sessions * 54 / 100,
                        pv: pv * 54 / 100,
                        clean_pv: clean_pv * 55 / 100,
                        uv: uv * 54 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Safari".to_string(),
                        sessions: sessions * 28 / 100,
                        pv: pv * 28 / 100,
                        clean_pv: clean_pv * 28 / 100,
                        uv: uv * 28 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Firefox".to_string(),
                        sessions: sessions * 12 / 100,
                        pv: pv * 12 / 100,
                        clean_pv: clean_pv * 11 / 100,
                        uv: uv * 12 / 100,
                        bounces: 0,
                    },
                ],
                AnalyticsDeviceSubDim::Os => vec![
                    AnalyticsBreakdownRowDto {
                        key: "macOS".to_string(),
                        sessions: sessions * 48 / 100,
                        pv: pv * 48 / 100,
                        clean_pv: clean_pv * 49 / 100,
                        uv: uv * 48 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "Windows".to_string(),
                        sessions: sessions * 22 / 100,
                        pv: pv * 22 / 100,
                        clean_pv: clean_pv * 22 / 100,
                        uv: uv * 22 / 100,
                        bounces: 0,
                    },
                    AnalyticsBreakdownRowDto {
                        key: "iOS".to_string(),
                        sessions: sessions * 18 / 100,
                        pv: pv * 18 / 100,
                        clean_pv: clean_pv * 17 / 100,
                        uv: uv * 18 / 100,
                        bounces: 0,
                    },
                ],
            },
        };

        let quality = AnalyticsQualityResponse {
            site_id: site.id.clone(),
            period: period.clone(),
            pv,
            clean_pv,
            suspect_pv,
            bot_pv,
            crawler_pv,
            dc_count: base_dc * mult,
            zero_interaction_count: (base_bot * mult * 8) / 10,
            fake_search_count: (base_bot * mult) / 5,
            invalid_alert_pct: 15.0,
            dc_alert_pct: 12.0,
            fake_search_alert_pct: 2.0,
            signals: vec![
                AnalyticsSignalCountDto {
                    key: "DATACENTER_ASN".to_string(),
                    name: "Datacenter / Hosting ASN".to_string(),
                    stage: "layer1".to_string(),
                    count: base_dc * mult,
                    skipped_behind_proxy: false,
                },
                AnalyticsSignalCountDto {
                    key: "WEBDRIVER_TRUE".to_string(),
                    name: "navigator.webdriver=true".to_string(),
                    stage: "layer1".to_string(),
                    count: (base_bot * mult * 6) / 10,
                    skipped_behind_proxy: false,
                },
                AnalyticsSignalCountDto {
                    key: "HONEYPOT_TRIGGERED".to_string(),
                    name: "Hidden Honeypot Anchor Hit".to_string(),
                    stage: "layer1".to_string(),
                    count: (base_bot * mult * 3) / 10,
                    skipped_behind_proxy: false,
                },
                AnalyticsSignalCountDto {
                    key: "HTTP1_MODERN_BROWSER".to_string(),
                    name: "Modern Browser over HTTP/1.x".to_string(),
                    stage: "layer1".to_string(),
                    count: 0,
                    skipped_behind_proxy: true,
                },
            ],
            crawlers: vec![
                AnalyticsCrawlerBucketDto {
                    category: "Googlebot".to_string(),
                    pv: (crawler_pv * 48) / 100,
                    verified_by_ip: true,
                },
                AnalyticsCrawlerBucketDto {
                    category: "GPTBot".to_string(),
                    pv: (crawler_pv * 24) / 100,
                    verified_by_ip: true,
                },
                AnalyticsCrawlerBucketDto {
                    category: "ClaudeBot".to_string(),
                    pv: (crawler_pv * 16) / 100,
                    verified_by_ip: true,
                },
                AnalyticsCrawlerBucketDto {
                    category: "PerplexityBot".to_string(),
                    pv: (crawler_pv * 12) / 100,
                    verified_by_ip: true,
                },
            ],
            edge_html_requests: pv + crawler_pv * 2,
            edge_browser_pv: pv,
            edge_gap: crawler_pv * 2,
            edge_agents: vec![
                AnalyticsEdgeAgentDto {
                    user_agent: "Mozilla/5.0 (compatible; GPTBot/1.2)".to_string(),
                    requests: crawler_pv,
                },
                AnalyticsEdgeAgentDto {
                    user_agent: "Mozilla/5.0 (compatible; Googlebot/2.1)".to_string(),
                    requests: crawler_pv,
                },
            ],
        };

        let adguard = AnalyticsAdguardResponse {
            site_id: site.id.clone(),
            current_mode: site.adguard_mode.clone(),
            consent_free: site.consent_free,
            shadow_days_remaining: site.shadow_days_remaining,
            timeout_ms: 350,
            cls_placeholder_snippet: r#"<div style="min-height:250px;contain:layout style;"><ins class="adsbygoogle" style="display:block;min-height:250px"></ins></div>"#.to_string(),
            tiers: vec![
                AnalyticsAdguardTierEstimateDto {
                    tier: "loose".to_string(),
                    blocked_pv: bot_pv * 80 / 100,
                    blocked_ratio: (bot_pv as f64 * 0.80) / (pv.max(1) as f64),
                    estimated_false_positive_ratio: 0.002,
                },
                AnalyticsAdguardTierEstimateDto {
                    tier: "balanced".to_string(),
                    blocked_pv: bot_pv + suspect_pv * 45 / 100,
                    blocked_ratio: ((bot_pv + suspect_pv * 45 / 100) as f64) / (pv.max(1) as f64),
                    estimated_false_positive_ratio: 0.008,
                },
                AnalyticsAdguardTierEstimateDto {
                    tier: "strict".to_string(),
                    blocked_pv: bot_pv + suspect_pv,
                    blocked_ratio: ((bot_pv + suspect_pv) as f64) / (pv.max(1) as f64),
                    estimated_false_positive_ratio: 0.025,
                },
            ],
        };

        let vitals = AnalyticsVitalsResponse {
            site_id: site.id.clone(),
            period: period.clone(),
            metrics: vec![
                AnalyticsVitalMetricDto {
                    name: "LCP".to_string(),
                    p75: 1420.0,
                    unit: "ms".to_string(),
                    rating: "good".to_string(),
                    samples: clean_pv / 3,
                },
                AnalyticsVitalMetricDto {
                    name: "INP".to_string(),
                    p75: 68.0,
                    unit: "ms".to_string(),
                    rating: "good".to_string(),
                    samples: clean_pv / 4,
                },
                AnalyticsVitalMetricDto {
                    name: "CLS".to_string(),
                    p75: 0.03,
                    unit: "".to_string(),
                    rating: "good".to_string(),
                    samples: clean_pv / 3,
                },
                AnalyticsVitalMetricDto {
                    name: "FCP".to_string(),
                    p75: 890.0,
                    unit: "ms".to_string(),
                    rating: "good".to_string(),
                    samples: clean_pv / 3,
                },
                AnalyticsVitalMetricDto {
                    name: "TTFB".to_string(),
                    p75: 180.0,
                    unit: "ms".to_string(),
                    rating: "good".to_string(),
                    samples: clean_pv / 3,
                },
            ],
            slow_pages: vec![
                AnalyticsSlowPageDto {
                    path: "/pricing".to_string(),
                    samples: clean_pv / 8,
                    lcp_p75_ms: 1980.0,
                    rating: "good".to_string(),
                },
                AnalyticsSlowPageDto {
                    path: "/docs/quickstart".to_string(),
                    samples: clean_pv / 9,
                    lcp_p75_ms: 1620.0,
                    rating: "good".to_string(),
                },
            ],
        };

        let visitors = AnalyticsVisitorsResponse {
            site_id: site.id.clone(),
            visitors: vec![
                AnalyticsVisitorSummaryDto {
                    visitor_id: "v_9f2a8c10".to_string(),
                    verdict: "bot".to_string(),
                    bot_score: 92,
                    stage: "batch".to_string(),
                    events: 48,
                    sessions: 1,
                    last_seen: now - Duration::minutes(4),
                    country: "US".to_string(),
                    asn_label: "AS16509 Amazon AWS".to_string(),
                    user_agent_summary: "HeadlessChrome / Linux".to_string(),
                    subnet_kind: (!site.consent_free).then(|| "v4_24".to_string()),
                    ip_subnet_hash: (!site.consent_free).then(|| "sub_a4f901c2".to_string()),
                    fp_hash: (!site.consent_free).then(|| "fp_883920ab".to_string()),
                    flags: vec![
                        "DATACENTER_ASN".to_string(),
                        "WEBDRIVER_TRUE".to_string(),
                        "HONEYPOT_TRIGGERED".to_string(),
                    ],
                    blocklisted: false,
                    can_blocklist: !site.consent_free,
                },
                AnalyticsVisitorSummaryDto {
                    visitor_id: "v_3b17e209".to_string(),
                    verdict: "suspect".to_string(),
                    bot_score: 54,
                    stage: "realtime".to_string(),
                    events: 9,
                    sessions: 1,
                    last_seen: now - Duration::minutes(12),
                    country: "DE".to_string(),
                    asn_label: "AS24940 Hetzner Online".to_string(),
                    user_agent_summary: "Chrome / Linux".to_string(),
                    subnet_kind: (!site.consent_free).then(|| "v4_24".to_string()),
                    ip_subnet_hash: (!site.consent_free).then(|| "sub_7c1182ef".to_string()),
                    fp_hash: (!site.consent_free).then(|| "fp_1901cc44".to_string()),
                    flags: vec!["DATACENTER_ASN".to_string(), "ZERO_INTERACTION".to_string()],
                    blocklisted: false,
                    can_blocklist: !site.consent_free,
                },
                AnalyticsVisitorSummaryDto {
                    visitor_id: "v_clean_01".to_string(),
                    verdict: "clean".to_string(),
                    bot_score: 4,
                    stage: "realtime".to_string(),
                    events: 6,
                    sessions: 2,
                    last_seen: now - Duration::minutes(2),
                    country: "JP".to_string(),
                    asn_label: "AS2516 KDDI".to_string(),
                    user_agent_summary: "Safari / macOS".to_string(),
                    subnet_kind: (!site.consent_free).then(|| "v4_24".to_string()),
                    ip_subnet_hash: (!site.consent_free).then(|| "sub_12de88a0".to_string()),
                    fp_hash: (!site.consent_free).then(|| "fp_554a10de".to_string()),
                    flags: Vec::new(),
                    blocklisted: false,
                    can_blocklist: !site.consent_free,
                },
            ],
        };

        if self
            .funnels
            .with_untracked(|list| list.is_empty() || list[0].site_id != site.id)
        {
            let demo_fid = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_0001);
            self.funnels.set(vec![AnalyticsFunnelDto {
                id: demo_fid,
                site_id: site.id.clone(),
                name: "Signup Flow".to_string(),
                steps: vec![
                    AnalyticsFunnelStepInput {
                        step_type: "page".to_string(),
                        value: "/".to_string(),
                    },
                    AnalyticsFunnelStepInput {
                        step_type: "page".to_string(),
                        value: "/pricing".to_string(),
                    },
                    AnalyticsFunnelStepInput {
                        step_type: "event".to_string(),
                        value: "signup_complete".to_string(),
                    },
                ],
                created_at: now - Duration::days(10),
            }]);
            self.active_funnel_id.set(Some(demo_fid));
        }

        let active_steps: Vec<AnalyticsFunnelStepInput> = self
            .active_funnel_id
            .get_untracked()
            .and_then(|fid| {
                self.funnels.with_untracked(|list| {
                    list.iter().find(|f| f.id == fid).map(|f| f.steps.clone())
                })
            })
            .unwrap_or_else(|| {
                vec![
                    AnalyticsFunnelStepInput {
                        step_type: "page".to_string(),
                        value: "/".to_string(),
                    },
                    AnalyticsFunnelStepInput {
                        step_type: "page".to_string(),
                        value: "/pricing".to_string(),
                    },
                    AnalyticsFunnelStepInput {
                        step_type: "event".to_string(),
                        value: "signup_complete".to_string(),
                    },
                ]
            });
        let step_weights = [100i64, 38, 12, 6, 4, 3, 2, 2, 1, 1];
        let mut prev_vis = uv;
        let mut f_steps = Vec::with_capacity(active_steps.len());
        for (idx, st) in active_steps.into_iter().enumerate() {
            let pct = step_weights.get(idx).copied().unwrap_or(1);
            let vis = if idx == 0 { uv } else { (uv * pct) / 100 };
            let drop_c = if idx == 0 { 0 } else { (prev_vis - vis).max(0) };
            let drop_p = if idx == 0 || prev_vis <= 0 {
                0.0
            } else {
                (drop_c as f64 / prev_vis as f64) * 100.0
            };
            prev_vis = vis;
            f_steps.push(AnalyticsFunnelStepResultDto {
                step_type: st.step_type,
                value: st.value,
                visitors: vis,
                conversion_pct: if uv > 0 {
                    (vis as f64 / uv as f64) * 100.0
                } else {
                    0.0
                },
                drop_count: drop_c,
                drop_pct: drop_p,
                avg_engaged_sec: 46 + (idx as i64) * 22,
                avg_scroll_pct: (68 + (idx as i32) * 8).min(96),
                rage_click_pct: 0.8,
                dead_click_pct: 1.4,
                js_error_pct: 0.1,
            });
        }
        let funnel = AnalyticsFunnelEvaluateResponse {
            site_id: site.id.clone(),
            period: period.clone(),
            steps: f_steps,
        };

        let ranking = AnalyticsMultiSiteRankingResponse {
            period: period.clone(),
            rows: self.sites.with_untracked(|all| {
                all.iter()
                    .map(|s| {
                        let tot = s.pv_today * mult;
                        let mutual = tot * 6 / 100;
                        AnalyticsSiteRankRowDto {
                            site_id: s.id.clone(),
                            site_name: s.name.clone(),
                            external_clean_pv: tot - mutual,
                            internal_mutual_pv: mutual,
                            total_clean_pv: tot,
                            clean_ratio: s.clean_ratio_today,
                            online_now: s.online_now,
                            has_data: s.has_data,
                        }
                    })
                    .collect()
            }),
        };

        let self_check = AnalyticsSelfCheckResponse {
            site_id: site.id.clone(),
            all_ok: true,
            deploy_topology: self.deploy_topology.get_untracked(),
            steps: vec![
                AnalyticsSelfCheckStepDto {
                    step: 1,
                    title: "Ingest topology & dynamic credential-free CORS".to_string(),
                    ok: true,
                    detail: "single_port_subrouter · ingest_pool=2 / query_pool=4".to_string(),
                },
                AnalyticsSelfCheckStepDto {
                    step: 2,
                    title: "Per-site 32-byte first-party proxy secret (P0-2)".to_string(),
                    ok: site.has_proxy_secret,
                    detail: "Site-bound constant-time verification · skips HTTP/1.x signal behind proxies".to_string(),
                },
                AnalyticsSelfCheckStepDto {
                    step: 3,
                    title: "Offline GeoIP & crawler CIDR baseline".to_string(),
                    ok: true,
                    detail: "Zero-config datacenter ASN/CIDR intelligence + 35 official crawler CIDRs".to_string(),
                },
                AnalyticsSelfCheckStepDto {
                    step: 4,
                    title: "Append-Only PG16 daily partitions".to_string(),
                    ok: site.has_data,
                    detail: "Events writing cleanly to daily received_at partitions".to_string(),
                },
            ],
        };

        let settings = AnalyticsSiteSettingsDto {
            site_id: site.id.clone(),
            honeypot_enabled: !site.consent_free,
            android_sensors_enabled: !site.consent_free,
            env_corroboration_enabled: true,
            clean_max_score: 29,
            suspect_max_score: 69,
            invalid_alert_pct: 15.0,
            dc_alert_pct: 12.0,
            fake_search_alert_pct: 2.0,
            adguard_timeout_ms: 350,
            ai_provider: "openai".to_string(),
            ai_model: "gpt-4o-mini".to_string(),
            ai_base_url: "https://api.openai.com/v1".to_string(),
            ai_has_api_key: false,
            ai_lang: "en".to_string(),
            raw_retain_days: 90,
            estimated_rows_7d: pv,
            estimated_rows_total: pv * 6,
        };

        let _ = AnalyticsFunnelStepInput {
            step_type: "page".to_string(),
            value: "/".to_string(),
        };
        let _ = AnalyticsVisitorDetailResponse {
            site_id: site.id.clone(),
            visitor: visitors.visitors[0].clone(),
            timeline: vec![AnalyticsVisitorTimelineItemDto {
                timestamp: now - Duration::minutes(4),
                kind: "pageview".to_string(),
                path: "/pricing".to_string(),
                meta: "score 92".to_string(),
                tone: "danger".to_string(),
            }],
        };

        batch(|| {
            self.overview.set(Some(overview));
            self.pages_breakdown.set(Some(pages));
            self.sources_breakdown.set(Some(sources));
            self.countries_breakdown.set(Some(countries));
            self.devices_breakdown.set(Some(devices));
            self.quality.set(Some(quality));
            self.adguard.set(Some(adguard));
            self.vitals.set(Some(vitals));
            self.visitors.set(Some(visitors));
            self.funnel_eval.set(Some(funnel));
            self.ranking.set(Some(ranking));
            self.self_check.set(Some(self_check));
            self.site_settings.set(Some(settings));
            self.error_msg.set(None);
            self.loading.set(false);
        });
    }
}

impl Default for AnalyticsClientState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn analytics_state_guest_downgrade_idempotency_and_settings_seq_guard() {
        #[component]
        fn AnalyticsStateInvariantsFixture() -> impl IntoElement {
            let an = AnalyticsClientState::new();
            let ws_id = Uuid::new_v4();
            an.seed_demo_data(ws_id);
            let active_site = an.active_site_untracked().expect("demo site");
            let demo_settings = an.site_settings.get_untracked().expect("demo settings");

            // Item #14: hydrate_settings_draft_from_loaded must increment settings_seq
            let seq_before_hydrate = an.settings_seq.get_untracked();
            an.hydrate_settings_draft_from_loaded(&active_site, &demo_settings);
            assert_ne!(
                an.settings_seq.get_untracked(),
                seq_before_hydrate,
                "hydrate_settings_draft_from_loaded must bump settings_seq"
            );

            // Item #13 & Round-4 High #3: every write action has its own 1-to-1 `*_seq` <-> `*_busy`
            // pair, and `clear_for_guest_downgrade` resets all 12 `*_busy` flags + bumps all 22 `*_seq` counters!
            let s_save = an.save_settings_seq.get_untracked();
            let s_ag = an.adguard_seq.get_untracked();
            let s_del = an.delete_site_seq.get_untracked();
            let s_bl = an.blocklist_seq.get_untracked();
            let s_rm_bl = an.remove_blocklist_seq.get_untracked();
            let s_rev_tok = an.revoke_token_seq.get_untracked();
            an.adguard_seq.update(|n| *n = n.wrapping_add(1));
            assert_eq!(an.save_settings_seq.get_untracked(), s_save);
            assert_ne!(an.adguard_seq.get_untracked(), s_ag);
            assert_eq!(an.delete_site_seq.get_untracked(), s_del);
            assert_eq!(an.blocklist_seq.get_untracked(), s_bl);
            assert_eq!(an.remove_blocklist_seq.get_untracked(), s_rm_bl);
            assert_eq!(an.revoke_token_seq.get_untracked(), s_rev_tok);

            an.hydrating_workspace_id.set(Some(ws_id));
            an.loading.set(true);
            an.ai_generating.set(true);
            an.proxy_secret_busy.set(true);
            an.public_share_busy.set(true);
            an.create_site_busy.set(true);
            an.create_token_busy.set(true);
            an.share_card_busy.set(true);
            an.save_settings_busy.set(true);
            an.adguard_busy.set(true);
            an.delete_site_busy.set(true);
            an.blocklist_busy.set(true);
            an.remove_blocklist_busy.set(true);
            an.revoke_token_busy.set(true);
            an.funnel_busy.set(true);
            an.settings_clear_ai_key_in.set(true);
            an.modal.set(AnalyticsModal::ApiTokens);
            an.more_menu_open.set(true);
            an.last_created_token.set(Some("oca_live_secret".into()));
            an.last_created_proxy_secret
                .set(Some((active_site.id.clone(), "prx_secret".into())));
            an.settings_ai_key_in.set("sk-secret".into());
            an.settings_draft_loaded_site_id
                .set(Some(active_site.id.clone()));
            an.settings_error.set(Some("load err".into()));

            let before = an.seq_snapshot_untracked();
            an.clear_for_guest_downgrade();

            assert_eq!(an.hydrating_workspace_id.get_untracked(), None);
            assert!(!an.loading.get_untracked());
            assert!(!an.ai_generating.get_untracked());
            assert!(!an.proxy_secret_busy.get_untracked());
            assert!(!an.public_share_busy.get_untracked());
            assert!(!an.create_site_busy.get_untracked());
            assert!(!an.create_token_busy.get_untracked());
            assert!(!an.share_card_busy.get_untracked());
            assert!(!an.save_settings_busy.get_untracked());
            assert!(!an.adguard_busy.get_untracked());
            assert!(!an.delete_site_busy.get_untracked());
            assert!(!an.blocklist_busy.get_untracked());
            assert!(!an.remove_blocklist_busy.get_untracked());
            assert!(!an.revoke_token_busy.get_untracked());
            assert!(!an.funnel_busy.get_untracked());
            assert!(!an.settings_clear_ai_key_in.get_untracked());
            assert_eq!(an.modal.get_untracked(), AnalyticsModal::None);
            assert!(!an.more_menu_open.get_untracked());
            assert_eq!(an.last_created_token.get_untracked(), None);
            assert_eq!(an.last_created_proxy_secret.get_untracked(), None);
            assert!(an.settings_ai_key_in.get_untracked().is_empty());
            assert_eq!(an.settings_draft_loaded_site_id.get_untracked(), None);
            assert_eq!(an.settings_error.get_untracked(), None);

            let after_first = an.seq_snapshot_untracked();
            for (idx, (prev, next)) in before.iter().zip(after_first.iter()).enumerate() {
                assert_ne!(prev, next, "seq[{idx}] must bump on guest downgrade");
            }

            // Second call must be a pure idempotent no-op
            an.clear_for_guest_downgrade();
            assert_eq!(an.seq_snapshot_untracked(), after_first);

            // Item #11: dismiss_active_modal steps back for the 4 confirmation dialogs while
            // close_modal tears down unconditionally, scrubs all ephemeral state, and bumps visitor_seq.
            let confirm_pairs = [
                (
                    AnalyticsModal::ConfirmRotateProxySecret,
                    AnalyticsModal::Embed,
                ),
                (
                    AnalyticsModal::ConfirmRevokeToken(Uuid::new_v4()),
                    AnalyticsModal::ApiTokens,
                ),
                (
                    AnalyticsModal::ConfirmRotatePublicShare,
                    AnalyticsModal::PublicShare,
                ),
                (
                    AnalyticsModal::ConfirmDisablePublicShare,
                    AnalyticsModal::PublicShare,
                ),
            ];
            for (confirm_modal, expected_parent) in confirm_pairs {
                an.last_created_proxy_secret
                    .set(Some((active_site.id.clone(), "prx_keep".into())));
                an.last_created_token.set(Some("oca_live_keep".into()));
                an.modal.set(confirm_modal.clone());
                assert!(an.dismiss_active_modal());
                assert_eq!(an.modal.get_untracked(), expected_parent);

                // Full teardown via close_modal closes nested confirmation dialogs directly
                an.settings_ai_key_in.set("sk-temp".into());
                an.settings_clear_ai_key_in.set(true);
                an.settings_draft_loaded_site_id
                    .set(Some(active_site.id.clone()));
                an.settings_error.set(Some("err".into()));
                if let Some(vis) = an
                    .visitors
                    .get_untracked()
                    .and_then(|v| v.visitors.into_iter().next())
                {
                    an.visitor_detail.set(Some(AnalyticsVisitorDetailResponse {
                        site_id: active_site.id.clone(),
                        visitor: vis,
                        timeline: Vec::new(),
                    }));
                }
                let vis_seq_before = an.visitor_seq.get_untracked();
                an.modal.set(confirm_modal);
                an.close_modal();
                assert_eq!(an.modal.get_untracked(), AnalyticsModal::None);
                assert_eq!(an.last_created_proxy_secret.get_untracked(), None);
                assert_eq!(an.last_created_token.get_untracked(), None);
                assert!(an.settings_ai_key_in.get_untracked().is_empty());
                assert!(!an.settings_clear_ai_key_in.get_untracked());
                assert_eq!(an.settings_draft_loaded_site_id.get_untracked(), None);
                assert_eq!(an.settings_error.get_untracked(), None);
                assert!(an.visitor_detail.get_untracked().is_none());
                assert_ne!(an.visitor_seq.get_untracked(), vis_seq_before);
            }

            // Item #12: demo prev_risk_pv excludes benign crawler traffic
            let ov = an.overview.get_untracked().expect("demo overview");
            assert!(ov.crawler_pv > 0);
            for pt in &ov.series {
                assert!(
                    pt.prev_risk_pv < (pt.prev_pv - pt.prev_clean_pv),
                    "prev_risk_pv ({}) must exclude benign prev crawlers (prev_pv={}, prev_clean_pv={})",
                    pt.prev_risk_pv,
                    pt.prev_pv,
                    pt.prev_clean_pv
                );
            }

            // Reactive convergence check (no infinite loop when called inside dynamic)
            an.create_site_busy.set(true);
            an.hydrating_workspace_id.set(Some(ws_id));
            an.modal.set(AnalyticsModal::CreateSite);
            let renders = Arc::new(AtomicUsize::new(0));
            let renders_c = Arc::clone(&renders);
            view().child(dynamic(move || {
                let count = renders_c.fetch_add(1, Ordering::AcqRel) + 1;
                let _ = (
                    an.modal.get(),
                    an.loading.get(),
                    an.create_site_busy.get(),
                    an.hydrating_workspace_id.get(),
                );
                an.clear_for_guest_downgrade();
                assert!(
                    count <= 3,
                    "clear_for_guest_downgrade must converge without reactive loop (count={count})"
                );
                text("analytics-state-ok")
            }))
        }

        let mut cfg = EngineConfig::new(windowed_root::<AnalyticsStateInvariantsFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start AnalyticsStateInvariantsFixture");
        app.wait_for("text:analytics-state-ok")
            .expect("analytics state invariants passed");
    }
}
