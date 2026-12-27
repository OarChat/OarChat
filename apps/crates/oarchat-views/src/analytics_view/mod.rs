//! OarChat Pulse Native Workspace View (Shared Desktop + Tablet + Mobile Pure Rust NSH)
//! & Channel Analytics Card Renderer (with Strict Guest Redaction, P0-1).
//!
//! Design & Accessibility Guarantees (P2-11..13):
//! - De-cluttered header: site switcher + period chips + `⋯` actions menu (no 9-button overflow!).
//! - 4 primary KPIs (`Clean UV`, `Clean PV`, `Human Rate`, `Clean Depth = clean_pv / uv`)
//!   + compact secondary metrics strip (`Engaged Bounce`, `Risk Rate`, `Avg Engaged`, `Online`).
//! - Calm static `P::green_dot()` online indicator (NO neon glow / infinite animation!).
//! - `>= 44pt` touch targets on mobile/touch (`vp.is_touch`).
//! - `.bounces(false)` on EVERY `scroll()`.
//! - Zero hardcoded hex/rgb colors, zero raw CJK characters.

pub mod chart;
pub mod dialogs;

use crate::analytics_api;
use crate::analytics_state::{AnalyticsChartMetric, AnalyticsModal, AnalyticsSection};
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use nsh_core::prelude::*;
use oarchat_protocol::{AnalyticsBreakdownResponse, AnalyticsCardDto};
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_action_button, oarchat_badge, oarchat_button, oarchat_filter_chip,
    oarchat_tooltip, tide_icon, ui_card, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

