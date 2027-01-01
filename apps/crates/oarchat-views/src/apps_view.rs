//! Shared Pure Rust NSH Workspace Apps Module (Scheme A — Sidebar Takeover + Full-Width Immersion):
//! - Desktop Flat Floating Island:
//!   - Apps with secondary navigation (e.g., Issues) take over the borderless `P::canvas()` sidebar
//!     slot directly beside the Left Icon Rail (`apps_desktop_sidebar`), with an anchored
//!     `oarchat_context_menu_card` App Switcher + Pin-to-Rail + Collapse toggle in the header.
//!   - Full-width data/dashboard apps (`Pulse`, `Beacon`) and the Apps Directory Hub automatically
//!     run as a full-width floating `P::surface()` island (`apps_desktop_island`) with ZERO left
//!     directory sidebar, hosting a compact `[App ▾]` switcher pill + Pin button in the header.
//! - Mobile Hub: Native Level-2 Mobile Apps Center (`apps_mobile_center_screen`) pushed from
//!   Home's Workspace Apps card -> Level-3 App Detail (`apps_mobile_detail_screen`) on `NavStack`.
//! - Book / Tabletop fallback: Unified `apps_pane_view` without redundant outer directory chrome.

use crate::analytics_state::AnalyticsSection;
use crate::analytics_view::analytics_pane_view;
use crate::issues_state::IssuesNavSection;
use crate::monitor_state::MonitorSection;
use crate::monitor_view::monitor_pane_view;
use crate::row_hover_wash;
use crate::state::{
    AppsViewMode, ClientStore, MAX_PINNED_RAIL_APPS, RailView, WorkspaceAppCategory,
    WorkspaceAppDescriptor, WorkspaceAppId,
};
use nsh_core::element::input;
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, OarChatScrollExt,
    SheetBadgeTone, SheetHeader, SheetRow, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_bottom_sheet_overlay, oarchat_context_menu_card, oarchat_input,
    oarchat_tooltip, tide_icon, ui_col, ui_eyebrow, ui_pressable, ui_row,
};

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c)
}

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn matches_app_filter(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    cat: WorkspaceAppCategory,
    query_lower: &str,
) -> bool {
    if cat != WorkspaceAppCategory::All && desc.category != cat {
        return false;
    }
    if query_lower.is_empty() {
        return true;
    }
    let title = store.tr(desc.title_key).to_lowercase();
    let sub = store.tr(desc.subtitle_key).to_lowercase();
    let desc_txt = store.tr(desc.description_key).to_lowercase();
    let slug = desc.slug;
    title.contains(query_lower)
        || sub.contains(query_lower)
        || desc_txt.contains(query_lower)
        || slug.contains(query_lower)
}

fn filtered_visible_apps(store: ClientStore) -> Vec<WorkspaceAppDescriptor> {
    let cat = store.apps_category_filter.get();
    let q = store.apps_search_query.get().trim().to_lowercase();
    store
        .visible_workspace_apps()
        .into_iter()
        .filter(|d| matches_app_filter(store, *d, cat, &q))
        .collect()
}

fn render_active_workspace_app_for_desktop_island(store: ClientStore, app: WorkspaceAppId) -> View {
    match app {
        WorkspaceAppId::Issues => {
            crate::issues_view::desktop::issues_desktop_island_body(store).key("apps-active-issues")
        }
        WorkspaceAppId::Pulse => analytics_pane_view(store).key("apps-active-pulse"),
        WorkspaceAppId::Beacon => monitor_pane_view(store).key("apps-active-beacon"),
    }
}

fn render_active_workspace_app_standalone(store: ClientStore, app: WorkspaceAppId) -> View {
    match app {
        WorkspaceAppId::Issues => {
            crate::issues_view::issues_pane_view(store).key("apps-active-issues")
        }
        WorkspaceAppId::Pulse => analytics_pane_view(store).key("apps-active-pulse"),
        WorkspaceAppId::Beacon => monitor_pane_view(store).key("apps-active-beacon"),
    }
}

/// Reusable Pin-to-Left-Rail toggle button mounted beside the App Switcher in the canvas sidebar
/// header or full-width island header. Uses reactive style/icon closures so toggling Pin never
/// invalidates an enclosing pane's outer `dynamic`.
pub(crate) fn apps_header_pin_button(
    store: ClientStore,
    app: WorkspaceAppId,
    on_canvas: bool,
    vp: ViewportProfile,
) -> View {
    let sz = if on_canvas {
        if vp.is_touch { 36.0 } else { 28.0 }
    } else {
        vp.control_height()
    };
    let rest_border = if on_canvas {
        P::transparent()
    } else {
        P::line()
    };
    let tip = move || {
        if store.is_workspace_app_pinned(app) {
            store.tr("appsUnpinFromRail")
        } else {
            store.tr("appsPinToRail")
        }
    };
    ui_pressable("apps-header-pin-btn", move || {
        store.toggle_pin_workspace_app(app);
    })
    .flex_shrink_0()
    .w(px(sz))
    .h(px(sz))
    .rounded(px(R::SM))
    .border_1()
    .border_color(move || {
        if store.is_workspace_app_pinned(app) {
            P::accent_border()
        } else {
            rest_border
        }
    })
    .bg(move || {
        if store.is_workspace_app_pinned(app) {
            P::accent_soft()
        } else {
            P::transparent()
        }
    })
    .items_center()
    .justify_center()
    .hover(move |s| {
        s.bg(move || {
            if store.is_workspace_app_pinned(app) {
                P::accent_soft_hover()
            } else {
                row_hover_wash()
            }
        })
    })
    .tooltip(oarchat_tooltip(tip))
    .child(tide_icon(I::Pin, 14.0, move || {
        if store.is_workspace_app_pinned(app) {
            P::accent()
        } else if on_canvas {
            P::ink3()
        } else {
            P::ink2()
        }
    }))
}

/// Trigger pill (`test_id("apps-switcher-btn")`) attached to `trigger_ref`. Never mounts an
/// inline `overlay()` child (zero flex-gap shrink/jitter) and never reads `apps_switcher_menu_open`
/// synchronously during build (zero outer `dynamic` invalidation / flash).
pub(crate) fn apps_switcher_trigger_with_ref(
    store: ClientStore,
    current_app: WorkspaceAppId,
    on_canvas: bool,
    vp: ViewportProfile,
    trigger_ref: &ElementRef,
) -> View {
    let desc = current_app.descriptor();
    let h = if on_canvas {
        if vp.is_touch { 36.0 } else { 32.0 }
    } else {
        vp.control_height()
    };
    let rest_bg = if on_canvas {
        P::transparent()
    } else {
        P::subtle()
    };
    let open_bg = if on_canvas { P::surface() } else { P::well() };
    let hover_bg = if on_canvas { P::surface() } else { P::well() };
    let rest_border = if on_canvas {
        P::transparent()
    } else {
        P::line()
    };
    let open_border = if on_canvas {
        P::line()
    } else {
        P::accent_border()
    };

    let btn = ui_pressable("apps-switcher-btn", move || {
        let next = !store.apps_switcher_menu_open.get_untracked();
        store.dismiss_workspace_app_transient_overlays(false);
        store.apps_switcher_menu_open.set(next);
    })
    .element_ref(trigger_ref)
    .h(px(h))
    .px(px(if on_canvas { 8.0 } else { 9.0 }))
    .rounded(px(R::SM))
    .border_1()
    .bg(move || {
        if store.apps_switcher_menu_open.get() {
            open_bg
        } else {
            rest_bg
        }
    })
    .border_color(move || {
        if store.apps_switcher_menu_open.get() {
            open_border
        } else {
            rest_border
        }
    })
    .hover(move |s| {
        s.bg(hover_bg).border_color(if on_canvas {
            P::line()
        } else {
            P::line_strong()
        })
    })
    .flex_row()
    .items_center()
    .gap(px(7.0))
    .tooltip(oarchat_tooltip(move || store.tr("appsSwitchApp")))
    .child(tide_icon(desc.icon, 15.0, P::accent()))
    .child(
        tsb(move || store.tr(desc.title_key), T::SUBHEAD, P::ink())
            .min_w(px(0.0))
            .truncate(),
    )
    .child(tide_icon(I::ChevronDown, 12.5, P::ink3()));
    if on_canvas {
        btn.min_w(px(0.0))
    } else {
        btn.flex_shrink_0()
    }
}

