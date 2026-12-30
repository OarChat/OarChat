//! OarChat Pulse Native Workspace View (Shared Desktop + Tablet + Mobile Pure Rust NSH)
//! & Channel Analytics Card Renderer (with Strict Guest Redaction, P0-1).
//!
//! Quiet Precision v5.0 (Pulse v2) Design & Accessibility Guarantees:
//! - 2-tier calm header (no 3-row pill soup!): Site dropdown + static live online pulse
//!   popover + `well`-track segmented period control + single primary CTA (`+ Add Site`) +
//!   floating `⋯` popover (Desktop) / `oarchat_modal_sheet` bottom sheet (Mobile).
//! - Clean underline section navigation bar (clearly distinct from controls & filters).
//! - 6-card comparison KPI strip (`Visitors`, `Sessions`, `Pageviews`, `Bounce rate`,
//!   `Visit duration`, `Human rate`) with previous-period deltas (`%` / `pp`, inverted
//!   green on lower bounce rate), `≈` estimation cue, anomaly UV sub-counts, and ceramic
//!   `selection_border()` active state that directly switches the trend chart.
//! - Precision 2-layer 60fps trend chart (nice integer Y-axis, previous-period / total
//!   dashed overlay, Area/Bar toggle, Plausible-style dashed current tail) + integrated
//!   Traffic Purity proportional bar.
//! - Equal-height (`items_stretch`) 2×2 multi-tab breakdown cards on Desktop and single
//!   4-tab breakdown card on Mobile, with soft full-row tinted bars, strict zero-width bar
//!   when `clean_pv == 0`, and `Humans / All` crawler toggle.
//! - `>= 44pt` touch targets on mobile/touch (`vp.is_touch`), `.bounces(false)` on EVERY
//!   `scroll()`, zero hardcoded hex/rgb colors, zero raw CJK characters.

pub mod chart;
pub mod dialogs;

use crate::analytics_api;
use crate::analytics_state::{
    AnalyticsBreakdownSlot, AnalyticsChartCompare, AnalyticsChartMetric, AnalyticsChartStyle,
    AnalyticsDeviceSubDim, AnalyticsGeoSubDim, AnalyticsMobileBdTab, AnalyticsModal,
    AnalyticsSection, AnalyticsSourceSubDim,
};
use crate::state::{ClientStore, RailView, RightPanel, ViewportFlags, WorkspaceAppId};
use crate::workspace_chrome::SidebarChromeLayout;
use nsh_core::prelude::*;
use oarchat_protocol::{AnalyticsBreakdownResponse, AnalyticsCardDto, AnalyticsSiteDto};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    ContextMenuAction, FoldPosture, OarChatButtonVariant as V, OarChatScrollExt,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, oarchat_action_button, oarchat_badge,
    oarchat_button, oarchat_filter_chip, oarchat_modal_sheet, oarchat_tooltip, tide_icon, ui_card,
    ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn format_duration_compact(ms: i64) -> String {
    let secs = (ms.max(0) + 500) / 1000;
    if secs < 60 {
        format!("{secs}s")
    } else {
        let mins = secs / 60;
        let rem = secs % 60;
        format!("{mins}m {rem:02}s")
    }
}

fn format_pct_delta(cur: i64, prev: i64, invert_good: bool) -> (String, Option<bool>) {
    if prev <= 0 {
        return ("—".to_string(), None);
    }
    let pct = ((cur - prev) as f64 / (prev as f64)) * 100.0;
    let rounded = pct.abs().round() as i64;
    if rounded == 0 && pct.abs() < 0.5 {
        return ("0%".to_string(), None);
    }
    let up = pct >= 0.0;
    let good = if invert_good { !up } else { up };
    let arrow = if up { "↑" } else { "↓" };
    (format!("{arrow}{}%", rounded.max(1)), Some(good))
}

fn format_pp_delta(cur_pct: f64, prev_pct: f64, invert_good: bool) -> (String, Option<bool>) {
    let diff = cur_pct - prev_pct;
    if diff.abs() < 0.05 {
        return ("0.0pp".to_string(), None);
    }
    let up = diff >= 0.0;
    let good = if invert_good { !up } else { up };
    let arrow = if up { "↑" } else { "↓" };
    (format!("{arrow}{:.1}pp", diff.abs()), Some(good))
}

fn delta_tone_color(good: Option<bool>) -> AdaptiveColor {
    match good {
        Some(true) => P::green_text(),
        Some(false) => P::red_text(),
        None => P::ink3(),
    }
}

/// Computes the actual horizontal width available to `analytics_pane_view` after accounting for
/// the shell's Left Icon Rail, docked Apps sidebar, docked Right Inspector, or foldable hinge.
fn effective_pane_width(store: ClientStore, vp: ViewportProfile, vf: ViewportFlags) -> f32 {
    if vf.is_compact_shell {
        return vp.width.max(0.0);
    }
    let safe_h = if vp.is_touch {
        vp.chrome.safe_left.max(0.0) + vp.chrome.safe_right.max(0.0)
    } else {
        0.0
    };
    let apps_sidebar_w = if store.rail_view.get() == RailView::Apps
        && !store.apps_sidebar_collapsed.get()
        && !vf.sidebar_as_drawer
    {
        if vp.width < 900.0 { 216.0 } else { 232.0 }
    } else {
        0.0
    };
    match store.fold_geometry.get().posture {
        FoldPosture::BookVertical {
            hinge_left,
            hinge_right,
        } => {
            let left_w = (hinge_left - vp.chrome.safe_left.max(0.0) - 6.0).max(220.0);
            let gutter_w = (hinge_right - hinge_left + 12.0).max(12.0);
            let outer_w = (vp.width - safe_h).max(0.0);
            (outer_w - left_w - gutter_w - apps_sidebar_w - 8.0).max(0.0)
        }
        FoldPosture::TabletopHorizontal { .. } => {
            (vp.width - safe_h - apps_sidebar_w - 16.0).max(0.0)
        }
        FoldPosture::Flat => {
            let rail_w = SidebarChromeLayout::resolve(&vp).rail_width;
            let right_panel_w = if !vf.right_panel_as_overlay {
                match store.right_panel.get() {
                    RightPanel::None => 0.0,
                    RightPanel::Pinned => 364.0 + 8.0,
                    RightPanel::ChannelNotebook => 400.0 + 8.0,
                    RightPanel::ChannelSettings => 344.0 + 8.0,
                    _ => 320.0 + 8.0,
                }
            } else {
                0.0
            };
            (vp.width - safe_h - rail_w - apps_sidebar_w - right_panel_w - 8.0).max(0.0)
        }
    }
}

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
        let vf = store.viewport_flags_memo.get();
        let is_touch = vp.is_touch;
        let is_mobile_shell = vf.is_compact_shell;
        let pane_w = effective_pane_width(store, vp, vf);
        let is_compact = pane_w < 760.0 || is_touch || is_mobile_shell;
        let an = store.analytics;
        let sites = an.sites.get();
        let active_site = an.active_site();
        let is_admin = store.is_workspace_admin_or_owner();

        let header = if is_mobile_shell {
            render_mobile_header(store, vp, active_site.as_ref())
        } else {
            render_desktop_header(store, vp, is_compact, active_site.as_ref(), is_admin)
        };
        let tab_bar = render_section_tabs(store, vp, active_site.as_ref(), is_mobile_shell);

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
                AnalyticsSection::Overview => {
                    render_overview_section(store, vp, pane_w, is_compact, is_mobile_shell)
                }
                AnalyticsSection::Quality => render_quality_section(store, vp, is_compact),
                AnalyticsSection::AdGuard => render_adguard_section(store, vp, is_admin),
                AnalyticsSection::Funnels => render_funnels_section(store, vp, is_admin),
                AnalyticsSection::Vitals => render_vitals_section(store, vp, is_compact),
                AnalyticsSection::Visitors => render_visitors_section(store, vp),
                AnalyticsSection::Ranking => render_ranking_section(store),
                AnalyticsSection::SelfCheck => render_self_check_section(store),
            }
        };

        let dbip_attr = an.geoip_attribution.get();
        let base_pad = if is_compact { 12.0 } else { 18.0 };
        let mut sc_inner = ui_col(12.0)
            .w_full()
            .pt(px(if is_mobile_shell { 10.0 } else { 14.0 }))
            .pl(px(base_pad + vp.chrome.safe_left))
            .pr(px(base_pad + vp.chrome.safe_right))
            .pb(px(base_pad + vp.chrome.safe_bottom));

        if is_mobile_shell && !sites.is_empty() {
            sc_inner = sc_inner.child(render_period_segmented_control(store, vp, true));
        }
        sc_inner = sc_inner.child(content);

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
            .bg(if is_mobile_shell {
                P::canvas()
            } else {
                P::surface()
            })
            .child(header)
            .child(tab_bar)
            .child(ui_divider())
            .child(sc)
            .child(render_overlays(
                store,
                vp,
                pane_w,
                is_mobile_shell,
                is_admin,
                &sites,
                active_site.as_ref(),
            ))
    });

    // Mount modal overlay as a sibling of `root` inside the full-size `relative()` container
    // so dialogs get full viewport height AND aren't destroyed by pane refreshes (Critical #5).
    view()
        .relative()
        .size_full()
        .child(root)
        .child(dialogs::render_analytics_modal(store))
}

fn render_period_segmented_control(store: ClientStore, vp: ViewportProfile, mobile: bool) -> View {
    let an = store.analytics;
    let cur_period = an.period.get();
    let periods = [
        ("today", "pulsePeriodToday"),
        (
            "24h",
            if mobile {
                "pulsePeriod24hShort"
            } else {
                "pulsePeriod24h"
            },
        ),
        ("7d", "pulsePeriod7d"),
        ("30d", "pulsePeriod30d"),
        ("90d", "pulsePeriod90d"),
    ];
    let btn_h = if vp.is_touch || mobile { 44.0 } else { 26.0 };
    let mut track = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(if mobile { R::MD } else { R::SM }))
        .bg(P::well());
    if mobile {
        track = track.w_full();
    }
    for (code, lbl_k) in periods {
        let active = cur_period == code;
        let mut btn = ui_pressable(&format!("pulse-period-{code}"), move || {
            if an.period.get_untracked() != code {
                an.period.set(code.to_string());
                an.chart_hover_idx.set(None);
                analytics_api::refresh_active_section(store);
            }
        })
        .h(px(btn_h))
        .px(px(if mobile { 4.0 } else { 9.0 }))
        .rounded(px(R::XS))
        .items_center()
        .justify_center()
        .bg(if active {
            P::active_pill()
        } else {
            P::transparent()
        })
        .child(ui_txt(
            store.tr(lbl_k),
            T::CAPTION,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink2() },
        ));
        if mobile {
            btn = btn.flex_1().min_w(px(0.0));
        }
        if active {
            btn = btn.shadow_2xs();
        } else {
            btn = btn.hover(|s| s.bg(P::subtle()));
        }
        let _ = vp;
        track = track.child(btn);
    }
    track
}