/// Main shared Pulse workspace view rendered in both Desktop Island (`rail_workspace_view`)
/// and Mobile Hub (`MobileRoute::Rail`).
pub fn analytics_pane_view(store: ClientStore) -> View {
    analytics_api::hydrate_analytics(store, false);

    let root = dynamic(move || {
        // Strict Guest Isolation: never render analytics surface for external Guests!
        if store.is_workspace_guest() {
            store.analytics.clear_for_guest_downgrade();
            return view()
                .size_full()
                .items_center()
                .justify_center()
                .bg(P::surface())
                .child(ui_txt(
                    store.tr("pulseCardRedactedSub"),
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ));
        }

        let vp = store.viewport.get();
        let is_touch = vp.is_touch;
        let is_compact = vp.width < 760.0 || is_touch;
        let an = store.analytics;
        let sites = an.sites.get();
        let active_site = an.active_site();
        let is_admin = store.is_workspace_admin_or_owner();

        let header = render_header(
            store,
            vp,
            is_compact,
            &sites,
            active_site.as_ref(),
            is_admin,
        );
        let tab_bar = render_section_tabs(store, vp);

        let err_msg = an.error_msg.get();
        let content = if let Some(msg) = err_msg {
            ui_card(16.0, R::MD)
                .w_full()
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .gap(px(10.0))
                .child(ui_txt(msg, T::SUBHEAD, FontWeight::MEDIUM, P::red_text()))
                .child(ui_row(8.0).child(oarchat_button(
                    "pulse-error-retry",
                    store.tr("pulseRetry"),
                    V::Secondary,
                    vp,
                    move || {
                        if an.sites.with_untracked(Vec::is_empty) {
                            analytics_api::hydrate_analytics(store, true);
                        } else {
                            analytics_api::refresh_active_section(store);
                        }
                    },
                )))
        } else if sites.is_empty() && !an.loading.get() {
            render_empty_onboarding(store, vp, is_admin)
        } else {
            let sec = an.section.get();
            match sec {
                AnalyticsSection::Overview => render_overview_section(store, vp, is_compact),
                AnalyticsSection::Quality => render_quality_section(store, vp, is_compact),
                AnalyticsSection::AdGuard => render_adguard_section(store, vp, is_admin),
                AnalyticsSection::Funnels => render_funnels_section(store, vp),
                AnalyticsSection::Vitals => render_vitals_section(store, vp, is_compact),
                AnalyticsSection::Visitors => render_visitors_section(store, vp),
                AnalyticsSection::Ranking => render_ranking_section(store),
                AnalyticsSection::Ai => render_ai_section(store, vp, is_admin),
                AnalyticsSection::SelfCheck => render_self_check_section(store),
            }
        };

        let dbip_attr = an.geoip_attribution.get();
        let base_pad = if is_compact { 14.0 } else { 20.0 };
        let mut sc_inner = ui_col(14.0)
            .w_full()
            .pt(px(base_pad))
            .pl(px(base_pad + vp.chrome.safe_left))
            .pr(px(base_pad + vp.chrome.safe_right))
            .pb(px(base_pad + vp.chrome.safe_bottom))
            .child(content);
        if !is_admin {
            sc_inner = sc_inner.child(ui_txt(
                store.tr("pulseReadOnlyMemberHint"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        }
        if let Some(attr) = dbip_attr {
            sc_inner = sc_inner.child(ui_txt(attr, T::CAPTION, FontWeight::NORMAL, P::ink4()));
        }

        let sc = scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(sc_inner);

        view()
            .test_id("pulse-analytics-pane")
            .relative()
            .size_full()
            .flex_col()
            .bg(P::surface())
            .child(header)
            .child(tab_bar)
            .child(ui_divider())
            .child(sc)
    });

    // Mount modal overlay as a sibling of `root` inside the full-size `relative()` container
    // so dialogs get full viewport height AND aren't destroyed by pane refreshes (Critical #5).
    view()
        .relative()
        .size_full()
        .child(root)
        .child(dialogs::render_analytics_modal(store))
}

fn render_header(
    store: ClientStore,
    vp: ViewportProfile,
    is_compact: bool,
    sites: &[oarchat_protocol::AnalyticsSiteDto],
    active_site: Option<&oarchat_protocol::AnalyticsSiteDto>,
    is_admin: bool,
) -> View {
    let an = store.analytics;
    let is_touch = vp.is_touch;
    let min_h = if is_touch { 44.0 } else { 32.0 };

    let vf = store.viewport_flags_memo.get();
    let in_apps_shell = store.rail_view.get() == RailView::Apps;
    let mut left_row = ui_row(8.0).items_center().flex_wrap();
    if vf.is_compact_shell {
        left_row = left_row.child(
            ui_pressable("pulse-mobile-back", move || {
                store.pop_mobile_screen(move || {
                    if !store.step_back_workspace_app() {
                        store.rail_view.set(RailView::Home);
                    }
                });
            })
            .min_w(px(44.0))
            .min_h(px(44.0))
            .items_center()
            .justify_center()
            .rounded(px(R::MD))
            .child(tide_icon(I::ArrowLeft, 20.0, P::ink())),
        );
    } else if in_apps_shell && vf.sidebar_as_drawer {
        left_row = left_row.child(
            ui_pressable("apps-back-to-hub-btn", move || {
                store.active_workspace_app.set(None);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .px(px(6.0))
            .items_center()
            .justify_center()
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .tooltip(oarchat_tooltip(store.t("appsAllApps")))
            .child(tide_icon(I::ArrowLeft, 15.0, P::ink2())),
        );
    } else if in_apps_shell && store.apps_sidebar_collapsed.get() {
        left_row = left_row.child(
            ui_pressable("apps-reopen-sidebar-btn", move || {
                store.apps_sidebar_collapsed.set(false);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .px(px(6.0))
            .items_center()
            .justify_center()
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .tooltip(oarchat_tooltip(store.t("appsExpandSidebar")))
            .child(tide_icon(I::PanelLeft, 15.0, P::ink2())),
        );
    }

    left_row = left_row
        .child(tide_icon(I::TrendingUp, 18.0, P::accent()))
        .child(ui_txt(
            store.tr("pulseTitle"),
            if is_compact { T::BODY_MOBILE } else { T::TITLE },
            FontWeight::SEMIBOLD,
            P::ink(),
        ));

    if let Some(site) = active_site {
        // Calm static live dot (NO neon glow or infinite animation, P2-13)
        let live_pill = ui_row(6.0)
            .items_center()
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(R::FULL))
            .bg(P::green_soft())
            .child(
                view()
                    .w(px(7.0))
                    .h(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(P::green_dot()),
            )
            .child(
                ui_txt(
                    format!("{} {}", site.online_now, store.tr("pulseKpiOnline")),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::green_text(),
                )
                .tabular_nums(),
            );
        left_row = left_row.child(live_pill);
    }

    // Site switcher pills
    let mut site_pills = ui_row(6.0).items_center().flex_wrap();
    for s in sites {
        let sid = s.id.clone();
        let active = active_site.is_some_and(|cur| cur.id == sid);
        let sel = signal(active);
        site_pills = site_pills.child(oarchat_filter_chip(
            &format!("pulse-site-{}", s.id),
            s.name.clone(),
            sel,
            vp,
            move || {
                if an.active_site_id.get_untracked().as_deref() != Some(sid.as_str()) {
                    an.clear_site_scoped_data();
                    an.active_site_id.set(Some(sid.clone()));
                    analytics_api::refresh_active_section(store);
                }
            },
        ));
    }

    // Period chips
    let cur_period = an.period.get();
    let periods = [
        ("today", "pulsePeriodToday"),
        ("24h", "pulsePeriod24h"),
        ("7d", "pulsePeriod7d"),
        ("30d", "pulsePeriod30d"),
        ("90d", "pulsePeriod90d"),
    ];
    let mut period_row = ui_row(6.0).items_center().flex_wrap();
    for (code, lbl_k) in periods {
        let sel = signal(cur_period == code);
        period_row = period_row.child(oarchat_filter_chip(
            &format!("pulse-period-{code}"),
            store.tr(lbl_k),
            sel,
            vp,
            move || {
                an.period.set(code.to_string());
                analytics_api::refresh_active_section(store);
            },
        ));
    }

    // De-cluttered actions: Pin-to-Rail (when inside Desktop Apps) + Refresh + Add Site (admin) + `⋯` secondary actions menu (P2-12)
    let mut actions = ui_row(6.0).items_center();
    if in_apps_shell && !vf.is_compact_shell {
        let is_pinned = store.is_workspace_app_pinned(WorkspaceAppId::Pulse);
        let tip = if is_pinned {
            store.t("appsUnpinFromRail")
        } else {
            store.t("appsPinToRail")
        };
        actions = actions.child(
            ui_pressable("apps-header-pin-btn", move || {
                store.toggle_pin_workspace_app(WorkspaceAppId::Pulse);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .px(px(8.0))
            .rounded(px(R::SM))
            .border_1()
            .border_color(if is_pinned {
                P::accent_border()
            } else {
                P::line()
            })
            .bg(if is_pinned {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(tip))
            .child(tide_icon(
                I::Pin,
                14.5,
                if is_pinned { P::accent() } else { P::ink2() },
            )),
        );
    }
    actions = actions.child(
        ui_pressable("pulse-refresh-btn", move || {
            analytics_api::hydrate_analytics(store, true);
        })
        .min_w(px(min_h))
        .min_h(px(min_h))
        .px(px(8.0))
        .rounded(px(R::SM))
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(I::RefreshCw, 15.0, P::ink2())),
    );
    if is_admin {
        actions = actions.child(oarchat_button(
            "pulse-add-site-btn",
            store.tr("pulseAddSite"),
            V::Primary,
            vp,
            move || an.modal.set(AnalyticsModal::CreateSite),
        ));
    }
    if active_site.is_some() {
        actions = actions.child(
            ui_pressable("pulse-more-actions-btn", move || {
                let next = !an.more_menu_open.get_untracked();
                an.more_menu_open.set(next);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .px(px(8.0))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_center()
            .child(tide_icon(I::MoreHoriz, 16.0, P::ink2())),
        );
    }

    let base_h_pad = if is_compact { 14.0 } else { 20.0 };
    let mut hdr = ui_col(10.0)
        .w_full()
        .pl(px(base_h_pad + vp.chrome.safe_left))
        .pr(px(base_h_pad + vp.chrome.safe_right))
        .pt(px((if is_touch { 10.0 } else { 14.0 }) + vp.chrome.safe_top))
        .pb(px(10.0))
        .child(
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(left_row)
                .child(actions),
        )
        .child(
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(site_pills)
                .child(period_row),
        );

    if an.more_menu_open.get() && active_site.is_some() {
        let mut menu = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .p(px(10.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(oarchat_button(
                "pulse-act-embed",
                store.tr("pulseEmbedTitle"),
                V::Secondary,
                vp,
                move || {
                    an.more_menu_open.set(false);
                    an.modal.set(AnalyticsModal::Embed);
                },
            ))
            .child(oarchat_button(
                "pulse-act-share-ch",
                store.tr("pulseShareChannelTitle"),
                V::Secondary,
                vp,
                move || {
                    batch(|| {
                        an.share_card_kind.set("snapshot".to_string());
                        an.share_visitor_id.set(None);
                        an.more_menu_open.set(false);
                        an.modal.set(AnalyticsModal::ShareChannel);
                    });
                },
            ))
            .child(oarchat_button(
                "pulse-act-pub-share",
                store.tr("pulseSharePublicTitle"),
                V::Secondary,
                vp,
                move || {
                    an.more_menu_open.set(false);
                    an.modal.set(AnalyticsModal::PublicShare);
                },
            ));
        if is_admin {
            menu = menu
                .child(oarchat_button(
                    "pulse-act-settings",
                    store.tr("pulseSettingsTitle"),
                    V::Secondary,
                    vp,
                    move || {
                        an.open_settings_draft();
                        analytics_api::load_site_settings_for_modal(store);
                    },
                ))
                .child(oarchat_button(
                    "pulse-act-tokens",
                    store.tr("pulseApiTokensTitle"),
                    V::Secondary,
                    vp,
                    move || {
                        an.more_menu_open.set(false);
                        analytics_api::load_api_tokens(store);
                        an.modal.set(AnalyticsModal::ApiTokens);
                    },
                ));
        }
        hdr = hdr.child(menu);
    }

    hdr
}

fn render_section_tabs(store: ClientStore, vp: ViewportProfile) -> View {
    let an = store.analytics;
    let cur = an.section.get();
    let tabs = [
        (AnalyticsSection::Overview, "pulseTabOverview", "overview"),
        (AnalyticsSection::Quality, "pulseTabQuality", "quality"),
        (AnalyticsSection::AdGuard, "pulseTabAdguard", "adguard"),
        (AnalyticsSection::Funnels, "pulseTabFunnels", "funnels"),
        (AnalyticsSection::Vitals, "pulseTabVitals", "vitals"),
        (AnalyticsSection::Visitors, "pulseTabVisitors", "visitors"),
        (AnalyticsSection::Ranking, "pulseTabRanking", "ranking"),
        (AnalyticsSection::Ai, "pulseTabAi", "ai"),
        (
            AnalyticsSection::SelfCheck,
            "pulseTabSelfCheck",
            "selfcheck",
        ),
    ];
    let h_pad = if vp.is_touch { 14.0 } else { 20.0 };
    let mut row = ui_row(6.0)
        .pl(px(h_pad + vp.chrome.safe_left))
        .pr(px(h_pad + vp.chrome.safe_right))
        .pb(px(10.0));
    for (sec, lbl_k, slug) in tabs {
        let sel = signal(cur == sec);
        row = row.child(oarchat_filter_chip(
            &format!("pulse-tab-{slug}"),
            store.tr(lbl_k),
            sel,
            vp,
            move || {
                an.section.set(sec);
                analytics_api::refresh_active_section(store);
            },
        ));
    }
    view()
        .w_full()
        .child(scroll().w_full().horizontal().bounces(false).child(row))
}

fn render_empty_onboarding(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> View {
    let mut card = ui_card(24.0, R::LG)
        .w_full()
        .items_center()
        .gap(px(10.0))
        .child(tide_icon(I::TrendingUp, 32.0, P::accent()))
        .child(ui_txt(
            store.tr("pulseNoSitesTitle"),
            T::TITLE,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(ui_txt(
            store.tr("pulseNoSitesSub"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    if is_admin {
        card = card.child(oarchat_button(
            "pulse-empty-add",
            store.tr("pulseAddSite"),
            V::Primary,
            vp,
            move || store.analytics.modal.set(AnalyticsModal::CreateSite),
        ));
    }
    card
}

fn kpi_card(title: String, value: String, sub: String, accent_col: AdaptiveColor) -> View {
    ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(136.0))
        .gap(px(4.0))
        .child(ui_txt(title, T::CAPTION, FontWeight::MEDIUM, P::ink3()))
        .child(ui_txt(value, T::TITLE, FontWeight::SEMIBOLD, accent_col).tabular_nums())
        .child(ui_txt(sub, T::CAPTION, FontWeight::NORMAL, P::ink3()).tabular_nums())
}

fn render_overview_section(store: ClientStore, vp: ViewportProfile, is_compact: bool) -> View {
    let an = store.analytics;
    let Some(ov) = an.overview.get() else {
        return view().child(ui_txt(
            store.tr("pulseLoading"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };

    // Active cross-filter chips (unified singular dimension keys, P3-15)
    let filters = an.cross_filters.get();
    let mut col = ui_col(14.0).w_full();
    if !filters.is_empty() {
        let mut frow = ui_row(6.0).w_full().flex_wrap().items_center();
        for (dim, val) in filters {
            let d_c = dim.clone();
            let v_c = val.clone();
            let active = signal(true);
            frow = frow.child(oarchat_filter_chip(
                &format!("pulse-flt-{dim}"),
                format!("{dim}: {val} ×"),
                active,
                vp,
                move || {
                    an.toggle_filter(&d_c, &v_c);
                    analytics_api::refresh_active_section(store);
                },
            ));
        }
        frow = frow.child(oarchat_button(
            "pulse-clear-filters",
            store.tr("pulseClearFilters"),
            V::Ghost,
            vp,
            move || {
                an.cross_filters.set(Vec::new());
                analytics_api::refresh_active_section(store);
            },
        ));
        col = col.child(frow);
    }

    // 4 primary KPIs (cleanly wraps 2x2 on narrow/mobile, 4x1 on wide — P2-12)
    let k1 = kpi_card(
        store.tr("pulseKpiCleanUv"),
        format!("{}", ov.uv),
        format!("{} {}", ov.sessions, store.tr("pulseKpiSessions")),
        P::ink(),
    );
    let k2 = kpi_card(
        store.tr("pulseKpiCleanPv"),
        format!("{}", ov.clean_pv),
        format!("{} {}", store.tr("pulseKpiTotalPv"), ov.pv),
        P::accent(),
    );
    let k3 = kpi_card(
        store.tr("pulseKpiHumanRate"),
        format!("{:.1}%", ov.clean_ratio * 100.0),
        format!(
            "{} {:.1}%",
            store.tr("pulseKpiRiskRate"),
            ov.risk_ratio * 100.0
        ),
        if ov.risk_ratio >= 0.15 {
            P::amber_text()
        } else {
            P::green_text()
        },
    );
    let k4 = kpi_card(
        store.tr("pulseKpiCleanDepth"),
        format!("{:.2}", ov.clean_pages_per_visitor),
        format!(
            "{} {:.1}%",
            store.tr("pulseKpiBounce"),
            ov.bounce_engaged_ratio * 100.0
        ),
        P::ink(),
    );

    let kpi_grid = if is_compact {
        ui_col(10.0)
            .w_full()
            .child(ui_row(10.0).w_full().child(k1).child(k2))
            .child(ui_row(10.0).w_full().child(k3).child(k4))
    } else {
        ui_row(10.0)
            .w_full()
            .flex_wrap()
            .child(k1)
            .child(k2)
            .child(k3)
            .child(k4)
    };
    col = col.child(kpi_grid);

    // Compact secondary metrics strip
    let secondary = ui_row(14.0)
        .w_full()
        .flex_wrap()
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .child(ui_txt(
            format!(
                "{}: {}s",
                store.tr("pulseKpiAvgEngaged"),
                ov.avg_engaged_ms / 1000
            ),
            T::CAPTION,
            FontWeight::MEDIUM,
            P::ink2(),
        ))
        .child(ui_txt(
            format!(
                "{} {} · {} {} · {} {}",
                store.tr("pulseVerdictSuspect"),
                ov.suspect_pv,
                store.tr("pulseVerdictBot"),
                ov.bot_pv,
                store.tr("pulseVerdictCrawler"),
                ov.crawler_pv
            ),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    col = col.child(secondary);

    // 2-Layer 60fps trend chart with metric switcher
    let cur_m = an.chart_metric.get();
    let mut m_row = ui_row(6.0).items_center().flex_wrap();
    for (m, lbl_k, slug) in [
        (AnalyticsChartMetric::CleanPv, "pulseChartCleanPv", "clean"),
        (AnalyticsChartMetric::Uv, "pulseChartUv", "uv"),
        (AnalyticsChartMetric::RiskPv, "pulseChartRiskPv", "risk"),
    ] {
        let sel = signal(cur_m == m);
        m_row = m_row.child(oarchat_filter_chip(
            &format!("pulse-metric-{slug}"),
            store.tr(lbl_k),
            sel,
            vp,
            move || an.chart_metric.set(m),
        ));
    }
    let mut chart_hdr = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(ui_txt(
            store.tr("pulseChartTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(m_row);
    if ov.sampled {
        chart_hdr = chart_hdr.child(oarchat_badge(store.tr("pulseChartSampledBadge"), false));
    }
    let chart_card = ui_card(14.0, R::MD)
        .w_full()
        .gap(px(10.0))
        .child(chart_hdr)
        .child(chart::render_trend_chart(
            store,
            ov.series,
            cur_m,
            vp.is_touch,
        ));
    col = col.child(chart_card);

    // Breakdown tables (Top Pages + Top Sources, Countries + Devices)
    let pages_tbl = render_breakdown_card(
        store,
        vp,
        store.tr("pulseTopPages"),
        "page",
        an.pages_breakdown.get(),
    );
    let sources_tbl = render_breakdown_card(
        store,
        vp,
        store.tr("pulseTopSources"),
        "source",
        an.sources_breakdown.get(),
    );
    let countries_tbl = render_breakdown_card(
        store,
        vp,
        store.tr("pulseTopCountries"),
        "country",
        an.countries_breakdown.get(),
    );
    let devices_tbl = render_breakdown_card(
        store,
        vp,
        store.tr("pulseTopDevices"),
        "device",
        an.devices_breakdown.get(),
    );

    if is_compact {
        col = col
            .child(pages_tbl)
            .child(sources_tbl)
            .child(countries_tbl)
            .child(devices_tbl);
    } else {
        col = col
            .child(ui_row(12.0).w_full().child(pages_tbl).child(sources_tbl))
            .child(
                ui_row(12.0)
                    .w_full()
                    .child(countries_tbl)
                    .child(devices_tbl),
            );
    }
    col
}

fn render_breakdown_card(
    store: ClientStore,
    vp: ViewportProfile,
    title: String,
    dim_key: &'static str,
    data: Option<AnalyticsBreakdownResponse>,
) -> View {
    let mut card = ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(220.0))
        .gap(px(8.0))
        .child(ui_txt(title, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()));

    let Some(d) = data else {
        return card.child(ui_txt("—", T::CAPTION, FontWeight::NORMAL, P::ink3()));
    };
    if d.disabled_by_consent_free {
        return card.child(ui_txt(
            store.tr("pulseConsentFreeDisabledHint"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    }
    let max_pv = d.rows.iter().map(|r| r.clean_pv).max().unwrap_or(1).max(1) as f32;
    for (idx, row) in d.rows.into_iter().enumerate() {
        let key_c = row.key.clone();
        let pct = ((row.clean_pv as f32) / max_pv * 100.0).clamp(4.0, 100.0);
        let item = ui_pressable(&format!("pulse-bd-{dim_key}-{idx}"), move || {
            store.analytics.toggle_filter(dim_key, &key_c);
            analytics_api::refresh_active_section(store);
        })
        .w_full()
        .min_h(px(if vp.is_touch { 44.0 } else { 32.0 }))
        .px(px(6.0))
        .rounded(px(R::SM))
        .flex_col()
        .justify_center()
        .gap(px(4.0))
        .hover(|s| s.bg(P::subtle()))
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(ui_txt(row.key, T::SUBHEAD, FontWeight::NORMAL, P::ink()).truncate())
                .child(
                    ui_txt(
                        format!("{}", row.clean_pv),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    )
                    .tabular_nums(),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(3.0))
                .rounded(px(2.0))
                .bg(P::well())
                .child(
                    view()
                        .w(relative(pct / 100.0))
                        .h_full()
                        .rounded(px(2.0))
                        .bg(P::accent()),
                ),
        );
        card = card.child(item);
    }
    card
}

fn render_quality_section(store: ClientStore, vp: ViewportProfile, is_compact: bool) -> View {
    let an = store.analytics;
    let Some(q) = an.quality.get() else {
        return view().child(ui_txt(
            store.tr("pulseLoading"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let pv = q.pv.max(1) as f64;
    let k1 = kpi_card(
        store.tr("pulseVerdictClean"),
        format!("{:.1}%", (q.clean_pv as f64) * 100.0 / pv),
        format!("{}", q.clean_pv),
        P::green_text(),
    );
    let k2 = kpi_card(
        store.tr("pulseVerdictSuspect"),
        format!("{:.1}%", (q.suspect_pv as f64) * 100.0 / pv),
        format!("{}", q.suspect_pv),
        P::amber_text(),
    );
    let k3 = kpi_card(
        store.tr("pulseVerdictBot"),
        format!("{:.1}%", (q.bot_pv as f64) * 100.0 / pv),
        format!("{}", q.bot_pv),
        P::red_text(),
    );
    let k4 = kpi_card(
        store.tr("pulseVerdictCrawler"),
        format!("{:.1}%", (q.crawler_pv as f64) * 100.0 / pv),
        format!("{}", q.crawler_pv),
        P::accent(),
    );

    let mut sig_card = ui_card(14.0, R::MD).w_full().gap(px(8.0)).child(ui_txt(
        store.tr("pulseSectionSignals"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    for s in q.signals {
        let mut r = ui_row(8.0)
            .w_full()
            .items_center()
            .justify_between()
            .py(px(4.0))
            .child(
                ui_col(2.0)
                    .child(ui_txt(s.name, T::SUBHEAD, FontWeight::MEDIUM, P::ink()))
                    .child(ui_txt(
                        format!("{} · {}", s.key, s.stage),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
        if s.skipped_behind_proxy {
            r = r.child(oarchat_badge(store.tr("pulseProxySkippedTag"), false));
        } else {
            r = r.child(
                ui_txt(
                    format!("{}", s.count),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .tabular_nums(),
            );
        }
        sig_card = sig_card.child(r);
    }

    let mut cr_card = ui_card(14.0, R::MD).w_full().gap(px(8.0)).child(ui_txt(
        store.tr("pulseSectionCrawlers"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    for c in q.crawlers {
        cr_card = cr_card.child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .py(px(4.0))
                .child(ui_txt(c.category, T::SUBHEAD, FontWeight::MEDIUM, P::ink()))
                .child(
                    ui_row(8.0)
                        .items_center()
                        .child(oarchat_badge(
                            store.tr(if c.verified_by_ip {
                                "pulseVerifiedTag"
                            } else {
                                "pulseSpoofedTag"
                            }),
                            c.verified_by_ip,
                        ))
                        .child(
                            ui_txt(
                                format!("{}", c.pv),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            )
                            .tabular_nums(),
                        ),
                ),
        );
    }

    let mut bl_card = ui_card(14.0, R::MD).w_full().gap(px(8.0)).child(ui_txt(
        store.tr("pulseSectionBlocklist"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    let bl = an.blocklist.get();
    let is_admin = store.is_workspace_admin_or_owner();
    if bl.is_empty() {
        bl_card = bl_card.child(ui_txt(
            store.tr("pulseBlocklistEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    } else {
        for e in bl {
            let eid = e.id;
            let mut row = ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .py(px(4.0))
                .child(
                    ui_col(2.0)
                        .child(ui_txt(
                            format!("{} + {}", e.ip_subnet_hash, e.fp_hash),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(ui_txt(
                            format!(
                                "{} · {} {}",
                                e.subnet_kind,
                                e.hits,
                                store.tr("pulseMetricHits")
                            ),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )),
                );
            if is_admin {
                row = row.child(oarchat_button(
                    &format!("pulse-bl-rm-{eid}"),
                    store.tr("pulseBlocklistRemove"),
                    V::Secondary,
                    vp,
                    move || analytics_api::remove_blocklist_entry(store, eid),
                ));
            }
            bl_card = bl_card.child(row);
        }
    }

    let kpi_row = if is_compact {
        ui_col(10.0)
            .w_full()
            .child(ui_row(10.0).w_full().child(k1).child(k2))
            .child(ui_row(10.0).w_full().child(k3).child(k4))
    } else {
        ui_row(10.0)
            .w_full()
            .child(k1)
            .child(k2)
            .child(k3)
            .child(k4)
    };

    ui_col(12.0)
        .w_full()
        .child(kpi_row)
        .child(sig_card)
        .child(cr_card)
        .child(bl_card)
}

fn render_adguard_section(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> View {
    let an = store.analytics;
    let Some(ag) = an.adguard.get() else {
        return view().child(ui_txt(
            store.tr("pulseLoading"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };

    let mut col = ui_col(12.0).w_full();
    if ag.shadow_days_remaining > 0 {
        let mut banner = ui_row(10.0)
            .w_full()
            .items_center()
            .justify_between()
            .flex_wrap()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .child(ui_txt(
                format!(
                    "{} ({}d)",
                    store.tr("pulseAdguardShadowBanner"),
                    ag.shadow_days_remaining
                ),
                T::SUBHEAD,
                FontWeight::MEDIUM,
                P::amber_text(),
            ));
        if is_admin {
            banner = banner.child(oarchat_button(
                "pulse-adguard-end-shadow",
                store.tr("pulseAdguardEndShadow"),
                V::DangerSoft,
                vp,
                move || an.modal.set(AnalyticsModal::ConfirmEndShadow),
            ));
        }
        col = col.child(banner);
    }

    let mut tier_row = ui_row(8.0).w_full().flex_wrap();
    for (mode, lbl_k) in [
        ("off", "pulseAdguardTierOff"),
        ("loose", "pulseAdguardTierLoose"),
        ("balanced", "pulseAdguardTierBalanced"),
        ("strict", "pulseAdguardTierStrict"),
    ] {
        let active = ag.current_mode == mode;
        let sel = signal(active);
        tier_row = tier_row.child(oarchat_filter_chip(
            &format!("pulse-ag-tier-{mode}"),
            store.tr(lbl_k),
            sel,
            vp,
            move || {
                if is_admin {
                    analytics_api::update_adguard_mode(store, mode, false);
                }
            },
        ));
    }

    let mut est_card = ui_card(14.0, R::MD)
        .w_full()
        .gap(px(10.0))
        .child(ui_txt(
            store.tr("pulseAdguardTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(tier_row);

    for t in ag.tiers {
        est_card = est_card.child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .child(ui_txt(t.tier, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()))
                .child(
                    ui_txt(
                        format!(
                            "{} {} ({:.1}%) · {} {:.2}%",
                            store.tr("pulseMetricBlocked"),
                            t.blocked_pv,
                            t.blocked_ratio * 100.0,
                            store.tr("pulseMetricEstFp"),
                            t.estimated_false_positive_ratio * 100.0
                        ),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink2(),
                    )
                    .tabular_nums(),
                ),
        );
    }

    let cls_card = ui_card(14.0, R::MD)
        .w_full()
        .gap(px(6.0))
        .child(ui_txt(
            store.tr("pulseAdguardClsHint"),
            T::CAPTION,
            FontWeight::SEMIBOLD,
            P::ink2(),
        ))
        .child(
            text(ag.cls_placeholder_snippet)
                .text_size(px(T::CAPTION))
                .text_color(P::ink())
                .selectable(true),
        );

    col.child(est_card).child(cls_card)
}

fn render_funnels_section(store: ClientStore, _vp: ViewportProfile) -> View {
    let Some(f) = store.analytics.funnel_eval.get() else {
        return view().child(ui_txt(
            store.tr("pulseFunnelEmpty"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let mut card = ui_card(14.0, R::MD).w_full().gap(px(10.0));
    for (idx, step) in f.steps.into_iter().enumerate() {
        let ratio = (step.conversion_pct / 100.0).clamp(0.04, 1.0) as f32;
        card = card.child(
            ui_col(6.0)
                .w_full()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .child(ui_txt(
                            format!("{}. [{}] {}", idx + 1, step.step_type, step.value),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            ui_txt(
                                format!("{} ({:.1}%)", step.visitors, step.conversion_pct),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )
                            .tabular_nums(),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .h(px(5.0))
                        .rounded(px(3.0))
                        .bg(P::well())
                        .child(
                            view()
                                .w(relative(ratio))
                                .h_full()
                                .rounded(px(3.0))
                                .bg(P::accent()),
                        ),
                )
                .child(
                    ui_txt(
                        format!(
                            "{} {}s · {} {}% · {} {:.1}% · {} {:.1}% · {} {:.1}%",
                            store.tr("pulseMetricEngaged"),
                            step.avg_engaged_sec,
                            store.tr("pulseMetricScroll"),
                            step.avg_scroll_pct,
                            store.tr("pulseMetricRage"),
                            step.rage_click_pct,
                            store.tr("pulseMetricDead"),
                            step.dead_click_pct,
                            store.tr("pulseMetricJsErr"),
                            step.js_error_pct
                        ),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .tabular_nums(),
                ),
        );
    }
    card
}

fn render_vitals_section(store: ClientStore, _vp: ViewportProfile, is_compact: bool) -> View {
    let Some(v) = store.analytics.vitals.get() else {
        return view().child(ui_txt(
            store.tr("pulseVitalsEmpty"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let mut metrics_row = ui_row(10.0).w_full().flex_wrap();
    for m in v.metrics {
        let col = match m.rating.as_str() {
            "poor" => P::red_text(),
            "needs_improvement" => P::amber_text(),
            _ => P::green_text(),
        };
        let val = if m.unit.is_empty() {
            format!("{:.2}", m.p75)
        } else {
            format!("{:.0}{}", m.p75, m.unit)
        };
        metrics_row = metrics_row.child(kpi_card(
            m.name,
            val,
            format!("{} {}", m.samples, store.tr("pulseMetricSamples")),
            col,
        ));
    }
    let mut slow_card = ui_card(14.0, R::MD).w_full().gap(px(8.0)).child(ui_txt(
        store.tr("pulseVitalsSlowPages"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    for p in v.slow_pages {
        slow_card = slow_card.child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .py(px(4.0))
                .child(ui_txt(p.path, T::SUBHEAD, FontWeight::NORMAL, P::ink()))
                .child(
                    ui_txt(
                        format!("{:.0}ms ({})", p.lcp_p75_ms, p.samples),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    )
                    .tabular_nums(),
                ),
        );
    }
    let _ = is_compact;
    ui_col(12.0).w_full().child(metrics_row).child(slow_card)
}

fn render_visitors_section(store: ClientStore, vp: ViewportProfile) -> View {
    let Some(vs) = store.analytics.visitors.get() else {
        return view().child(ui_txt(
            store.tr("pulseVisitorsEmpty"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let mut card = ui_card(14.0, R::MD).w_full().gap(px(6.0));
    if vs.visitors.is_empty() {
        return card.child(ui_txt(
            store.tr("pulseVisitorsEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    }
    for v in vs.visitors {
        let vid = v.visitor_id.clone();
        let tone = match v.verdict.as_str() {
            "bot" => P::red_text(),
            "suspect" => P::amber_text(),
            "crawler" => P::accent(),
            _ => P::green_text(),
        };
        card = card.child(
            ui_pressable(&format!("pulse-vis-row-{}", v.visitor_id), move || {
                analytics_api::open_visitor_detail(store, vid.clone());
            })
            .w_full()
            .min_h(px(if vp.is_touch { 48.0 } else { 40.0 }))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(R::SM))
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .child(ui_txt(
                        format!("{} · {}", v.visitor_id, v.user_agent_summary),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(ui_txt(
                        format!(
                            "{} · {} · {} {}",
                            v.country,
                            v.asn_label,
                            v.events,
                            store.tr("pulseMetricEvents")
                        ),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            )
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(ui_txt(
                        format!("{} ({})", v.verdict, v.bot_score),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        tone,
                    ))
                    .child(tide_icon(I::ChevronRight, 14.0, P::ink4())),
            ),
        );
    }
    card
}

fn render_ranking_section(store: ClientStore) -> View {
    let Some(rk) = store.analytics.ranking.get() else {
        return view().child(ui_txt(
            store.tr("pulseRankingEmpty"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let mut card = ui_card(14.0, R::MD).w_full().gap(px(8.0)).child(ui_txt(
        store.tr("pulseRankingTitle"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    for (idx, r) in rk.rows.into_iter().enumerate() {
        card = card.child(
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .child(ui_txt(
                    format!("#{} {}", idx + 1, r.site_name),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))
                .child(
                    ui_txt(
                        format!(
                            "{} {} · {} {} · {:.1}%",
                            store.tr("pulseRankingExternal"),
                            r.external_clean_pv,
                            store.tr("pulseRankingMutual"),
                            r.internal_mutual_pv,
                            r.clean_ratio * 100.0
                        ),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )
                    .tabular_nums(),
                ),
        );
    }
    card
}

fn render_ai_section(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> View {
    let an = store.analytics;
    let reports = an.ai_reports.get();
    let generating = an.ai_generating.get();
    let mut col = ui_col(12.0).w_full();

    let mut hdr = ui_row(10.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(ui_txt(
            store.tr("pulseAiSafeNotice"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    if is_admin {
        hdr = hdr.child(oarchat_action_button(
            "pulse-ai-generate",
            None,
            store.tr(if generating {
                "pulseAiGenerating"
            } else {
                "pulseAiGenerate"
            }),
            V::Primary,
            vp,
            !generating,
            false,
            false,
            move || analytics_api::generate_ai_report(store),
        ));
    }
    col = col.child(hdr);

    if reports.is_empty() {
        return col.child(ui_card(18.0, R::MD).w_full().child(ui_txt(
            store.tr("pulseAiNoReports"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        )));
    }

    for r in reports {
        let mut card = ui_card(14.0, R::MD).w_full().gap(px(6.0)).child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(ui_txt(
                    format!("{} · {}", r.model, r.period),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                ))
                .child(ui_txt(
                    r.generated_at.format("%Y-%m-%d %H:%M UTC").to_string(),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                )),
        );
        // Strictly plain text bullets — zero rendered hyperlinks (P1-9)!
        for b in r.bullets {
            card = card.child(ui_txt(
                format!("• {b}"),
                T::SUBHEAD,
                FontWeight::NORMAL,
                P::ink(),
            ));
        }
        col = col.child(card);
    }
    col
}

fn render_self_check_section(store: ClientStore) -> View {
    let Some(sc) = store.analytics.self_check.get() else {
        return view().child(ui_txt(
            store.tr("pulseLoading"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let mut card = ui_card(14.0, R::MD).w_full().gap(px(10.0)).child(ui_txt(
        store.tr("pulseSelfCheckTitle"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    for step in sc.steps {
        card = card.child(
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_between()
                .p(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(ui_txt(
                            format!("{}. {}", step.step, step.title),
                            T::SUBHEAD,
                            FontWeight::MEDIUM,
                            P::ink(),
                        ))
                        .child(ui_txt(
                            step.detail,
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )),
                )
                .child(oarchat_badge(
                    store.tr(if step.ok {
                        "pulseSelfCheckPass"
                    } else {
                        "pulseSelfCheckPending"
                    }),
                    step.ok,
                )),
        );
    }
    card
}

/* =========================================================================
   CHANNEL ANALYTICS CARD (SERVER-GENERATED ONLY · STRICT GUEST REDACTION)
========================================================================= */

pub(crate) fn render_analytics_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> impl IntoElement {
    when(
        move || {
            store.has_any_analytics_cards_memo.get()
                && store.analytics_cards.with(|m| m.contains_key(&stable_key))
        },
        move || {
            dynamic(move || {
                let card = store.analytics_cards.with(|m| m.get(&stable_key).cloned());
                match card {
                    Some(c) => render_analytics_card_view(store, &c, touch),
                    None => view(),
                }
            })
        },
    )
}

pub(crate) fn render_analytics_card_view(
    store: ClientStore,
    card: &AnalyticsCardDto,
    touch: bool,
) -> View {
    // Defense in depth: even if a cached card arrived, hide metrics when Guest or redacted!
    if card.redacted || store.is_workspace_guest() {
        return ui_card(12.0, R::MD)
            .test_id("analytics-card-redacted")
            .w_full()
            .max_w(px(420.0))
            .mt(px(6.0))
            .bg(P::subtle())
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tide_icon(I::Lock, 15.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("pulseCardRedactedTitle"),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
            )
            .child(ui_txt(
                store.tr("pulseCardRedactedSub"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
    }

    let site_id = card.site_id.clone();
    let target_sec = card.target_section.clone();
    let mut header = ui_row(8.0).w_full().items_center().justify_between().child(
        ui_row(6.0)
            .items_center()
            .child(tide_icon(I::TrendingUp, 15.0, P::accent()))
            .child(ui_txt(
                card.title.clone(),
                T::SUBHEAD,
                FontWeight::SEMIBOLD,
                P::ink(),
            )),
    );
    if let Some(ref b) = card.badge {
        header = header.child(oarchat_badge(b.clone(), true));
    }

    let open_btn = ui_pressable("analytics-card-open-pulse", move || {
        let an = store.analytics;
        let ws_id = store.active_workspace_id.get_untracked();
        let already_hydrated = an.hydrated_workspace_id.get_untracked() == Some(ws_id);
        let is_hydrating = an.hydrating_workspace_id.get_untracked() == Some(ws_id);
        batch(|| {
            if let Some(ref sid) = site_id {
                if an.active_site_id.get_untracked().as_deref() != Some(sid.as_str()) {
                    an.clear_site_scoped_data();
                }
                an.active_site_id.set(Some(sid.clone()));
            }
            if let Some(ref sec) = target_sec {
                an.section.set(match sec.as_str() {
                    "quality" => AnalyticsSection::Quality,
                    "adguard" => AnalyticsSection::AdGuard,
                    "visitors" => AnalyticsSection::Visitors,
                    "ai" => AnalyticsSection::Ai,
                    _ => AnalyticsSection::Overview,
                });
            }
            store.open_workspace_app(WorkspaceAppId::Pulse);
        });
        if already_hydrated {
            analytics_api::refresh_active_section(store);
        } else if !is_hydrating {
            analytics_api::hydrate_analytics(store, false);
        }
    })
    .min_h(px(if touch { 44.0 } else { 28.0 }))
    .px(px(10.0))
    .rounded(px(R::SM))
    .bg(P::accent_soft())
    .flex_row()
    .items_center()
    .gap(px(6.0))
    .child(ui_txt(
        store.tr("pulseCardOpenPulse"),
        T::CAPTION,
        FontWeight::SEMIBOLD,
        P::accent(),
    ))
    .child(tide_icon(I::ArrowUpRight, 13.0, P::accent()));

    ui_card(12.0, R::MD)
        .test_id("analytics-card-live")
        .w_full()
        .max_w(px(440.0))
        .mt(px(6.0))
        .gap(px(6.0))
        .child(header)
        .child(ui_txt(
            card.summary.clone(),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink2(),
        ))
        .child(ui_row(6.0).justify_end().child(open_btn))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_protocol::AnalyticsCardDto;

    #[test]
    fn demo_metrics_and_settings_draft_rollback_invariants() {
        #[component]
        fn InvariantProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.analytics.seed_demo_data(ws);

            for sid in ["oarchat-web", "oarchat-docs", "oarchat-app"] {
                store.analytics.active_site_id.set(Some(sid.to_string()));
                store.analytics.refresh_demo_for_active_site();
                let ov = store.analytics.overview.get_untracked().expect("overview");
                assert_eq!(
                    ov.clean_pv + ov.suspect_pv + ov.bot_pv + ov.crawler_pv,
                    ov.pv,
                    "site {sid} mutually exclusive traffic buckets must sum to total PV"
                );
                let expected_depth = (ov.clean_pv as f64) / (ov.uv as f64);
                assert!(
                    (ov.clean_pages_per_visitor - expected_depth).abs() < 1e-6,
                    "site {sid} clean_pages_per_visitor must be clean_pv/uv, not pv/uv"
                );
            }

            let before = store
                .analytics
                .active_site_untracked()
                .expect("active site");
            store.analytics.open_settings_draft();
            store
                .analytics
                .settings_name_in
                .set("Mutated Name".to_string());
            store
                .analytics
                .settings_consent_free_in
                .set(!before.consent_free);
            store.analytics.cancel_settings_draft();

            let after = store
                .analytics
                .active_site_untracked()
                .expect("active site");
            assert_eq!(after.name, before.name);
            assert_eq!(after.consent_free, before.consent_free);
            assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);

            view().child(text("invariants-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<InvariantProbe>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start InvariantProbe");
        app.wait_for("invariants-ok")
            .expect("all pulse invariants passed");
    }

    #[test]
    fn pulse_modal_renders_with_full_overlay_bounds_not_collapsed_to_zero() {
        #[component]
        fn PulseModalFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.analytics.modal.set(AnalyticsModal::CreateSite);
            analytics_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PulseModalFixture>());
        cfg.viewport = Size::new(Points(1180.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start PulseModalFixture");
        app.wait_for("Create site")
            .expect("Pulse CreateSite modal button must render visibly");
        let dialog_bounds = app
            .screen()
            .layout("id:pulse-dialog-create")
            .unwrap()
            .expect("pulse-dialog-create must exist in layout tree")
            .bounds;
        assert!(
            dialog_bounds.size.height.0 > 120.0 && dialog_bounds.size.width.0 > 240.0,
            "Pulse modal must NEVER collapse to 0pt height, got {dialog_bounds:?}"
        );
    }

    #[test]
    fn pulse_round2_settings_draft_race_ai_reset_embed_caddy_and_escape_dismiss() {
        #[component]
        fn Round2Probe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let an = store.analytics;
            an.seed_demo_data(store.active_workspace_id.get_untracked());
            let active_site = an.active_site_untracked().expect("active site");

            // High #7: opening Settings when site_settings is not yet loaded leaves draft unloaded;
            // hydrating populates once and NEVER overwrites user edits afterward.
            an.site_settings.set(None);
            an.open_settings_draft();
            assert_eq!(an.settings_draft_loaded_site_id.get_untracked(), None);

            let fetched = oarchat_protocol::AnalyticsSiteSettingsDto {
                site_id: active_site.id.clone(),
                honeypot_enabled: false,
                android_sensors_enabled: true,
                env_corroboration_enabled: true,
                clean_max_score: 29,
                suspect_max_score: 59,
                invalid_alert_pct: 15.0,
                dc_alert_pct: 20.0,
                fake_search_alert_pct: 10.0,
                adguard_timeout_ms: 400,
                raw_retain_days: 90,
                estimated_rows_7d: 1000,
                estimated_rows_total: 5000,
                ai_provider: "openai".to_string(),
                ai_base_url: "https://custom.llm.example/v1".to_string(),
                ai_model: "gpt-4o".to_string(),
                ai_has_api_key: true,
                ai_lang: "en".to_string(),
            };
            an.hydrate_settings_draft_from_loaded(&active_site, &fetched);
            assert_eq!(
                an.settings_draft_loaded_site_id.get_untracked().as_deref(),
                Some(active_site.id.as_str())
            );
            assert_eq!(
                an.settings_ai_base_in.get_untracked(),
                "https://custom.llm.example/v1"
            );

            // Simulate user editing the URL, then a duplicate Overview `/settings` response arriving
            an.settings_ai_base_in
                .set("https://user-edited.example/v1".to_string());
            an.hydrate_settings_draft_from_loaded(&active_site, &fetched);
            assert_eq!(
                an.settings_ai_base_in.get_untracked(),
                "https://user-edited.example/v1",
                "duplicate /settings load must NOT overwrite active user edits"
            );

            // High #8 & Round-3 High #3: clear_site_scoped_data resets loading/ai_generating/ai_key,
            // closes site-scoped modals, preserves workspace-level modals, and bumps ai_seq
            let prev_ai_seq = an.ai_seq.get_untracked();
            an.loading.set(true);
            an.ai_generating.set(true);
            an.settings_ai_key_in.set("sk-secret-temp".to_string());
            an.modal.set(AnalyticsModal::ConfirmDeleteSite);
            an.clear_site_scoped_data();
            assert!(!an.loading.get_untracked());
            assert!(!an.ai_generating.get_untracked());
            assert!(an.settings_ai_key_in.get_untracked().is_empty());
            assert_eq!(an.settings_draft_loaded_site_id.get_untracked(), None);
            assert_eq!(
                an.modal.get_untracked(),
                AnalyticsModal::None,
                "site-scoped ConfirmDeleteSite modal must close on clear_site_scoped_data"
            );
            assert_ne!(an.ai_seq.get_untracked(), prev_ai_seq);

            // Workspace-level modals (`CreateSite`, `ApiTokens`) stay open across site switches
            an.modal.set(AnalyticsModal::CreateSite);
            an.clear_site_scoped_data();
            assert_eq!(an.modal.get_untracked(), AnalyticsModal::CreateSite);
            an.modal.set(AnalyticsModal::ApiTokens);
            an.clear_site_scoped_data();
            assert_eq!(an.modal.get_untracked(), AnalyticsModal::ApiTokens);

            // Round-3 High #3: hydrate_settings_draft_from_loaded must NOT unlock a mismatched draft
            an.modal.set(AnalyticsModal::Settings);
            an.settings_draft
                .update(|d| d.site_id = "other-site".to_string());
            an.hydrate_settings_draft_from_loaded(&active_site, &fetched);
            assert_eq!(
                an.settings_draft_loaded_site_id.get_untracked(),
                None,
                "mismatched settings_draft.site_id must NOT be marked loaded"
            );

            // Round-3 Low #9: offline demo save_settings_draft persists updated site_settings after demo refresh
            an.open_settings_draft();
            an.settings_honeypot_in.set(false);
            an.settings_ai_base_in
                .set("https://demo-saved.example/v1".to_string());
            an.settings_ai_model_in.set("demo-model-x".to_string());
            analytics_api::save_settings_draft(store);
            let saved_st = an
                .site_settings
                .get_untracked()
                .expect("demo site settings");
            assert!(!saved_st.honeypot_enabled);
            assert_eq!(saved_st.ai_base_url, "https://demo-saved.example/v1");
            assert_eq!(saved_st.ai_model, "demo-model-x");

            // Low #21: dismiss_active_modal cleans up VisitorDetail & bumps visitor_seq
            let prev_vis_seq = an.visitor_seq.get_untracked();
            an.modal.set(AnalyticsModal::VisitorDetail);
            assert!(an.dismiss_active_modal());
            assert_eq!(an.modal.get_untracked(), AnalyticsModal::None);
            assert_ne!(an.visitor_seq.get_untracked(), prev_vis_seq);

            // Medium #14: Embed modal Caddy snippet uses `handle /_pulse/*` + origin-only `reverse_proxy`
            an.ingest_endpoint_base
                .set("https://app.oarchat.com/_pulse".to_string());
            an.modal.set(AnalyticsModal::Embed);
            analytics_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<Round2Probe>());
        cfg.viewport = Size::new(Points(1180.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start Round2Probe");
        app.wait_for("Embed snippet & first-party proxy")
            .expect("Embed modal title must render visibly");
        let texts: Vec<String> = app
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let joined = texts.join("\n");
        assert!(
            joined.contains("handle /_pulse/* {"),
            "Embed Caddy snippet must use `handle /_pulse/*`: {joined}"
        );
        assert!(
            joined.contains("reverse_proxy https://app.oarchat.com {"),
            "Caddy reverse_proxy must receive bare upstream origin without /_pulse path: {joined}"
        );
        assert!(
            !joined.contains("handle_path /_pulse/*"),
            "Caddy snippet must NOT use handle_path (breaks single-port /_pulse/*): {joined}"
        );
    }

    #[test]
    fn analytics_pane_renders_clean_english_with_zero_cjk_and_hides_for_guest() {
        #[component]
        fn PulseEnFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            analytics_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PulseEnFixture>());
        cfg.viewport = Size::new(Points(1180.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start PulseEnFixture");
        app.wait_for("Pulse Analytics")
            .expect("Pulse Analytics title rendered");
        let texts: Vec<String> = app
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        let cjk: Vec<&String> = texts
            .iter()
            .filter(|t| t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)))
            .collect();
        assert!(cjk.is_empty(), "English Pulse screen leaked CJK: {cjk:?}");

        #[component]
        fn GuestCardFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws_id = store.active_workspace_id.get_untracked();
            store.workspaces.update(|ws| {
                for w in ws.iter_mut() {
                    if w.id == ws_id {
                        w.role = "guest".to_string();
                    }
                }
            });
            store.current_user_id.set(None);
            let card = AnalyticsCardDto {
                redacted: false,
                site_id: Some("oarchat-web".to_string()),
                site_name: Some("oarchat.com".to_string()),
                card_kind: "alert".to_string(),
                title: "Sensitive Internal Alert".to_string(),
                badge: Some("IVT 40%".to_string()),
                summary: "Confidential metrics".to_string(),
                visitor_id: None,
                target_section: Some("quality".to_string()),
                generated_at: None,
            };
            render_analytics_card_view(store, &card, false)
        }

        let mut gcfg = EngineConfig::new(windowed_root::<GuestCardFixture>());
        gcfg.viewport = Size::new(Points(600.0), Points(260.0));
        let mut guest_app = Headless::start(gcfg).expect("start GuestCardFixture");
        guest_app
            .wait_for("Restricted analytics card")
            .expect("redacted card shown for Guest");
        let gtexts: Vec<String> = guest_app
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            !gtexts
                .iter()
                .any(|t| t.contains("Sensitive Internal Alert")
                    || t.contains("Confidential metrics")),
            "Guest must never see internal Pulse card metrics: {gtexts:?}"
        );
    }

    #[test]
    fn pulse_guest_downgrade_scrubs_secrets_settings_error_retry_and_demo_site_preserve() {
        #[component]
        fn PulseHardeningFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws_id = store.active_workspace_id.get_untracked();
            let an = store.analytics;

            // 1. seed_demo_data preserves pre-selected active_site_id matching a seeded site
            an.active_site_id.set(Some("oarchat-docs".to_string()));
            an.seed_demo_data(ws_id);
            assert_eq!(
                an.active_site_id.get_untracked().as_deref(),
                Some("oarchat-docs"),
                "seed_demo_data must preserve matching active_site_id instead of overwriting"
            );

            // 2. Open Settings modal with settings_error to verify explicit error + Retry UI
            an.site_settings.set(None);
            an.open_settings_draft();
            an.settings_error
                .set(Some("Settings load timeout".to_string()));

            let probe_state = computed(move || {
                let is_guest = store.is_workspace_guest();
                let modal_closed = an.modal.get() == AnalyticsModal::None;
                let proxy_cleared = an.last_created_proxy_secret.get().is_none();
                let tok_cleared = an.last_created_token.get().is_none();
                let ai_key_cleared = an.settings_ai_key_in.get().is_empty();
                let share_urls_cleared = an
                    .sites
                    .with(|list| list.iter().all(|s| s.public_share_url.is_none()));
                if is_guest
                    && modal_closed
                    && proxy_cleared
                    && tok_cleared
                    && ai_key_cleared
                    && share_urls_cleared
                {
                    "pulse-guest-scrubbed-ok"
                } else {
                    "pulse-guest-not-yet"
                }
            });

            view()
                .size_full()
                .relative()
                .child(analytics_pane_view(store))
                .child(
                    view()
                        .absolute()
                        .top(px(4.0))
                        .left(px(4.0))
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            ui_pressable("pulse-test-open-embed-secrets", move || {
                                an.sites.update(|list| {
                                    for s in list.iter_mut() {
                                        s.public_share_url = Some(
                                            "https://share.oarchat.test/pub/secret123".to_string(),
                                        );
                                    }
                                });
                                an.last_created_proxy_secret.set(Some((
                                    "oarchat-docs".to_string(),
                                    "prx_live_secret_xyz987".to_string(),
                                )));
                                an.last_created_token
                                    .set(Some("oca_live_secret_token_654".to_string()));
                                an.settings_ai_key_in.set("sk-live-secret-ai".to_string());
                                an.modal.set(AnalyticsModal::Embed);
                            })
                            .child(text("open-embed")),
                        )
                        .child(
                            ui_pressable("pulse-test-downgrade-guest", move || {
                                store.workspaces.update(|ws| {
                                    for w in ws.iter_mut() {
                                        if w.id == ws_id {
                                            w.role = "guest".to_string();
                                        }
                                    }
                                });
                                store.current_user_id.set(None);
                            })
                            .child(text("downgrade")),
                        )
                        .child(text(move || probe_state.get())),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<PulseHardeningFixture>());
        cfg.viewport = Size::new(Points(1180.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start PulseHardeningFixture");
        app.wait_for("id:pulse-settings-load-error")
            .expect("Settings modal must show explicit error banner instead of infinite loading");
        app.wait_for("id:pulse-settings-retry")
            .expect("Settings modal must provide Retry button on load error");

        app.press("id:pulse-test-open-embed-secrets")
            .expect("open Embed modal with secrets");
        app.wait_for("id:pulse-dialog-embed")
            .expect("Embed dialog visible");
        let before = app.screen().texts().join(" ");
        assert!(
            before.contains("prx_live_secret_xyz987"),
            "proxy secret must be visible before guest downgrade: {before}"
        );

        app.press("id:pulse-test-downgrade-guest")
            .expect("downgrade user to guest");
        app.wait_for("pulse-guest-scrubbed-ok")
            .expect("Guest downgrade must close Embed modal and scrub all Pulse secrets");
        assert!(
            app.screen()
                .layout("id:pulse-dialog-embed")
                .expect("query embed dialog")
                .is_none(),
            "Embed modal must close immediately upon Guest downgrade"
        );
        let texts = app.screen().texts().join(" ");
        assert!(
            !texts.contains("prx_live_secret_xyz987")
                && !texts.contains("oca_live_secret_token_654")
                && !texts.contains("share.oarchat.test"),
            "Guest downgrade must scrub all plaintext Pulse secrets: {texts}"
        );
    }
}