/// Out-of-flow anchored overlay host (`absolute().inset_0()`) mounting the official Quiet
/// Precision `oarchat_context_menu_card` directly underneath `anchor_ref` while `enabled()` and
/// `store.apps_switcher_menu_open.get()` are both true.
pub(crate) fn apps_switcher_menu_host_with_ref(
    store: ClientStore,
    current_app: WorkspaceAppId,
    anchor_ref: ElementRef,
    enabled: impl Fn() -> bool + 'static,
) -> View {
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || enabled() && store.apps_switcher_menu_open.get(),
            move || {
                let reduce_motion = store.viewport.get_untracked().reduce_motion;
                let apps = store.visible_workspace_apps();
                let app_rows: Vec<ContextMenuRow> = apps
                    .into_iter()
                    .map(|d| {
                        let id = d.id;
                        let is_cur = id == current_app;
                        ContextMenuRow::action(
                            format!("apps-switcher-item-{}", d.slug),
                            d.icon,
                            store.tr(d.title_key),
                            move || {
                                store.apps_switcher_menu_open.set(false);
                                store.open_workspace_app(id);
                            },
                        )
                        .with_icon_color(if is_cur { P::accent() } else { P::ink2() })
                        .with_selected(is_cur)
                    })
                    .collect();

                let is_pinned = store.is_workspace_app_pinned(current_app);
                let footer_rows = vec![
                    ContextMenuRow::action(
                        "apps-switcher-toggle-pin",
                        if is_pinned { I::PinOff } else { I::Pin },
                        store.tr(if is_pinned {
                            "appsUnpinFromRail"
                        } else {
                            "appsPinToRail"
                        }),
                        move || {
                            store.apps_switcher_menu_open.set(false);
                            store.toggle_pin_workspace_app(current_app);
                        },
                    )
                    .with_icon_color(if is_pinned {
                        P::accent()
                    } else {
                        P::ink2()
                    }),
                    ContextMenuRow::action(
                        "apps-switcher-all",
                        I::LayoutGrid,
                        store.tr("appsAllApps"),
                        move || {
                            store.apps_switcher_menu_open.set(false);
                            store.open_apps_hub();
                        },
                    )
                    .with_icon_color(P::ink2()),
                ];

                let spec = ContextMenuSpec::new("apps-switcher-menu", 236.0)
                    .bounded_height()
                    .group(ContextMenuGroup::titled(
                        store.tr("appsSwitchApp"),
                        app_rows,
                    ))
                    .group(ContextMenuGroup::unnamed(footer_rows));

                let card = oarchat_context_menu_card(spec, reduce_motion, false);
                overlay()
                    .anchor(&anchor_ref)
                    .placement(Placement::Bottom)
                    .align(Align::Start)
                    .offset(Points(6.0))
                    .margin(Points(8.0))
                    .on_press_outside(move |_: &Point<Points>| {
                        store.apps_switcher_menu_open.set(false);
                    })
                    .on_cancel(move |_: &()| {
                        store.mark_escape_consumed();
                        store.apps_switcher_menu_open.set(false);
                    })
                    .child(card)
            },
        ))
}

/// Convenience builder for an always-mounted App Switcher `(trigger, menu_host)` pair.
pub(crate) fn build_apps_switcher(
    store: ClientStore,
    current_app: WorkspaceAppId,
    on_canvas: bool,
    vp: ViewportProfile,
) -> (View, View) {
    let trigger_ref = element_ref();
    let trigger = apps_switcher_trigger_with_ref(store, current_app, on_canvas, vp, &trigger_ref);
    let menu_host = apps_switcher_menu_host_with_ref(store, current_app, trigger_ref, || true);
    (trigger, menu_host)
}

/// Borderless `P::canvas()` sidebar slot beside the Left Icon Rail on Desktop Flat Floating Island
/// shell (Scheme A: Sidebar Takeover). Only mounted when the active workspace app declares
/// `has_canvas_sidebar == true` (e.g., Issues); full-width apps (`Pulse`, `Beacon`) and All Apps
/// Hub render directly at 100% width with no outer sidebar.
pub fn apps_desktop_sidebar(store: ClientStore, top_inset: f32) -> View {
    match store.active_workspace_app.get() {
        Some(WorkspaceAppId::Issues) => crate::issues_view::desktop::issues_desktop_canvas_sidebar(
            store,
            crate::issues_view::desktop::IssuesSidebarMount::DockedCanvas(top_inset),
        )
        .key("apps-canvas-sidebar-issues"),
        _ => view(),
    }
}