fn render_desktop_header(
    store: ClientStore,
    vp: ViewportProfile,
    is_compact: bool,
    active_site: Option<&AnalyticsSiteDto>,
    is_admin: bool,
) -> View {
    let an = store.analytics;
    let is_touch = vp.is_touch;
    let min_h = if is_touch { 44.0 } else { 32.0 };
    let vf = store.viewport_flags_memo.get();
    let in_apps_shell = store.rail_view.get() == RailView::Apps;

    let mut left_row = ui_row(8.0).items_center().flex_wrap();
    if in_apps_shell && vf.sidebar_as_drawer {
        left_row = left_row.child(
            ui_pressable("apps-back-to-hub-btn", move || {
                store.dismiss_workspace_app_transient_overlays(false);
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
        .child(tide_icon(I::TrendingUp, 16.5, P::accent()))
        .child(ui_txt(
            store.tr("pulseTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ));

    if let Some(site) = active_site {
        let initial = site
            .name
            .chars()
            .next()
            .unwrap_or('P')
            .to_uppercase()
            .to_string();
        let site_trigger = ui_pressable("pulse-site-switcher-btn", move || {
            let next = !an.site_menu_open.get_untracked();
            an.dismiss_popovers();
            an.site_menu_open.set(next);
        })
        .min_h(px(min_h))
        .px(px(9.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(if an.site_menu_open.get() {
            P::accent_border()
        } else {
            P::line()
        })
        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(P::accent_soft())
                .items_center()
                .justify_center()
                .child(ui_txt(initial, T::MICRO, FontWeight::BOLD, P::accent())),
        )
        .child(ui_txt(
            site.name.clone(),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(tide_icon(I::ChevronDown, 13.0, P::ink3()));
        left_row = left_row.child(site_trigger);

        // Calm static live online pill (clicking opens 30-min real-time pulse spark popover)
        let live_cnt = an
            .overview
            .with(|o| o.as_ref().map(|x| x.online_now))
            .unwrap_or(site.online_now);
        let live_pill = ui_pressable("pulse-realtime-pill", move || {
            let next = !an.realtime_popover_open.get_untracked();
            an.dismiss_popovers();
            an.realtime_popover_open.set(next);
        })
        .min_h(px(if is_touch { 44.0 } else { 26.0 }))
        .px(px(9.0))
        .rounded(px(R::FULL))
        .bg(P::green_soft())
        .border_1()
        .border_color(if an.realtime_popover_open.get() {
            P::green_border()
        } else {
            P::transparent()
        })
        .hover(|s| s.border_color(P::green_border()))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .child(
            view()
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(R::FULL))
                .bg(P::green_dot()),
        )
        .child(
            ui_txt(
                format!("{} {}", live_cnt, store.tr("pulseKpiOnline")),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::green_text(),
            )
            .tabular_nums(),
        );
        left_row = left_row.child(live_pill);
    }

    let mut actions = ui_row(6.0).items_center().flex_wrap();
    if active_site.is_some() {
        actions = actions.child(render_period_segmented_control(store, vp, false));
    }
    if in_apps_shell {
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
            an.dismiss_popovers();
            analytics_api::hydrate_analytics(store, true);
        })
        .min_w(px(min_h))
        .min_h(px(min_h))
        .px(px(8.0))
        .rounded(px(R::SM))
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(store.t("pulseRefresh")))
        .child(tide_icon(I::RefreshCw, 14.5, P::ink2())),
    );
    // Quiet Precision v5.0: reserve Primary CTA for at most ONE button per viewport
    // (empty state renders `pulse-empty-add` Primary).
    if is_admin && active_site.is_some() {
        let header_add_variant =
            if an.modal.get() != AnalyticsModal::None || store.overlay.get().is_some() {
                V::Secondary
            } else {
                V::Primary
            };
        actions = actions.child(oarchat_button(
            "pulse-add-site-btn",
            store.tr("pulseAddSite"),
            header_add_variant,
            vp,
            move || {
                an.dismiss_popovers();
                an.modal.set(AnalyticsModal::CreateSite);
            },
        ));
    }
    if active_site.is_some() {
        actions = actions.child(
            ui_pressable("pulse-more-actions-btn", move || {
                let next = !an.more_menu_open.get_untracked();
                an.dismiss_popovers();
                an.more_menu_open.set(next);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .px(px(8.0))
            .rounded(px(R::SM))
            .border_1()
            .border_color(if an.more_menu_open.get() {
                P::accent_border()
            } else {
                P::line()
            })
            .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(store.t("pulseMoreActions")))
            .child(tide_icon(I::MoreHoriz, 15.5, P::ink2())),
        );
    }

    let h_pad = if is_compact { 14.0 } else { 18.0 };
    view()
        .w_full()
        .bg(P::surface())
        .pl(px(h_pad + vp.chrome.safe_left))
        .pr(px(h_pad + vp.chrome.safe_right))
        .pt(px((if is_touch { 10.0 } else { 12.0 }) + vp.chrome.safe_top))
        .pb(px(8.0))
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.0))
        .child(left_row)
        .child(actions)
}

fn render_mobile_header(
    store: ClientStore,
    vp: ViewportProfile,
    active_site: Option<&AnalyticsSiteDto>,
) -> View {
    let an = store.analytics;
    let back_btn = ui_pressable("pulse-mobile-back", move || {
        an.dismiss_popovers();
        store.pop_mobile_screen(move || {
            if !store.step_back_workspace_app() {
                store.rail_view.set(RailView::Home);
            }
        });
    })
    .flex_shrink_0()
    .min_w(px(44.0))
    .min_h(px(44.0))
    .items_center()
    .justify_center()
    .rounded(px(R::MD))
    .child(tide_icon(I::ArrowLeft, 20.0, P::ink()));

    let center = if let Some(site) = active_site {
        let live_cnt = an
            .overview
            .with(|o| o.as_ref().map(|x| x.online_now))
            .unwrap_or(site.online_now);
        ui_pressable("pulse-site-switcher-btn", move || {
            an.dismiss_popovers();
            an.site_menu_open.set(true);
        })
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .min_h(px(44.0))
        .px(px(10.0))
        .rounded(px(R::MD))
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(1.0))
        .child(
            ui_row(4.0)
                .max_w_full()
                .items_center()
                .child(
                    ui_txt(
                        site.name.clone(),
                        T::BODY_MOBILE,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .min_w(px(0.0))
                    .truncate(),
                )
                .child(tide_icon(I::ChevronDown, 13.0, P::ink3()).flex_shrink_0()),
        )
        .child(
            ui_row(5.0)
                .items_center()
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::green_dot()),
                )
                .child(
                    ui_txt(
                        format!("{} {}", live_cnt, store.tr("pulseKpiOnline")),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::green_text(),
                    )
                    .tabular_nums(),
                ),
        )
    } else {
        view()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .min_h(px(44.0))
            .items_center()
            .justify_center()
            .child(
                ui_txt(
                    store.tr("pulseTitle"),
                    T::BODY_MOBILE,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .truncate(),
            )
    };

    let more_btn = ui_pressable("pulse-more-actions-btn", move || {
        an.dismiss_popovers();
        an.more_menu_open.set(true);
    })
    .flex_shrink_0()
    .min_w(px(44.0))
    .min_h(px(44.0))
    .items_center()
    .justify_center()
    .rounded(px(R::MD))
    .child(tide_icon(I::MoreHoriz, 19.0, P::ink()));

    view()
        .w_full()
        .bg(P::surface())
        .pl(px(8.0 + vp.chrome.safe_left))
        .pr(px(8.0 + vp.chrome.safe_right))
        .pt(px(6.0 + vp.chrome.safe_top))
        .pb(px(4.0))
        .flex_row()
        .items_center()
        .justify_between()
        .child(back_btn)
        .child(center)
        .child(more_btn)
}

fn render_section_tabs(
    store: ClientStore,
    vp: ViewportProfile,
    active_site: Option<&AnalyticsSiteDto>,
    is_mobile_shell: bool,
) -> View {
    let an = store.analytics;
    let cur = an.section.get();
    let shadow_active = active_site.is_some_and(|s| s.shadow_days_remaining > 0);
    let tabs = [
        (AnalyticsSection::Overview, "pulseTabOverview", "overview"),
        (AnalyticsSection::Quality, "pulseTabQuality", "quality"),
        (AnalyticsSection::AdGuard, "pulseTabAdguard", "adguard"),
        (AnalyticsSection::Funnels, "pulseTabFunnels", "funnels"),
        (AnalyticsSection::Vitals, "pulseTabVitals", "vitals"),
        (AnalyticsSection::Visitors, "pulseTabVisitors", "visitors"),
        (AnalyticsSection::Ranking, "pulseTabRanking", "ranking"),
        (
            AnalyticsSection::SelfCheck,
            "pulseTabSelfCheck",
            "selfcheck",
        ),
    ];
    let h_pad = if is_mobile_shell { 12.0 } else { 18.0 };
    let tab_h = if vp.is_touch { 44.0 } else { 34.0 };
    let mut row = ui_row(2.0)
        .pl(px(h_pad + vp.chrome.safe_left))
        .pr(px(h_pad + vp.chrome.safe_right));

    for (sec, lbl_k, slug) in tabs {
        let active = cur == sec;
        let mut label_row = ui_row(5.0).items_center().child(ui_txt(
            store.tr(lbl_k),
            T::SUBHEAD,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink3() },
        ));
        if sec == AnalyticsSection::AdGuard && shadow_active {
            label_row = label_row.child(
                view()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::amber()),
            );
        }
        let tab_btn = ui_pressable(&format!("pulse-tab-{slug}"), move || {
            an.dismiss_popovers();
            an.section.set(sec);
            analytics_api::refresh_active_section(store);
        })
        .relative()
        .h(px(tab_h))
        .px(px(10.0))
        .items_center()
        .justify_center()
        .child(label_row)
        .child(
            view()
                .absolute()
                .bottom(px(0.0))
                .left(px(8.0))
                .right(px(8.0))
                .h(px(2.0))
                .rounded(px(2.0))
                .bg(if active {
                    P::accent()
                } else {
                    P::transparent()
                }),
        );
        row = row.child(tab_btn);
    }

    view()
        .w_full()
        .bg(P::surface())
        .child(scroll().w_full().horizontal().bounces(false).child(row))
}

fn render_overlays(
    store: ClientStore,
    vp: ViewportProfile,
    pane_w: f32,
    is_mobile_shell: bool,
    is_admin: bool,
    sites: &[AnalyticsSiteDto],
    active_site: Option<&AnalyticsSiteDto>,
) -> View {
    let an = store.analytics;
    let site_open = an.site_menu_open.get();
    let more_open = an.more_menu_open.get();
    let rt_open = an.realtime_popover_open.get();
    if !site_open && !more_open && !rt_open {
        return view();
    }

    let has_rendered_overlay = if is_mobile_shell {
        site_open || more_open
    } else {
        site_open || (active_site.is_some() && (rt_open || more_open))
    };
    if !has_rendered_overlay {
        if is_mobile_shell && rt_open {
            an.realtime_popover_open.set(false);
        }
        if !is_mobile_shell && active_site.is_none() {
            if rt_open {
                an.realtime_popover_open.set(false);
            }
            if more_open {
                an.more_menu_open.set(false);
            }
        }
        return view();
    }

    on_key_with(
        "Escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            pass_through: true,
            ..Default::default()
        },
        move |_| {
            if !store.is_escape_consumed_untracked()
                && store.has_mounted_pulse_popover_untracked()
                && !store.has_mounted_pulse_modal_untracked()
                && store.overlay.with_untracked(Option::is_none)
                && !store.workspace_menu_open.get_untracked()
                && !store.command_palette_open.get_untracked()
            {
                an.dismiss_popovers();
                store.mark_escape_consumed();
            }
        },
    );

    if is_mobile_shell {
        if site_open {
            let mut actions: Vec<ContextMenuAction> = sites
                .iter()
                .map(|s| ContextMenuAction {
                    id: format!("site:{}", s.id),
                    label: format!("{} ({})", s.name, s.online_now),
                    danger: false,
                    divider_before: false,
                })
                .collect();
            if is_admin {
                actions.push(ContextMenuAction {
                    id: "__create_site__".to_string(),
                    label: store.t("pulseAddSite").to_string(),
                    danger: false,
                    divider_before: !actions.is_empty(),
                });
            }
            return oarchat_modal_sheet(
                "pulse-mobile-site-sheet",
                store.t("pulseSwitchSiteTitle"),
                &actions,
                store.t("pulseSettingsCancel"),
                vp,
                move |sel| {
                    an.dismiss_popovers();
                    if sel == "__create_site__" {
                        an.modal.set(AnalyticsModal::CreateSite);
                    } else if let Some(sid) = sel.strip_prefix("site:")
                        && an.active_site_id.get_untracked().as_deref() != Some(sid)
                    {
                        an.clear_site_scoped_data();
                        an.active_site_id.set(Some(sid.to_string()));
                        analytics_api::refresh_active_section(store);
                    }
                },
                move || an.dismiss_popovers(),
            );
        }
        if more_open {
            let mut actions = Vec::new();
            if active_site.is_some() {
                actions.push(ContextMenuAction {
                    id: "embed".to_string(),
                    label: store.t("pulseEmbedTitle").to_string(),
                    danger: false,
                    divider_before: false,
                });
                actions.push(ContextMenuAction {
                    id: "share_channel".to_string(),
                    label: store.t("pulseShareChannelTitle").to_string(),
                    danger: false,
                    divider_before: false,
                });
                actions.push(ContextMenuAction {
                    id: "public_share".to_string(),
                    label: store.t("pulseSharePublicTitle").to_string(),
                    danger: false,
                    divider_before: false,
                });
                if is_admin {
                    actions.push(ContextMenuAction {
                        id: "settings".to_string(),
                        label: store.t("pulseSettingsTitle").to_string(),
                        danger: false,
                        divider_before: true,
                    });
                    actions.push(ContextMenuAction {
                        id: "tokens".to_string(),
                        label: store.t("pulseApiTokensTitle").to_string(),
                        danger: false,
                        divider_before: false,
                    });
                }
            }
            if is_admin {
                actions.push(ContextMenuAction {
                    id: "create_site".to_string(),
                    label: store.t("pulseAddSite").to_string(),
                    danger: false,
                    divider_before: !actions.is_empty(),
                });
            }
            actions.push(ContextMenuAction {
                id: "refresh".to_string(),
                label: store.t("pulseRefresh").to_string(),
                danger: false,
                divider_before: true,
            });
            return oarchat_modal_sheet(
                "pulse-mobile-more-sheet",
                store.t("pulseMoreActions"),
                &actions,
                store.t("pulseSettingsCancel"),
                vp,
                move |sel| {
                    an.dismiss_popovers();
                    match sel.as_str() {
                        "embed" => {
                            analytics_api::load_site_settings_for_modal(store);
                            an.modal.set(AnalyticsModal::Embed);
                        }
                        "share_channel" => batch(|| {
                            an.share_card_kind.set("snapshot".to_string());
                            an.share_visitor_id.set(None);
                            an.modal.set(AnalyticsModal::ShareChannel);
                        }),
                        "public_share" => an.modal.set(AnalyticsModal::PublicShare),
                        "settings" => {
                            an.open_settings_draft();
                            analytics_api::load_site_settings_for_modal(store);
                        }
                        "tokens" => {
                            analytics_api::load_api_tokens(store);
                            an.modal.set(AnalyticsModal::ApiTokens);
                        }
                        "create_site" => an.modal.set(AnalyticsModal::CreateSite),
                        "refresh" => analytics_api::hydrate_analytics(store, true),
                        _ => {}
                    }
                },
                move || an.dismiss_popovers(),
            );
        }
        if rt_open {
            an.realtime_popover_open.set(false);
        }
        return view();
    }

    // Desktop floating popovers with outside-click backdrop dismissal (zero header layout jump!)
    let backdrop = view()
        .test_id("pulse-popover-backdrop")
        .absolute()
        .inset_0()
        .on_press(move |_: &()| an.dismiss_popovers());
    let row_h = if vp.is_touch { 44.0 } else { 32.0 };

    if site_open {
        let active_id = active_site.map(|s| s.id.as_str());
        let mut site_rows = ui_col(2.0).w_full();
        for s in sites {
            let sid = s.id.clone();
            let selected = active_id == Some(sid.as_str());
            site_rows = site_rows.child(
                ui_pressable(&format!("pulse-site-{}", s.id), move || {
                    an.dismiss_popovers();
                    if an.active_site_id.get_untracked().as_deref() != Some(sid.as_str()) {
                        an.clear_site_scoped_data();
                        an.active_site_id.set(Some(sid.clone()));
                        analytics_api::refresh_active_section(store);
                    }
                })
                .w_full()
                .min_h(px(row_h))
                .px(px(9.0))
                .rounded(px(R::SM))
                .bg(if selected {
                    P::accent_soft()
                } else {
                    P::transparent()
                })
                .hover(|st| st.bg(P::subtle()))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    ui_txt(
                        s.name.clone(),
                        T::CAPTION,
                        if selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if selected { P::accent() } else { P::ink() },
                    )
                    .truncate(),
                )
                .child(
                    ui_txt(
                        format!("{} {}", s.online_now, store.tr("pulseKpiOnline")),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .tabular_nums(),
                ),
            );
        }
        let site_scroll = scroll()
            .w_full()
            .max_h(px(280.0))
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(site_rows);
        let mut col = ui_col(2.0).w_full().child(site_scroll);
        if is_admin {
            col = col.child(ui_divider()).child(
                ui_pressable("pulse-site-menu-add", move || {
                    an.dismiss_popovers();
                    an.modal.set(AnalyticsModal::CreateSite);
                })
                .w_full()
                .min_h(px(row_h))
                .px(px(9.0))
                .rounded(px(R::SM))
                .hover(|st| st.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .child(tide_icon(I::Plus, 13.5, P::accent()))
                .child(ui_txt(
                    store.tr("pulseAddSite"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::accent(),
                )),
            );
        }
        let site_w = (pane_w - 24.0).clamp(0.0, 248.0);
        let site_left = (pane_w - site_w - 12.0).clamp(12.0, 120.0);
        let card = view()
            .test_id("pulse-site-popover")
            .absolute()
            .top(px(50.0))
            .left(px(site_left))
            .w(px(site_w))
            .p(px(6.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(col);
        return view().absolute().inset_0().child(backdrop).child(card);
    }

    if rt_open && active_site.is_some() {
        let (rt_pv_30m, spark) = an.overview.with(|o| {
            o.as_ref()
                .map(|x| (x.rt_pv_30m, x.rt_spark.clone()))
                .unwrap_or((0, Vec::new()))
        });
        let max_v = spark.iter().copied().max().unwrap_or(1).max(1) as f32;
        let mut bars = view()
            .w_full()
            .h(px(42.0))
            .flex_row()
            .items_end()
            .gap(px(3.0));
        if spark.is_empty() {
            bars = bars.items_center().justify_center().child(ui_txt(
                "—",
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        } else {
            for v in spark {
                let bh = if v <= 0 {
                    3.0
                } else {
                    ((v as f32 / max_v) * 38.0).max(5.0)
                };
                bars = bars.child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(bh))
                        .rounded(px(2.0))
                        .bg(if v <= 0 { P::well() } else { P::green() }),
                );
            }
        }
        let rt_w = (pane_w - 24.0).clamp(0.0, 276.0);
        let rt_left = (pane_w - rt_w - 12.0).clamp(12.0, 220.0);
        let rt_card = view()
            .test_id("pulse-realtime-popover")
            .absolute()
            .top(px(50.0))
            .left(px(rt_left))
            .w(px(rt_w))
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .flex_col()
            .gap(px(8.0))
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(ui_txt(
                        store.tr("pulseRealtimeTitle"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(
                        view()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(R::FULL))
                            .bg(P::green_soft())
                            .child(
                                ui_txt(
                                    format!("{rt_pv_30m} PV"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::green_text(),
                                )
                                .tabular_nums(),
                            ),
                    ),
            )
            .child(bars)
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(ui_txt(
                        store.tr("pulseRealtimeAgo"),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(ui_txt(
                        store.tr("pulseRealtimeNow"),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
        return view().absolute().inset_0().child(backdrop).child(rt_card);
    }

    if !more_open || active_site.is_none() {
        return view();
    }

    // Desktop `⋯` More Actions Popover
    let menu_item = |id: &'static str, icon: I, label: String, on_click: Box<dyn Fn()>| {
        ui_pressable(id, on_click)
            .w_full()
            .min_h(px(row_h))
            .px(px(10.0))
            .rounded(px(R::SM))
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(tide_icon(icon, 14.0, P::ink2()))
            .child(ui_txt(label, T::CAPTION, FontWeight::MEDIUM, P::ink()))
    };

    let mut menu = ui_col(2.0)
        .w_full()
        .child(menu_item(
            "pulse-act-embed",
            I::Code,
            store.tr("pulseEmbedTitle"),
            Box::new(move || {
                an.dismiss_popovers();
                analytics_api::load_site_settings_for_modal(store);
                an.modal.set(AnalyticsModal::Embed);
            }),
        ))
        .child(menu_item(
            "pulse-act-share-ch",
            I::Share,
            store.tr("pulseShareChannelTitle"),
            Box::new(move || {
                batch(|| {
                    an.share_card_kind.set("snapshot".to_string());
                    an.share_visitor_id.set(None);
                    an.dismiss_popovers();
                    an.modal.set(AnalyticsModal::ShareChannel);
                });
            }),
        ))
        .child(menu_item(
            "pulse-act-pub-share",
            I::Globe,
            store.tr("pulseSharePublicTitle"),
            Box::new(move || {
                an.dismiss_popovers();
                an.modal.set(AnalyticsModal::PublicShare);
            }),
        ));

    if is_admin {
        menu = menu
            .child(ui_divider())
            .child(menu_item(
                "pulse-act-settings",
                I::Settings,
                store.tr("pulseSettingsTitle"),
                Box::new(move || {
                    an.open_settings_draft();
                    analytics_api::load_site_settings_for_modal(store);
                }),
            ))
            .child(menu_item(
                "pulse-act-tokens",
                I::KeyRound,
                store.tr("pulseApiTokensTitle"),
                Box::new(move || {
                    an.dismiss_popovers();
                    analytics_api::load_api_tokens(store);
                    an.modal.set(AnalyticsModal::ApiTokens);
                }),
            ));
    }

    let more_card = view()
        .test_id("pulse-more-popover")
        .absolute()
        .top(px(50.0))
        .right(px(18.0))
        .w(px(236.0))
        .p(px(6.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(menu);

    view().absolute().inset_0().child(backdrop).child(more_card)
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
        let empty_add_var = if store.analytics.modal.get() != AnalyticsModal::None
            || store.overlay.get().is_some()
        {
            V::Secondary
        } else {
            V::Primary
        };
        card = card.child(oarchat_button(
            "pulse-empty-add",
            store.tr("pulseAddSite"),
            empty_add_var,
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
        .child(
            ui_txt(value, T::TITLE_LG, FontWeight::SEMIBOLD, accent_col)
                .letter_spacing(px(T::TRACKING_TITLE_LG_PX))
                .tabular_nums(),
        )
        .child(ui_txt(sub, T::CAPTION, FontWeight::NORMAL, P::ink3()).tabular_nums())
}

#[allow(clippy::too_many_arguments)]
fn comparison_kpi_card(
    id: &'static str,
    approx: bool,
    value: String,
    delta_text: Option<(String, Option<bool>)>,
    label: String,
    extra: Option<String>,
    compare_line: String,
    active: bool,
    on_select: Option<Box<dyn Fn()>>,
) -> View {
    let mut val_row = ui_row(5.0).items_baseline();
    if approx {
        val_row = val_row.child(ui_txt("≈", T::TITLE, FontWeight::MEDIUM, P::ink3()));
    }
    val_row = val_row.child(
        ui_txt(value, T::TITLE_LG, FontWeight::BOLD, P::ink())
            .letter_spacing(px(T::TRACKING_TITLE_LG_PX))
            .tabular_nums()
            .truncate(),
    );
    if let Some((dt, tone)) = delta_text {
        val_row = val_row.child(
            ui_txt(dt, T::MICRO, FontWeight::SEMIBOLD, delta_tone_color(tone)).tabular_nums(),
        );
    }

    let mut name_row =
        ui_row(4.0)
            .items_center()
            .child(ui_txt(label, T::CAPTION, FontWeight::MEDIUM, P::ink2()));
    if let Some(ex) = extra {
        name_row = name_row.child(
            ui_txt(ex, T::MICRO, FontWeight::NORMAL, P::ink3())
                .tabular_nums()
                .truncate(),
        );
    }

    let inner = ui_col(3.0).w_full().child(val_row).child(name_row).child(
        ui_txt(compare_line, T::MICRO, FontWeight::NORMAL, P::ink3())
            .tabular_nums()
            .truncate(),
    );

    let border_col = if active {
        P::selection_border()
    } else {
        P::line()
    };

    if let Some(cb) = on_select {
        let mut card = ui_pressable(id, cb)
            .relative()
            .flex_1()
            .min_w(px(124.0))
            .p(px(11.0))
            .rounded(px(R::MD))
            .bg(if active {
                P::selection_card_bg()
            } else {
                P::surface()
            })
            .border_1()
            .border_color(border_col)
            .hover(move |s| {
                if active {
                    s.border_color(P::selection_border())
                } else {
                    s.bg(P::subtle()).border_color(P::line_strong())
                }
            })
            .overflow_hidden()
            .child(inner);
        if active {
            card = card.child(
                view()
                    .absolute()
                    .top(px(0.0))
                    .left(px(0.0))
                    .right(px(0.0))
                    .h(px(2.0))
                    .bg(P::accent()),
            );
        }
        card
    } else {
        view()
            .test_id(id)
            .flex_1()
            .min_w(px(124.0))
            .p(px(11.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(inner)
    }
}

fn build_purity_bar(
    clean_pv: i64,
    crawler_pv: i64,
    suspect_pv: i64,
    bot_pv: i64,
    total_pv: i64,
    full_width: bool,
) -> View {
    let denom = total_pv.max(1) as f32;
    let w_clean = (clean_pv as f32 / denom).clamp(0.0, 1.0);
    let w_crawl = (crawler_pv as f32 / denom).clamp(0.0, 1.0);
    let w_susp = (suspect_pv as f32 / denom).clamp(0.0, 1.0);
    let w_bot = (bot_pv as f32 / denom).clamp(0.0, 1.0);

    let mut bar = view()
        .h(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden()
        .flex_row()
        .gap(px(1.5));
    bar = if full_width {
        bar.w_full()
    } else {
        bar.w(px(210.0))
    };
    if clean_pv > 0 {
        bar = bar.child(view().w(relative(w_clean)).h_full().bg(P::accent()));
    }
    if crawler_pv > 0 {
        bar = bar.child(view().w(relative(w_crawl)).h_full().bg(P::purple()));
    }
    if suspect_pv > 0 {
        bar = bar.child(view().w(relative(w_susp)).h_full().bg(P::amber()));
    }
    if bot_pv > 0 {
        bar = bar.child(view().w(relative(w_bot)).h_full().bg(P::red()));
    }
    bar
}

fn render_overview_section(
    store: ClientStore,
    vp: ViewportProfile,
    pane_w: f32,
    is_compact: bool,
    is_mobile_shell: bool,
) -> View {
    let an = store.analytics;
    let Some(ov) = an.overview.get() else {
        return view().child(ui_txt(
            store.tr("pulseLoading"),
            T::SUBHEAD,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    };
    let active_site = an.active_site();
    let is_consent_free = active_site.as_ref().is_some_and(|s| s.consent_free);
    let approx_dedup = ov.sampled || (is_consent_free && !matches!(ov.period.as_str(), "today"));

    let mut col = ui_col(12.0).w_full();

    // Active cross-filter chips
    let filters = an.cross_filters.get();
    if !filters.is_empty() {
        let mut frow = ui_row(6.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .child(ui_txt(
                store.tr("pulseFilterLabel"),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::ink3(),
            ));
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

    // 6-Card Comparison KPI Strip (6x1 on wide desktop, 3x2 on medium, 2x3 on compact/mobile)
    let cur_m = an.chart_metric.get();
    let cmp_prefix = store.tr("pulseComparePrefix");
    let no_prior = store.tr("pulseNoPriorData");
    let prev = ov.prev.as_ref();

    let non_human_uv = ov.bot_uv + ov.crawler_uv;
    let uv_extra = if ov.suspect_uv > 0 && non_human_uv > 0 {
        Some(format!(
            "+{}{}·+{}{}",
            chart::format_compact_num(ov.suspect_uv),
            store.tr("pulseVerdictSuspect"),
            chart::format_compact_num(non_human_uv),
            store.tr("pulseVerdictCrawler"),
        ))
    } else if non_human_uv > 0 {
        Some(format!(
            "+{} {}",
            chart::format_compact_num(non_human_uv),
            store.tr("pulseVerdictCrawler"),
        ))
    } else if ov.suspect_uv > 0 {
        Some(format!(
            "+{} {}",
            chart::format_compact_num(ov.suspect_uv),
            store.tr("pulseVerdictSuspect"),
        ))
    } else {
        None
    };

    let c1 = comparison_kpi_card(
        "pulse-kpi-uv",
        approx_dedup,
        chart::format_compact_num(ov.uv),
        prev.map(|p| format_pct_delta(ov.uv, p.uv, false)),
        store.tr("pulseKpiVisitors"),
        uv_extra,
        prev.map_or_else(
            || no_prior.clone(),
            |p| format!("{cmp_prefix} {}", chart::format_compact_num(p.uv)),
        ),
        cur_m == AnalyticsChartMetric::Uv,
        Some(Box::new(move || {
            an.chart_metric.set(AnalyticsChartMetric::Uv);
            if an.chart_compare.get_untracked() == AnalyticsChartCompare::Total {
                an.chart_compare.set(AnalyticsChartCompare::Prev);
            }
        })),
    );
    let c2 = comparison_kpi_card(
        "pulse-kpi-sessions",
        approx_dedup,
        chart::format_compact_num(ov.sessions),
        prev.map(|p| format_pct_delta(ov.sessions, p.sessions, false)),
        store.tr("pulseKpiSessionsLabel"),
        None,
        prev.map_or_else(
            || no_prior.clone(),
            |p| format!("{cmp_prefix} {}", chart::format_compact_num(p.sessions)),
        ),
        cur_m == AnalyticsChartMetric::Sessions,
        Some(Box::new(move || {
            an.chart_metric.set(AnalyticsChartMetric::Sessions);
            if an.chart_compare.get_untracked() == AnalyticsChartCompare::Total {
                an.chart_compare.set(AnalyticsChartCompare::Prev);
            }
        })),
    );
    let c3 = comparison_kpi_card(
        "pulse-kpi-pv",
        false,
        chart::format_compact_num(ov.clean_pv),
        prev.map(|p| format_pct_delta(ov.clean_pv, p.clean_pv, false)),
        store.tr("pulseKpiPageviews"),
        None,
        prev.map_or_else(
            || {
                format!(
                    "{} {}",
                    store.tr("pulseKpiTotalPv"),
                    chart::format_compact_num(ov.pv)
                )
            },
            |p| format!("{cmp_prefix} {}", chart::format_compact_num(p.clean_pv)),
        ),
        cur_m == AnalyticsChartMetric::CleanPv,
        Some(Box::new(move || {
            an.chart_metric.set(AnalyticsChartMetric::CleanPv);
        })),
    );
    let bounce_pct = ov.bounce_engaged_ratio * 100.0;
    let c4 = comparison_kpi_card(
        "pulse-kpi-bounce",
        false,
        if ov.sessions > 0 {
            format!("{bounce_pct:.1}%")
        } else {
            "—".to_string()
        },
        prev.map(|p| {
            if ov.sessions > 0 && p.sessions > 0 {
                format_pp_delta(bounce_pct, p.bounce_engaged_ratio * 100.0, true)
            } else {
                ("—".to_string(), None)
            }
        }),
        store.tr("pulseKpiBounceShort"),
        None,
        prev.filter(|p| ov.sessions > 0 && p.sessions > 0)
            .map_or_else(
                || no_prior.clone(),
                |p| format!("{cmp_prefix} {:.1}%", p.bounce_engaged_ratio * 100.0),
            ),
        false,
        None,
    );
    let c5 = comparison_kpi_card(
        "pulse-kpi-duration",
        false,
        format_duration_compact(ov.avg_engaged_ms),
        prev.map(|p| format_pct_delta(ov.avg_engaged_ms, p.avg_engaged_ms, false)),
        store.tr("pulseKpiDuration"),
        None,
        prev.map_or_else(
            || no_prior.clone(),
            |p| format!("{cmp_prefix} {}", format_duration_compact(p.avg_engaged_ms)),
        ),
        false,
        None,
    );
    let clean_pct = ov.clean_ratio * 100.0;
    let c6 = comparison_kpi_card(
        "pulse-kpi-human-rate",
        false,
        if ov.pv > 0 {
            format!("{clean_pct:.1}%")
        } else {
            "—".to_string()
        },
        prev.map(|p| {
            if ov.pv > 0 && p.pv > 0 {
                format_pp_delta(clean_pct, p.clean_ratio * 100.0, false)
            } else {
                ("—".to_string(), None)
            }
        }),
        store.tr("pulseKpiHumanRate"),
        None,
        match prev {
            Some(p) if ov.pv > 0 && p.pv > 0 => {
                format!("{cmp_prefix} {:.1}%", p.clean_ratio * 100.0)
            }
            Some(_) => no_prior.clone(),
            None if ov.pv > 0 => format!(
                "{} {:.1}%",
                store.tr("pulseKpiRiskRate"),
                ov.risk_ratio * 100.0
            ),
            None => no_prior.clone(),
        },
        cur_m == AnalyticsChartMetric::RiskPv,
        Some(Box::new(move || {
            an.chart_metric.set(AnalyticsChartMetric::RiskPv);
            if an.chart_compare.get_untracked() == AnalyticsChartCompare::Total {
                an.chart_compare.set(AnalyticsChartCompare::Prev);
            }
        })),
    );

    let kpi_grid = if is_compact {
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(c1)
                    .child(c2),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(c3)
                    .child(c4),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(c5)
                    .child(c6),
            )
    } else if pane_w < 1120.0 {
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(c1)
                    .child(c2)
                    .child(c3),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(c4)
                    .child(c5)
                    .child(c6),
            )
    } else {
        view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(8.0))
            .child(c1)
            .child(c2)
            .child(c3)
            .child(c4)
            .child(c5)
            .child(c6)
    };
    col = col.child(kpi_grid);

    if is_mobile_shell {
        let m_purity_card = ui_pressable("pulse-mobile-purity-card", move || {
            an.section.set(AnalyticsSection::Quality);
            analytics_api::refresh_active_section(store);
        })
        .w_full()
        .min_h(px(48.0))
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            ui_col(6.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("pulsePurityLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ))
                        .child(
                            ui_txt(
                                format!(
                                    "{} {} · {} {}",
                                    store.tr("pulseVerdictClean"),
                                    chart::format_compact_num(ov.clean_pv),
                                    store.tr("pulseVerdictCrawler"),
                                    chart::format_compact_num(ov.crawler_pv),
                                ),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .tabular_nums(),
                        ),
                )
                .child(build_purity_bar(
                    ov.clean_pv,
                    ov.crawler_pv,
                    ov.suspect_pv,
                    ov.bot_pv,
                    ov.pv,
                    true,
                )),
        )
        .child(tide_icon(I::ChevronRight, 15.0, P::ink4()));
        col = col.child(m_purity_card);
    }

    // Precision Trend Chart Card (Zero inner box border!)
    let cur_style = an.chart_style.get();
    let cur_cmp = an.chart_compare.get();

    let mut cmp_track = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::well());
    let cmp_opts: Vec<(AnalyticsChartCompare, &'static str, &'static str)> =
        if cur_m == AnalyticsChartMetric::CleanPv {
            vec![
                (AnalyticsChartCompare::Prev, "pulseChartComparePrev", "prev"),
                (
                    AnalyticsChartCompare::Total,
                    "pulseChartCompareTotal",
                    "total",
                ),
                (AnalyticsChartCompare::None, "pulseChartCompareNone", "none"),
            ]
        } else {
            vec![
                (AnalyticsChartCompare::Prev, "pulseChartComparePrev", "prev"),
                (AnalyticsChartCompare::None, "pulseChartCompareNone", "none"),
            ]
        };
    let pill_h = if vp.is_touch { 44.0 } else { 22.0 };
    for (mode, lbl_k, slug) in cmp_opts {
        let active = cur_cmp == mode;
        let mut btn = ui_pressable(&format!("pulse-chart-cmp-{slug}"), move || {
            an.chart_compare.set(mode);
        })
        .min_h(px(pill_h))
        .px(px(8.0))
        .rounded(px(R::XS))
        .items_center()
        .justify_center()
        .bg(if active {
            P::active_pill()
        } else {
            P::transparent()
        })
        .child(ui_txt(
            store.tr(lbl_k),
            T::MICRO,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink2() },
        ));
        if active {
            btn = btn.shadow_2xs();
        }
        cmp_track = cmp_track.child(btn);
    }

    let mut style_track = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::well());
    for (st, lbl_k, slug) in [
        (AnalyticsChartStyle::Area, "pulseChartStyleArea", "area"),
        (AnalyticsChartStyle::Bar, "pulseChartStyleBar", "bar"),
    ] {
        let active = cur_style == st;
        let mut btn = ui_pressable(&format!("pulse-chart-style-{slug}"), move || {
            an.chart_style.set(st);
        })
        .min_h(px(pill_h))
        .px(px(8.0))
        .rounded(px(R::XS))
        .items_center()
        .justify_center()
        .bg(if active {
            P::active_pill()
        } else {
            P::transparent()
        })
        .child(ui_txt(
            store.tr(lbl_k),
            T::MICRO,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink2() },
        ));
        if active {
            btn = btn.shadow_2xs();
        }
        style_track = style_track.child(btn);
    }

    let mut chart_controls = ui_row(6.0)
        .items_center()
        .flex_wrap()
        .child(cmp_track)
        .child(style_track);
    if ov.sampled {
        chart_controls =
            chart_controls.child(oarchat_badge(store.tr("pulseChartSampledBadge"), false));
    }

    let mut chart_card = view()
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col()
        .child(
            ui_col(10.0)
                .w_full()
                .p(px(14.0))
                .child(
                    ui_row(8.0)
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
                        .child(chart_controls),
                )
                .child(chart::render_trend_chart(
                    store,
                    ov.series,
                    cur_m,
                    cur_style,
                    cur_cmp,
                    vp.is_touch,
                )),
        );

    if !is_mobile_shell {
        let purity_legend = ui_row(10.0)
            .items_center()
            .flex_wrap()
            .child(purity_dot_item(
                P::accent(),
                store.tr("pulseVerdictClean"),
                ov.clean_pv,
            ))
            .child(purity_dot_item(
                P::purple(),
                store.tr("pulseVerdictCrawler"),
                ov.crawler_pv,
            ))
            .child(purity_dot_item(
                P::amber(),
                store.tr("pulseVerdictSuspect"),
                ov.suspect_pv,
            ))
            .child(purity_dot_item(
                P::red(),
                store.tr("pulseVerdictBot"),
                ov.bot_pv,
            ));

        let purity_footer = ui_pressable("pulse-purity-footer", move || {
            an.section.set(AnalyticsSection::Quality);
            analytics_api::refresh_active_section(store);
        })
        .w_full()
        .min_h(px(if vp.is_touch { 44.0 } else { 34.0 }))
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
        .border_t_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .justify_between()
        .flex_wrap()
        .gap(px(10.0))
        .child(
            ui_row(10.0)
                .items_center()
                .child(ui_txt(
                    store.tr("pulsePurityLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(build_purity_bar(
                    ov.clean_pv,
                    ov.crawler_pv,
                    ov.suspect_pv,
                    ov.bot_pv,
                    ov.pv,
                    false,
                )),
        )
        .child(purity_legend);
        chart_card = chart_card.child(purity_footer);
    }
    col = col.child(chart_card);

    // Breakdown Panels:
    // - Mobile: Single 4-tab breakdown card (`Pages | Sources | Geo | Devices`) to avoid long scrolls
    // - Desktop: Equal-height (`items_stretch`) 2x2 grid with card-level dimension tabs!
    let total_clean = ov.clean_pv.max(1);
    if is_mobile_shell {
        col = col.child(render_mobile_tabbed_breakdown(store, vp, total_clean));
    } else {
        let pages_tbl = render_pages_breakdown_card(store, vp, total_clean);
        let sources_tbl = render_sources_breakdown_card(store, vp, total_clean);
        let geo_tbl = render_geo_breakdown_card(store, vp, total_clean);
        let dev_tbl = render_devices_breakdown_card(store, vp, total_clean);

        if is_compact {
            col = col
                .child(pages_tbl)
                .child(sources_tbl)
                .child(geo_tbl)
                .child(dev_tbl);
        } else {
            col = col
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_stretch()
                        .gap(px(12.0))
                        .child(pages_tbl)
                        .child(sources_tbl),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_stretch()
                        .gap(px(12.0))
                        .child(geo_tbl)
                        .child(dev_tbl),
                );
        }
    }
    col
}

fn purity_dot_item(dot_col: AdaptiveColor, label: String, count: i64) -> View {
    ui_row(5.0)
        .items_center()
        .child(view().w(px(7.0)).h(px(7.0)).rounded(px(2.0)).bg(dot_col))
        .child(
            ui_txt(
                format!("{label} {}", chart::format_compact_num(count)),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::ink2(),
            )
            .tabular_nums(),
        )
}

fn render_card_inline_tab(
    id: &'static str,
    label: String,
    active: bool,
    is_touch: bool,
    on_press: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_press)
        .relative()
        .min_h(px(if is_touch { 44.0 } else { 26.0 }))
        .items_center()
        .justify_center()
        .pb(px(4.0))
        .child(ui_txt(
            label,
            T::SUBHEAD,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink3() },
        ))
        .child(
            view()
                .absolute()
                .bottom(px(0.0))
                .left(px(0.0))
                .right(px(0.0))
                .h(px(2.0))
                .rounded(px(2.0))
                .bg(if active {
                    P::accent()
                } else {
                    P::transparent()
                }),
        )
}

fn render_breakdown_cols_header(store: ClientStore, left_key: &'static str) -> View {
    ui_row(8.0)
        .w_full()
        .justify_between()
        .px(px(8.0))
        .pb(px(6.0))
        .border_b_1()
        .border_color(P::line())
        .child(ui_txt(
            store.tr(left_key),
            T::MICRO,
            FontWeight::MEDIUM,
            P::ink3(),
        ))
        .child(
            ui_row(12.0)
                .child(ui_txt(
                    store.tr("pulseKpiPageviews"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ))
                .child(view().w(px(40.0)).items_end().child(ui_txt(
                    store.tr("pulseColShare"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ))),
        )
}

fn render_breakdown_rows_list(
    store: ClientStore,
    vp: ViewportProfile,
    dim_key: &'static str,
    data: Option<AnalyticsBreakdownResponse>,
    total_clean: i64,
    hide_zero_clean: bool,
    show_crawler_tags: bool,
) -> (View, usize) {
    let mut list = ui_col(4.0).w_full().flex_1();
    let Some(d) = data else {
        return (
            list.child(ui_txt("—", T::CAPTION, FontWeight::NORMAL, P::ink3())),
            0,
        );
    };
    if d.disabled_by_consent_free {
        return (
            list.child(ui_txt(
                store.tr("pulseConsentFreeDisabledHint"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            )),
            0,
        );
    }

    let hidden_zero_count = d
        .rows
        .iter()
        .filter(|r| r.clean_pv == 0 && r.pv > 0)
        .count();

    let rows: Vec<_> = if hide_zero_clean {
        d.rows.into_iter().filter(|r| r.clean_pv > 0).collect()
    } else {
        d.rows
    };

    if rows.is_empty() {
        return (
            list.child(ui_txt("—", T::CAPTION, FontWeight::NORMAL, P::ink3())),
            hidden_zero_count,
        );
    }

    let max_pv = rows.iter().map(|r| r.clean_pv).max().unwrap_or(1).max(1) as f32;
    let active_filters = store.analytics.cross_filters.get();
    let row_min_h = if vp.is_touch { 44.0 } else { 32.0 };

    for (idx, row) in rows.into_iter().enumerate() {
        let key_c = row.key.clone();
        let is_zero = row.clean_pv <= 0;
        let non_human = (row.pv - row.clean_pv).max(0);
        let is_filtered = active_filters
            .iter()
            .any(|(d_k, v_k)| d_k == dim_key && v_k == &row.key);
        let share_pct = (row.clean_pv as f64 / (total_clean.max(1) as f64)) * 100.0;
        let share_txt = if is_zero {
            "0%".to_string()
        } else if share_pct >= 99.9 {
            "100%".to_string()
        } else if share_pct < 10.0 {
            format!("{share_pct:.1}%")
        } else {
            format!("{share_pct:.0}%")
        };

        let mut left_group = ui_row(6.0).flex_1().min_w(px(0.0)).items_center().child(
            ui_txt(
                row.key.clone(),
                T::SUBHEAD,
                FontWeight::NORMAL,
                if is_zero { P::ink3() } else { P::ink() },
            )
            .truncate(),
        );
        if show_crawler_tags && non_human > 0 {
            left_group = left_group.child(
                view()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::purple_soft())
                    .child(
                        ui_txt(
                            format!(
                                "{} {}",
                                store.tr("pulseVerdictCrawler"),
                                chart::format_compact_num(non_human)
                            ),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::purple(),
                        )
                        .tabular_nums(),
                    ),
            );
        }

        let content_row = ui_row(8.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(left_group)
            .child(
                ui_row(12.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        ui_txt(
                            chart::format_compact_num(row.clean_pv),
                            T::SUBHEAD,
                            if is_zero {
                                FontWeight::MEDIUM
                            } else {
                                FontWeight::SEMIBOLD
                            },
                            if is_zero { P::ink3() } else { P::ink() },
                        )
                        .tabular_nums(),
                    )
                    .child(view().w(px(40.0)).items_end().child(
                        ui_txt(share_txt, T::CAPTION, FontWeight::NORMAL, P::ink3()).tabular_nums(),
                    )),
            );

        let mut item = ui_pressable(&format!("pulse-bd-{dim_key}-{idx}"), move || {
            store.analytics.toggle_filter(dim_key, &key_c);
            analytics_api::refresh_active_section(store);
        })
        .relative()
        .w_full()
        .min_h(px(row_min_h))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(R::XS))
        .border_1()
        .border_color(if is_filtered {
            P::selection_border()
        } else {
            P::transparent()
        })
        .bg(if is_filtered {
            P::accent_soft()
        } else {
            P::transparent()
        })
        .hover(|s| s.bg(P::subtle()))
        .overflow_hidden()
        .justify_center();

        // CRITICAL FIX: strictly draw ZERO progress bar when `clean_pv == 0` (never clamp(4.0)!)
        if !is_zero {
            let ratio = ((row.clean_pv as f32) / max_pv).clamp(0.03, 1.0);
            item = item.child(
                view()
                    .test_id(&format!("pulse-bd-bar-{dim_key}-{idx}"))
                    .absolute()
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .left(px(0.0))
                    .w(relative(ratio))
                    .rounded(px(5.0))
                    .bg(P::accent_soft()),
            );
        }
        item = item.child(content_row);
        list = list.child(item);
    }

    (list, hidden_zero_count)
}

fn render_pages_breakdown_card(store: ClientStore, vp: ViewportProfile, total_clean: i64) -> View {
    let an = store.analytics;
    let show_all = an.pages_show_crawlers.get();
    let data = an.pages_breakdown.get();
    let total_rows = data.as_ref().map_or(0, |d| d.rows.len());

    let mode_h = if vp.is_touch { 44.0 } else { 22.0 };
    let mode_toggle = view()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::well())
        .child(
            ui_pressable("pulse-pages-mode-human", move || {
                an.pages_show_crawlers.set(false);
            })
            .min_h(px(mode_h))
            .px(px(8.0))
            .rounded(px(R::XS))
            .items_center()
            .justify_center()
            .bg(if !show_all {
                P::active_pill()
            } else {
                P::transparent()
            })
            .child(ui_txt(
                store.tr("pulsePagesHumanOnly"),
                T::MICRO,
                if !show_all {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if !show_all { P::ink() } else { P::ink2() },
            )),
        )
        .child(
            ui_pressable("pulse-pages-mode-all", move || {
                an.pages_show_crawlers.set(true);
            })
            .min_h(px(mode_h))
            .px(px(8.0))
            .rounded(px(R::XS))
            .items_center()
            .justify_center()
            .bg(if show_all {
                P::active_pill()
            } else {
                P::transparent()
            })
            .child(ui_txt(
                format!("{} ({total_rows})", store.tr("pulsePagesWithCrawlers")),
                T::MICRO,
                if show_all {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if show_all { P::ink() } else { P::ink2() },
            )),
        );

    let (rows_view, hidden_zero) =
        render_breakdown_rows_list(store, vp, "page", data, total_clean, !show_all, show_all);

    let mut card = ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(240.0))
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(ui_txt(
                    store.tr("pulseTopPages"),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))
                .child(mode_toggle),
        )
        .child(render_breakdown_cols_header(store, "pulseColPath"))
        .child(rows_view);

    if !show_all && hidden_zero > 0 {
        card = card.child(
            ui_row(8.0)
                .w_full()
                .pt(px(7.0))
                .border_t_1()
                .border_color(P::line())
                .justify_between()
                .child(ui_txt(
                    store.tr_args(
                        "pulsePagesHiddenCrawlers",
                        &[("count", &hidden_zero.to_string())],
                    ),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                ))
                .child(
                    ui_pressable("pulse-pages-reveal-crawlers", move || {
                        an.pages_show_crawlers.set(true);
                    })
                    .min_h(px(if vp.is_touch { 44.0 } else { 20.0 }))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("pulsePagesShowCrawlersAction"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::accent(),
                    )),
                ),
        );
    }
    card
}

fn render_sources_breakdown_card(
    store: ClientStore,
    vp: ViewportProfile,
    total_clean: i64,
) -> View {
    let an = store.analytics;
    let cur = an.source_sub_dim.get();
    let tabs = ui_row(12.0)
        .items_center()
        .child(render_card_inline_tab(
            "pulse-src-tab-source",
            store.tr("pulseTopSources"),
            cur == AnalyticsSourceSubDim::Source,
            vp.is_touch,
            move || {
                if an.source_sub_dim.get_untracked() != AnalyticsSourceSubDim::Source {
                    an.source_sub_dim.set(AnalyticsSourceSubDim::Source);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Source);
                }
            },
        ))
        .child(render_card_inline_tab(
            "pulse-src-tab-channel",
            store.tr("pulseTabChannels"),
            cur == AnalyticsSourceSubDim::Channel,
            vp.is_touch,
            move || {
                if an.source_sub_dim.get_untracked() != AnalyticsSourceSubDim::Channel {
                    an.source_sub_dim.set(AnalyticsSourceSubDim::Channel);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Source);
                }
            },
        ))
        .child(render_card_inline_tab(
            "pulse-src-tab-utm",
            store.tr("pulseTabUtm"),
            cur == AnalyticsSourceSubDim::Utm,
            vp.is_touch,
            move || {
                if an.source_sub_dim.get_untracked() != AnalyticsSourceSubDim::Utm {
                    an.source_sub_dim.set(AnalyticsSourceSubDim::Utm);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Source);
                }
            },
        ));

    let (rows_view, _) = render_breakdown_rows_list(
        store,
        vp,
        cur.api_dim(),
        an.sources_breakdown.get(),
        total_clean,
        false,
        false,
    );

    ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(240.0))
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(tabs)
                .child(ui_txt(
                    store.tr("pulseClickToFilterHint"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )),
        )
        .child(render_breakdown_cols_header(store, "pulseColSource"))
        .child(rows_view)
}

fn render_geo_breakdown_card(store: ClientStore, vp: ViewportProfile, total_clean: i64) -> View {
    let an = store.analytics;
    let cur = an.geo_sub_dim.get();
    let tabs = ui_row(12.0)
        .items_center()
        .child(render_card_inline_tab(
            "pulse-geo-tab-country",
            store.tr("pulseTopCountries"),
            cur == AnalyticsGeoSubDim::Country,
            vp.is_touch,
            move || {
                if an.geo_sub_dim.get_untracked() != AnalyticsGeoSubDim::Country {
                    an.geo_sub_dim.set(AnalyticsGeoSubDim::Country);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Geo);
                }
            },
        ))
        .child(render_card_inline_tab(
            "pulse-geo-tab-city",
            store.tr("pulseTabCities"),
            cur == AnalyticsGeoSubDim::City,
            vp.is_touch,
            move || {
                if an.geo_sub_dim.get_untracked() != AnalyticsGeoSubDim::City {
                    an.geo_sub_dim.set(AnalyticsGeoSubDim::City);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Geo);
                }
            },
        ));

    let (rows_view, _) = render_breakdown_rows_list(
        store,
        vp,
        cur.api_dim(),
        an.countries_breakdown.get(),
        total_clean,
        false,
        false,
    );

    ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(240.0))
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(tabs),
        )
        .child(render_breakdown_cols_header(store, "pulseColRegion"))
        .child(rows_view)
}

fn render_devices_breakdown_card(
    store: ClientStore,
    vp: ViewportProfile,
    total_clean: i64,
) -> View {
    let an = store.analytics;
    let cur = an.device_sub_dim.get();
    let tabs = ui_row(12.0)
        .items_center()
        .child(render_card_inline_tab(
            "pulse-dev-tab-device",
            store.tr("pulseTopDevices"),
            cur == AnalyticsDeviceSubDim::Device,
            vp.is_touch,
            move || {
                if an.device_sub_dim.get_untracked() != AnalyticsDeviceSubDim::Device {
                    an.device_sub_dim.set(AnalyticsDeviceSubDim::Device);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Device);
                }
            },
        ))
        .child(render_card_inline_tab(
            "pulse-dev-tab-browser",
            store.tr("pulseTabBrowsers"),
            cur == AnalyticsDeviceSubDim::Browser,
            vp.is_touch,
            move || {
                if an.device_sub_dim.get_untracked() != AnalyticsDeviceSubDim::Browser {
                    an.device_sub_dim.set(AnalyticsDeviceSubDim::Browser);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Device);
                }
            },
        ))
        .child(render_card_inline_tab(
            "pulse-dev-tab-os",
            store.tr("pulseTabOs"),
            cur == AnalyticsDeviceSubDim::Os,
            vp.is_touch,
            move || {
                if an.device_sub_dim.get_untracked() != AnalyticsDeviceSubDim::Os {
                    an.device_sub_dim.set(AnalyticsDeviceSubDim::Os);
                    analytics_api::refresh_breakdown_slot(store, AnalyticsBreakdownSlot::Device);
                }
            },
        ));

    let (rows_view, _) = render_breakdown_rows_list(
        store,
        vp,
        cur.api_dim(),
        an.devices_breakdown.get(),
        total_clean,
        false,
        false,
    );

    ui_card(14.0, R::MD)
        .flex_1()
        .min_w(px(240.0))
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(tabs),
        )
        .child(render_breakdown_cols_header(store, "pulseColDevice"))
        .child(rows_view)
}

fn render_mobile_tabbed_breakdown(
    store: ClientStore,
    vp: ViewportProfile,
    total_clean: i64,
) -> View {
    let an = store.analytics;
    let cur = an.mobile_bd_tab.get();
    let show_all = an.pages_show_crawlers.get();

    let mut tab_track = view()
        .w_full()
        .flex_row()
        .items_center()
        .gap(px(2.0))
        .p(px(3.0))
        .rounded(px(R::SM))
        .bg(P::subtle());
    for (t, lbl_k, slug) in [
        (AnalyticsMobileBdTab::Page, "pulseMobileTabPages", "page"),
        (
            AnalyticsMobileBdTab::Source,
            "pulseMobileTabSources",
            "source",
        ),
        (AnalyticsMobileBdTab::Country, "pulseMobileTabGeo", "geo"),
        (
            AnalyticsMobileBdTab::Device,
            "pulseMobileTabDevices",
            "device",
        ),
    ] {
        let active = cur == t;
        let mut btn = ui_pressable(&format!("pulse-mbd-tab-{slug}"), move || {
            an.mobile_bd_tab.set(t);
        })
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(if vp.is_touch { 44.0 } else { 34.0 }))
        .rounded(px(R::XS))
        .items_center()
        .justify_center()
        .bg(if active {
            P::surface()
        } else {
            P::transparent()
        })
        .child(ui_txt(
            store.tr(lbl_k),
            T::CAPTION,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink2() },
        ));
        if active {
            btn = btn.shadow_2xs();
        }
        tab_track = tab_track.child(btn);
    }

    let (dim_key, data, hide_zero, show_crawl) = match cur {
        AnalyticsMobileBdTab::Page => ("page", an.pages_breakdown.get(), !show_all, show_all),
        AnalyticsMobileBdTab::Source => (
            an.source_sub_dim.get().api_dim(),
            an.sources_breakdown.get(),
            false,
            false,
        ),
        AnalyticsMobileBdTab::Country => (
            an.geo_sub_dim.get().api_dim(),
            an.countries_breakdown.get(),
            false,
            false,
        ),
        AnalyticsMobileBdTab::Device => (
            an.device_sub_dim.get().api_dim(),
            an.devices_breakdown.get(),
            false,
            false,
        ),
    };
    let (rows_view, hidden_zero) =
        render_breakdown_rows_list(store, vp, dim_key, data, total_clean, hide_zero, show_crawl);

    let mut card = ui_card(12.0, R::MD).w_full().gap(px(8.0)).child(tab_track);
    if cur == AnalyticsMobileBdTab::Page && (hidden_zero > 0 || show_all) {
        card = card.child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .px(px(2.0))
                .child(ui_txt(
                    store.tr("pulseTopPages"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ))
                .child(
                    ui_pressable("pulse-mobile-toggle-crawlers", move || {
                        an.pages_show_crawlers.update(|v| *v = !*v);
                    })
                    .min_h(px(44.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        if show_all {
                            store.tr("pulsePagesHumanOnly")
                        } else {
                            format!(
                                "{} (+{hidden_zero})",
                                store.tr("pulsePagesShowCrawlersAction")
                            )
                        },
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::accent(),
                    )),
                ),
        );
    }
    card.child(rows_view)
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
                row = row.child(dynamic(move || {
                    oarchat_action_button(
                        &format!("pulse-bl-rm-{eid}"),
                        None,
                        store.tr("pulseBlocklistRemove"),
                        V::Secondary,
                        vp,
                        !an.remove_blocklist_busy.get(),
                        false,
                        false,
                        move || analytics_api::remove_blocklist_entry(store, eid),
                    )
                }));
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
                .line_height(px(T::CAPTION_LINE_HEIGHT_PX))
                .text_color(P::ink())
                .selectable(true),
        );

    col.child(est_card).child(cls_card)
}