/// Slide-over ceramic sidebar drawer for Pad Portrait / narrow split-screen (`sidebar_as_drawer`)
/// when an app with secondary navigation (e.g., Issues) is active.
pub fn apps_desktop_sidebar_drawer(store: ClientStore) -> View {
    match store.active_workspace_app.get() {
        Some(WorkspaceAppId::Issues) => crate::issues_view::desktop::issues_desktop_canvas_sidebar(
            store,
            crate::issues_view::desktop::IssuesSidebarMount::Drawer,
        )
        .key("apps-drawer-sidebar-issues"),
        _ => view(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMetricTone {
    Neutral,
    Green,
    Amber,
    Red,
}

impl AppMetricTone {
    fn value_color(self) -> AdaptiveColor {
        match self {
            Self::Neutral => P::ink(),
            Self::Green => P::green_text(),
            Self::Amber => P::amber_text(),
            Self::Red => P::red_text(),
        }
    }

    fn badge_colors(self) -> (AdaptiveColor, AdaptiveColor) {
        match self {
            Self::Neutral => (P::subtle(), P::ink2()),
            Self::Green => (P::green_soft(), P::green_text()),
            Self::Amber => (P::amber_soft(), P::amber_text()),
            Self::Red => (P::red_soft(), P::red_text()),
        }
    }

    fn dot_color(self) -> Option<AdaptiveColor> {
        match self {
            Self::Neutral => None,
            Self::Green => Some(P::green_dot()),
            Self::Amber => Some(P::amber()),
            Self::Red => Some(P::red()),
        }
    }
}

struct AppMetricItem {
    value: String,
    label: String,
    tone: AppMetricTone,
}

struct AppQuickJump {
    label: String,
    badge: Option<(String, AppMetricTone)>,
    on_press: Box<dyn Fn()>,
}

fn format_grouped_i64(n: i64) -> String {
    let neg = n < 0;
    let abs = n.unsigned_abs();
    if abs >= 100_000 {
        return format!("{}{:.1}k", if neg { "-" } else { "" }, abs as f64 / 1000.0);
    }
    let digits = abs.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn app_icon_palette(app: WorkspaceAppId) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match app {
        WorkspaceAppId::Issues => (P::accent_soft(), P::accent_border(), P::accent()),
        WorkspaceAppId::Pulse => (P::green_soft(), P::green_border(), P::green_text()),
        WorkspaceAppId::Beacon => (P::purple_soft(), P::purple_border(), P::purple()),
    }
}

fn app_sheet_badge_tone(app: WorkspaceAppId) -> SheetBadgeTone {
    match app {
        WorkspaceAppId::Issues => SheetBadgeTone::Accent,
        WorkspaceAppId::Pulse => SheetBadgeTone::Neutral,
        WorkspaceAppId::Beacon => SheetBadgeTone::Amber,
    }
}

fn app_live_dot(store: ClientStore, app: WorkspaceAppId) -> Option<AdaptiveColor> {
    match app {
        WorkspaceAppId::Issues => {
            if store.issues.triage_count() > 0 {
                AppMetricTone::Amber.dot_color()
            } else {
                None
            }
        }
        WorkspaceAppId::Pulse => store.analytics.overview.with(|ov| {
            ov.as_ref()
                .filter(|o| o.online_now > 0)
                .and_then(|_| AppMetricTone::Green.dot_color())
        }),
        WorkspaceAppId::Beacon => store.monitor.overview.with(|ov| {
            ov.as_ref().and_then(|o| {
                if o.active_incident_count > 0 {
                    AppMetricTone::Red.dot_color()
                } else if o.online_count > 0 {
                    AppMetricTone::Green.dot_color()
                } else {
                    None
                }
            })
        }),
    }
}

fn app_telemetry_metrics(store: ClientStore, app: WorkspaceAppId) -> Vec<AppMetricItem> {
    match app {
        WorkspaceAppId::Issues => {
            let triage = store.issues.triage_count();
            let (in_progress, total) = store.issues.issues.with(|list| {
                let ip = list.iter().filter(|i| i.status == "in_progress").count();
                (ip, list.len())
            });
            let active_cycle_pct = store.issues.cycles.with(|cs| {
                cs.iter()
                    .find(|c| c.status == "active" && c.total_count > 0)
                    .map(|c| (c.done_count * 100) / c.total_count)
            });
            if total == 0 && active_cycle_pct.is_none() {
                return Vec::new();
            }
            let third = match active_cycle_pct {
                Some(pct) => AppMetricItem {
                    value: format!("{pct}%"),
                    label: store.tr("appsMetricCycle"),
                    tone: AppMetricTone::Neutral,
                },
                None => AppMetricItem {
                    value: total.to_string(),
                    label: store.tr("appsMetricIssuesTotal"),
                    tone: AppMetricTone::Neutral,
                },
            };
            vec![
                AppMetricItem {
                    value: triage.to_string(),
                    label: store.tr("appsMetricTriage"),
                    tone: if triage > 0 {
                        AppMetricTone::Amber
                    } else {
                        AppMetricTone::Neutral
                    },
                },
                AppMetricItem {
                    value: in_progress.to_string(),
                    label: store.tr("appsMetricInProgress"),
                    tone: AppMetricTone::Neutral,
                },
                third,
            ]
        }
        WorkspaceAppId::Pulse => store.analytics.overview.with(|ov| match ov.as_ref() {
            Some(o) => {
                let blocked = o.bot_pv.saturating_add(o.suspect_pv);
                vec![
                    AppMetricItem {
                        value: format_grouped_i64(o.uv),
                        label: store.tr("appsMetricUv"),
                        tone: AppMetricTone::Neutral,
                    },
                    AppMetricItem {
                        value: format_grouped_i64(o.online_now),
                        label: store.tr("appsMetricOnline"),
                        tone: if o.online_now > 0 {
                            AppMetricTone::Green
                        } else {
                            AppMetricTone::Neutral
                        },
                    },
                    AppMetricItem {
                        value: format_grouped_i64(blocked),
                        label: store.tr("appsMetricBlocked"),
                        tone: AppMetricTone::Neutral,
                    },
                ]
            }
            None => Vec::new(),
        }),
        WorkspaceAppId::Beacon => store.monitor.overview.with(|ov| match ov.as_ref() {
            Some(o) => vec![
                AppMetricItem {
                    value: format!("{}/{}", o.online_count, o.total_count),
                    label: store.tr("appsMetricOnline"),
                    tone: AppMetricTone::Neutral,
                },
                AppMetricItem {
                    value: o.active_incident_count.to_string(),
                    label: store.tr("appsMetricAlerts"),
                    tone: if o.active_incident_count > 0 {
                        AppMetricTone::Red
                    } else {
                        AppMetricTone::Neutral
                    },
                },
                AppMetricItem {
                    value: format!("{}%", o.avg_cpu_pct.round().clamp(0.0, 100.0) as u32),
                    label: store.tr("appsMetricCpu"),
                    tone: AppMetricTone::Neutral,
                },
            ],
            None => Vec::new(),
        }),
    }
}

fn app_mobile_status_badge(
    store: ClientStore,
    app: WorkspaceAppId,
) -> Option<(String, AppMetricTone)> {
    match app {
        WorkspaceAppId::Issues => {
            let triage = store.issues.triage_count();
            if triage > 0 {
                return Some((
                    store.tr_args("appsBadgeTriage", &[("count", &triage.to_string())]),
                    AppMetricTone::Amber,
                ));
            }
            let total = store.issues.issues.with(Vec::len);
            (total > 0).then(|| {
                (
                    format!("{total} {}", store.tr("appsMetricIssuesTotal")),
                    AppMetricTone::Neutral,
                )
            })
        }
        WorkspaceAppId::Pulse => store.analytics.overview.with(|ov| {
            let o = ov.as_ref()?;
            if o.online_now > 0 {
                Some((
                    store.tr_args(
                        "appsBadgeOnline",
                        &[("count", &format_grouped_i64(o.online_now))],
                    ),
                    AppMetricTone::Green,
                ))
            } else {
                Some((
                    format!("{} {}", format_grouped_i64(o.uv), store.tr("appsMetricUv")),
                    AppMetricTone::Neutral,
                ))
            }
        }),
        WorkspaceAppId::Beacon => store.monitor.overview.with(|ov| {
            let o = ov.as_ref()?;
            if o.active_incident_count > 0 {
                Some((
                    store.tr_args(
                        "appsBadgeAlerts",
                        &[("count", &o.active_incident_count.to_string())],
                    ),
                    AppMetricTone::Red,
                ))
            } else if o.total_count > 0 {
                Some((
                    store.tr_args(
                        "appsBadgeHealthy",
                        &[
                            ("online", &o.online_count.to_string()),
                            ("total", &o.total_count.to_string()),
                        ],
                    ),
                    AppMetricTone::Green,
                ))
            } else {
                None
            }
        }),
    }
}

fn open_issues_subview(store: ClientStore, nav: IssuesNavSection) {
    let mobile_tab = match nav {
        IssuesNavSection::Triage => crate::issues_state::MobileIssuesTab::Triage,
        IssuesNavSection::MyIssues => crate::issues_state::MobileIssuesTab::MyIssues,
        IssuesNavSection::AllIssues | IssuesNavSection::Channel(_) => {
            crate::issues_state::MobileIssuesTab::AllIssues
        }
        IssuesNavSection::ActiveCycle => crate::issues_state::MobileIssuesTab::ActiveCycle,
        IssuesNavSection::Projects | IssuesNavSection::Project(_) => {
            crate::issues_state::MobileIssuesTab::Projects
        }
    };
    batch(|| {
        store.issues.active_nav.set(nav);
        store.issues.mobile_tab.set(mobile_tab);
        store.issues.mobile_detail_open.set(false);
        store.issues.mobile_channel_issues_id.set(None);
    });
    store.open_workspace_app(WorkspaceAppId::Issues);
}

fn open_pulse_subview(store: ClientStore, sec: AnalyticsSection) {
    store.analytics.section.set(sec);
    store.open_workspace_app(WorkspaceAppId::Pulse);
}

fn open_beacon_subview(store: ClientStore, sec: MonitorSection) {
    batch(|| {
        store.monitor.section.set(sec);
        store.monitor.mobile_node_open.set(false);
    });
    store.open_workspace_app(WorkspaceAppId::Beacon);
}

fn app_quick_jumps(store: ClientStore, app: WorkspaceAppId, is_mobile: bool) -> Vec<AppQuickJump> {
    match app {
        WorkspaceAppId::Issues => {
            let triage = store.issues.triage_count();
            let mut list = vec![
                AppQuickJump {
                    label: store.tr("appsQuickTriage"),
                    badge: (triage > 0).then(|| (triage.to_string(), AppMetricTone::Amber)),
                    on_press: Box::new(move || {
                        open_issues_subview(store, IssuesNavSection::Triage)
                    }),
                },
                AppQuickJump {
                    label: store.tr("appsQuickMyIssues"),
                    badge: None,
                    on_press: Box::new(move || {
                        open_issues_subview(store, IssuesNavSection::MyIssues)
                    }),
                },
            ];
            if is_mobile {
                list.push(AppQuickJump {
                    label: store.tr("appsQuickCycle"),
                    badge: None,
                    on_press: Box::new(move || {
                        open_issues_subview(store, IssuesNavSection::ActiveCycle)
                    }),
                });
            }
            list
        }
        WorkspaceAppId::Pulse => vec![
            AppQuickJump {
                label: store.tr("appsQuickPulseOverview"),
                badge: None,
                on_press: Box::new(move || open_pulse_subview(store, AnalyticsSection::Overview)),
            },
            AppQuickJump {
                label: store.tr("appsQuickPulseQuality"),
                badge: None,
                on_press: Box::new(move || open_pulse_subview(store, AnalyticsSection::Quality)),
            },
        ],
        WorkspaceAppId::Beacon => {
            let alerts = store
                .monitor
                .overview
                .with(|ov| ov.as_ref().map_or(0, |o| o.active_incident_count));
            vec![
                AppQuickJump {
                    label: store.tr("appsQuickBeaconAlerts"),
                    badge: (alerts > 0).then(|| (alerts.to_string(), AppMetricTone::Red)),
                    on_press: Box::new(move || open_beacon_subview(store, MonitorSection::Alerts)),
                },
                AppQuickJump {
                    label: store.tr("appsQuickBeaconNodes"),
                    badge: None,
                    on_press: Box::new(move || open_beacon_subview(store, MonitorSection::Fleet)),
                },
            ]
        }
    }
}

fn render_app_icon_tile(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    box_sz: f32,
    icon_sz: f32,
) -> View {
    let (bg, border, fg) = app_icon_palette(desc.id);
    let mut tile = view()
        .relative()
        .flex_shrink_0()
        .w(px(box_sz))
        .h(px(box_sz))
        .rounded(px(R::MD))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .justify_center()
        .child(tide_icon(desc.icon, icon_sz, fg));
    if let Some(dot_color) = app_live_dot(store, desc.id) {
        tile = tile.child(
            view()
                .absolute()
                .top(px(-3.0))
                .right(px(-3.0))
                .w(px(9.0))
                .h(px(9.0))
                .rounded(px(R::FULL))
                .bg(dot_color)
                .border_2()
                .border_color(P::surface()),
        );
    }
    tile
}

fn render_desktop_pin_icon_btn(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    vp: ViewportProfile,
) -> View {
    let app_id = desc.id;
    let is_pinned = store.is_workspace_app_pinned(app_id);
    let btn_sz = if vp.is_touch { 36.0 } else { 28.0 };
    let tip = if is_pinned {
        store.tr("appsUnpinFromRail")
    } else {
        store.tr("appsPinToRail")
    };
    ui_pressable(&format!("apps-card-pin-{}", desc.slug), move || {
        store.toggle_pin_workspace_app(app_id);
    })
    .flex_shrink_0()
    .w(px(btn_sz))
    .h(px(btn_sz))
    .rounded(px(R::SM))
    .border_1()
    .border_color(if is_pinned {
        P::accent_border()
    } else {
        P::transparent()
    })
    .bg(if is_pinned {
        P::accent_soft()
    } else {
        P::transparent()
    })
    .items_center()
    .justify_center()
    .hover(move |s| {
        s.bg(if is_pinned {
            P::accent_soft_hover()
        } else {
            P::subtle()
        })
        .border_color(if is_pinned {
            P::accent_border()
        } else {
            P::line()
        })
    })
    .focus_visible(|s| s.border_color(P::accent()))
    .tooltip(oarchat_tooltip(tip))
    .child(tide_icon(
        I::Pin,
        14.0,
        if is_pinned { P::accent() } else { P::ink3() },
    ))
}

fn render_telemetry_well(store: ClientStore, app: WorkspaceAppId) -> View {
    let metrics = app_telemetry_metrics(store, app);
    let well = view()
        .w_full()
        .mt(px(14.0))
        .px(px(11.0))
        .py(px(8.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line());

    if metrics.is_empty() {
        return well
            .flex_row()
            .items_center()
            .child(tc(store.tr("appsMetricReady"), T::MICRO, P::ink3()).truncate());
    }

    let mut row = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap();
    for m in metrics {
        row = row.child(
            ui_row(4.0)
                .items_center()
                .flex_shrink_0()
                .child(
                    tsb(m.value, T::MICRO, m.tone.value_color())
                        .font_family(F::MONO)
                        .tabular_nums(),
                )
                .child(tc(m.label, T::MICRO, P::ink2())),
        );
    }
    well.child(row)
}

fn render_desktop_app_card(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    vp: ViewportProfile,
) -> View {
    let app_id = desc.id;
    let touch_idx = vp.is_touch as usize;
    let action_h = [28.0, 36.0][touch_idx];
    let qlink_h = [26.0, 34.0][touch_idx];
    let open_font_sz = T::scaled([T::CAPTION, T::SUBHEAD][touch_idx], vp.text_scale);

    // Top row: sibling pressable identity area + single top-right pin toggle (no duplicate badge).
    let identity_area = ui_pressable("", move || {
        store.open_workspace_app(app_id);
    })
    .flex_1()
    .min_w(px(0.0))
    .flex_row()
    .items_center()
    .gap(px(12.0))
    .child(render_app_icon_tile(store, desc, 42.0, 19.0))
    .child(
        ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                tsb(
                    store.tr(desc.title_key),
                    T::scaled(T::BODY_MOBILE, vp.text_scale),
                    P::ink(),
                )
                .truncate(),
            )
            .child(tc(store.tr(desc.category.label_key()), T::MICRO, P::ink3()).truncate()),
    );

    let top_row = ui_row(10.0)
        .w_full()
        .items_start()
        .justify_between()
        .child(identity_area)
        .child(render_desktop_pin_icon_btn(store, desc, vp));

    // Middle pressable body stretches with `flex_1` so footers across all 3 cards share an exact
    // horizontal baseline regardless of line count.
    let middle_body = ui_pressable("", move || {
        store.open_workspace_app(app_id);
    })
    .w_full()
    .flex_1()
    .min_w(px(0.0))
    .mt(px(12.0))
    .flex_col()
    .child(
        view().w_full().min_h(px(40.0)).child(
            tc(
                store.tr(desc.description_key),
                T::scaled(T::SUBHEAD, vp.text_scale),
                P::ink2(),
            )
            .line_height(px(20.0)),
        ),
    )
    .child(render_telemetry_well(store, app_id));

    // Footer: quick-jump sub-view chips on left + calm internal `Enter ->` cue on right.
    let mut qlinks_row = ui_row(6.0)
        .items_center()
        .flex_wrap()
        .flex_1()
        .min_w(px(0.0));
    for (idx, q) in app_quick_jumps(store, app_id, false)
        .into_iter()
        .enumerate()
    {
        let on_press = q.on_press;
        let mut chip = ui_pressable(&format!("apps-card-qlink-{}-{idx}", desc.slug), move || {
            on_press();
        })
        .min_h(px(qlink_h))
        .px(px(8.0))
        .rounded(px(R::XS))
        .bg(P::transparent())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
        .focus_visible(|s| s.border_color(P::accent()))
        .child(tm(q.label, T::MICRO, P::ink2()));
        if let Some((badge_txt, badge_tone)) = q.badge {
            chip = chip.child(
                tsb(badge_txt, T::MICRO, badge_tone.value_color())
                    .font_family(F::MONO)
                    .tabular_nums(),
            );
        }
        qlinks_row = qlinks_row.child(chip);
    }

    let open_btn = ui_pressable(&format!("apps-card-open-{}", desc.slug), move || {
        store.open_workspace_app(app_id);
    })
    .flex_shrink_0()
    .flex_row()
    .items_center()
    .justify_center()
    .gap(px(4.0))
    .min_h(px(action_h))
    .px(px(8.0))
    .rounded(px(R::SM))
    .bg(P::transparent())
    .hover(|s| s.bg(P::subtle()))
    .active(|s| s.opacity(0.86))
    .focus_visible(|s| s.border_color(P::accent()))
    .child(tm(store.tr("appsEnterAction"), open_font_sz, P::ink2()))
    .child(tide_icon(I::ArrowRight, 13.5, P::ink3()));

    let footer = ui_row(8.0)
        .w_full()
        .mt(px(18.0))
        .items_center()
        .justify_between()
        .child(qlinks_row)
        .child(open_btn);

    let card_tid = format!("apps-hub-card-{}", desc.slug);
    view()
        .test_id(&card_tid)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .transition()
        .hover(|s| s.border_color(P::line_strong()))
        .child(top_row)
        .child(middle_body)
        .child(footer)
}

fn render_desktop_app_list_row(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    vp: ViewportProfile,
    island_w: f32,
    show_divider: bool,
) -> View {
    let app_id = desc.id;
    let action_h = if vp.is_touch { 36.0 } else { 28.0 };
    let show_metrics = island_w >= 740.0;
    let metrics = if show_metrics {
        app_telemetry_metrics(store, app_id)
    } else {
        Vec::new()
    };

    let main_press = ui_pressable("", move || {
        store.open_workspace_app(app_id);
    })
    .flex_1()
    .min_w(px(0.0))
    .flex_row()
    .items_center()
    .gap(px(12.0))
    .child(render_app_icon_tile(store, desc, 36.0, 17.5))
    .child(
        ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tsb(store.tr(desc.title_key), T::BODY_DESKTOP, P::ink()).truncate())
                    .child(tc(store.tr(desc.category.label_key()), T::MICRO, P::ink3()).truncate()),
            )
            .child(tc(store.tr(desc.description_key), T::CAPTION, P::ink2()).truncate()),
    );

    let mut metrics_row = ui_row(14.0).flex_shrink_0().items_center();
    for m in metrics.iter().take(2) {
        metrics_row = metrics_row.child(
            ui_row(4.0)
                .items_center()
                .child(
                    tsb(m.value.clone(), T::MICRO, m.tone.value_color())
                        .font_family(F::MONO)
                        .tabular_nums(),
                )
                .child(tc(m.label.clone(), T::MICRO, P::ink3())),
        );
    }

    let open_btn = ui_pressable(&format!("apps-card-open-{}", desc.slug), move || {
        store.open_workspace_app(app_id);
    })
    .flex_shrink_0()
    .flex_row()
    .items_center()
    .gap(px(4.0))
    .min_h(px(action_h))
    .px(px(8.0))
    .rounded(px(R::SM))
    .hover(|s| s.bg(P::subtle()))
    .child(tm(store.tr("appsEnterAction"), T::CAPTION, P::ink2()))
    .child(tide_icon(I::ArrowRight, 13.5, P::ink3()));

    let mut row = view()
        .test_id(&format!("apps-hub-card-{}", desc.slug))
        .w_full()
        .px(px(16.0))
        .py(px(13.0))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(16.0))
        .hover(|s| s.bg(P::subtle()))
        .child(main_press);
    if show_metrics && !metrics.is_empty() {
        row = row.child(metrics_row);
    }
    row = row.child(
        ui_row(6.0)
            .flex_shrink_0()
            .items_center()
            .child(render_desktop_pin_icon_btn(store, desc, vp))
            .child(open_btn),
    );
    if show_divider {
        row = row.border_t_1().border_color(P::line());
    }
    row
}

fn render_desktop_meta_band(store: ClientStore, island_w: f32) -> View {
    let items = [
        (I::Keyboard, "appsMetaCmdTitle", "appsMetaCmdDesc"),
        (I::Link, "appsMetaLinkTitle", "appsMetaLinkDesc"),
        (I::Shield, "appsMetaRbacTitle", "appsMetaRbacDesc"),
    ];
    let build_item = |(ic, title_k, desc_k): (I, &'static str, &'static str)| {
        view()
            .flex_1()
            .min_w(px(0.0))
            .p(px(14.0))
            .rounded(px(12.0))
            .bg(P::sheet_bg())
            .border_1()
            .border_color(P::line())
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(R::SM))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(ic, 14.0, P::ink2())),
            )
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tsb(store.tr(title_k), T::CAPTION, P::ink()))
                    .child(tc(store.tr(desc_k), T::MICRO, P::ink3()).line_height(px(17.0))),
            )
    };

    let cards = if island_w < 780.0 {
        let mut col = ui_col(10.0).w_full();
        for item in items {
            col = col.child(build_item(item));
        }
        col
    } else {
        let mut row = view().w_full().flex_row().items_stretch().gap(px(12.0));
        for item in items {
            row = row.child(build_item(item));
        }
        row
    };

    ui_col(10.0)
        .w_full()
        .mt(px(4.0))
        .child(ui_eyebrow(store.tr("appsMetaSectionTitle"), P::ink3()))
        .child(cards)
}