fn render_funnels_section(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> View {
    let an = store.analytics;
    let funnels = an.funnels.get();
    let active_fid = an.active_funnel_id.get();

    let mut chips = ui_row(8.0).items_center().flex_wrap();
    if funnels.is_empty() {
        let sel = signal(true);
        chips = chips.child(oarchat_filter_chip(
            "pulse-funnel-chip-default",
            store.tr("pulseFunnelDefaultName"),
            sel,
            vp,
            || {},
        ));
    } else {
        for f in &funnels {
            let fid = f.id;
            let active = active_fid == Some(fid);
            let sel = signal(active);
            chips = chips.child(oarchat_filter_chip(
                &format!("pulse-funnel-chip-{fid}"),
                f.name.clone(),
                sel,
                vp,
                move || analytics_api::select_funnel(store, Some(fid)),
            ));
        }
    }

    let mut actions = ui_row(8.0).items_center().flex_wrap();
    if is_admin {
        if let Some(fid) = active_fid.filter(|id| funnels.iter().any(|f| f.id == *id)) {
            actions = actions.child(oarchat_button(
                "pulse-funnel-delete-btn",
                store.tr("pulseFunnelDeleteBtn"),
                V::DangerSoft,
                vp,
                move || an.modal.set(AnalyticsModal::ConfirmDeleteFunnel(fid)),
            ));
        }
        actions = actions.child(oarchat_button(
            "pulse-funnel-new-btn",
            store.tr("pulseFunnelNewBtn"),
            V::Secondary,
            vp,
            move || an.modal.set(AnalyticsModal::CreateFunnel),
        ));
    }

    let toolbar = ui_row(10.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(chips)
        .child(actions);

    let Some(f) = an.funnel_eval.get() else {
        return ui_col(12.0).w_full().child(toolbar).child(ui_txt(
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
    ui_col(12.0).w_full().child(toolbar).child(card)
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
        let no_samples = m.samples <= 0 || m.rating == "no_data";
        let col = if no_samples {
            P::ink3()
        } else {
            match m.rating.as_str() {
                "poor" => P::red_text(),
                "needs_improvement" => P::amber_text(),
                _ => P::green_text(),
            }
        };
        let val = if no_samples {
            "—".to_string()
        } else if m.unit.is_empty() {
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

fn parse_first_int_in_segment(seg: &str) -> Option<i64> {
    let bytes = seg.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b',') {
                i += 1;
            }
            let cleaned: String = seg[start..i]
                .chars()
                .filter(|c| c.is_ascii_digit())
                .collect();
            if let Ok(v) = cleaned.parse::<i64>() {
                return Some(v);
            }
        } else {
            i += 1;
        }
    }
    None
}

fn parse_last_int_in_segment(seg: &str) -> Option<i64> {
    let bytes = seg.as_bytes();
    let mut i = bytes.len();
    while i > 0 {
        i -= 1;
        if bytes[i].is_ascii_digit() {
            let end = i + 1;
            while i > 0 && (bytes[i - 1].is_ascii_digit() || bytes[i - 1] == b',') {
                i -= 1;
            }
            let cleaned: String = seg[i..end].chars().filter(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = cleaned.parse::<i64>() {
                return Some(v);
            }
        }
    }
    None
}

fn parse_pct_before_percent_sign(raw: &str) -> Option<f64> {
    let before = raw.split('%').next()?;
    let bytes = before.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'.') {
        start -= 1;
    }
    before[start..end]
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn parse_legacy_pulse_period(title: &str) -> Option<String> {
    let open = title.rfind('(')?;
    let close = title[open + 1..].find(')')?;
    let tok = title[open + 1..open + 1 + close].trim();
    match tok {
        "today" | "24h" | "7d" | "30d" | "90d" => Some(tok.to_string()),
        _ => None,
    }
}

/// Language-agnostic back-compat parser for legacy Pulse snapshot summaries (both zh & en):
/// e.g. `"35 Clean UV · 50 Clean PV · Bounce 65.0% · 2 Online"` or the zh equivalent.
fn parse_legacy_pulse_snapshot(summary: &str) -> Option<(i64, i64, f64, i64)> {
    let parts: Vec<&str> = summary.split('\u{00B7}').map(str::trim).collect();
    if parts.len() < 4 {
        return None;
    }
    if !parts[0].contains("UV") || !parts[1].contains("PV") || !parts[2].contains('%') {
        return None;
    }
    let uv = parse_first_int_in_segment(parts[0])?;
    let clean_pv = parse_first_int_in_segment(parts[1])?;
    let bounce = parse_pct_before_percent_sign(parts[2])?;
    let online = parse_first_int_in_segment(parts[3])?;
    Some((uv, clean_pv, bounce, online))
}

/// Language-agnostic back-compat parser for legacy Pulse alert summaries (both zh & en):
/// e.g. `"Last 1h: 1420 PV · Datacenter ASN 214 · Spoofed crawlers 47"` or the zh equivalent.
fn parse_legacy_pulse_alert(summary: &str) -> Option<(i64, i64, i64)> {
    let parts: Vec<&str> = summary.split('\u{00B7}').map(str::trim).collect();
    if parts.len() < 3 {
        return None;
    }
    let pv_prefix = parts[0].split("PV").next()?;
    let pv = parse_last_int_in_segment(pv_prefix)?;
    let asn_rest = parts[1].split("ASN").nth(1)?;
    let dc = parse_first_int_in_segment(asn_rest)?;
    let spoof = parse_last_int_in_segment(parts[2])?;
    Some((pv, dc, spoof))
}

fn localize_pulse_period_label(store: ClientStore, period: &str) -> String {
    match period {
        "today" => store.tr("pulsePeriodToday"),
        "24h" => store.tr("pulsePeriod24h"),
        "7d" => store.tr("pulsePeriod7d"),
        "30d" => store.tr("pulsePeriod30d"),
        "90d" => store.tr("pulsePeriod90d"),
        other => other.to_string(),
    }
}

fn format_card_count(v: i64) -> String {
    let abs = v.unsigned_abs();
    if abs >= 1_000_000 {
        format!("{:.1}M", v as f64 / 1_000_000.0)
    } else if abs >= 10_000 {
        format!("{:.1}k", v as f64 / 1_000.0)
    } else {
        let digits = abs.to_string();
        let mut out = String::with_capacity(digits.len() + 3);
        if v < 0 {
            out.push('-');
        }
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i).is_multiple_of(3) {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }
}

pub(crate) fn render_analytics_card_view(
    store: ClientStore,
    card: &AnalyticsCardDto,
    touch: bool,
) -> View {
    use crate::stream_cards::{
        ShareCardTone, share_card_footer, share_card_footer_link, share_card_palette,
        share_card_redacted, share_card_shell, share_card_stat_tile, share_card_status_pill,
        share_card_subtag,
    };

    // Defense in depth: even if a cached card arrived, hide metrics when Guest or redacted!
    if card.redacted || store.is_workspace_guest() {
        return share_card_redacted(
            "analytics-card-redacted",
            store.tr("pulseCardRedactedTitle"),
            store.tr("pulseCardRedactedSub"),
        );
    }

    let site_id = card.site_id.clone();
    let target_sec = card.target_section.clone();
    let kind = card.card_kind.as_str();
    let (tone, lead_icon) = match kind {
        "alert" => (ShareCardTone::Danger, I::AlertTriangle),
        "visitor_evidence" => (ShareCardTone::Warning, I::Shield),
        _ => (ShareCardTone::Accent, I::TrendingUp),
    };
    let pal = share_card_palette(tone);

    let resolved_period = card
        .period
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            (kind == "snapshot")
                .then(|| parse_legacy_pulse_period(&card.title))
                .flatten()
        });

    let (title_text, period_tag) = if kind == "snapshot"
        && let Some(ref sname) = card.site_name
        && !sname.trim().is_empty()
        && let Some(ref per) = resolved_period
    {
        (sname.clone(), Some(localize_pulse_period_label(store, per)))
    } else {
        (card.title.clone(), None)
    };

    let mut title_wrap = ui_row(7.0)
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .child(tide_icon(lead_icon, 15.0, pal.stripe))
        .child(
            ui_txt(title_text, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                .line_height(px(20.0))
                .truncate(),
        );
    if let Some(pt) = period_tag {
        title_wrap = title_wrap.child(share_card_subtag(pt));
    }

    let badge_pill = match kind {
        "snapshot" => {
            let pct_opt = card.clean_ratio_pct.or_else(|| {
                card.badge
                    .as_deref()
                    .and_then(parse_pct_before_percent_sign)
            });
            if let Some(pct) = pct_opt {
                let ptone = if pct >= 80.0 {
                    ShareCardTone::Success
                } else if pct >= 50.0 {
                    ShareCardTone::Warning
                } else {
                    ShareCardTone::Danger
                };
                Some(share_card_status_pill(
                    store.tr_args("pulseCardBadgeHuman", &[("pct", &format!("{pct:.1}"))]),
                    ptone,
                    None,
                    true,
                ))
            } else {
                card.badge
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|b| {
                        share_card_status_pill(b.to_string(), ShareCardTone::Success, None, true)
                    })
            }
        }
        "alert" => {
            let pct_opt = card.risk_ratio_pct.or_else(|| {
                card.badge
                    .as_deref()
                    .and_then(parse_pct_before_percent_sign)
            });
            if let Some(pct) = pct_opt {
                Some(share_card_status_pill(
                    store.tr_args("pulseCardBadgeRisk", &[("pct", &format!("{pct:.1}"))]),
                    ShareCardTone::Danger,
                    None,
                    true,
                ))
            } else {
                card.badge
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|b| {
                        share_card_status_pill(b.to_string(), ShareCardTone::Danger, None, true)
                    })
            }
        }
        "visitor_evidence" => Some(share_card_status_pill(
            store.tr("pulseCardBadgeEvidence"),
            ShareCardTone::Warning,
            None,
            true,
        )),
        _ => card
            .badge
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|b| share_card_status_pill(b.to_string(), tone, None, true)),
    };

    let mut header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(title_wrap);
    if let Some(pill) = badge_pill {
        header = header.child(pill);
    }

    let mut body = ui_col(9.0).child(header);

    let snapshot_metrics = if kind == "snapshot" {
        match (card.uv, card.clean_pv) {
            (Some(uv), Some(clean_pv)) => Some((
                uv,
                clean_pv,
                card.bounce_pct.unwrap_or(0.0),
                card.online_now.unwrap_or(0),
            )),
            _ => parse_legacy_pulse_snapshot(&card.summary),
        }
    } else {
        None
    };
    let alert_metrics = if kind == "alert" {
        match card.pv {
            Some(pv) => Some((
                pv,
                card.dc_count.unwrap_or(0),
                card.fake_search_count.unwrap_or(0),
            )),
            None => parse_legacy_pulse_alert(&card.summary),
        }
    } else {
        None
    };

    if let Some((uv, clean_pv, bounce, online)) = snapshot_metrics {
        let stats = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .gap(px(6.0))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatUv"),
                None,
                format_card_count(uv),
                P::ink(),
                FontWeight::BOLD,
                74.0,
            ))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatCleanPv"),
                None,
                format_card_count(clean_pv),
                P::ink(),
                FontWeight::BOLD,
                74.0,
            ))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatBounce"),
                None,
                format!("{bounce:.1}%"),
                P::ink(),
                FontWeight::BOLD,
                74.0,
            ))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatOnline"),
                Some(if online > 0 { P::green() } else { P::ink4() }),
                format_card_count(online),
                if online > 0 {
                    P::green_text()
                } else {
                    P::ink3()
                },
                if online > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                74.0,
            ));
        body = body.child(stats);
    } else if let Some((pv, dc, spoof)) = alert_metrics {
        let stats = ui_row(7.0)
            .w_full()
            .child(share_card_stat_tile(
                store.tr("pulseCardStatPv"),
                None,
                format_card_count(pv),
                P::ink(),
                FontWeight::BOLD,
                0.0,
            ))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatDc"),
                Some(if dc > 0 { P::red() } else { P::ink4() }),
                format_card_count(dc),
                if dc > 0 { P::red_text() } else { P::ink3() },
                if dc > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                0.0,
            ))
            .child(share_card_stat_tile(
                store.tr("pulseCardStatSpoof"),
                Some(if spoof > 0 { P::amber() } else { P::ink4() }),
                format_card_count(spoof),
                if spoof > 0 {
                    P::amber_text()
                } else {
                    P::ink3()
                },
                if spoof > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                0.0,
            ));
        body = body.child(stats);
    } else if kind == "visitor_evidence"
        && card.visitor_id.as_deref().is_some_and(|v| !v.is_empty())
    {
        let vid = card.visitor_id.clone().unwrap_or_default();
        let mut ev_bar = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .child(
                ui_row(5.0)
                    .items_center()
                    .child(ui_txt(
                        store.tr("pulseCardVisitorLabel"),
                        11.5,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    ))
                    .child(
                        ui_txt(vid, 11.5, FontWeight::SEMIBOLD, P::ink())
                            .font_family(F::MONO)
                            .truncate(),
                    ),
            );
        if card.clean_ratio_pct.is_some() || card.risk_ratio_pct.is_some() {
            let mut nums = ui_row(8.0).items_center();
            if let Some(hp) = card.clean_ratio_pct {
                nums = nums.child(
                    ui_txt(
                        store.tr_args("pulseCardBadgeHuman", &[("pct", &format!("{hp:.1}"))]),
                        11.5,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    )
                    .tabular_nums(),
                );
            }
            if let Some(rp) = card.risk_ratio_pct {
                nums = nums.child(
                    ui_txt(
                        store.tr_args("pulseCardBadgeRisk", &[("pct", &format!("{rp:.1}"))]),
                        11.5,
                        FontWeight::SEMIBOLD,
                        P::amber_text(),
                    )
                    .tabular_nums(),
                );
            }
            ev_bar = ev_bar.child(nums);
        }
        body = body.child(ev_bar);
    } else if !card.summary.trim().is_empty() {
        body = body.child(
            text(card.summary.clone())
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        );
    }

    let (footer_meta, cta_label) = match kind {
        "alert" => (
            store.tr("pulseCardMetaAlert"),
            store.tr("pulseCardViewQuality"),
        ),
        "visitor_evidence" => (
            store.tr("pulseCardMetaVisitor"),
            store.tr("pulseCardViewVisitors"),
        ),
        _ => (
            store.tr("pulseCardMetaSnapshot"),
            store.tr("pulseCardOpenPulse"),
        ),
    };

    let open_link = share_card_footer_link(
        "analytics-card-open-pulse",
        cta_label,
        tone,
        touch,
        move || {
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
        },
    );

    body = body.child(share_card_footer(footer_meta, open_link));
    share_card_shell(
        "analytics-card-live",
        tone,
        if touch { 600.0 } else { 440.0 },
        body,
    )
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
            };
            an.hydrate_settings_draft_from_loaded(&active_site, &fetched);
            assert_eq!(
                an.settings_draft_loaded_site_id.get_untracked().as_deref(),
                Some(active_site.id.as_str())
            );
            assert_eq!(an.settings_adguard_timeout_in.get_untracked(), "400");

            // Simulate user editing the timeout, then a duplicate Overview `/settings` response arriving
            an.settings_adguard_timeout_in.set("650".to_string());
            an.hydrate_settings_draft_from_loaded(&active_site, &fetched);
            assert_eq!(
                an.settings_adguard_timeout_in.get_untracked(),
                "650",
                "duplicate /settings load must NOT overwrite active user edits"
            );

            // High #8 & Round-3 High #3: clear_site_scoped_data resets loading,
            // closes site-scoped modals, preserves workspace-level modals, and bumps section_seq
            let prev_sec_seq = an.section_seq.get_untracked();
            an.loading.set(true);
            an.modal.set(AnalyticsModal::ConfirmDeleteSite);
            an.clear_site_scoped_data();
            assert!(!an.loading.get_untracked());
            assert_eq!(an.settings_draft_loaded_site_id.get_untracked(), None);
            assert_eq!(
                an.modal.get_untracked(),
                AnalyticsModal::None,
                "site-scoped ConfirmDeleteSite modal must close on clear_site_scoped_data"
            );
            assert_ne!(an.section_seq.get_untracked(), prev_sec_seq);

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
            an.settings_adguard_timeout_in.set("500".to_string());
            an.settings_retain_days_in.set("120".to_string());
            analytics_api::save_settings_draft(store);
            let saved_st = an
                .site_settings
                .get_untracked()
                .expect("demo site settings");
            assert!(!saved_st.honeypot_enabled);
            assert_eq!(saved_st.adguard_timeout_ms, 500);
            assert_eq!(saved_st.raw_retain_days, 120);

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
                let share_urls_cleared = an
                    .sites
                    .with(|list| list.iter().all(|s| s.public_share_url.is_none()));
                if is_guest && modal_closed && proxy_cleared && tok_cleared && share_urls_cleared {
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

    #[test]
    fn pulse_v2_six_kpis_zero_bar_guard_and_desktop_popovers() {
        #[component]
        fn PulseV2Fixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws_id = store.active_workspace_id.get_untracked();
            let an = store.analytics;
            an.seed_demo_data(ws_id);
            an.pages_show_crawlers.set(true);
            an.pages_breakdown.set(Some(AnalyticsBreakdownResponse {
                site_id: "oarchat-web".to_string(),
                dimension: "page".to_string(),
                disabled_by_consent_free: false,
                sampled: false,
                rows: vec![
                    oarchat_protocol::AnalyticsBreakdownRowDto {
                        key: "/".to_string(),
                        sessions: 3,
                        pv: 5,
                        clean_pv: 5,
                        uv: 3,
                        bounces: 1,
                    },
                    oarchat_protocol::AnalyticsBreakdownRowDto {
                        key: "/guides/crawler-only".to_string(),
                        sessions: 0,
                        pv: 4,
                        clean_pv: 0,
                        uv: 0,
                        bounces: 0,
                    },
                ],
            }));
            analytics_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<PulseV2Fixture>());
        cfg.viewport = Size::new(Points(1240.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start PulseV2Fixture");

        // All 6 comparison KPI cards exist and clicking switches chart metric
        for id in [
            "id:pulse-kpi-uv",
            "id:pulse-kpi-sessions",
            "id:pulse-kpi-pv",
            "id:pulse-kpi-bounce",
            "id:pulse-kpi-duration",
            "id:pulse-kpi-human-rate",
        ] {
            app.wait_for(id)
                .unwrap_or_else(|e| panic!("missing {id}: {e}"));
        }

        // Row 0 (`clean_pv == 5`) has a progress bar; row 1 (`clean_pv == 0`) MUST NOT draw a bar!
        assert!(
            app.screen()
                .layout("id:pulse-bd-bar-page-0")
                .expect("query row 0 bar")
                .is_some(),
            "positive clean_pv row must render progress bar"
        );
        assert!(
            app.screen()
                .layout("id:pulse-bd-bar-page-1")
                .expect("query row 1 bar")
                .is_none(),
            "zero clean_pv row must NOT render a fake progress bar"
        );

        // Desktop floating popovers (site switcher, realtime 30m pulse, more actions) open & dismiss cleanly
        app.press("id:pulse-site-switcher-btn")
            .expect("open site popover");
        app.wait_for("id:pulse-site-popover")
            .expect("site popover visible");
        app.press("id:pulse-popover-backdrop")
            .expect("dismiss site popover");
        assert!(
            app.screen()
                .layout("id:pulse-site-popover")
                .expect("query site popover")
                .is_none()
        );

        app.press("id:pulse-realtime-pill")
            .expect("open realtime popover");
        app.wait_for("id:pulse-realtime-popover")
            .expect("realtime popover visible");
        app.press("id:pulse-popover-backdrop")
            .expect("dismiss realtime popover");

        app.press("id:pulse-more-actions-btn")
            .expect("open more popover");
        app.wait_for("id:pulse-more-popover")
            .expect("more popover visible");
        app.press("id:pulse-popover-backdrop")
            .expect("dismiss more popover");
    }

    #[test]
    fn pulse_option_a_cards_upgrade_legacy_summaries_and_fit_260px_mobile_width() {
        assert_eq!(
            parse_legacy_pulse_snapshot("真人 35 UV · 50 净 PV · 有效跳出 65.0% · 在线 2"),
            Some((35, 50, 65.0, 2))
        );
        assert_eq!(
            parse_legacy_pulse_snapshot("35 Clean UV · 50 Clean PV · Bounce 65.0% · 2 Online"),
            Some((35, 50, 65.0, 2))
        );
        assert_eq!(
            parse_legacy_pulse_alert(
                "近 1 小时：总浏览 1420 PV · 机房 ASN 214 次 · 伪造爬虫 47 次"
            ),
            Some((1420, 214, 47))
        );
        assert_eq!(
            parse_legacy_pulse_alert("Last 1h: 1420 PV · Datacenter ASN 214 · Spoofed crawlers 47"),
            Some((1420, 214, 47))
        );
        assert_eq!(
            parse_legacy_pulse_period("oarchat官网 · 流量概览 (7d)"),
            Some("7d".to_string())
        );
        assert_eq!(parse_pct_before_percent_sign("真人 83.2%"), Some(83.2));
        assert_eq!(parse_pct_before_percent_sign("Risk 18.4%"), Some(18.4));

        #[component]
        fn LegacyPulseSnapFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_zh"));
            store.set_locale_preference(crate::LocalePreference::ZhCn);
            let legacy_snap = AnalyticsCardDto {
                redacted: false,
                site_id: Some("site-1".into()),
                site_name: Some("oarchat官网".into()),
                card_kind: "snapshot".into(),
                title: "oarchat官网 · 流量概览 (7d)".into(),
                badge: Some("Human 83.2%".into()),
                summary: "35 Clean UV · 50 Clean PV · Bounce 65.0% · 2 Online".into(),
                visitor_id: None,
                target_section: Some("overview".into()),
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
            };
            render_analytics_card_view(store, &legacy_snap, false)
        }

        #[component]
        fn LegacyPulseAlertFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_zh"));
            store.set_locale_preference(crate::LocalePreference::ZhCn);
            let legacy_alert = AnalyticsCardDto {
                redacted: false,
                site_id: Some("site-1".into()),
                site_name: Some("oarchat官网".into()),
                card_kind: "alert".into(),
                title: "oarchat官网 · 异常流量自动预警".into(),
                badge: Some("Risk 18.4%".into()),
                summary: "Last 1h: 1420 PV · Datacenter ASN 214 · Spoofed crawlers 47".into(),
                visitor_id: None,
                target_section: Some("quality".into()),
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
            };
            render_analytics_card_view(store, &legacy_alert, false)
        }

        let mut scfg = EngineConfig::new(windowed_root::<LegacyPulseSnapFixture>());
        scfg.viewport = Size::new(Points(260.0), Points(360.0));
        let mut sapp = Headless::start(scfg).expect("start LegacyPulseSnapFixture");
        sapp.wait_for("真人 UV")
            .expect("upgraded snapshot stat tile");
        let stexts: Vec<String> = sapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(stexts.iter().any(|t| t == "7天"), "got {stexts:?}");
        assert!(stexts.iter().any(|t| t == "真人 83.2%"), "got {stexts:?}");
        let s_stripe = sapp
            .screen()
            .layout("id:analytics-card-live-stripe")
            .expect("query snap stripe")
            .expect("snap stripe bounds")
            .bounds;
        assert!(
            s_stripe.size.height.0 >= 40.0,
            "Pulse snapshot stripe must stretch vertically, got h={}",
            s_stripe.size.height.0
        );
        let s_card = sapp
            .screen()
            .layout("id:analytics-card-live")
            .expect("query snap card")
            .expect("snap card bounds")
            .bounds;
        assert!(
            s_card.origin.x.0 + s_card.size.width.0 <= 260.5,
            "Pulse snapshot card must NOT overflow 260px mobile chat column (right={})",
            s_card.origin.x.0 + s_card.size.width.0
        );

        let mut acfg = EngineConfig::new(windowed_root::<LegacyPulseAlertFixture>());
        acfg.viewport = Size::new(Points(260.0), Points(360.0));
        let mut aapp = Headless::start(acfg).expect("start LegacyPulseAlertFixture");
        aapp.wait_for("1,420").expect("upgraded alert pv tile");
        let atexts: Vec<String> = aapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(atexts.iter().any(|t| t == "风险 18.4%"), "got {atexts:?}");
        assert!(atexts.iter().any(|t| t == "214"), "got {atexts:?}");
        let a_stripe = aapp
            .screen()
            .layout("id:analytics-card-live-stripe")
            .expect("query alert stripe")
            .expect("alert stripe bounds")
            .bounds;
        assert!(
            a_stripe.size.height.0 >= 40.0,
            "Pulse alert stripe must stretch vertically, got h={}",
            a_stripe.size.height.0
        );
        let a_card = aapp
            .screen()
            .layout("id:analytics-card-live")
            .expect("query alert card")
            .expect("alert card bounds")
            .bounds;
        assert!(
            a_card.origin.x.0 + a_card.size.width.0 <= 260.5,
            "3-col Pulse alert card must NOT overflow 260px mobile chat column (right={})",
            a_card.origin.x.0 + a_card.size.width.0
        );
    }
}