fn apps_rail_manager_menu_host(store: ClientStore, anchor_ref: ElementRef) -> View {
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || store.apps_rail_popover_open.get(),
            move || {
                let reduce_motion = store.viewport.get_untracked().reduce_motion;
                let apps = store.visible_workspace_apps();
                let rows: Vec<ContextMenuRow> = apps
                    .into_iter()
                    .map(|d| {
                        let id = d.id;
                        let pinned = store.is_workspace_app_pinned(id);
                        ContextMenuRow::action(
                            format!("apps-rail-mgr-item-{}", d.slug),
                            d.icon,
                            store.tr(d.title_key),
                            move || {
                                store.toggle_pin_workspace_app(id);
                            },
                        )
                        .with_icon_color(if pinned { P::accent() } else { P::ink3() })
                        .with_trailing(store.tr(if pinned {
                            "appsPinnedBadge"
                        } else {
                            "appsPinActionShort"
                        }))
                        .with_selected(pinned)
                    })
                    .collect();

                let heading = format!(
                    "{} · {}/{}",
                    store.tr("appsRailPinnedPopoverTitle"),
                    store.pinned_visible_workspace_apps().len(),
                    MAX_PINNED_RAIL_APPS
                );
                let spec = ContextMenuSpec::new("apps-rail-manager-menu", 252.0)
                    .bounded_height()
                    .group(ContextMenuGroup::titled(heading, rows));

                let card = oarchat_context_menu_card(spec, reduce_motion, false);
                overlay()
                    .anchor(&anchor_ref)
                    .placement(Placement::Bottom)
                    .align(Align::End)
                    .offset(Points(6.0))
                    .margin(Points(8.0))
                    .on_press_outside(move |_: &Point<Points>| {
                        store.apps_rail_popover_open.set(false);
                    })
                    .on_cancel(move |_: &()| {
                        store.mark_escape_consumed();
                        store.apps_rail_popover_open.set(false);
                    })
                    .child(card)
            },
        ))
}

fn apps_desktop_hub_page(store: ClientStore) -> View {
    let vp_init = store.viewport.get_untracked();
    let ctrl_h = vp_init.control_height();
    let ctrl_rad = [R::SM, R::MD][vp_init.is_touch as usize];
    let rail_mgr_ref = element_ref();
    let search_input_ref = element_ref();

    // Wire `/` shortcut (when not editing & no blocking modal) to focus the App Center search box.
    {
        let focus_ref = search_input_ref;
        on_key_with(
            "/",
            KeyOptions {
                when: nsh_core::keymap::When::NotEditing,
                ..Default::default()
            },
            move |_: &str| {
                if store.rail_view.get_untracked() == RailView::Apps
                    && store.active_workspace_app.get_untracked().is_none()
                    && !store.settings_open.get_untracked()
                    && !store.command_palette_open.get_untracked()
                    && store.overlay.with_untracked(Option::is_none)
                    && store.has_visible_workspace_apps_untracked()
                {
                    focus_ref.focus();
                }
            },
        );
    }

    // Unified 48px (52px touch) Quiet Precision Top Bar — aligned 1:1 with Chat/Issues/Notebook.
    let topbar_left = ui_row(9.0)
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .child(tide_icon(I::LayoutGrid, 16.5, P::accent()))
        .child(
            tsb(move || store.tr("appsHubTitle"), T::TITLE, P::ink())
                .letter_spacing(px(T::TRACKING_TITLE_PX))
                .truncate(),
        )
        .child(when(
            move || store.has_visible_workspace_apps() && store.viewport.get().width >= 700.0,
            move || {
                tc(
                    move || {
                        let cnt = store.visible_workspace_apps().len();
                        store.tr_args("appsHeaderCountInline", &[("count", &cnt.to_string())])
                    },
                    T::CAPTION,
                    P::ink3(),
                )
                .tabular_nums()
            },
        ));

    let search_font_sz = T::scaled(
        if vp_init.is_touch {
            T::BODY_MOBILE
        } else {
            T::SUBHEAD
        },
        vp_init.text_scale,
    );
    let rail_mgr_ref_btn = rail_mgr_ref;
    let search_ref_in = search_input_ref;
    let topbar_right = when(
        move || store.has_visible_workspace_apps(),
        move || {
            let clear_or_hint = dynamic(move || {
                if !store.apps_search_query.with(String::is_empty) {
                    let clear_sz = if vp_init.is_touch { 30.0 } else { 18.0 };
                    ui_pressable("apps-search-clear", move || {
                        store.apps_search_query.set(String::new());
                    })
                    .flex_shrink_0()
                    .w(px(clear_sz))
                    .h(px(clear_sz))
                    .rounded(px(R::FULL))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tide_icon(I::Close, 11.5, P::ink3()))
                } else if !vp_init.is_touch {
                    view()
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .child(tc("/", 10.5, P::ink3()).font_family(F::MONO))
                } else {
                    view()
                }
            });

            let search_box = ui_row(7.0)
                .w(move || {
                    let w = store.viewport.get().width;
                    px(if w < 700.0 {
                        150.0
                    } else if w < 780.0 {
                        184.0
                    } else {
                        232.0
                    })
                })
                .h(px(ctrl_h))
                .px(px(9.0))
                .rounded(px(ctrl_rad))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .transition()
                .hover(|s| s.border_color(P::line_strong()))
                .focus_within(|s| s.bg(P::surface()).border_color(P::accent()))
                .items_center()
                .child(tide_icon(I::Search, 13.5, P::ink3()))
                .child(
                    input()
                        .test_id("apps-search-input")
                        .element_ref(&search_ref_in)
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .bg(P::transparent())
                        .value(move || store.apps_search_query.get())
                        .placeholder(move || store.tr("appsSearchPlaceholder"))
                        .text_size(px(search_font_sz))
                        .text_color(P::ink())
                        .on_change(move |next: &str| store.apps_search_query.set(next.to_string())),
                )
                .child(clear_or_hint);

            let rail_mgr_btn = ui_pressable("apps-rail-manager-btn", move || {
                let next = !store.apps_rail_popover_open.get_untracked();
                store.apps_switcher_menu_open.set(false);
                store.apps_rail_popover_open.set(next);
            })
            .element_ref(&rail_mgr_ref_btn)
            .flex_shrink_0()
            .h(px(ctrl_h))
            .px(px(9.0))
            .rounded(px(ctrl_rad))
            .border_1()
            .bg(move || {
                if store.apps_rail_popover_open.get() {
                    P::accent_soft()
                } else {
                    P::surface()
                }
            })
            .border_color(move || {
                if store.apps_rail_popover_open.get() {
                    P::accent_border()
                } else {
                    P::line()
                }
            })
            .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .tooltip(oarchat_tooltip(move || {
                store.tr("appsRailPinnedPopoverTitle")
            }))
            .child(tide_icon(I::Pin, 13.0, move || {
                if store.apps_rail_popover_open.get() {
                    P::accent()
                } else {
                    P::ink3()
                }
            }))
            .child(when(
                move || store.viewport.get().width >= 700.0,
                move || {
                    tm(
                        move || store.tr("appsRailPinnedTrigger"),
                        T::CAPTION,
                        move || {
                            if store.apps_rail_popover_open.get() {
                                P::accent()
                            } else {
                                P::ink2()
                            }
                        },
                    )
                },
            ))
            .child(
                tc(
                    move || {
                        format!(
                            "{}/{}",
                            store.pinned_visible_workspace_apps().len(),
                            MAX_PINNED_RAIL_APPS
                        )
                    },
                    T::MICRO,
                    move || {
                        if store.apps_rail_popover_open.get() {
                            P::accent()
                        } else {
                            P::ink3()
                        }
                    },
                )
                .font_family(F::MONO)
                .tabular_nums(),
            );

            ui_row(8.0)
                .flex_shrink_0()
                .items_center()
                .child(search_box)
                .child(rail_mgr_btn)
        },
    );

    let header = ui_row(12.0)
        .w_full()
        .h(px(if vp_init.is_touch { 52.0 } else { 48.0 }))
        .px(px(20.0))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(topbar_left)
        .child(topbar_right);

    let body = dynamic(move || {
        let vp = store.viewport.get();
        let visible_all = store.visible_workspace_apps();
        let filtered = filtered_visible_apps(store);
        let view_mode = store.apps_view_mode.get();
        let cur_cat = store.apps_category_filter.get();
        let cur_q = store.apps_search_query.get();

        // Scheme A: All Apps Hub always runs full-width (`56pt` Rail + `100%` floating island).
        let island_w = (vp.width - 72.0).max(320.0);
        let pad_x = if island_w < 780.0 { 20.0 } else { 32.0 };
        let pad_top = if island_w < 780.0 { 20.0 } else { 26.0 };

        if visible_all.is_empty() {
            return view()
                .w_full()
                .items_center()
                .px(px(pad_x))
                .py(px(72.0))
                .child(
                    ui_col(8.0)
                        .items_center()
                        .child(
                            view()
                                .w(px(48.0))
                                .h(px(48.0))
                                .rounded(px(R::LG))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .items_center()
                                .justify_center()
                                .mb(px(4.0))
                                .child(tide_icon(I::Shield, 22.0, P::ink3())),
                        )
                        .child(tsb(store.tr("appsEmptyGuest"), T::BODY_DESKTOP, P::ink()))
                        .child(tc(store.tr("appsEmptyGuestSub"), T::CAPTION, P::ink3())),
                );
        }

        let mut container = ui_col(20.0).w_full().max_w(px(1060.0));

        // Optional inline pin-cap notice (zero noisy toast for normal pin/unpin).
        if store.apps_pin_cap_notice.get() {
            container = container.child(
                ui_row(8.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(R::MD))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .items_center()
                    .justify_between()
                    .child(
                        tm(
                            store.tr_args(
                                "appsPinCapInlineNotice",
                                &[("max", &MAX_PINNED_RAIL_APPS.to_string())],
                            ),
                            T::CAPTION,
                            P::amber_text(),
                        )
                        .flex_1()
                        .min_w(px(0.0)),
                    )
                    .child(
                        ui_pressable("apps-pin-cap-dismiss", move || {
                            store.apps_pin_cap_notice.set(false);
                        })
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(R::FULL))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Close, 12.0, P::amber_text())),
                    ),
            );
        }

        // Quiet Ghost Category Tabs + Grid/List View Toggle.
        let mut cat_tabs = ui_row(4.0).items_center().flex_wrap();
        for &cat in WorkspaceAppCategory::ALL {
            let cnt = if cat == WorkspaceAppCategory::All {
                visible_all.len()
            } else {
                visible_all.iter().filter(|d| d.category == cat).count()
            };
            if cat != WorkspaceAppCategory::All && cnt == 0 {
                continue;
            }
            let active = cur_cat == cat;
            let tab_h = if vp.is_touch { 38.0 } else { 30.0 };
            cat_tabs = cat_tabs.child(
                ui_pressable(&format!("apps-cat-{}", cat.slug()), move || {
                    store.apps_category_filter.set(cat);
                })
                .min_h(px(tab_h))
                .px(px(11.0))
                .rounded(px(R::SM))
                .border_1()
                .bg(if active {
                    P::accent_soft()
                } else {
                    P::transparent()
                })
                .border_color(if active {
                    P::accent_border()
                } else {
                    P::transparent()
                })
                .hover(move |s| {
                    s.bg(if active {
                        P::accent_soft_hover()
                    } else {
                        row_hover_wash()
                    })
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tm(
                    store.tr(cat.label_key()),
                    T::scaled(T::CAPTION, vp.text_scale),
                    if active { P::accent() } else { P::ink2() },
                ))
                .child(
                    tc(
                        cnt.to_string(),
                        T::MICRO,
                        if active { P::accent() } else { P::ink3() },
                    )
                    .font_family(F::MONO)
                    .tabular_nums(),
                ),
            );
        }

        let toggle_btn_sz = if vp.is_touch { 32.0 } else { 26.0 };
        let view_toggle = ui_row(2.0)
            .flex_shrink_0()
            .p(px(2.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_pressable("apps-view-grid", move || {
                    store.apps_view_mode.set(AppsViewMode::Grid);
                })
                .w(px(toggle_btn_sz))
                .h(px(toggle_btn_sz - 2.0))
                .rounded(px(R::XS))
                .bg(if view_mode == AppsViewMode::Grid {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .tooltip(oarchat_tooltip(store.tr("appsViewGrid")))
                .child(tide_icon(
                    I::LayoutGrid,
                    14.0,
                    if view_mode == AppsViewMode::Grid {
                        P::ink()
                    } else {
                        P::ink3()
                    },
                )),
            )
            .child(
                ui_pressable("apps-view-list", move || {
                    store.apps_view_mode.set(AppsViewMode::List);
                })
                .w(px(toggle_btn_sz))
                .h(px(toggle_btn_sz - 2.0))
                .rounded(px(R::XS))
                .bg(if view_mode == AppsViewMode::List {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .tooltip(oarchat_tooltip(store.tr("appsViewList")))
                .child(tide_icon(
                    I::ListBulleted,
                    14.0,
                    if view_mode == AppsViewMode::List {
                        P::ink()
                    } else {
                        P::ink3()
                    },
                )),
            );

        let filter_row = ui_row(12.0)
            .w_full()
            .items_center()
            .justify_between()
            .flex_wrap()
            .child(cat_tabs)
            .child(view_toggle);
        container = container.child(filter_row);

        // Main Apps Content: 3-column balanced grid (cols=3 down to 860pt island) or compact list.
        if filtered.is_empty() {
            container = container.child(
                ui_col(8.0)
                    .w_full()
                    .py(px(64.0))
                    .items_center()
                    .child(
                        view()
                            .w(px(46.0))
                            .h(px(46.0))
                            .rounded(px(R::LG))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_center()
                            .mb(px(4.0))
                            .child(tide_icon(I::Search, 20.0, P::ink3())),
                    )
                    .child(tsb(store.tr("appsEmptySearch"), T::BODY_DESKTOP, P::ink()))
                    .child(tc(store.tr("appsEmptySearchSub"), T::CAPTION, P::ink3()))
                    .child(
                        ui_pressable("apps-reset-filters-btn", move || {
                            batch(|| {
                                store.apps_search_query.set(String::new());
                                store.apps_category_filter.set(WorkspaceAppCategory::All);
                            });
                        })
                        .mt(px(6.0))
                        .min_h(px(vp.control_height()))
                        .px(px(12.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line_strong())
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(P::subtle()))
                        .child(tm(
                            store.tr("appsResetFilters"),
                            T::CAPTION,
                            P::ink(),
                        )),
                    ),
            );
        } else if view_mode == AppsViewMode::List {
            let mut list_card = view()
                .w_full()
                .rounded(px(R::LG))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .shadow_2xs()
                .overflow_hidden()
                .flex_col();
            for (idx, desc) in filtered.iter().enumerate() {
                list_card = list_card.child(render_desktop_app_list_row(
                    store,
                    *desc,
                    vp,
                    island_w,
                    idx > 0,
                ));
            }
            container = container.child(list_card);
        } else {
            let cols = if island_w < 620.0 {
                1usize
            } else if island_w >= 860.0 && visible_all.len() >= 3 {
                3usize
            } else {
                2usize
            };
            let mut grid = ui_col(16.0).w_full();
            for chunk in filtered.chunks(cols) {
                let mut row = view().w_full().flex_row().items_stretch().gap(px(16.0));
                for desc in chunk {
                    row = row.child(render_desktop_app_card(store, *desc, vp));
                }
                for _ in chunk.len()..cols {
                    row = row.child(view().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
            container = container.child(grid);
        }

        // Calm workspace capability & shortcuts footer band when showing all apps unfiltered.
        if cur_q.trim().is_empty() && cur_cat == WorkspaceAppCategory::All {
            container = container.child(render_desktop_meta_band(store, island_w));
        }

        view()
            .w_full()
            .items_center()
            .px(px(pad_x))
            .pt(px(pad_top))
            .pb(px(36.0))
            .child(container)
    });

    view()
        .test_id("apps-hub-page")
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(body),
        )
        .child(apps_rail_manager_menu_host(store, rail_mgr_ref))
}

/// Pure ceramic-surface (`P::surface()`) island body hosted inside `desktop-floating-island`
/// when `RailView::Apps` is active.
pub fn apps_desktop_island(store: ClientStore) -> View {
    view()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(P::surface())
        .child(dynamic(move || match store.active_workspace_app.get() {
            Some(app) => render_active_workspace_app_for_desktop_island(store, app),
            None => apps_desktop_hub_page(store).key("apps-hub-page"),
        }))
}

fn apps_mobile_action_sheet_overlay(store: ClientStore) -> View {
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || store.apps_mobile_sheet_app.get().is_some(),
            move || {
                let Some(app_id) = store.apps_mobile_sheet_app.get_untracked() else {
                    return view();
                };
                let desc = app_id.descriptor();
                let vp = store.viewport.get_untracked();
                let title = store.tr(desc.title_key);
                let cat_lbl = store.tr(desc.category.label_key());
                let sub = store.tr_args("appsMobileSheetSubtitle", &[("category", &cat_lbl)]);
                let close = move || store.apps_mobile_sheet_app.set(None);

                let mut primary_rows = vec![SheetRow::action(
                    format!("apps-sheet-open-{}", desc.slug),
                    I::ArrowRight,
                    store.tr_args("appsMobileSheetOpenApp", &[("name", &title)]),
                    move || {
                        store.trigger_haptic(Haptic::Selection);
                        store.apps_mobile_sheet_app.set(None);
                        store.open_workspace_app(app_id);
                    },
                )];
                if let Some(first_jump) = app_quick_jumps(store, app_id, true).into_iter().next() {
                    let on_press = first_jump.on_press;
                    let mut row = SheetRow::action(
                        format!("apps-sheet-jump-{}", desc.slug),
                        desc.icon,
                        first_jump.label,
                        move || {
                            store.trigger_haptic(Haptic::Selection);
                            store.apps_mobile_sheet_app.set(None);
                            on_press();
                        },
                    );
                    if let Some((badge_txt, _)) = first_jump.badge {
                        row = row.with_trailing(badge_txt);
                    }
                    primary_rows.push(row);
                }

                let rbac_row = SheetRow::action(
                    "apps-sheet-rbac-note",
                    I::Shield,
                    store.tr("appsMobileSheetRbacNote"),
                    || {},
                )
                .with_disabled(true);

                let spec = BottomSheetSpec::new("apps-mobile-action-sheet")
                    .header(SheetHeader::with_icon(
                        desc.icon,
                        app_sheet_badge_tone(app_id),
                        title,
                        Some(sub),
                        Some("apps-mobile-sheet-close".to_string()),
                        store.tr("close"),
                    ))
                    .group(primary_rows)
                    .group(vec![rbac_row]);

                oarchat_bottom_sheet_overlay(
                    Some("apps-mobile-sheet-backdrop"),
                    None,
                    spec,
                    vp,
                    move || {
                        let c = store.viewport_chrome_memo.get();
                        (c.safe_left, c.safe_right, c.safe_bottom)
                    },
                    close,
                )
            },
        ))
}

/// Level-2 Mobile Apps Center screen pushed onto `mobile_hub_shell`'s native `NavStack`.
pub fn apps_mobile_center_screen(store: ClientStore) -> View {
    let vp_init = store.viewport.get_untracked();

    let back_btn = ui_pressable("rail-mobile-back", move || {
        store.pop_mobile_screen(move || {
            store.apps_mobile_sheet_app.set(None);
            store.apps_mobile_search_open.set(false);
            store.monitor.mobile_node_open.set(false);
            store.active_workspace_app.set(None);
            store.rail_view.set(RailView::Home);
        });
    })
    .min_w(px(44.0))
    .min_h(px(44.0))
    .rounded(px(R::MD))
    .items_center()
    .justify_center()
    .child(tide_icon(I::ArrowLeft, 20.0, P::ink()));

    let search_toggle_btn = when(
        move || store.has_visible_workspace_apps(),
        move || {
            ui_pressable("apps-mobile-search-toggle", move || {
                store.trigger_haptic(Haptic::Selection);
                let next = !store.apps_mobile_search_open.get_untracked();
                store.apps_mobile_search_open.set(next);
                if !next {
                    store.apps_search_query.set(String::new());
                }
            })
            .min_w(px(44.0))
            .min_h(px(44.0))
            .rounded(px(R::MD))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Search, 18.5, move || {
                if store.apps_mobile_search_open.get()
                    || !store.apps_search_query.with(String::is_empty)
                {
                    P::accent()
                } else {
                    P::ink2()
                }
            }))
        },
    );

    let header = ui_row(6.0)
        .test_id("apps-mobile-header")
        .w_full()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .pt(move || px(store.viewport_chrome_memo.get().safe_top + 6.0))
        .pb(px(8.0))
        .pl(move || px(6.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(8.0 + store.viewport_chrome_memo.get().safe_right))
        .items_center()
        .child(back_btn)
        .child(
            ui_row(7.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(
                    tsb(move || store.tr("appsHubTitle"), T::TITLE, P::ink())
                        .letter_spacing(px(T::TRACKING_TITLE_PX))
                        .truncate(),
                )
                .child(when(
                    move || store.has_visible_workspace_apps(),
                    move || {
                        view()
                            .flex_shrink_0()
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded(px(R::FULL))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                tsb(
                                    move || {
                                        SharedString::from(
                                            store.visible_workspace_apps().len().to_string(),
                                        )
                                    },
                                    T::MICRO,
                                    P::ink3(),
                                )
                                .font_family(F::MONO)
                                .tabular_nums(),
                            )
                    },
                )),
        )
        .child(search_toggle_btn);

    // Collapsible mobile search drawer: hidden by default for <= 5 apps so cards sit above the fold.
    let search_drawer = when(
        move || {
            let visible_len = store.visible_workspace_apps().len();
            visible_len > 0
                && (visible_len > 5
                    || store.apps_mobile_search_open.get()
                    || !store.apps_search_query.with(String::is_empty))
        },
        move || {
            let search_field = oarchat_input(
                "mobile-apps-search-input",
                store.apps_search_query,
                store.t("appsSearchPlaceholder"),
                vp_init,
                false,
            )
            .flex_1()
            .min_w(px(0.0));
            let cancel_btn = when(
                move || store.visible_workspace_apps().len() <= 5,
                move || {
                    ui_pressable("apps-mobile-search-cancel", move || {
                        dismiss_keyboard();
                        batch(|| {
                            store.apps_mobile_search_open.set(false);
                            store.apps_search_query.set(String::new());
                        });
                    })
                    .flex_shrink_0()
                    .min_h(px(44.0))
                    .px(px(8.0))
                    .items_center()
                    .justify_center()
                    .child(tm(
                        move || store.tr("cancel"),
                        T::scaled(T::SUBHEAD, vp_init.text_scale),
                        P::accent(),
                    ))
                },
            );
            ui_row(8.0)
                .w_full()
                .bg(P::surface())
                .border_b_1()
                .border_color(P::line())
                .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(10.0 + store.viewport_chrome_memo.get().safe_right))
                .py(px(8.0))
                .items_center()
                .child(search_field)
                .child(cancel_btn)
        },
    );

    let list_content = dynamic(move || {
        let vp = store.viewport.get();
        let visible_all = store.visible_workspace_apps();
        let filtered = filtered_visible_apps(store);
        let cur_cat = store.apps_category_filter.get();

        if visible_all.is_empty() {
            return ui_col(8.0)
                .w_full()
                .py(px(56.0))
                .items_center()
                .child(tide_icon(I::Shield, 26.0, P::ink4()))
                .child(tsb(store.tr("appsEmptyGuest"), T::SUBHEAD, P::ink2()))
                .child(tc(store.tr("appsEmptyGuestSub"), T::CAPTION, P::ink3()));
        }

        let mut stack = ui_col(12.0).w_full();

        // Show horizontal category chips cleanly when > 3 apps or actively filtered (zero leaked effects).
        if visible_all.len() > 3 || cur_cat != WorkspaceAppCategory::All {
            let mut cat_row = ui_row(6.0).items_center();
            let cat_h = if vp.width <= 340.0 || vp.text_scale > 1.1 {
                44.0
            } else {
                36.0
            };
            let cat_sz = T::scaled(T::CAPTION, vp.text_scale);
            for &cat in WorkspaceAppCategory::ALL {
                let cnt = if cat == WorkspaceAppCategory::All {
                    visible_all.len()
                } else {
                    visible_all.iter().filter(|d| d.category == cat).count()
                };
                if cat != WorkspaceAppCategory::All && cnt == 0 {
                    continue;
                }
                let active = cur_cat == cat;
                cat_row = cat_row.child(
                    ui_pressable(&format!("mobile-apps-cat-{}", cat.slug()), move || {
                        store.trigger_haptic(Haptic::Selection);
                        store.apps_category_filter.set(cat);
                    })
                    .flex_shrink_0()
                    .min_h(px(cat_h))
                    .px(px(12.0))
                    .rounded(px(R::FULL))
                    .border_1()
                    .bg(if active {
                        P::accent_soft()
                    } else {
                        P::surface()
                    })
                    .border_color(if active {
                        P::accent_border()
                    } else {
                        P::line()
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(tm(
                        store.tr(cat.label_key()),
                        cat_sz,
                        if active { P::accent() } else { P::ink2() },
                    ))
                    .child(
                        tc(
                            cnt.to_string(),
                            T::MICRO,
                            if active { P::accent() } else { P::ink3() },
                        )
                        .font_family(F::MONO)
                        .tabular_nums(),
                    ),
                );
            }
            let cat_strip = scroll()
                .w_full()
                .horizontal()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
                .child(cat_row);
            stack = stack.child(cat_strip);
        }

        if filtered.is_empty() {
            return stack.child(
                ui_col(8.0)
                    .w_full()
                    .py(px(48.0))
                    .items_center()
                    .child(tide_icon(I::Search, 26.0, P::ink4()))
                    .child(tsb(store.tr("appsEmptySearch"), T::SUBHEAD, P::ink2()))
                    .child(tc(store.tr("appsEmptySearchSub"), T::CAPTION, P::ink3()))
                    .child(
                        ui_pressable("apps-reset-filters-btn", move || {
                            batch(|| {
                                store.apps_search_query.set(String::new());
                                store.apps_category_filter.set(WorkspaceAppCategory::All);
                            });
                        })
                        .mt(px(6.0))
                        .min_h(px(44.0))
                        .px(px(16.0))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line_strong())
                        .items_center()
                        .justify_center()
                        .child(tm(
                            store.tr("appsResetFilters"),
                            T::SUBHEAD,
                            P::ink(),
                        )),
                    ),
            );
        }

        let qlink_h = if vp.width <= 340.0 || vp.text_scale > 1.1 {
            44.0
        } else {
            36.0
        };
        let title_sz = T::scaled(T::BODY_MOBILE, vp.text_scale);
        let sub_sz = T::scaled(T::CAPTION, vp.text_scale);
        let chip_sz = T::scaled(T::CAPTION, vp.text_scale);

        for desc in filtered {
            let app_id = desc.id;
            let mut top_line = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .flex_wrap()
                .child(tsb(store.tr(desc.title_key), title_sz, P::ink()));
            if let Some((badge_txt, badge_tone)) = app_mobile_status_badge(store, app_id) {
                let (bg, fg) = badge_tone.badge_colors();
                top_line = top_line.child(
                    view()
                        .flex_shrink_0()
                        .px(px(7.5))
                        .py(px(2.0))
                        .rounded(px(R::FULL))
                        .bg(bg)
                        .child(tsb(badge_txt, T::MICRO, fg).tabular_nums()),
                );
            }

            let main_row = ui_pressable(&format!("mobile-app-row-{}", desc.slug), move || {
                store.trigger_haptic(Haptic::Selection);
                store.open_workspace_app(app_id);
            })
            .w_full()
            .min_h(px(64.0))
            .px(px(14.0))
            .pt(px(13.0))
            .pb(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                ui_row(12.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_start()
                    .child(render_app_icon_tile(store, desc, 42.0, 19.0))
                    .child(
                        ui_col(3.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(top_line)
                            .child(tc(store.tr(desc.subtitle_key), sub_sz, P::ink2())),
                    ),
            )
            .child(view().flex_shrink_0().child(tide_icon(
                I::ChevronRight,
                15.0,
                P::ink4(),
            )));

            let mut qlinks = ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .flex_wrap();
            for (idx, q) in app_quick_jumps(store, app_id, true).into_iter().enumerate() {
                let on_press = q.on_press;
                let mut chip = ui_pressable(
                    &format!("mobile-app-qlink-{}-{idx}", desc.slug),
                    move || {
                        store.trigger_haptic(Haptic::Selection);
                        on_press();
                    },
                )
                .min_h(px(qlink_h))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(tm(q.label, chip_sz, P::ink2()));
                if let Some((badge_txt, badge_tone)) = q.badge {
                    chip = chip.child(
                        tsb(badge_txt, T::MICRO, badge_tone.value_color())
                            .font_family(F::MONO)
                            .tabular_nums(),
                    );
                }
                qlinks = qlinks.child(chip);
            }

            let more_btn = ui_pressable(&format!("mobile-app-more-{}", desc.slug), move || {
                store.trigger_haptic(Haptic::Selection);
                store.apps_mobile_sheet_app.set(Some(app_id));
            })
            .flex_shrink_0()
            .min_w(px(44.0))
            .min_h(px(44.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .child(tide_icon(I::MoreHoriz, 17.5, P::ink3()));

            let actions_row = ui_row(6.0)
                .w_full()
                .pl(px(14.0))
                .pr(px(8.0))
                .pb(px(10.0))
                .items_center()
                .justify_between()
                .child(qlinks)
                .child(more_btn);

            let card = view()
                .w_full()
                .flex_shrink_0()
                .rounded(px(R::LG))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .shadow_2xs()
                .overflow_hidden()
                .flex_col()
                .child(crate::with_row_press_feedback(main_row, store))
                .child(actions_row);
            stack = stack.child(card);
        }

        stack
    });

    let scroll_body = ui_col(12.0)
        .w_full()
        .pt(px(14.0))
        .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
        .pb(move || px(24.0 + store.viewport_chrome_memo.get().safe_bottom))
        .child(list_content);

    view()
        .test_id("apps-mobile-center")
        .relative()
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(header)
        .child(search_drawer)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(scroll_body),
        )
        .child(apps_mobile_action_sheet_overlay(store))
}

/// Level-3 Mobile App Detail screen pushed on top of `apps_mobile_center_screen`.
pub fn apps_mobile_detail_screen(store: ClientStore) -> View {
    view().size_full().bg(P::surface()).child(dynamic(move || {
        match store.active_workspace_app.get() {
            Some(app) => render_active_workspace_app_standalone(store, app),
            None => view(),
        }
    }))
}

/// Unified Apps view rendered inside `rail_workspace_view` on Book / Tabletop / fallback shells.
pub fn apps_pane_view(store: ClientStore) -> View {
    view().size_full().child(dynamic(move || {
        let vf = store.viewport_flags_memo.get();
        if vf.is_compact_shell {
            if store.active_workspace_app.get().is_some() {
                return apps_mobile_detail_screen(store).key("apps-compact-detail");
            }
            return apps_mobile_center_screen(store).key("apps-compact-center");
        }

        match store.active_workspace_app.get() {
            Some(app) => render_active_workspace_app_standalone(store, app),
            None => apps_desktop_hub_page(store).key("apps-hub-page"),
        }
    }))
}
