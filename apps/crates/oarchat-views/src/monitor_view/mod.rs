//! OarChat Beacon Native Server Monitoring View (Shared Desktop + Tablet + Mobile Pure Rust NSH)
//! & Channel Monitor Card Renderer (Strict Guest Redaction, P0-1).
//!
//! Quiet Precision v5.0 Guarantees:
//! - Calm ceramic surfaces (`P::surface()`, `P::sheet_bg()`), whisper-thin `1px` hairlines (`P::line()`).
//! - Single primary CTA (`V::Primary`) per viewport (`+ Add Server`).
//! - Static semantic status dots (ZERO neon glows or idle animation battery drain).
//! - 4 core KPI cards + compact secondary strip; Cards / List view switchable on Desktop.
//! - Mobile 5-second inverted pyramid + stacked partition bars + `>= 44pt` touch targets +
//!   dedicated Level-4 `monitor_mobile_node_screen` on `MobileRoute::BeaconNode`.
//! - `.bounces(false)` on EVERY `scroll()`; zero hardcoded hex colors; zero raw CJK.

pub mod charts;
pub mod dialogs;

use crate::monitor_api;
use crate::monitor_state::{
    MonitorFleetViewMode, MonitorGroupFilter, MonitorModal, MonitorNodeSubTab, MonitorSection,
    MonitorSortOrder,
};
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use charts::{
    MonitorChartKind, render_metric_chart, render_progress_bar, render_sparkline,
    render_uptime_bars,
};
use nsh_core::prelude::*;
use oarchat_protocol::{MonitorCardDto, MonitorNodeDetailResponse, MonitorNodeSummaryDto};
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_button, oarchat_filter_chip, oarchat_input, oarchat_switch,
    oarchat_tooltip, tide_icon, ui_card, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn status_dot(status: &str) -> View {
    let col = match status {
        "offline" => P::red(),
        "warn" => P::amber(),
        "online" => P::green_dot(),
        _ => P::ink4(),
    };
    view()
        .flex_shrink_0()
        .w(px(7.0))
        .h(px(7.0))
        .rounded(px(R::FULL))
        .bg(col)
}

fn semantic_pill(
    label: impl IntoReactive<SharedString>,
    fg: AdaptiveColor,
    bg: AdaptiveColor,
) -> View {
    view()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(ui_txt(label, T::MICRO, FontWeight::SEMIBOLD, fg))
}

fn status_pill(store: ClientStore, status: &str) -> View {
    let (key, fg, bg) = match status {
        "offline" => ("beaconStatusOffline", P::red_text(), P::red_soft()),
        "warn" => ("beaconStatusWarn", P::amber_text(), P::amber_soft()),
        "online" => ("beaconStatusOnline", P::green_text(), P::green_soft()),
        _ => ("beaconStatusPending", P::ink2(), P::well()),
    };
    semantic_pill(store.tr(key), fg, bg)
}

fn container_status_pill(store: ClientStore, status: &str) -> View {
    let (key, fg, bg) = match status.trim().to_ascii_lowercase().as_str() {
        "running" => ("beaconContainerRunning", P::green_text(), P::green_soft()),
        "stopped" => ("beaconContainerStopped", P::ink2(), P::well()),
        "restarting" => (
            "beaconContainerRestarting",
            P::amber_text(),
            P::amber_soft(),
        ),
        "oomkilled" => ("beaconContainerOom", P::red_text(), P::red_soft()),
        "exited" | "dead" => ("beaconContainerExited", P::red_text(), P::red_soft()),
        _ => ("beaconStatusOffline", P::red_text(), P::red_soft()),
    };
    semantic_pill(store.tr(key), fg, bg)
}

fn format_rule_threshold(store: ClientStore, metric_kind: &str, threshold: f64) -> String {
    let num = if (threshold.fract()).abs() < 0.01 {
        format!("{threshold:.0}")
    } else {
        format!("{threshold:.1}")
    };
    match metric_kind {
        "cpu" | "ram" | "disk" => format!("{num}%"),
        "offline" => format!("{num}s"),
        "ssl_expiry" => store.tr_args("beaconUnitDays", &[("n", &num)]),
        "container_restart" | "probe_down" => store.tr_args("beaconUnitCount", &[("n", &num)]),
        _ => num,
    }
}

fn render_period_switcher(
    store: ClientStore,
    id_prefix: &'static str,
    vp: ViewportProfile,
) -> View {
    let mon = store.monitor;
    let cur_period = mon.period.get();
    let label_sz = T::scaled(T::CAPTION, vp.text_scale);
    let label_lh = T::scaled_line_height(T::CAPTION_LINE_HEIGHT_PX, vp.text_scale);
    let pad_x = if vp.is_touch { 6.0 } else { 8.0 };
    let mut p_row = ui_row(2.0)
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::well())
        .border_1()
        .border_color(P::line());
    for p in ["1h", "6h", "24h", "7d", "30d"] {
        let active = cur_period == p;
        p_row = p_row.child(
            ui_pressable(&format!("{id_prefix}-{p}"), move || {
                mon.period.set(p.to_string());
                if let Some(nid) = mon.active_node_id.get_untracked() {
                    monitor_api::fetch_node_detail(store, nid);
                }
            })
            .min_h(px(if vp.is_touch { 44.0 } else { 26.0 }))
            .min_w(px(if vp.is_touch { 44.0 } else { 0.0 }))
            .px(px(pad_x))
            .py(px(4.0))
            .rounded(px(6.0))
            .items_center()
            .justify_center()
            .bg(if active {
                P::surface()
            } else {
                P::transparent()
            })
            .child(
                ui_txt(
                    p,
                    label_sz,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::ink() } else { P::ink2() },
                )
                .line_height(px(label_lh)),
            ),
        );
    }
    p_row
}

fn format_uptime(store: ClientStore, secs: u64, offline: bool) -> String {
    if offline || secs == 0 {
        return "—".to_string();
    }
    let days = secs / 86400;
    let hours = (secs % 86400) / 3600;
    let mins = (secs % 3600) / 60;
    if days > 0 {
        store.tr_args(
            "beaconUptimeDays",
            &[("d", &days.to_string()), ("h", &hours.to_string())],
        )
    } else {
        store.tr_args(
            "beaconUptimeHours",
            &[("h", &hours.to_string()), ("m", &mins.to_string())],
        )
    }
}

fn metric_value_color(pct: f64, offline: bool) -> AdaptiveColor {
    if offline {
        P::ink3()
    } else if pct >= 85.0 {
        P::red_text()
    } else if pct >= 72.0 {
        P::amber_text()
    } else {
        P::ink()
    }
}

fn open_add_node_modal(store: ClientStore) {
    store.monitor.open_add_node_modal();
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FleetDataStage {
    Loading,
    Empty,
    Populated,
}

fn open_share_modal(store: ClientStore, node_id: Option<String>) {
    let mon = store.monitor;
    let default_ch = store
        .channels
        .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id));
    batch(|| {
        mon.dismiss_popovers();
        mon.share_channel_id.set(default_ch);
        mon.share_note.set(String::new());
        mon.modal.set(MonitorModal::ShareChannel { node_id });
    });
}

/// Main shared Beacon workspace view rendered inside Desktop Apps Island & Mobile Level-3 (`AppsDetail`).
pub fn monitor_pane_view(store: ClientStore) -> View {
    monitor_api::hydrate_monitor(store, false);
    monitor_api::ensure_monitor_poller(store);

    let mon = store.monitor;
    let has_overview = computed(move || mon.overview.with(Option::is_some));
    let fleet_stage = computed(move || {
        mon.overview.with(|ov| match ov {
            None => FleetDataStage::Loading,
            Some(o) if o.nodes.is_empty() => {
                if mon.loading.get() {
                    FleetDataStage::Loading
                } else {
                    FleetDataStage::Empty
                }
            }
            Some(_) => FleetDataStage::Populated,
        })
    });

    let root = dynamic(move || {
        // Strict Guest Isolation: never render server monitoring surface for external Guests!
        if store.is_workspace_guest() {
            store.monitor.clear_for_guest_downgrade();
            return view()
                .size_full()
                .items_center()
                .justify_center()
                .bg(P::surface())
                .child(ui_txt(
                    store.tr("beaconCardRedactedSub"),
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ));
        }

        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let is_compact = vp.width < 760.0 || vp.is_touch || vf.is_compact_shell;
        let is_admin = store.is_workspace_admin_or_owner();
        let overview_present = has_overview.get();
        let blocking_err = if overview_present {
            None
        } else {
            mon.error_msg.get()
        };
        let stage = fleet_stage.get();

        let header = render_header(store, vp, is_compact, is_admin);
        let tab_bar = dynamic(move || render_section_tabs(store, vp, is_compact));

        let content = if let Some(msg) = blocking_err {
            ui_card(16.0, R::MD)
                .test_id("beacon-error-card")
                .w_full()
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .gap(px(10.0))
                .child(ui_txt(msg, T::SUBHEAD, FontWeight::MEDIUM, P::red_text()))
                .child(ui_row(8.0).child(oarchat_button(
                    "beacon-error-retry",
                    store.tr("beaconRetry"),
                    V::Secondary,
                    vp,
                    move || {
                        mon.error_msg.set(None);
                        monitor_api::hydrate_monitor(store, true);
                    },
                )))
        } else {
            let sec = if vf.is_compact_shell && mon.section.get() == MonitorSection::NodeDetail {
                // On mobile, Level-4 screen renders node detail; Level-3 stays on Fleet/Alerts.
                MonitorSection::Fleet
            } else {
                mon.section.get()
            };
            let is_empty_fleet = stage == FleetDataStage::Empty;
            let section_view = match sec {
                MonitorSection::Alerts => render_alerts_section(store, vp, is_compact, is_admin),
                MonitorSection::Fleet if is_empty_fleet => render_empty_state(store, vp, is_admin),
                MonitorSection::NodeDetail if is_empty_fleet => {
                    let has_explicit = mon.active_node_id.get().as_deref().is_some_and(|id| {
                        mon.detail_loading.get()
                            || mon.loading.get()
                            || mon
                                .node_detail
                                .with(|det| det.as_ref().is_some_and(|d| d.node.id == id))
                    });
                    if has_explicit {
                        render_node_detail_body(store, vp, is_compact, is_admin, false)
                    } else {
                        render_empty_state(store, vp, is_admin)
                    }
                }
                MonitorSection::Fleet if stage == FleetDataStage::Loading => view()
                    .w_full()
                    .py(px(48.0))
                    .items_center()
                    .child(ui_txt("...", T::SUBHEAD, FontWeight::MEDIUM, P::ink3())),
                MonitorSection::Fleet => render_fleet_section(store, vp, is_compact),
                MonitorSection::NodeDetail => {
                    render_node_detail_body(store, vp, is_compact, is_admin, false)
                }
            };
            if overview_present {
                let inline_err = dynamic(move || {
                    let Some(msg) = mon.error_msg.get() else {
                        return view().h(px(0.0)).into_element();
                    };
                    ui_row(8.0)
                        .test_id("beacon-inline-error")
                        .w_full()
                        .mb(px(12.0))
                        .p(px(10.0))
                        .rounded(px(R::MD))
                        .bg(P::red_soft())
                        .border_1()
                        .border_color(P::danger_border())
                        .items_center()
                        .justify_between()
                        .child(
                            ui_txt(msg, T::CAPTION, FontWeight::MEDIUM, P::red_text())
                                .flex_1()
                                .min_w(px(0.0)),
                        )
                        .child(oarchat_button(
                            "beacon-error-retry",
                            store.tr("beaconRetry"),
                            V::Secondary,
                            vp,
                            move || {
                                mon.error_msg.set(None);
                                monitor_api::hydrate_monitor(store, true);
                            },
                        ))
                        .into_element()
                });
                ui_col(0.0).w_full().child(inline_err).child(section_view)
            } else {
                section_view
            }
        };

        let base_pad = if is_compact { 14.0 } else { 20.0 };
        let mut sc_inner = ui_col(12.0)
            .w_full()
            .pt(px(base_pad))
            .pl(px(base_pad + vp.chrome.safe_left))
            .pr(px(base_pad + vp.chrome.safe_right))
            .pb(px(base_pad + vp.chrome.safe_bottom))
            .child(content);
        if !is_admin {
            sc_inner = sc_inner.child(ui_txt(
                store.tr("beaconReadOnlyHint"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        }

        let sc = scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(sc_inner);

        view()
            .test_id("beacon-monitor-pane")
            .relative()
            .size_full()
            .flex_col()
            .bg(if vf.is_compact_shell {
                P::canvas()
            } else {
                P::surface()
            })
            .child(header)
            .child(tab_bar)
            .child(ui_divider())
            .child(sc)
            .child(render_desktop_popovers(store, vp, is_admin))
    });

    let modal_layer = dynamic(move || {
        let is_compact_shell = store.viewport_flags_memo.get().is_compact_shell;
        if is_compact_shell && store.monitor.mobile_node_open.get() {
            return view()
                .key("beacon-modal-delegated-mobile-node")
                .into_element();
        }
        dialogs::render_monitor_modal(store)
    });

    view().relative().size_full().child(root).child(modal_layer)
}

/// Dedicated Level-4 Native Mobile Single-Node Detail Screen (`MobileRoute::BeaconNode`).
pub fn monitor_mobile_node_screen(store: ClientStore) -> View {
    monitor_api::ensure_monitor_poller(store);
    let root = dynamic(move || {
        if store.is_workspace_guest() {
            store.monitor.clear_for_guest_downgrade();
            return view().size_full().bg(P::surface());
        }
        let vp = store.viewport.get();
        let mon = store.monitor;
        let is_admin = store.is_workspace_admin_or_owner();
        let explicit_active_id = mon.active_node_id.get();
        let detail_loading = mon.detail_loading.get();
        let overview_loading = mon.loading.get();
        let matched_detail_node = explicit_active_id.as_deref().and_then(|expected| {
            mon.node_detail.with(|det| {
                det.as_ref()
                    .filter(|d| d.node.id == expected)
                    .map(|d| d.node.clone())
            })
        });
        let prefer_explicit_active = explicit_active_id.is_some()
            && (detail_loading || overview_loading || matched_detail_node.is_some());
        let (node_id, node_name) = if prefer_explicit_active {
            let nid = explicit_active_id.clone().unwrap_or_default();
            let name = matched_detail_node
                .map(|n| n.name)
                .or_else(|| {
                    mon.overview.with(|ov| {
                        ov.as_ref()
                            .and_then(|o| o.nodes.iter().find(|n| n.id == nid))
                            .map(|n| n.name.clone())
                    })
                })
                .unwrap_or_else(|| store.tr("beaconTabNode"));
            (nid, name)
        } else {
            let node_opt = mon.active_node();
            let nid = node_opt.as_ref().map(|n| n.id.clone()).unwrap_or_default();
            let name = node_opt
                .as_ref()
                .map(|n| n.name.clone())
                .unwrap_or_else(|| store.tr("beaconTabNode"));
            (nid, name)
        };

        let back_btn = ui_pressable("beacon-mobile-node-back", move || {
            store.pop_mobile_screen(move || {
                mon.mobile_node_open.set(false);
            });
        })
        .min_w(px(44.0))
        .min_h(px(44.0))
        .px(px(6.0))
        .rounded(px(R::MD))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::ChevronLeft, 18.0, P::accent()))
        .child(ui_txt(
            store.tr("beaconMobileBackFleet"),
            T::SUBHEAD,
            FontWeight::MEDIUM,
            P::accent(),
        ));

        let nid_sheet = node_id.clone();
        let more_btn = ui_pressable("beacon-mobile-node-more", move || {
            mon.modal.set(MonitorModal::MobileNodeSheet {
                node_id: nid_sheet.clone(),
            });
        })
        .min_w(px(44.0))
        .min_h(px(44.0))
        .rounded(px(R::MD))
        .items_center()
        .justify_center()
        .child(tide_icon(I::MoreHoriz, 20.0, P::ink()));

        let header = ui_row(6.0)
            .test_id("beacon-mobile-node-header")
            .w_full()
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .pt(px(vp.chrome.safe_top + 6.0))
            .pb(px(8.0))
            .pl(px(8.0 + vp.chrome.safe_left))
            .pr(px(8.0 + vp.chrome.safe_right))
            .items_center()
            .child(back_btn)
            .child(
                ui_txt(
                    node_name.clone(),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
            )
            .child(more_btn);

        let body = render_node_detail_body(store, vp, true, is_admin, true);
        let sc = scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(
                ui_col(12.0)
                    .w_full()
                    .pt(px(12.0))
                    .pl(px(14.0 + vp.chrome.safe_left))
                    .pr(px(14.0 + vp.chrome.safe_right))
                    .pb(px(18.0))
                    .child(body),
            );

        // One-handed thumb-zone bottom bar (>= 44pt buttons)
        let is_muted = mon
            .node_detail
            .with(|det| {
                det.as_ref()
                    .filter(|d| d.node.id == node_id)
                    .map(|d| d.node.muted_until.is_some())
            })
            .or_else(|| {
                mon.overview.with(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == node_id))
                        .map(|n| n.muted_until.is_some())
                })
            })
            .unwrap_or(false);
        let nid_mute = node_id.clone();
        let nname_mute = node_name.clone();
        let nid_share = node_id.clone();
        let mut thumb_bar = ui_row(8.0)
            .w_full()
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .pt(px(8.0))
            .pb(px(10.0 + vp.chrome.safe_bottom))
            .pl(px(14.0 + vp.chrome.safe_left))
            .pr(px(14.0 + vp.chrome.safe_right));
        if is_admin {
            thumb_bar = thumb_bar.child(
                oarchat_button(
                    "beacon-mobile-thumb-mute",
                    store.tr(if is_muted {
                        "beaconUnmute"
                    } else {
                        "beaconMute1h"
                    }),
                    V::Secondary,
                    vp,
                    move || {
                        if !nid_mute.is_empty() {
                            if is_muted {
                                monitor_api::unmute_node(
                                    store,
                                    nid_mute.clone(),
                                    nname_mute.clone(),
                                );
                            } else {
                                monitor_api::mute_node_one_hour(
                                    store,
                                    nid_mute.clone(),
                                    nname_mute.clone(),
                                );
                            }
                        }
                    },
                )
                .flex_1(),
            );
        }
        thumb_bar = thumb_bar.child(
            oarchat_button(
                "beacon-mobile-thumb-share",
                store.tr("beaconShareToChannel"),
                V::Primary,
                vp,
                move || {
                    open_share_modal(store, (!nid_share.is_empty()).then_some(nid_share.clone()))
                },
            )
            .flex_1(),
        );

        view()
            .test_id("beacon-mobile-node-screen")
            .relative()
            .size_full()
            .flex_col()
            .bg(P::canvas())
            .child(header)
            .child(sc)
            .child(thumb_bar)
    });

    view()
        .relative()
        .size_full()
        .child(root)
        .child(dialogs::render_monitor_modal(store))
}

fn render_header(
    store: ClientStore,
    vp: ViewportProfile,
    is_compact: bool,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let vf = store.viewport_flags_memo.get();
    let in_apps_shell = store.rail_view.get() == RailView::Apps;
    let is_touch = vp.is_touch;
    let min_h = if is_touch { 44.0 } else { 30.0 };

    let mut left_row = ui_row(8.0).items_center().flex_1().min_w(px(0.0));
    if vf.is_compact_shell {
        left_row = left_row.child(
            ui_pressable("beacon-mobile-back", move || {
                store.pop_mobile_screen(move || {
                    if !store.step_back_workspace_app() {
                        store.rail_view.set(RailView::Home);
                    }
                });
            })
            .min_w(px(44.0))
            .min_h(px(44.0))
            .rounded(px(R::MD))
            .items_center()
            .justify_center()
            .child(tide_icon(I::ArrowLeft, 20.0, P::ink())),
        );
    } else if in_apps_shell && vf.sidebar_as_drawer {
        left_row = left_row.child(
            ui_pressable("beacon-back-to-hub", move || {
                store.active_workspace_app.set(None);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(store.t("appsAllApps")))
            .child(tide_icon(I::ArrowLeft, 15.0, P::ink2())),
        );
    } else if in_apps_shell && store.apps_sidebar_collapsed.get() {
        left_row = left_row.child(
            ui_pressable("beacon-reopen-sidebar", move || {
                store.apps_sidebar_collapsed.set(false);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(store.t("appsExpandSidebar")))
            .child(tide_icon(I::PanelLeft, 15.0, P::ink2())),
        );
    }

    if !vf.is_compact_shell && mon.section.get() == MonitorSection::NodeDetail {
        let cur = mon.active_node();
        let cur_name = cur
            .as_ref()
            .map(|n| n.name.clone())
            .unwrap_or_else(|| store.tr("beaconTabNode"));
        let cur_st = cur.as_ref().map(|n| n.status.as_str()).unwrap_or("online");
        left_row = left_row
            .child(
                ui_pressable("beacon-breadcrumb-fleet", move || {
                    mon.dismiss_popovers();
                    mon.section.set(MonitorSection::Fleet);
                })
                .min_h(px(min_h))
                .px(px(8.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .hover(|s| s.bg(P::subtle()))
                .child(tide_icon(I::ArrowLeft, 14.0, P::ink2()))
                .child(ui_txt(
                    store.tr("beaconAllNodes"),
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )),
            )
            .child(ui_txt("/", T::SUBHEAD, FontWeight::NORMAL, P::ink4()))
            .child(
                ui_pressable("beacon-host-switcher", move || {
                    mon.more_menu_open.set(false);
                    mon.host_menu_open.update(|v| *v = !*v);
                })
                .min_h(px(min_h))
                .px(px(8.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .hover(|s| s.bg(P::subtle()))
                .child(status_dot(cur_st))
                .child(ui_txt(cur_name, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()))
                .child(tide_icon(I::ChevronDown, 13.0, P::ink3())),
            )
            .child(status_pill(store, cur_st));
    } else {
        left_row = left_row
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(7.0))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Server, 14.5, P::accent())),
            )
            .child(
                ui_txt(
                    store.tr("beaconTitle"),
                    T::TITLE,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .truncate(),
            );
        if !is_compact {
            left_row = left_row.child(
                ui_txt(
                    move || {
                        mon.overview.with(|ov| {
                            ov.as_ref()
                                .map(|o| format!("{}/{}", o.online_count, o.total_count))
                                .unwrap_or_default()
                        })
                    },
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )
                .tabular_nums(),
            );
        }
    }

    let mut right_row = ui_row(6.0).items_center().flex_shrink_0();
    if !is_compact {
        right_row = right_row.child(render_period_switcher(store, "beacon-period", vp));
    }

    right_row = right_row.child(
        ui_pressable("beacon-refresh-btn", move || {
            mon.error_msg.set(None);
            monitor_api::hydrate_monitor(store, true);
            store.show_toast(store.tr("beaconToastRefreshed"), OpsToastTone::Info);
        })
        .min_w(px(min_h))
        .min_h(px(min_h))
        .rounded(px(R::SM))
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .hover(|s| s.bg(P::subtle()))
        .tooltip(oarchat_tooltip(store.t("beaconRefresh")))
        .child(tide_icon(I::RefreshCw, 14.0, P::ink2())),
    );

    if !vf.is_compact_shell {
        right_row = right_row.child(
            ui_pressable("beacon-more-btn", move || {
                mon.host_menu_open.set(false);
                mon.more_menu_open.update(|v| *v = !*v);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::subtle()))
            .tooltip(oarchat_tooltip(store.t("beaconMoreActions")))
            .child(tide_icon(I::MoreHoriz, 15.0, P::ink2())),
        );
    }

    if is_admin {
        if vf.is_compact_shell {
            right_row = right_row.child(
                ui_pressable("beacon-mobile-add-btn", move || open_add_node_modal(store))
                    .min_w(px(44.0))
                    .min_h(px(44.0))
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Plus, 20.0, P::accent())),
            );
        } else {
            right_row = right_row.child(oarchat_button(
                "beacon-add-node-btn",
                store.tr("beaconAddNode"),
                V::Primary,
                vp,
                move || open_add_node_modal(store),
            ));
        }
    }

    ui_row(10.0)
        .w_full()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .pt(px(if vf.is_compact_shell {
            vp.chrome.safe_top + 6.0
        } else {
            10.0
        }))
        .pb(px(10.0))
        .pl(px(if vf.is_compact_shell {
            8.0 + vp.chrome.safe_left
        } else {
            16.0
        }))
        .pr(px(if vf.is_compact_shell {
            8.0 + vp.chrome.safe_right
        } else {
            16.0
        }))
        .items_center()
        .justify_between()
        .child(left_row)
        .child(right_row)
}

fn render_desktop_popovers(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> AnyElement {
    let mon = store.monitor;
    dynamic(move || {
        let host_open = mon.host_menu_open.get();
        let more_open = mon.more_menu_open.get();
        if !host_open && !more_open {
            return view();
        }
        on_key_with(
            "Escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            },
            move |_| {
                if !store.is_escape_consumed_untracked()
                    && (mon.host_menu_open.get_untracked() || mon.more_menu_open.get_untracked())
                {
                    mon.dismiss_popovers();
                    store.mark_escape_consumed();
                }
            },
        );
        let backdrop = view()
            .test_id("beacon-popover-backdrop")
            .absolute()
            .inset_0()
            .on_press(move |_: &()| mon.dismiss_popovers());
        let min_h = if vp.is_touch { 44.0 } else { 32.0 };
        if host_open {
            let overview = mon.overview.get();
            let mut col = ui_col(2.0).w_full();
            if let Some(ref ov) = overview {
                for n in &ov.nodes {
                    let nid = n.id.clone();
                    col = col.child(
                        ui_pressable(&format!("beacon-host-pick-{nid}"), move || {
                            monitor_api::open_node_detail(store, nid.clone(), false);
                        })
                        .w_full()
                        .min_h(px(min_h))
                        .px(px(8.0))
                        .rounded(px(R::SM))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .hover(|s| s.bg(P::subtle()))
                        .child(
                            ui_row(7.0)
                                .items_center()
                                .flex_1()
                                .min_w(px(0.0))
                                .child(status_dot(&n.status))
                                .child(
                                    ui_txt(
                                        n.name.clone(),
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    )
                                    .truncate(),
                                ),
                        )
                        .child(
                            ui_txt(
                                if n.status == "offline" {
                                    "—".to_string()
                                } else {
                                    format!("{:.0}%", n.cpu_pct)
                                },
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            )
                            .tabular_nums(),
                        ),
                    );
                }
            }
            let host_scroll = scroll()
                .w_full()
                .max_h(px(300.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(col);
            let host_card = view()
                .test_id("beacon-host-popover")
                .absolute()
                .top(px(50.0))
                .left(px(96.0))
                .w(px(248.0))
                .p(px(6.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .on_press(|_: &()| {})
                .child(host_scroll);
            return view().absolute().inset_0().child(backdrop).child(host_card);
        }

        let is_pinned = store.is_workspace_app_pinned(WorkspaceAppId::Beacon);
        let cur_node = mon.active_node();
        let mut menu = ui_col(2.0)
            .w_full()
            .child(
                ui_pressable("beacon-menu-pin", move || {
                    mon.dismiss_popovers();
                    store.toggle_pin_workspace_app(WorkspaceAppId::Beacon);
                })
                .w_full()
                .min_h(px(min_h))
                .px(px(9.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .justify_between()
                .hover(|s| s.bg(P::subtle()))
                .child(ui_txt(
                    store.tr(if is_pinned {
                        "appsUnpinFromRail"
                    } else {
                        "appsPinToRail"
                    }),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink(),
                ))
                .child(tide_icon(I::Pin, 13.0, P::ink3())),
            )
            .child(
                ui_pressable("beacon-menu-share-fleet", move || {
                    let target = if mon.section.get_untracked() == MonitorSection::NodeDetail {
                        mon.active_node_id.get_untracked()
                    } else {
                        None
                    };
                    open_share_modal(store, target);
                })
                .w_full()
                .min_h(px(min_h))
                .px(px(9.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .justify_between()
                .hover(|s| s.bg(P::subtle()))
                .child(ui_txt(
                    store.tr("beaconShareToChannel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink(),
                ))
                .child(tide_icon(I::Send, 13.0, P::ink3())),
            );

        if is_admin
            && mon.section.get() == MonitorSection::NodeDetail
            && let Some(node) = cur_node
        {
            let node_edit = node.clone();
            let nid_rot = node.id.clone();
            let nname_rot = node.name.clone();
            let nid_del = node.id.clone();
            let nname_del = node.name.clone();
            menu = menu
                .child(ui_divider())
                .child(
                    ui_pressable("beacon-menu-edit", move || {
                        mon.open_edit_node_modal(&node_edit);
                    })
                    .w_full()
                    .min_h(px(min_h))
                    .px(px(9.0))
                    .rounded(px(R::SM))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .hover(|s| s.bg(P::subtle()))
                    .child(ui_txt(
                        store.tr("beaconEditNode"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(tide_icon(I::Edit, 13.0, P::ink3())),
                )
                .child(
                    ui_pressable("beacon-menu-rotate", move || {
                        mon.dismiss_popovers();
                        monitor_api::rotate_node_token(store, nid_rot.clone(), nname_rot.clone());
                    })
                    .w_full()
                    .min_h(px(min_h))
                    .px(px(9.0))
                    .rounded(px(R::SM))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .hover(|s| s.bg(P::subtle()))
                    .child(ui_txt(
                        store.tr("beaconRotateToken"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(tide_icon(I::KeyRound, 13.0, P::ink3())),
                )
                .child(
                    ui_pressable("beacon-menu-delete", move || {
                        mon.dismiss_popovers();
                        mon.modal.set(MonitorModal::ConfirmDeleteNode {
                            node_id: nid_del.clone(),
                            node_name: nname_del.clone(),
                        });
                    })
                    .w_full()
                    .min_h(px(min_h))
                    .px(px(9.0))
                    .rounded(px(R::SM))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .hover(|s| s.bg(P::red_soft()))
                    .child(ui_txt(
                        store.tr("beaconDeleteNode"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::red_text(),
                    ))
                    .child(tide_icon(I::Trash, 13.0, P::red_text())),
                );
        }

        let more_card = view()
            .test_id("beacon-more-popover")
            .absolute()
            .top(px(50.0))
            .right(px(16.0))
            .w(px(220.0))
            .p(px(6.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(menu);
        view().absolute().inset_0().child(backdrop).child(more_card)
    })
}

fn render_section_tabs(store: ClientStore, vp: ViewportProfile, is_compact: bool) -> View {
    let mon = store.monitor;
    let vf = store.viewport_flags_memo.get();
    let active_sec = mon.section.get();
    let total = mon
        .overview
        .with(|ov| ov.as_ref().map_or(0, |o| o.total_count));
    let inc_cnt = mon.active_incident_count();

    if vf.is_compact_shell {
        let gf = mon.group_filter.get();
        let on_alerts = active_sec == MonitorSection::Alerts;
        let strip = ui_row(6.0)
            .px(px(14.0))
            .py(px(8.0))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-all",
                format!("{} ({total})", store.tr("beaconFilterAll")),
                signal(!on_alerts && gf == MonitorGroupFilter::All),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::All);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-abn",
                store.tr("beaconFilterAbnormal"),
                signal(!on_alerts && gf == MonitorGroupFilter::Abnormal),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::Abnormal);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-prod",
                store.tr("beaconFilterProd"),
                signal(!on_alerts && gf == MonitorGroupFilter::Prod),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::Prod);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-db",
                store.tr("beaconFilterDb"),
                signal(!on_alerts && gf == MonitorGroupFilter::Db),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::Db);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-edge",
                store.tr("beaconFilterEdge"),
                signal(!on_alerts && gf == MonitorGroupFilter::Edge),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::Edge);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-gen",
                store.tr("beaconFilterGeneral"),
                signal(!on_alerts && gf == MonitorGroupFilter::General),
                vp,
                move || {
                    mon.section.set(MonitorSection::Fleet);
                    mon.group_filter.set(MonitorGroupFilter::General);
                },
            ))
            .child(oarchat_filter_chip(
                "beacon-mob-pill-alerts",
                format!("{} ({inc_cnt})", store.tr("beaconTabAlerts")),
                signal(on_alerts),
                vp,
                move || {
                    mon.section.set(MonitorSection::Alerts);
                    monitor_api::fetch_alerts(store);
                },
            ));
        return view().w_full().bg(P::canvas()).child(
            scroll()
                .w_full()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .child(strip),
        );
    }

    let tab_btn =
        |id: &str, icon: I, label: String, count: Option<(String, bool)>, sec: MonitorSection| {
            let active = active_sec == sec;
            let mut row = ui_row(6.0)
                .items_center()
                .child(tide_icon(
                    icon,
                    14.0,
                    if active { P::accent() } else { P::ink3() },
                ))
                .child(ui_txt(
                    label,
                    T::CAPTION,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::accent() } else { P::ink2() },
                ));
            if let Some((txt, alert)) = count {
                row = row.child(
                    view()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(R::FULL))
                        .bg(if alert { P::red_soft() } else { P::well() })
                        .child(
                            ui_txt(
                                txt,
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                if alert { P::red_text() } else { P::ink2() },
                            )
                            .tabular_nums(),
                        ),
                );
            }
            ui_pressable(id, move || {
                mon.dismiss_popovers();
                mon.section.set(sec);
                match sec {
                    MonitorSection::NodeDetail => {
                        if let Some(nid) = mon.active_node_id.get_untracked() {
                            monitor_api::fetch_node_detail(store, nid);
                        }
                    }
                    MonitorSection::Alerts => monitor_api::fetch_alerts(store),
                    MonitorSection::Fleet => {}
                }
            })
            .px(px(12.0))
            .py(px(10.0))
            .border_b_1()
            .border_color(if active {
                P::accent()
            } else {
                P::transparent()
            })
            .child(row)
        };

    let mut row = ui_row(4.0)
        .w_full()
        .px(px(if is_compact { 10.0 } else { 16.0 }))
        .bg(P::sheet_bg())
        .items_center()
        .child(tab_btn(
            "beacon-tab-fleet",
            I::LayoutGrid,
            store.tr("beaconTabFleet"),
            Some((total.to_string(), false)),
            MonitorSection::Fleet,
        ))
        .child(tab_btn(
            "beacon-tab-node",
            I::Activity,
            store.tr("beaconTabNode"),
            None,
            MonitorSection::NodeDetail,
        ))
        .child(tab_btn(
            "beacon-tab-alerts",
            I::Bell,
            store.tr("beaconTabAlerts"),
            Some((inc_cnt.to_string(), inc_cnt > 0)),
            MonitorSection::Alerts,
        ));
    if !is_compact {
        row = row.child(view().flex_1()).child(ui_txt(
            "oarchat-agent · 10s",
            T::MICRO,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    }
    row
}

fn render_empty_state(store: ClientStore, vp: ViewportProfile, is_admin: bool) -> View {
    let mut col = ui_col(10.0)
        .w_full()
        .py(px(64.0))
        .px(px(20.0))
        .items_center()
        .child(
            view()
                .w(px(48.0))
                .h(px(48.0))
                .rounded(px(R::MD))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Server, 22.0, P::accent())),
        )
        .child(ui_txt(
            store.tr("beaconEmptyTitle"),
            T::TITLE,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(ui_txt(
            store.tr("beaconEmptySub"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink2(),
        ));
    if is_admin {
        col = col.child(oarchat_button(
            "beacon-empty-add-btn",
            store.tr("beaconAddNode"),
            V::Primary,
            vp,
            move || open_add_node_modal(store),
        ));
    }
    col
}

fn render_fleet_section(store: ClientStore, vp: ViewportProfile, is_compact: bool) -> View {
    let mon = store.monitor;

    // 1-3. Status-First Banner, 4-Core KPI Grid & Secondary Strip (reactive inner dynamic so
    // telemetry refreshes never unmount the search input toolbar below).
    let summary_block = dynamic(move || {
        let Some(ov) = mon.overview.get() else {
            return view();
        };
        let inc_cnt = mon.active_incident_count();

        // 1. Status-First Banner (5-Second Rule)
        let banner = if inc_cnt > 0 {
            ui_pressable("beacon-alert-banner", move || {
                mon.section.set(MonitorSection::Alerts);
                monitor_api::fetch_alerts(store);
            })
            .w_full()
            .px(px(13.0))
            .py(px(10.0))
            .rounded(px(R::MD))
            .bg(P::red_soft())
            .border_1()
            .border_color(P::danger_border())
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                ui_row(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(tide_icon(I::AlertTriangle, 16.0, P::red_text()))
                    .child(ui_txt(
                        store.tr_args("beaconBannerAlerts", &[("count", &inc_cnt.to_string())]),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::red_text(),
                    )),
            )
            .child(ui_txt(
                store.tr("beaconBannerAlertsAction"),
                T::CAPTION,
                FontWeight::SEMIBOLD,
                P::red_text(),
            ))
        } else {
            ui_row(8.0)
                .w_full()
                .px(px(13.0))
                .py(px(10.0))
                .rounded(px(R::MD))
                .bg(P::green_soft())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(tide_icon(I::CheckCircle, 16.0, P::green_text()))
                .child(ui_txt(
                    store.tr_args(
                        "beaconBannerHealthy",
                        &[("count", &ov.total_count.to_string())],
                    ),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::green_text(),
                ))
        };

        // 2. Converged 4-Core KPI Grid (2x1 compact on mobile, 4-up on desktop)
        let kpi_box = |label: String,
                       value: String,
                       sub: String,
                       tint_bg: AdaptiveColor,
                       val_col: AdaptiveColor| {
            ui_col(4.0)
                .flex_1()
                .min_w(px(if is_compact { 132.0 } else { 156.0 }))
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(tint_bg)
                .border_1()
                .border_color(P::line())
                .child(
                    ui_txt(label, T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                        .letter_spacing(px(T::TRACKING_EYEBROW_PX))
                        .truncate(),
                )
                .child(
                    ui_txt(value, T::TITLE_LG, FontWeight::BOLD, val_col)
                        .letter_spacing(px(T::TRACKING_TITLE_LG_PX))
                        .tabular_nums()
                        .truncate(),
                )
                .child(
                    ui_txt(sub, T::CAPTION, FontWeight::NORMAL, P::ink3())
                        .tabular_nums()
                        .truncate(),
                )
        };

        let online_sub = if ov.offline_count > 0 {
            store.tr_args(
                "beaconKpiOnlineOffline",
                &[("count", &ov.offline_count.to_string())],
            )
        } else {
            store.tr("beaconKpiOnlineAllOk")
        };
        let peak_node = ov.nodes.iter().max_by(|a, b| {
            a.cpu_pct
                .partial_cmp(&b.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let cpu_sub = peak_node
            .map(|n| {
                store.tr_args(
                    "beaconKpiPeakNode",
                    &[("name", &n.name), ("pct", &format!("{:.0}", n.cpu_pct))],
                )
            })
            .unwrap_or_default();

        let kpi_online = kpi_box(
            store.tr("beaconKpiOnline"),
            format!("{} / {}", ov.online_count, ov.total_count),
            online_sub,
            if ov.offline_count > 0 {
                P::amber_soft()
            } else {
                P::green_soft()
            },
            if ov.offline_count > 0 {
                P::amber_text()
            } else {
                P::green_text()
            },
        );
        let kpi_cpu = kpi_box(
            store.tr("beaconKpiAvgCpu"),
            format!("{:.1}%", ov.avg_cpu_pct),
            if is_compact {
                format!("{} {:.1}%", store.tr("beaconMetricRam"), ov.avg_ram_pct)
            } else {
                cpu_sub
            },
            P::sheet_bg(),
            P::ink(),
        );
        let kpi_ram = kpi_box(
            store.tr("beaconKpiAvgRam"),
            format!("{:.1}%", ov.avg_ram_pct),
            store.tr_args(
                "beaconKpiRamQuota",
                &[
                    ("used", &format!("{:.1}", ov.used_ram_gb)),
                    ("total", &format!("{:.0}", ov.total_ram_gb)),
                ],
            ),
            P::sheet_bg(),
            P::ink(),
        );
        let kpi_alerts = ui_pressable("beacon-kpi-alerts", move || {
            mon.section.set(MonitorSection::Alerts);
            monitor_api::fetch_alerts(store);
        })
        .flex_1()
        .min_w(px(156.0))
        .child(kpi_box(
            store.tr("beaconKpiActiveAlerts"),
            inc_cnt.to_string(),
            if inc_cnt > 0 {
                store.tr("beaconKpiAlertsHint")
            } else {
                store.tr("beaconKpiAlertsZero")
            },
            if inc_cnt > 0 {
                P::red_soft()
            } else {
                P::green_soft()
            },
            if inc_cnt > 0 {
                P::red_text()
            } else {
                P::green_text()
            },
        ));

        let kpi_row = if is_compact {
            ui_row(8.0).w_full().child(kpi_online).child(kpi_cpu)
        } else {
            ui_row(10.0)
                .w_full()
                .flex_wrap()
                .child(kpi_online)
                .child(kpi_cpu)
                .child(kpi_ram)
                .child(kpi_alerts)
        };

        // 3. Compact Secondary Metrics Strip (Desktop)
        let mut col = ui_col(10.0).w_full().child(banner).child(kpi_row);
        if !is_compact {
            let strip = ui_row(16.0)
                .w_full()
                .flex_wrap()
                .px(px(13.0))
                .py(px(8.0))
                .rounded(px(R::MD))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line())
                .child(ui_txt(
                    format!(
                        "{} {:.0} Mbps",
                        store.tr("beaconStripDown"),
                        ov.total_net_in_mbps
                    ),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ui_txt(
                    format!(
                        "{} {:.0} Mbps",
                        store.tr("beaconStripUp"),
                        ov.total_net_out_mbps
                    ),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ui_txt(
                    format!(
                        "{} {}",
                        store.tr("beaconStripContainers"),
                        ov.total_containers
                    ),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ui_txt(
                    format!("{} {:.0}%", store.tr("beaconStripMaxDisk"), ov.max_disk_pct),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    if ov.max_disk_pct >= 85.0 {
                        P::red_text()
                    } else {
                        P::ink2()
                    },
                ))
                .child(ui_txt(
                    format!(
                        "{} {}",
                        store.tr("beaconStripLatency"),
                        ov.avg_latency_ms
                            .map(|v| format!("{v:.1}\u{00A0}ms"))
                            .unwrap_or_else(|| "—".to_string())
                    ),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ));
            col = col.child(strip);
        }
        col
    });

    let mut root_col = ui_col(10.0).w_full().child(summary_block);

    // 4. Filter, Search, Sort & View Mode Toolbar (Desktop) — statically mounted outside any
    // dynamic closure that reads `search_query` / `group_filter` / `sort_order` / `fleet_view_mode`
    // so typing (including CJK IME composition) never unmounts the input or drops focus.
    if !is_compact {
        let mut filter_row = ui_row(6.0).items_center().flex_wrap().child(
            view().w(px(210.0)).child(
                oarchat_input(
                    "beacon-fleet-search",
                    mon.search_query,
                    &store.tr("beaconSearchPlaceholder"),
                    vp,
                    false,
                )
                .w_full(),
            ),
        );

        for (id, key, group) in [
            ("beacon-f-all", "beaconFilterAll", MonitorGroupFilter::All),
            (
                "beacon-f-abn",
                "beaconFilterAbnormal",
                MonitorGroupFilter::Abnormal,
            ),
            (
                "beacon-f-prod",
                "beaconFilterProd",
                MonitorGroupFilter::Prod,
            ),
            ("beacon-f-db", "beaconFilterDb", MonitorGroupFilter::Db),
            (
                "beacon-f-edge",
                "beaconFilterEdge",
                MonitorGroupFilter::Edge,
            ),
            (
                "beacon-f-gen",
                "beaconFilterGeneral",
                MonitorGroupFilter::General,
            ),
        ] {
            let sel = signal(mon.group_filter.get_untracked() == group);
            effect(move || {
                let next = mon.group_filter.get() == group;
                if sel.get_untracked() != next {
                    sel.set(next);
                }
            });
            filter_row =
                filter_row.child(oarchat_filter_chip(id, store.tr(key), sel, vp, move || {
                    mon.group_filter.set(group)
                }));
        }

        let sort_btn = oarchat_button(
            "beacon-sort-cycle",
            move || match mon.sort_order.get() {
                MonitorSortOrder::Status => store.tr("beaconSortStatus"),
                MonitorSortOrder::Cpu => store.tr("beaconSortCpu"),
                MonitorSortOrder::Ram => store.tr("beaconSortRam"),
                MonitorSortOrder::Disk => store.tr("beaconSortDisk"),
            },
            V::Secondary,
            vp,
            move || {
                mon.sort_order.update(|s| {
                    *s = match *s {
                        MonitorSortOrder::Status => MonitorSortOrder::Cpu,
                        MonitorSortOrder::Cpu => MonitorSortOrder::Ram,
                        MonitorSortOrder::Ram => MonitorSortOrder::Disk,
                        MonitorSortOrder::Disk => MonitorSortOrder::Status,
                    };
                });
            },
        );
        let view_toggle = ui_row(2.0)
            .p(px(2.0))
            .rounded(px(R::SM))
            .bg(P::well())
            .border_1()
            .border_color(P::line())
            .child(
                ui_pressable("beacon-view-cards", move || {
                    mon.fleet_view_mode.set(MonitorFleetViewMode::Cards);
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(move || {
                    if mon.fleet_view_mode.get() == MonitorFleetViewMode::Cards {
                        P::surface()
                    } else {
                        P::transparent()
                    }
                })
                .child(
                    text(store.tr("beaconViewCards"))
                        .text_size(px(T::CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if mon.fleet_view_mode.get() == MonitorFleetViewMode::Cards {
                                P::ink()
                            } else {
                                P::ink2()
                            }
                        }),
                ),
            )
            .child(
                ui_pressable("beacon-view-table", move || {
                    mon.fleet_view_mode.set(MonitorFleetViewMode::Table);
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(move || {
                    if mon.fleet_view_mode.get() == MonitorFleetViewMode::Table {
                        P::surface()
                    } else {
                        P::transparent()
                    }
                })
                .child(
                    text(store.tr("beaconViewTable"))
                        .text_size(px(T::CAPTION))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || {
                            if mon.fleet_view_mode.get() == MonitorFleetViewMode::Table {
                                P::ink()
                            } else {
                                P::ink2()
                            }
                        }),
                ),
            );

        root_col = root_col.child(
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .child(filter_row)
                .child(
                    ui_row(6.0)
                        .items_center()
                        .child(sort_btn)
                        .child(view_toggle),
                ),
        );
    }

    // 5. Filtered & Sorted Host Cards or Compact High-Density List (reactive inner dynamic)
    let host_list = dynamic(move || {
        let Some(ov) = mon.overview.get() else {
            return view();
        };
        let vf = store.viewport_flags_memo.get();
        let gf = mon.group_filter.get();
        let sort = mon.sort_order.get();
        let vm = mon.fleet_view_mode.get();
        let q = mon.search_query.get().trim().to_lowercase();

        let mut nodes: Vec<MonitorNodeSummaryDto> = ov
            .nodes
            .into_iter()
            .filter(|n| {
                let group_ok = match gf {
                    MonitorGroupFilter::All => true,
                    MonitorGroupFilter::Abnormal => n.status != "online",
                    MonitorGroupFilter::Prod => n.group_key == "prod",
                    MonitorGroupFilter::Db => n.group_key == "db",
                    MonitorGroupFilter::Edge => n.group_key == "edge",
                    MonitorGroupFilter::General => n.group_key == "other",
                };
                if !group_ok {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                n.name.to_lowercase().contains(&q)
                    || n.ip_addr.to_lowercase().contains(&q)
                    || n.region.to_lowercase().contains(&q)
                    || n.os_name.to_lowercase().contains(&q)
            })
            .collect();

        nodes.sort_by(|a, b| match sort {
            MonitorSortOrder::Cpu => b
                .cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal),
            MonitorSortOrder::Ram => b
                .ram_pct
                .partial_cmp(&a.ram_pct)
                .unwrap_or(std::cmp::Ordering::Equal),
            MonitorSortOrder::Disk => b
                .disk_pct
                .partial_cmp(&a.disk_pct)
                .unwrap_or(std::cmp::Ordering::Equal),
            MonitorSortOrder::Status => {
                let rank = |s: &str| match s {
                    "offline" => 0,
                    "warn" => 1,
                    "online" => 2,
                    _ => 3,
                };
                rank(&a.status).cmp(&rank(&b.status)).then_with(|| {
                    b.cpu_pct
                        .partial_cmp(&a.cpu_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
            }
        });

        if nodes.is_empty() {
            return view().w_full().py(px(48.0)).items_center().child(ui_txt(
                store.tr("beaconNoMatchingNodes"),
                T::SUBHEAD,
                FontWeight::MEDIUM,
                P::ink3(),
            ));
        }

        if is_compact || vm == MonitorFleetViewMode::Cards {
            let mut grid = ui_row(10.0).w_full().flex_wrap().items_start();
            for n in nodes {
                grid = grid.child(render_host_card(store, n, is_compact, vf.is_compact_shell));
            }
            grid
        } else {
            render_host_table(store, nodes)
        }
    });

    root_col.child(host_list)
}

fn render_host_card(
    store: ClientStore,
    n: MonitorNodeSummaryDto,
    is_compact: bool,
    mobile_push: bool,
) -> View {
    let off = n.status == "offline";
    let nid = n.id.clone();
    let border_col = match n.status.as_str() {
        "offline" => P::danger_border(),
        "warn" => P::amber(),
        _ => P::line(),
    };
    let bg_col = if off { P::red_soft() } else { P::surface() };

    let head = ui_row(8.0)
        .w_full()
        .items_start()
        .justify_between()
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(7.0)
                        .items_center()
                        .child(status_dot(&n.status))
                        .child(
                            ui_txt(n.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        ),
                )
                .child(
                    ui_txt(
                        format!(
                            "{} · {} vCPU · {:.0} GB",
                            n.region, n.vcpu_count, n.ram_total_gb
                        ),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .truncate(),
                ),
        )
        .child({
            let mut pill_row = ui_row(4.0).items_center();
            if n.muted_until.is_some() {
                pill_row = pill_row.child(semantic_pill(
                    store.tr("beaconMutedBadge"),
                    P::ink2(),
                    P::well(),
                ));
            }
            pill_row
                .child(status_pill(store, &n.status))
                .child(if mobile_push {
                    tide_icon(I::ChevronRight, 14.0, P::ink4())
                } else {
                    view()
                })
        });

    let bar_line = |lbl: String, pct: f64, hide_off: bool| {
        let val_str = if hide_off && off {
            "—".to_string()
        } else {
            format!("{pct:.0}%")
        };
        ui_row(8.0)
            .w_full()
            .items_center()
            .child(
                ui_txt(lbl, T::MICRO, FontWeight::MEDIUM, P::ink3())
                    .w(px(36.0))
                    .flex_shrink_0(),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(render_progress_bar(pct, hide_off && off)),
            )
            .child(
                ui_txt(
                    val_str,
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    metric_value_color(pct, hide_off && off),
                )
                .w(px(36.0))
                .text_right()
                .tabular_nums()
                .flex_shrink_0(),
            )
    };

    let bars = if is_compact {
        let tri = |lbl: String, pct: f64, hide_off: bool| {
            let val_str = if hide_off && off {
                "—".to_string()
            } else {
                format!("{pct:.0}%")
            };
            ui_col(4.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(4.0)
                        .w_full()
                        .justify_between()
                        .child(ui_txt(lbl, T::MICRO, FontWeight::NORMAL, P::ink3()))
                        .child(
                            ui_txt(
                                val_str,
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                metric_value_color(pct, hide_off && off),
                            )
                            .tabular_nums(),
                        ),
                )
                .child(render_progress_bar(pct, hide_off && off))
        };
        ui_row(8.0)
            .w_full()
            .child(tri(store.tr("beaconMetricCpu"), n.cpu_pct, true))
            .child(tri(store.tr("beaconMetricRam"), n.ram_pct, true))
            .child(tri(store.tr("beaconMetricDisk"), n.disk_pct, false))
    } else {
        ui_col(6.0)
            .w_full()
            .child(bar_line(store.tr("beaconMetricCpu"), n.cpu_pct, true))
            .child(bar_line(store.tr("beaconMetricRam"), n.ram_pct, true))
            .child(bar_line(store.tr("beaconMetricDisk"), n.disk_pct, false))
    };

    let foot_left = if off {
        store.tr("beaconStatusOffline")
    } else {
        format!(
            "↓{:.0}M ↑{:.0}M · {}",
            n.net_in_mbps,
            n.net_out_mbps,
            store.tr_args(
                "beaconContainersCount",
                &[("count", &n.container_count.to_string())]
            )
        )
    };
    let foot = ui_row(8.0)
        .w_full()
        .pt(px(8.0))
        .border_t_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(
            ui_txt(
                foot_left,
                T::MICRO,
                FontWeight::NORMAL,
                if off { P::red_text() } else { P::ink3() },
            )
            .tabular_nums()
            .truncate(),
        )
        .child(
            ui_row(6.0)
                .items_center()
                .flex_shrink_0()
                .child(render_sparkline(&n.spark_cpu, &n.status, 56.0, 16.0))
                .child(
                    ui_txt(
                        n.latency_ms
                            .map(|l| format!("{l:.1}ms"))
                            .unwrap_or_else(|| "—".to_string()),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .tabular_nums(),
                ),
        );

    let mut card = ui_pressable(&format!("beacon-host-card-{}", n.id), move || {
        monitor_api::open_node_detail(store, nid.clone(), mobile_push);
    })
    .p(px(13.0))
    .rounded(px(R::LG))
    .bg(bg_col)
    .border_1()
    .border_color(border_col)
    .shadow_2xs()
    .flex_col()
    .gap(px(10.0))
    .hover(|s| s.border_color(P::accent_border()))
    .child(head)
    .child(bars)
    .child(foot);

    if is_compact {
        card = card.w_full();
    } else {
        card = card.w(px(308.0));
    }
    card
}

fn render_host_table(store: ClientStore, nodes: Vec<MonitorNodeSummaryDto>) -> View {
    let header = ui_row(8.0)
        .w_full()
        .px(px(12.0))
        .py(px(8.0))
        .bg(P::sheet_bg())
        .border_b_1()
        .border_color(P::line())
        .child(
            ui_txt(
                store.tr("beaconColHost"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .flex_1()
            .min_w(px(160.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconColStatus"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(68.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricCpu"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(84.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricRam"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(84.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricDisk"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(84.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricNet"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(96.0))
            .text_right(),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricUptime"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(84.0))
            .text_right(),
        );

    let mut tbl = ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(header);

    for n in nodes {
        let off = n.status == "offline";
        let nid = n.id.clone();
        let mini_cell = |pct: f64, hide_off: bool| {
            ui_row(6.0)
                .w(px(84.0))
                .items_center()
                .child(
                    view()
                        .w(px(40.0))
                        .child(render_progress_bar(pct, hide_off && off)),
                )
                .child(
                    ui_txt(
                        if hide_off && off {
                            "—".to_string()
                        } else {
                            format!("{pct:.0}%")
                        },
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        metric_value_color(pct, hide_off && off),
                    )
                    .tabular_nums(),
                )
        };
        let row = ui_pressable(&format!("beacon-table-row-{}", n.id), move || {
            monitor_api::open_node_detail(store, nid.clone(), false);
        })
        .w_full()
        .px(px(12.0))
        .py(px(9.0))
        .border_b_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .hover(|s| s.bg(P::subtle()))
        .child(
            ui_row(7.0)
                .flex_1()
                .min_w(px(160.0))
                .items_center()
                .child(status_dot(&n.status))
                .child(
                    ui_col(1.0)
                        .min_w(px(0.0))
                        .child(
                            ui_txt(n.name.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        )
                        .child(
                            ui_txt(
                                format!("{} · {}", n.region, n.ip_addr),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .truncate(),
                        ),
                ),
        )
        .child(view().w(px(68.0)).child(status_pill(store, &n.status)))
        .child(mini_cell(n.cpu_pct, true))
        .child(mini_cell(n.ram_pct, true))
        .child(mini_cell(n.disk_pct, false))
        .child(
            ui_txt(
                if off {
                    "—".to_string()
                } else {
                    format!("↓{:.0}/↑{:.0}M", n.net_in_mbps, n.net_out_mbps)
                },
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink2(),
            )
            .w(px(96.0))
            .text_right()
            .tabular_nums(),
        )
        .child(
            ui_txt(
                format_uptime(store, n.uptime_secs, off),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            )
            .w(px(84.0))
            .text_right(),
        );
        tbl = tbl.child(row);
    }
    tbl
}

fn render_node_detail_body(
    store: ClientStore,
    vp: ViewportProfile,
    is_compact: bool,
    is_admin: bool,
    is_mobile_screen: bool,
) -> View {
    let mon = store.monitor;
    let explicit_active_id = mon.active_node_id.get();
    let detail_loading = mon.detail_loading.get();
    let overview_loading = mon.loading.get();
    let detail_err = mon.detail_error.get();
    let detail_matches_explicit = explicit_active_id.as_deref().is_some_and(|expected| {
        mon.node_detail
            .with(|det| det.as_ref().is_some_and(|d| d.node.id == expected))
    });
    let prefer_explicit_active = explicit_active_id.is_some()
        && (detail_loading || overview_loading || detail_matches_explicit);
    let has_overview = mon.overview.with(|ov| ov.is_some());
    let target_id = if prefer_explicit_active {
        explicit_active_id
    } else if has_overview {
        mon.active_node().map(|n| n.id)
    } else {
        explicit_active_id
    };
    let detail_opt = mon.node_detail.get().filter(|d| {
        target_id
            .as_deref()
            .is_some_and(|expected| d.node.id == expected)
    });
    let Some(detail) = detail_opt else {
        if let Some(msg) = detail_err {
            let retry_id = target_id.clone();
            return ui_card(16.0, R::MD)
                .test_id("beacon-detail-error")
                .w_full()
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .gap(px(10.0))
                .child(ui_txt(msg, T::SUBHEAD, FontWeight::MEDIUM, P::red_text()))
                .child(ui_row(8.0).child(oarchat_button(
                    "beacon-detail-error-retry",
                    store.tr("beaconRetry"),
                    V::Secondary,
                    vp,
                    move || {
                        if let Some(nid) = retry_id.clone() {
                            monitor_api::fetch_node_detail(store, nid);
                        }
                    },
                )));
        }
        if !detail_loading && let Some(nid) = target_id.clone() {
            crate::live_api::spawn_app(async move {
                if store.is_workspace_guest_untracked()
                    || mon.detail_loading.get_untracked()
                    || mon.detail_error.get_untracked().is_some()
                {
                    return;
                }
                let already_loaded = mon
                    .node_detail
                    .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id == nid));
                if already_loaded {
                    return;
                }
                if mon.active_node_id.get_untracked().as_deref() != Some(nid.as_str()) {
                    mon.active_node_id.set(Some(nid.clone()));
                }
                monitor_api::fetch_node_detail(store, nid);
            });
        }
        return view()
            .test_id("beacon-detail-loading")
            .w_full()
            .py(px(48.0))
            .items_center()
            .child(ui_txt("...", T::SUBHEAD, FontWeight::MEDIUM, P::ink3()));
    };
    let node = &detail.node;
    let sub = mon.node_sub_tab.get();

    let is_node_muted = node.muted_until.is_some();

    // Hardware & spec summary strip
    let spec_card = {
        let mut strip = ui_row(12.0)
            .w_full()
            .flex_wrap()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::sheet_bg())
            .border_1()
            .border_color(P::line())
            .items_center()
            .child(status_pill(store, &node.status));
        if is_node_muted {
            strip = strip.child(semantic_pill(
                store.tr("beaconMutedBadge"),
                P::ink2(),
                P::well(),
            ));
        }
        strip = strip
            .child(ui_txt(
                node.os_name.clone(),
                T::CAPTION,
                FontWeight::SEMIBOLD,
                P::ink(),
            ))
            .child(ui_txt(
                format!(
                    "{} ({} vCPU · {:.0} GB)",
                    node.cpu_model, node.vcpu_count, node.ram_total_gb
                ),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink2(),
            ))
            .child(ui_txt(
                format!("IP {}", node.ip_addr),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink2(),
            ))
            .child(ui_txt(
                format!(
                    "{} {}",
                    store.tr("beaconMetricUptime"),
                    format_uptime(store, node.uptime_secs, node.status == "offline")
                ),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));

        if !is_mobile_screen {
            let nid_s = node.id.clone();
            let nid_m = node.id.clone();
            let nname_m = node.name.clone();
            let node_edit = node.clone();
            strip = strip.child(view().flex_1()).child(oarchat_button(
                "beacon-detail-share",
                store.tr("beaconShareToChannel"),
                V::Secondary,
                vp,
                move || open_share_modal(store, Some(nid_s.clone())),
            ));
            if is_admin {
                strip = strip
                    .child(oarchat_button(
                        "beacon-detail-edit",
                        store.tr("beaconEditNode"),
                        V::Secondary,
                        vp,
                        move || mon.open_edit_node_modal(&node_edit),
                    ))
                    .child(oarchat_button(
                        "beacon-detail-mute",
                        store.tr(if is_node_muted {
                            "beaconUnmute"
                        } else {
                            "beaconMute1h"
                        }),
                        V::Secondary,
                        vp,
                        move || {
                            if is_node_muted {
                                monitor_api::unmute_node(store, nid_m.clone(), nname_m.clone());
                            } else {
                                monitor_api::mute_node_one_hour(
                                    store,
                                    nid_m.clone(),
                                    nname_m.clone(),
                                );
                            }
                        },
                    ));
            }
        }
        strip
    };

    // Sub-tabs: Metrics / Docker / Top Processes / Probes & SSL
    let sub_row = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .child(oarchat_filter_chip(
            "beacon-sub-metrics",
            store.tr("beaconSubMetrics"),
            signal(sub == MonitorNodeSubTab::Metrics),
            vp,
            move || mon.node_sub_tab.set(MonitorNodeSubTab::Metrics),
        ))
        .child(oarchat_filter_chip(
            "beacon-sub-docker",
            format!(
                "{} ({})",
                store.tr("beaconSubDocker"),
                detail.containers.len()
            ),
            signal(sub == MonitorNodeSubTab::Docker),
            vp,
            move || mon.node_sub_tab.set(MonitorNodeSubTab::Docker),
        ))
        .child(oarchat_filter_chip(
            "beacon-sub-procs",
            format!(
                "{} ({})",
                store.tr("beaconSubProcs"),
                detail.processes.len()
            ),
            signal(sub == MonitorNodeSubTab::Processes),
            vp,
            move || mon.node_sub_tab.set(MonitorNodeSubTab::Processes),
        ))
        .child(oarchat_filter_chip(
            "beacon-sub-probes",
            format!("{} ({})", store.tr("beaconSubProbes"), detail.probes.len()),
            signal(sub == MonitorNodeSubTab::Probes),
            vp,
            move || mon.node_sub_tab.set(MonitorNodeSubTab::Probes),
        ));

    let body = match sub {
        MonitorNodeSubTab::Metrics => render_node_metrics_subtab(store, &detail, vp, is_compact),
        MonitorNodeSubTab::Docker => render_node_docker_subtab(store, &detail),
        MonitorNodeSubTab::Processes => render_node_procs_subtab(store, &detail),
        MonitorNodeSubTab::Probes => render_node_probes_subtab(store, &detail, vp, is_admin),
    };

    let mut col = ui_col(12.0).w_full();
    if let Some(msg) = detail_err {
        let retry_id = node.id.clone();
        col = col.child(
            ui_row(8.0)
                .w_full()
                .p(px(10.0))
                .rounded(px(R::MD))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .items_center()
                .justify_between()
                .child(ui_txt(msg, T::CAPTION, FontWeight::MEDIUM, P::red_text()))
                .child(oarchat_button(
                    "beacon-detail-inline-retry",
                    store.tr("beaconRetry"),
                    V::Secondary,
                    vp,
                    move || monitor_api::fetch_node_detail(store, retry_id.clone()),
                )),
        );
    }
    col.child(spec_card).child(sub_row).child(body)
}

fn render_node_metrics_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_compact: bool,
) -> View {
    let ch_h = if is_compact { 114.0 } else { 142.0 };
    let is_touch = vp.is_touch;
    let c_cpu = render_metric_chart(
        store,
        &detail.series,
        MonitorChartKind::CpuLoad,
        store.tr("beaconChartCpuLoad").into(),
        ch_h,
        is_touch,
    );
    let c_ram = render_metric_chart(
        store,
        &detail.series,
        MonitorChartKind::RamSwap,
        store.tr("beaconChartRamSwap").into(),
        ch_h,
        is_touch,
    );
    let c_net = render_metric_chart(
        store,
        &detail.series,
        MonitorChartKind::NetIo,
        store.tr("beaconChartNetIo").into(),
        ch_h,
        is_touch,
    );
    let c_disk = render_metric_chart(
        store,
        &detail.series,
        MonitorChartKind::DiskIo,
        store.tr("beaconChartDiskIo").into(),
        ch_h,
        is_touch,
    );

    let charts_layout = if is_compact {
        ui_col(10.0)
            .w_full()
            .child(c_cpu)
            .child(c_ram)
            .child(c_net)
            .child(c_disk)
    } else {
        ui_col(10.0)
            .w_full()
            .child(
                ui_row(10.0)
                    .w_full()
                    .child(view().flex_1().min_w(px(0.0)).child(c_cpu))
                    .child(view().flex_1().min_w(px(0.0)).child(c_ram)),
            )
            .child(
                ui_row(10.0)
                    .w_full()
                    .child(view().flex_1().min_w(px(0.0)).child(c_net))
                    .child(view().flex_1().min_w(px(0.0)).child(c_disk)),
            )
    };

    // Stacked Partition Capacity Card (zero horizontal overflow even on 320px!)
    let mut parts_col = ui_col(10.0).w_full();
    for p in &detail.partitions {
        parts_col = parts_col.child(
            ui_col(5.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .child(
                            ui_txt(p.mount.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                        )
                        .child(
                            ui_txt(
                                format!(
                                    "{:.0}/{:.0}\u{00A0}GB · {:.0}%",
                                    p.used_gb, p.total_gb, p.pct
                                ),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                metric_value_color(p.pct, false),
                            )
                            .tabular_nums()
                            .flex_shrink_0(),
                        ),
                )
                .child(render_progress_bar(p.pct, false)),
        );
    }

    let parts_card = ui_card(14.0, R::MD)
        .w_full()
        .gap(px(10.0))
        .child(ui_txt(
            store.tr("beaconPartitionsTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ))
        .child(parts_col);

    let mut out_col = ui_col(12.0).w_full();
    if is_compact {
        out_col = out_col.child(
            ui_row(6.0)
                .w_full()
                .justify_end()
                .child(render_period_switcher(store, "beacon-compact-period", vp)),
        );
    }
    out_col.child(charts_layout).child(parts_card)
}

fn render_node_docker_subtab(store: ClientStore, detail: &MonitorNodeDetailResponse) -> View {
    if detail.containers.is_empty() {
        return ui_card(20.0, R::MD).w_full().items_center().child(ui_txt(
            store.tr("beaconContainersEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    }
    let mut col = ui_col(2.0)
        .w_full()
        .py(px(4.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden();

    for c in &detail.containers {
        let mem_txt = if c.mem_limit_mb > 0.0 {
            format!("MEM {:.0}/{:.0}\u{00A0}MB", c.mem_used_mb, c.mem_limit_mb)
        } else {
            format!("MEM {:.0}\u{00A0}MB", c.mem_used_mb)
        };
        let mut meta_parts = vec![c.image.clone(), format!("CPU {:.1}%", c.cpu_pct), mem_txt];
        if c.net_in_mbps > 0.0 || c.net_out_mbps > 0.0 {
            meta_parts.push(format!(
                "↓{:.1}/↑{:.1}\u{00A0}Mbps",
                c.net_in_mbps, c.net_out_mbps
            ));
        }
        if !c.uptime_text.is_empty() {
            meta_parts.push(c.uptime_text.clone());
        }
        if c.restart_count > 0 {
            meta_parts.push(store.tr_args(
                "beaconContainerRestarts",
                &[("count", &c.restart_count.to_string())],
            ));
        }
        meta_parts.retain(|s| !s.is_empty());

        col = col.child(
            ui_row(10.0)
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_between()
                .child(
                    ui_col(4.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(c.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        )
                        .child(
                            ui_txt(
                                meta_parts.join(" · "),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .tabular_nums()
                            .truncate(),
                        ),
                )
                .child(container_status_pill(store, &c.status)),
        );
    }
    col
}

fn render_node_procs_subtab(store: ClientStore, detail: &MonitorNodeDetailResponse) -> View {
    if detail.processes.is_empty() {
        return ui_card(20.0, R::MD).w_full().items_center().child(ui_txt(
            store.tr("beaconProcsEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    }
    let mut col = ui_col(2.0)
        .w_full()
        .py(px(4.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden();

    for p in &detail.processes {
        col = col.child(
            ui_row(10.0)
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_between()
                .child(
                    ui_col(4.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(
                                p.command.clone(),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .truncate(),
                        )
                        .child(
                            ui_txt(
                                format!(
                                    "PID {} · {} · RSS {:.0}\u{00A0}MB",
                                    p.pid, p.user, p.rss_mb
                                ),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .tabular_nums()
                            .truncate(),
                        ),
                )
                .child(
                    ui_txt(
                        format!("{:.1}%", p.cpu_pct),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .tabular_nums()
                    .flex_shrink_0(),
                ),
        );
    }
    col
}

fn render_node_probes_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let nid = detail.node.id.clone();
    let mut header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(ui_txt(
            store.tr("beaconSubProbes"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ));
    if is_admin {
        header = header.child(oarchat_button(
            "beacon-add-probe-btn",
            store.tr("beaconAddProbe"),
            V::Secondary,
            vp,
            move || {
                mon.probe_name.set(String::new());
                mon.probe_target.set(String::new());
                mon.probe_kind.set("https".to_string());
                mon.modal.set(MonitorModal::AddProbe {
                    node_id: nid.clone(),
                });
            },
        ));
    }

    let mut list = ui_col(10.0).w_full().child(header);
    if detail.probes.is_empty() {
        return list.child(ui_card(20.0, R::MD).w_full().items_center().child(ui_txt(
            store.tr("beaconProbesEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        )));
    }
    for pr in &detail.probes {
        let is_pending = pr.status == "pending" || pr.bars.is_empty();
        let ssl_txt = pr
            .ssl_days_left
            .map(|d| store.tr_args("beaconSslDays", &[("days", &d.to_string())]))
            .unwrap_or_default();
        let meta = if is_pending {
            format!("{} · —", pr.target)
        } else {
            format!(
                "{} · {} · {:.2}% {}",
                pr.target,
                pr.latency_ms
                    .map(|l| format!("{l:.1}\u{00A0}ms"))
                    .unwrap_or_else(|| "—".to_string()),
                pr.uptime_pct,
                ssl_txt
            )
        };
        let badge = if is_pending {
            status_pill(store, "pending")
        } else if pr.status == "down" {
            semantic_pill(
                store.tr_args(
                    "beaconProbeDownBadge",
                    &[("pct", &format!("{:.1}", pr.uptime_pct))],
                ),
                P::red_text(),
                P::red_soft(),
            )
        } else if pr.status == "warn" {
            semantic_pill(
                format!("{:.2}%", pr.uptime_pct),
                P::amber_text(),
                P::amber_soft(),
            )
        } else {
            semantic_pill(
                format!("{:.2}%", pr.uptime_pct),
                P::green_text(),
                P::green_soft(),
            )
        };
        let mut right_actions = ui_row(6.0).items_center().child(badge);
        if is_admin {
            let nid_del = detail.node.id.clone();
            let pid_del = pr.id.clone();
            let pname_del = pr.name.clone();
            let del_sz = if vp.is_touch { 44.0 } else { 26.0 };
            right_actions = right_actions.child(
                ui_pressable(&format!("beacon-del-probe-{}", pr.id), move || {
                    mon.modal.set(MonitorModal::ConfirmDeleteProbe {
                        node_id: nid_del.clone(),
                        probe_id: pid_del.clone(),
                        probe_name: pname_del.clone(),
                    });
                })
                .min_w(px(del_sz))
                .min_h(px(del_sz))
                .rounded(px(R::SM))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(P::red_soft()))
                .child(tide_icon(I::Trash, 13.5, P::ink3())),
            );
        }
        list = list.child(
            ui_card(13.0, R::MD)
                .w_full()
                .gap(px(8.0))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_txt(pr.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        )
                        .child(right_actions),
                )
                .child(ui_txt(meta, T::MICRO, FontWeight::NORMAL, P::ink3()).truncate())
                .child(render_uptime_bars(&pr.bars)),
        );
    }
    list
}

fn render_alerts_section(
    store: ClientStore,
    vp: ViewportProfile,
    _is_compact: bool,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let vf = store.viewport_flags_memo.get();
    let incidents = mon.incidents.get();
    let rules = mon.rules.get();
    let alerts_err = mon.alerts_error.get();
    let alerts_loading = mon.alerts_loading.get();
    let alerts_loaded = mon.alerts_loaded.get();

    let mut inc_col = ui_col(8.0).w_full().child(ui_txt(
        store.tr("beaconAlertsActiveTitle"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));

    let has_alerts_err = alerts_err.is_some();
    if let Some(msg) = alerts_err {
        inc_col = inc_col.child(
            ui_card(14.0, R::MD)
                .test_id("beacon-alerts-error")
                .w_full()
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .gap(px(10.0))
                .child(ui_txt(msg, T::SUBHEAD, FontWeight::MEDIUM, P::red_text()))
                .child(ui_row(8.0).child(oarchat_button(
                    "beacon-alerts-error-retry",
                    store.tr("beaconRetry"),
                    V::Secondary,
                    vp,
                    move || monitor_api::fetch_alerts(store),
                ))),
        );
    }

    if incidents.is_empty() && !alerts_loaded && alerts_loading {
        inc_col = inc_col.child(view().w_full().py(px(24.0)).items_center().child(ui_txt(
            "...",
            T::SUBHEAD,
            FontWeight::MEDIUM,
            P::ink3(),
        )));
    } else if incidents.is_empty() && !has_alerts_err {
        inc_col = inc_col.child(
            ui_row(8.0)
                .test_id("beacon-alerts-empty")
                .w_full()
                .p(px(13.0))
                .rounded(px(R::MD))
                .bg(P::green_soft())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(tide_icon(I::CheckCircle, 16.0, P::green_text()))
                .child(ui_txt(
                    store.tr("beaconAlertsEmpty"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::green_text(),
                )),
        );
    } else {
        let loc = store.locale.get_untracked();
        for inc in incidents {
            let iid_ack = inc.id.clone();
            let iid_mute = inc.id.clone();
            let iid_res = inc.id.clone();
            let nid = inc.node_id.clone();
            let is_acked = inc.status == "acked";
            let is_muted = inc.status == "muted";
            let card_bg = if is_acked || is_muted {
                P::sheet_bg()
            } else {
                match inc.severity.as_str() {
                    "crit" => P::red_soft(),
                    "info" => P::accent_soft(),
                    _ => P::amber_soft(),
                }
            };
            let (sev_key, sev_col) = match inc.severity.as_str() {
                "crit" => ("beaconSevCrit", P::red_text()),
                "info" => ("beaconSevInfo", P::accent()),
                _ => ("beaconSevWarn", P::amber_text()),
            };
            let mut meta_items = vec![oarchat_i18n::formatters::format_local_short_datetime(
                loc,
                inc.triggered_at,
            )];
            if is_acked
                && let Some(ref who) = inc.acked_by_name
                && !who.is_empty()
            {
                meta_items.push(store.tr_args("beaconIncidentAckedBy", &[("name", who)]));
            }
            if is_muted && let Some(until) = inc.muted_until {
                let until_str = oarchat_i18n::formatters::format_local_short_datetime(loc, until);
                meta_items.push(store.tr_args("beaconIncidentMutedUntil", &[("time", &until_str)]));
            }

            let actions = ui_row(6.0)
                .flex_wrap()
                .child(oarchat_button(
                    &format!("beacon-inc-inspect-{}", inc.id),
                    store.tr("beaconInspectNode"),
                    V::Secondary,
                    vp,
                    move || monitor_api::open_node_detail(store, nid.clone(), vf.is_compact_shell),
                ))
                .child(oarchat_button(
                    &format!("beacon-inc-ack-{}", inc.id),
                    store.tr(if is_acked {
                        "beaconAckedBadge"
                    } else {
                        "beaconAckBtn"
                    }),
                    V::Secondary,
                    vp,
                    move || {
                        monitor_api::act_on_incident(
                            store,
                            iid_ack.clone(),
                            if is_acked { "unack" } else { "ack" },
                        );
                    },
                ))
                .child(oarchat_button(
                    &format!("beacon-inc-mute-{}", inc.id),
                    store.tr(if is_muted {
                        "beaconUnmute"
                    } else {
                        "beaconMute1h"
                    }),
                    V::Secondary,
                    vp,
                    move || {
                        monitor_api::act_on_incident(
                            store,
                            iid_mute.clone(),
                            if is_muted { "unmute" } else { "mute" },
                        );
                    },
                ))
                .child(oarchat_button(
                    &format!("beacon-inc-resolve-{}", inc.id),
                    store.tr("beaconResolveBtn"),
                    V::Secondary,
                    vp,
                    move || {
                        monitor_api::act_on_incident(store, iid_res.clone(), "resolve");
                    },
                ));

            let mut head_row = ui_row(8.0)
                .items_center()
                .flex_wrap()
                .child(ui_txt(
                    store.tr(sev_key),
                    T::MICRO,
                    FontWeight::BOLD,
                    sev_col,
                ))
                .child(ui_txt(
                    inc.node_name.clone(),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ));
            if !inc.region.is_empty() {
                head_row = head_row.child(ui_txt(
                    inc.region.clone(),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            head_row = head_row.child(
                ui_txt(
                    meta_items.join(" · "),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .tabular_nums(),
            );

            inc_col = inc_col.child(
                ui_col(8.0)
                    .w_full()
                    .p(px(13.0))
                    .rounded(px(R::MD))
                    .bg(card_bg)
                    .border_1()
                    .border_color(P::line())
                    .child(head_row)
                    .child(ui_txt(
                        inc.title,
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(ui_txt(
                        inc.detail,
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink2(),
                    ))
                    .child(actions),
            );
        }
    }

    let mut rules_card = ui_col(4.0)
        .w_full()
        .py(px(4.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden();

    for r in rules {
        let rid = r.id.clone();
        let rule_for_edit = r.clone();
        let rid_del = r.id.clone();
        let rname_del = r.name.clone();
        let checked = signal(r.enabled);
        let ch_lbl = r
            .channel_name
            .as_deref()
            .map(|c| format!("#{c}"))
            .unwrap_or_else(|| store.tr("beaconRuleChannelUnbound"));
        let th_lbl = format_rule_threshold(store, &r.metric_kind, r.threshold);
        let sub = format!(
            "{} {} · {} {}s · {}",
            store.tr("beaconRuleThreshold"),
            th_lbl,
            store.tr("beaconRuleDuration"),
            r.duration_secs,
            ch_lbl
        );
        let mut row = ui_row(10.0)
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_txt(r.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                            .truncate(),
                    )
                    .child(
                        ui_txt(sub, T::MICRO, FontWeight::NORMAL, P::ink3())
                            .tabular_nums()
                            .truncate(),
                    ),
            );
        if is_admin {
            let btn_sz = if vp.is_touch { 44.0 } else { 26.0 };
            let controls = ui_row(6.0)
                .items_center()
                .flex_shrink_0()
                .child(
                    ui_pressable(&format!("beacon-rule-edit-{}", r.id), move || {
                        mon.open_edit_rule_modal(&rule_for_edit);
                    })
                    .min_w(px(btn_sz))
                    .min_h(px(btn_sz))
                    .px(px(6.0))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(P::subtle()))
                    .child(tide_icon(I::Edit, 13.5, P::ink2())),
                )
                .child(
                    ui_pressable(&format!("beacon-rule-del-{}", r.id), move || {
                        mon.modal.set(MonitorModal::ConfirmDeleteRule {
                            rule_id: rid_del.clone(),
                            rule_name: rname_del.clone(),
                        });
                    })
                    .min_w(px(btn_sz))
                    .min_h(px(btn_sz))
                    .px(px(6.0))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(P::red_soft()))
                    .child(tide_icon(I::Trash, 13.5, P::ink3())),
                )
                .child(oarchat_switch(
                    &format!("beacon-rule-sw-{}", r.id),
                    checked,
                    move |next| monitor_api::toggle_alert_rule(store, rid.clone(), next),
                ));
            row = row.child(controls);
        } else {
            let (lbl, fg, bg) = if r.enabled {
                (
                    store.tr("beaconRuleEnabled"),
                    P::green_text(),
                    P::green_soft(),
                )
            } else {
                (store.tr("beaconRuleDisabled"), P::ink3(), P::well())
            };
            row = row.child(semantic_pill(lbl, fg, bg));
        }
        rules_card = rules_card.child(row);
    }

    let mut rules_header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(ui_txt(
            store.tr("beaconAlertsRulesTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ));
    if is_admin {
        rules_header = rules_header.child(oarchat_button(
            "beacon-add-rule-btn",
            store.tr("beaconAddRule"),
            V::Secondary,
            vp,
            move || mon.open_add_rule_modal(),
        ));
    }

    ui_col(14.0)
        .w_full()
        .child(inc_col)
        .child(ui_col(8.0).w_full().child(rules_header).child(rules_card))
}

// ---------------------------------------------------------------------------
// Channel Stream Monitor Card Renderer (P0-1 Strict Guest Redaction)
// ---------------------------------------------------------------------------

pub(crate) fn render_monitor_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> AnyElement {
    let has_card = computed(move || {
        store.has_any_monitor_cards_memo.get()
            && store.monitor_cards.with(|m| m.contains_key(&stable_key))
    });
    dynamic(move || {
        if !has_card.get() {
            return view();
        }
        let card = store.monitor_cards.with(|m| m.get(&stable_key).cloned());
        match card {
            Some(c) => render_monitor_card_view(store, &c, touch),
            None => view(),
        }
    })
}

pub(crate) fn render_monitor_card_view(
    store: ClientStore,
    card: &MonitorCardDto,
    touch: bool,
) -> View {
    // Defense in depth: strictly hide telemetry when Guest or redacted!
    if card.redacted || store.is_workspace_guest() {
        return ui_card(12.0, R::MD)
            .test_id("monitor-card-redacted")
            .w_full()
            .max_w(px(420.0))
            .mt(px(6.0))
            .bg(P::subtle())
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tide_icon(I::Lock, 15.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("beaconCardRedactedTitle"),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
            )
            .child(ui_txt(
                store.tr("beaconCardRedactedSub"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
    }

    let accent_col = match card.severity.as_str() {
        "crit" => P::red(),
        "warn" => P::amber(),
        _ => P::accent(),
    };
    let node_id = card.node_id.clone();
    let target_tab = card.target_tab.clone();

    let mut header = ui_row(8.0).w_full().items_center().justify_between().child(
        ui_row(6.0)
            .items_center()
            .flex_1()
            .min_w(px(0.0))
            .child(tide_icon(I::Server, 15.0, accent_col))
            .child(
                ui_txt(
                    card.title.clone(),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .truncate(),
            ),
    );
    if let Some(ref b) = card.badge {
        let (fg, bg) = match card.severity.as_str() {
            "crit" => (P::red_text(), P::red_soft()),
            "warn" => (P::amber_text(), P::amber_soft()),
            "info" => (P::accent(), P::accent_soft()),
            _ => (P::green_text(), P::green_soft()),
        };
        header = header.child(semantic_pill(b.clone(), fg, bg));
    }

    let open_btn = ui_pressable("monitor-card-open-beacon", move || {
        if store.is_workspace_guest_untracked() {
            return;
        }
        let mon = store.monitor;
        let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
        let target = target_tab.as_deref();
        let open_alerts = target == Some("alerts");
        let open_node_id = match target {
            Some("node") => node_id.clone(),
            _ => None,
        };
        let needs_overview_refresh = store.live_mode.get_untracked()
            && open_node_id.as_deref().is_some_and(|nid| {
                mon.overview.with_untracked(|ov| {
                    ov.as_ref()
                        .is_none_or(|o| o.nodes.is_empty() || !o.nodes.iter().any(|n| n.id == nid))
                })
            });
        batch(|| {
            // Open Beacon first so offline demo seeding and mobile_node_open reset happen
            // before applying the card's target route/node state.
            store.open_workspace_app(WorkspaceAppId::Beacon);
            if let Some(ref nid) = node_id {
                let switching = mon
                    .node_detail
                    .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id != *nid));
                mon.active_node_id.set(Some(nid.clone()));
                if switching {
                    mon.node_detail.set(None);
                    mon.detail_error.set(None);
                }
            }
            match target {
                Some("alerts") => {
                    mon.mobile_node_open.set(false);
                    mon.section.set(MonitorSection::Alerts);
                }
                Some("node") if open_node_id.is_some() => {
                    mon.section.set(MonitorSection::NodeDetail);
                    mon.mobile_node_open.set(is_compact);
                }
                _ => {
                    mon.mobile_node_open.set(false);
                    mon.section.set(MonitorSection::Fleet);
                }
            }
        });
        if open_alerts {
            monitor_api::fetch_alerts(store);
        } else if let Some(nid) = open_node_id {
            if needs_overview_refresh {
                monitor_api::hydrate_monitor(store, true);
            }
            monitor_api::fetch_node_detail(store, nid);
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
        store.tr("beaconCardOpenBeacon"),
        T::CAPTION,
        FontWeight::SEMIBOLD,
        P::accent(),
    ))
    .child(tide_icon(I::ArrowUpRight, 13.0, P::accent()));

    ui_card(12.0, R::MD)
        .test_id("monitor-card-live")
        .w_full()
        .max_w(px(440.0))
        .mt(px(6.0))
        .gap(px(6.0))
        .border_l_1()
        .border_color(accent_col)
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
    use oarchat_protocol::MonitorCardDto;

    #[test]
    fn beacon_fleet_node_detail_and_guest_card_redaction() {
        #[component]
        fn BeaconDesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            let ov = store
                .monitor
                .overview
                .get_untracked()
                .expect("demo overview");
            assert_eq!(ov.total_count, 4);
            assert_eq!(ov.online_count, 3);
            assert_eq!(ov.offline_count, 1);
            assert_eq!(store.monitor.active_incident_count(), 2);

            monitor_pane_view(store)
        }

        let mut dcfg = EngineConfig::new(windowed_root::<BeaconDesktopFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut desktop_app = Headless::start(dcfg).expect("start BeaconDesktopFixture");
        desktop_app
            .wait_for("prod-db-tokyo-01")
            .expect("fleet node card rendered");
        desktop_app
            .wait_for("Beacon Server Monitor")
            .expect("beacon title rendered");

        #[component]
        fn BeaconMobileNodeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.mobile_node_open.set(true);
            monitor_mobile_node_screen(store)
        }

        let mut mcfg = EngineConfig::new(windowed_root::<BeaconMobileNodeFixture>());
        mcfg.viewport = Size::new(Points(320.0), Points(680.0));
        let mut mobile_app = Headless::start(mcfg).expect("start BeaconMobileNodeFixture");
        mobile_app
            .wait_for("prod-db-tokyo-01")
            .expect("mobile node header rendered at 320px");
        mobile_app
            .wait_for("/var/lib/postgresql")
            .expect("mobile disk partition rendered at 320px");

        #[component]
        fn BeaconGuestCardFixture() -> impl IntoElement {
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
            let card = MonitorCardDto {
                redacted: false,
                node_id: Some("node-secret".to_string()),
                node_name: Some("prod-db-secret-01".to_string()),
                region: Some("Tokyo".to_string()),
                card_kind: "alert".to_string(),
                severity: "crit".to_string(),
                title: "Sensitive Infra Outage".to_string(),
                badge: Some("CRITICAL".to_string()),
                summary: "10.24.0.12 disk 99%".to_string(),
                cpu_pct: Some(98.0),
                ram_pct: Some(95.0),
                disk_pct: Some(99.0),
                net_in_mbps: Some(250.0),
                incident_id: None,
                target_tab: Some("alerts".to_string()),
                generated_at: None,
            };
            render_monitor_card_view(store, &card, false)
        }

        let mut gcfg = EngineConfig::new(windowed_root::<BeaconGuestCardFixture>());
        gcfg.viewport = Size::new(Points(600.0), Points(260.0));
        let mut guest_app = Headless::start(gcfg).expect("start BeaconGuestCardFixture");
        guest_app
            .wait_for("Server monitor card hidden")
            .expect("redacted card shown for Guest");
        let gtexts: Vec<String> = guest_app
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            !gtexts.iter().any(|t| t.contains("Sensitive Infra Outage")
                || t.contains("10.24.0.12")
                || t.contains("prod-db-secret-01")),
            "Guest must never see internal Beacon card telemetry: {gtexts:?}"
        );
    }

    #[test]
    fn beacon_node_switch_clears_stale_detail_and_renders_error_and_pending_probe() {
        #[component]
        fn BeaconDetailErrorAndPendingFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.section.set(MonitorSection::NodeDetail);
            // Simulate switching to another node whose detail failed to load:
            // cached node_detail still points at prod-db-tokyo-01, while active_node_id is prod-api-sg-01!
            store
                .monitor
                .active_node_id
                .set(Some("node-prod-api-sg-01".to_string()));
            store
                .monitor
                .detail_error
                .set(Some("Failed to load node telemetry".to_string()));
            monitor_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconDetailErrorAndPendingFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start BeaconDetailErrorAndPendingFixture");
        app.wait_for("id:beacon-detail-error")
            .expect("node detail error card shown when active node detail is missing/failed");
        app.wait_for("Failed to load node telemetry")
            .expect("error message displayed");
        let texts = app.screen().texts().join(" ");
        assert!(
            !texts.contains("10.24.0.12"),
            "stale node A IP must not be rendered under node B: {texts}"
        );

        #[component]
        fn BeaconPendingProbeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.section.set(MonitorSection::NodeDetail);
            store.monitor.node_sub_tab.set(MonitorNodeSubTab::Probes);
            store.monitor.node_detail.update(|det| {
                if let Some(d) = det {
                    d.probes = vec![oarchat_protocol::MonitorProbeDto {
                        id: "probe-pending-1".to_string(),
                        name: "Unchecked Health Probe".to_string(),
                        target: "https://pending.example.com/healthz".to_string(),
                        probe_kind: "https".to_string(),
                        latency_ms: None,
                        uptime_pct: 0.0,
                        ssl_days_left: None,
                        status: "pending".to_string(),
                        bars: Vec::new(),
                    }];
                }
            });
            monitor_pane_view(store)
        }

        let mut pcfg = EngineConfig::new(windowed_root::<BeaconPendingProbeFixture>());
        pcfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut papp = Headless::start(pcfg).expect("start BeaconPendingProbeFixture");
        papp.wait_for("Unchecked Health Probe")
            .expect("pending probe rendered");
        papp.wait_for("Pending")
            .expect("pending probe shows Pending pill");
        let ptexts = papp.screen().texts().join(" ");
        assert!(
            !ptexts.contains("100.00%"),
            "pending probe must not show fake 100.00% uptime: {ptexts}"
        );
    }

    #[test]
    fn beacon_install_command_quoting_and_chart_non_finite_safety() {
        use crate::monitor_state::MonitorInstallPlatform;

        assert_eq!(dialogs::posix_shell_single_quote("abc"), "'abc'");
        assert_eq!(
            dialogs::posix_shell_single_quote("a'b'c"),
            "'a'\\''b'\\''c'"
        );

        let evil_base = "https://chat.example.com/'$(id)\n;rm -rf /";
        let evil_token = "ocm_live_'`whoami`\r\n;echo pwned";
        let evil_name = "prod-01\nrm -rf / && $(id)";

        for plat in [
            MonitorInstallPlatform::Linux,
            MonitorInstallPlatform::Docker,
            MonitorInstallPlatform::Macos,
        ] {
            let cmd = dialogs::build_install_command(plat, evil_base, evil_token, evil_name);
            assert!(
                !cmd.chars().any(char::is_control),
                "{plat:?} command must contain zero control/newline chars: {cmd:?}"
            );
            assert!(
                !cmd.contains("prod-01"),
                "{plat:?} command must not interpolate unquoted node name comment: {cmd:?}"
            );
            assert!(
                cmd.contains("'\\''"),
                "{plat:?} command must POSIX single-quote escape embedded quotes: {cmd:?}"
            );
            if plat == MonitorInstallPlatform::Macos {
                assert!(
                    !cmd.contains("OARCHAT_SERVER=\""),
                    "macOS command must use POSIX single quotes, not double quotes: {cmd:?}"
                );
            }
        }

        // Non-finite, huge f64, and edge dimensions must never produce NaN/inf in SVG markup
        type LineSvgCase<'a> = (&'a [f64], Option<f64>, f32, f32, bool);
        let cases: &[LineSvgCase<'_>] = &[
            (
                &[f64::NAN, 50.0, f64::INFINITY, f64::NEG_INFINITY, 1e300],
                None,
                520.0,
                140.0,
                true,
            ),
            (
                &[f64::MAX, f64::MAX * 0.5, -10.0],
                None,
                520.0,
                140.0,
                false,
            ),
            (&[f64::NAN], Some(f64::NAN), 100.0, 40.0, true),
            (&[f64::INFINITY], Some(f64::INFINITY), 0.0, f32::NAN, false),
            (&[], Some(0.0), 56.0, 16.0, false),
        ];
        for &(vals, max_ov, w, h, filled) in cases {
            let svg = charts::build_line_svg_markup(vals, max_ov, w, h, filled);
            assert!(
                svg.starts_with("<svg ") && svg.ends_with("</svg>"),
                "bad svg: {svg}"
            );
            assert!(
                !svg.contains("NaN") && !svg.contains("inf") && !svg.contains("Inf"),
                "SVG markup must never contain NaN/inf: {svg}"
            );
        }
    }

    #[test]
    fn beacon_guest_downgrade_closes_modal_and_scrubs_one_time_token() {
        #[component]
        fn BeaconGuestDowngradeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws_id = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws_id);
            store.monitor.created_token_once.set(Some((
                "prod-db-tokyo-01".to_string(),
                "ocm_live_super_secret_token_999".to_string(),
                "https://chat.oarchat.dev".to_string(),
            )));
            store.monitor.modal.set(MonitorModal::AddNode);

            let probe_state = computed(move || {
                let is_guest = store.is_workspace_guest();
                let modal_closed = store.monitor.modal.get() == MonitorModal::None;
                let token_cleared = store.monitor.created_token_once.get().is_none();
                let telemetry_cleared = store.monitor.overview.get().is_none()
                    && store.monitor.node_detail.get().is_none()
                    && store.monitor.incidents.with(Vec::is_empty)
                    && store.monitor.rules.with(Vec::is_empty)
                    && store.monitor.hydrated_workspace_id.get().is_none();
                if is_guest && modal_closed && token_cleared && telemetry_cleared {
                    "guest-scrubbed-ok"
                } else {
                    "guest-not-yet"
                }
            });

            view()
                .size_full()
                .relative()
                .child(monitor_pane_view(store))
                .child(
                    view()
                        .absolute()
                        .top(px(4.0))
                        .left(px(4.0))
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            ui_pressable("trigger-downgrade-guest", move || {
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

        let mut cfg = EngineConfig::new(windowed_root::<BeaconGuestDowngradeFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start BeaconGuestDowngradeFixture");
        app.wait_for("id:beacon-add-node-dialog")
            .expect("AddNode modal visible before downgrade");
        let before = app.screen().texts().join(" ");
        assert!(
            before.contains("ocm_live_super_secret_token_999"),
            "one-time token must be shown before downgrade: {before}"
        );

        app.press("id:trigger-downgrade-guest")
            .expect("downgrade user to guest");
        app.wait_for("guest-scrubbed-ok")
            .expect("Guest downgrade must close AddNode modal and scrub created_token_once");
        assert!(
            app.screen()
                .layout("id:beacon-add-node-dialog")
                .expect("query dialog")
                .is_none(),
            "AddNode modal must close immediately upon Guest downgrade"
        );
        let joined = app.screen().texts().join(" ");
        assert!(
            !joined.contains("ocm_live_super_secret_token_999"),
            "one-time agent token must be scrubbed on Guest downgrade: {joined}"
        );
    }

    #[test]
    fn beacon_mobile_bottom_sheet_in_viewport_admin_mute_gate_and_single_modal() {
        #[component]
        fn BeaconMobileSheetFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            let ws_id = store.active_workspace_id.get_untracked();
            // Non-admin member role
            store.workspaces.update(|ws| {
                for w in ws.iter_mut() {
                    if w.id == ws_id {
                        w.role = "member".to_string();
                    }
                }
            });
            store.monitor.seed_demo_data(ws_id);
            store.monitor.mobile_node_open.set(true);

            // Mount BOTH monitor_pane_view and monitor_mobile_node_screen (like mobile_hub.rs)
            view()
                .size_full()
                .relative()
                .child(monitor_pane_view(store))
                .child(
                    view()
                        .absolute()
                        .inset_0()
                        .child(monitor_mobile_node_screen(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconMobileSheetFixture>());
        cfg.viewport = Size::new(Points(375.0), Points(680.0));
        let mut app = Headless::start(cfg).expect("start BeaconMobileSheetFixture");
        app.wait_for("id:beacon-mobile-node-screen")
            .expect("mobile node screen mounted");
        app.wait_for("id:beacon-mobile-thumb-share")
            .expect("share thumb button visible");
        assert!(
            app.screen()
                .layout("id:beacon-mobile-thumb-mute")
                .expect("query mute btn")
                .is_none(),
            "non-admin member must NOT see node-level Mute 1h thumb button"
        );

        app.press("id:beacon-mobile-node-more")
            .expect("open mobile node bottom sheet");
        app.wait_for("id:beacon-mobile-node-sheet")
            .expect("mobile bottom sheet mounted");
        let sheet_bounds = app
            .screen()
            .layout("id:beacon-mobile-node-sheet")
            .expect("query sheet bounds")
            .expect("sheet bounds present")
            .bounds;
        assert!(
            sheet_bounds.origin.y.0 >= 0.0
                && sheet_bounds.origin.y.0 < 680.0
                && sheet_bounds.size.height.0 > 40.0,
            "MobileNodeSheet must render inside viewport via oarchat_bottom_sheet_overlay, got {sheet_bounds:?}"
        );
        assert!(
            app.screen()
                .layout("id:beacon-mobile-node-sheet-mute")
                .expect("query sheet mute row")
                .is_none(),
            "non-admin member must NOT see node-level Mute 1h in mobile sheet"
        );

        app.press("id:beacon-mobile-node-sheet-scrim")
            .expect("dismiss bottom sheet via scrim tap");
        assert!(
            app.screen()
                .layout("id:beacon-mobile-node-sheet")
                .expect("query sheet after scrim")
                .is_none(),
            "bottom sheet must close cleanly on scrim press"
        );
    }

    #[test]
    fn beacon_zero_nodes_alerts_tab_popover_dismiss_offline_delete_and_reset() {
        #[component]
        fn BeaconStateAndControlsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws_id = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws_id);

            // Verify open_add_node_modal & reset clear add_alert_channel_id and all modal drafts
            let ch_id = Uuid::new_v4();
            store.monitor.add_name.set("stale-node".to_string());
            store.monitor.add_region.set("stale-region".to_string());
            store.monitor.add_alert_channel_id.set(Some(ch_id));
            store.monitor.probe_name.set("stale-probe".to_string());
            store.monitor.probe_target.set("https://stale".to_string());
            store.monitor.open_add_node_modal();
            assert!(store.monitor.add_name.get_untracked().is_empty());
            assert_eq!(store.monitor.add_alert_channel_id.get_untracked(), None);
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::AddNode);

            store.monitor.alerts_error.set(Some("net fail".to_string()));
            store.monitor.reset();
            assert_eq!(store.monitor.add_alert_channel_id.get_untracked(), None);
            assert!(store.monitor.probe_name.get_untracked().is_empty());
            assert!(store.monitor.probe_target.get_untracked().is_empty());
            assert_eq!(store.monitor.alerts_error.get_untracked(), None);
            assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);

            // Re-seed demo data and test offline delete_node recalculating summary + active_node_id
            store.monitor.seed_demo_data(ws_id);
            let deleted_id = "node-prod-db-tokyo-01".to_string();
            assert_eq!(
                store.monitor.active_node_id.get_untracked().as_deref(),
                Some(deleted_id.as_str())
            );
            monitor_api::delete_node(store, deleted_id.clone(), "prod-db-tokyo-01".to_string());
            let ov = store.monitor.overview.get_untracked().expect("overview");
            assert_eq!(ov.total_count, 3);
            assert_eq!(ov.online_count, 2);
            assert_eq!(ov.warn_count, 0);
            assert_eq!(ov.offline_count, 1);
            assert_ne!(
                store.monitor.active_node_id.get_untracked().as_deref(),
                Some(deleted_id.as_str()),
                "offline delete_node must advance active_node_id away from deleted node"
            );
            let det = store
                .monitor
                .node_detail
                .get_untracked()
                .expect("updated detail");
            assert_eq!(
                Some(det.node.id.as_str()),
                store.monitor.active_node_id.get_untracked().as_deref()
            );

            // Verify active_incident_count falls back to overview.active_incident_count before alerts load
            store.monitor.alerts_loaded.set(false);
            store.monitor.incidents.set(Vec::new());
            store.monitor.overview.update(|o| {
                if let Some(ov) = o {
                    ov.active_incident_count = 7;
                }
            });
            assert_eq!(store.monitor.active_incident_count(), 7);
            store.monitor.alerts_loaded.set(true);
            assert_eq!(store.monitor.active_incident_count(), 0);

            // Clear all nodes to test 0-node Alerts tab access + alerts_error display
            store.monitor.overview.update(|o| {
                if let Some(ov) = o {
                    ov.nodes.clear();
                    monitor_api::recompute_overview_summary(ov);
                }
            });
            store
                .monitor
                .alerts_error
                .set(Some("Alerts fetch failed".to_string()));
            monitor_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconStateAndControlsFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start BeaconStateAndControlsFixture");
        // On Fleet tab with 0 nodes, empty state shows
        app.wait_for("id:beacon-empty-add-btn")
            .expect("empty fleet state shown on Fleet tab");
        // Desktop more popover opens and dismisses via outside backdrop click
        app.press("id:beacon-more-btn").expect("open more popover");
        app.wait_for("id:beacon-more-popover")
            .expect("more popover rendered");
        app.press("id:beacon-popover-backdrop")
            .expect("dismiss popover via outside click");
        assert!(
            app.screen()
                .layout("id:beacon-more-popover")
                .expect("query popover")
                .is_none(),
            "popover must close on outside click"
        );
        // Switching to Alerts tab with 0 nodes must show Alerts & Rules (NOT empty-fleet short-circuit)
        app.press("id:beacon-tab-alerts")
            .expect("switch to alerts tab with 0 nodes");
        app.wait_for("id:beacon-alerts-error")
            .expect("alerts error banner visible on Alerts tab");
        app.wait_for("id:beacon-alerts-error-retry")
            .expect("alerts retry button visible");
        app.wait_for("Node Heartbeat Offline")
            .expect("default alert rules accessible even with 0 nodes");
    }

    #[test]
    fn beacon_round2_card_deeplink_search_stability_dm_filter_and_alerts_error() {
        // 1. Item #9: channel monitor card "node" deep link on compact mobile sets active_node_id,
        //    section = NodeDetail, and mobile_node_open = true AFTER open_workspace_app.
        #[component]
        fn BeaconCardMobileDeepLinkFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            store.rail_view.set(RailView::Home);
            store.active_workspace_app.set(None);
            store.monitor.reset();

            let card = MonitorCardDto {
                redacted: false,
                node_id: Some("node-prod-api-sg-01".to_string()),
                node_name: Some("prod-api-sg-01".to_string()),
                region: Some("Singapore".to_string()),
                card_kind: "snapshot".to_string(),
                severity: "info".to_string(),
                title: "prod-api-sg-01 snapshot".to_string(),
                badge: None,
                summary: "CPU 36% · RAM 52%".to_string(),
                cpu_pct: Some(36.0),
                ram_pct: Some(52.0),
                disk_pct: Some(44.0),
                net_in_mbps: Some(92.0),
                incident_id: None,
                target_tab: Some("node".to_string()),
                generated_at: None,
            };

            let status_probe = computed(move || {
                format!(
                    "state:{:?}|{:?}|{:?}|{:?}|{}|{}",
                    store.rail_view.get(),
                    store.active_workspace_app.get(),
                    store.monitor.section.get(),
                    store.monitor.active_node_id.get(),
                    store.monitor.mobile_node_open.get(),
                    store
                        .monitor
                        .node_detail
                        .with(|d| d.as_ref().map(|x| x.node.id.clone()).unwrap_or_default()),
                )
            });

            ui_col(8.0)
                .size_full()
                .child(render_monitor_card_view(store, &card, true))
                .child(text(move || status_probe.get()))
        }

        let mut card_cfg = EngineConfig::new(windowed_root::<BeaconCardMobileDeepLinkFixture>());
        card_cfg.viewport = Size::new(Points(375.0), Points(680.0));
        let mut card_app =
            Headless::start(card_cfg).expect("start BeaconCardMobileDeepLinkFixture");
        card_app
            .wait_for("id:monitor-card-open-beacon")
            .expect("card open button rendered");
        card_app
            .press("id:monitor-card-open-beacon")
            .expect("click monitor card open beacon");
        card_app
            .wait_for("text:state:Apps|Some(Beacon)|NodeDetail|Some(\"node-prod-api-sg-01\")|true|node-prod-api-sg-01")
            .expect("mobile node card click must set active_node_id, section=NodeDetail, and mobile_node_open=true after open_workspace_app");

        // Also verify Desktop "node" deep link sets section=NodeDetail & mobile_node_open=false,
        // and "alerts" card sets section=Alerts & mobile_node_open=false.
        #[component]
        fn BeaconCardDesktopDeepLinkFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            store.rail_view.set(RailView::Home);
            store.active_workspace_app.set(None);
            store.monitor.reset();

            let card = MonitorCardDto {
                redacted: false,
                node_id: Some("node-prod-api-sg-01".to_string()),
                node_name: Some("prod-api-sg-01".to_string()),
                region: Some("Singapore".to_string()),
                card_kind: "snapshot".to_string(),
                severity: "info".to_string(),
                title: "prod-api-sg-01 desktop snapshot".to_string(),
                badge: None,
                summary: "CPU 36% · RAM 52%".to_string(),
                cpu_pct: Some(36.0),
                ram_pct: Some(52.0),
                disk_pct: Some(44.0),
                net_in_mbps: Some(92.0),
                incident_id: None,
                target_tab: Some("node".to_string()),
                generated_at: None,
            };

            let status_probe = computed(move || {
                format!(
                    "desktop:{:?}|{:?}|{:?}|{}",
                    store.active_workspace_app.get(),
                    store.monitor.section.get(),
                    store.monitor.active_node_id.get(),
                    store.monitor.mobile_node_open.get(),
                )
            });

            ui_col(8.0)
                .size_full()
                .child(render_monitor_card_view(store, &card, false))
                .child(text(move || status_probe.get()))
        }

        let mut dcard_cfg = EngineConfig::new(windowed_root::<BeaconCardDesktopDeepLinkFixture>());
        dcard_cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut dcard_app =
            Headless::start(dcard_cfg).expect("start BeaconCardDesktopDeepLinkFixture");
        dcard_app
            .wait_for("id:monitor-card-open-beacon")
            .expect("desktop card open button rendered");
        dcard_app
            .press("id:monitor-card-open-beacon")
            .expect("click desktop monitor card");
        dcard_app
            .wait_for("text:desktop:Some(Beacon)|NodeDetail|Some(\"node-prod-api-sg-01\")|false")
            .expect(
                "desktop node card click must set section=NodeDetail and mobile_node_open=false",
            );

        // 2. Item #10: beacon-fleet-search stays mounted and retains focus across sequential typing
        //    (does not unmount via outer root dynamic reading search_query).
        #[component]
        fn BeaconSearchFocusFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            let q_probe = computed(move || format!("query:{}", store.monitor.search_query.get()));
            ui_col(0.0)
                .size_full()
                .child(text(move || q_probe.get()))
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(monitor_pane_view(store)),
                )
        }

        let mut search_cfg = EngineConfig::new(windowed_root::<BeaconSearchFocusFixture>());
        search_cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut search_app = Headless::start(search_cfg).expect("start BeaconSearchFocusFixture");
        search_app
            .wait_for("id:beacon-fleet-search")
            .expect("fleet search input mounted");
        search_app
            .wait_for("prod-api-sg-01")
            .expect("initial nodes rendered");
        // Type first char via type_text (focuses input & triggers search_query update),
        // then send subsequent keystrokes via press_key WITHOUT refocusing.
        // If outer dynamic read search_query, the input would unmount after 't' and lose focus.
        search_app
            .type_text("id:beacon-fleet-search", "t")
            .expect("type first search char");
        search_app
            .wait_for("text:query:t")
            .expect("first search char applied");
        for key in ["o", "k", "y", "o"] {
            search_app.press_key(key).expect("type search key");
        }
        search_app
            .wait_for("text:query:tokyo")
            .expect("beacon-fleet-search must stay mounted and keep focus across keystrokes");
        search_app
            .wait_for("prod-db-tokyo-01")
            .expect("matching node remains visible");
        let after_search = search_app.screen().texts().join(" ");
        assert!(
            !after_search.contains("prod-api-sg-01"),
            "non-matching node must be filtered out: {after_search}"
        );

        // 3. Item #11: channel filters exclude BOTH kind == "dm" and kind == "direct" (!c.is_direct()).
        #[component]
        fn BeaconChannelFilterFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);

            let dm_id = Uuid::from_u128(0x1111);
            let direct_id = Uuid::from_u128(0x2222);
            let pub_id = Uuid::from_u128(0x3333);
            store.channels.set(vec![
                crate::state::ChannelItem::new_basic(dm_id, "DM Alice", "", "dm"),
                crate::state::ChannelItem::new_basic(direct_id, "Legacy Direct", "", "direct"),
                crate::state::ChannelItem::new_basic(pub_id, "ops-alerts", "", "public"),
            ]);

            // open_share_modal must skip dm/direct and select ops-alerts
            open_share_modal(store, None);
            assert_eq!(
                store.monitor.share_channel_id.get_untracked(),
                Some(pub_id),
                "open_share_modal must exclude kind=='dm' and kind=='direct'"
            );

            ui_col(0.0)
                .size_full()
                .child(
                    ui_row(4.0)
                        .child(
                            ui_pressable("open-add-node-test", move || {
                                store.monitor.open_add_node_modal();
                            })
                            .child(text("add")),
                        )
                        .child(
                            ui_pressable("open-share-test", move || {
                                open_share_modal(store, None);
                            })
                            .child(text("share")),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(monitor_pane_view(store)),
                )
        }

        let mut ch_cfg = EngineConfig::new(windowed_root::<BeaconChannelFilterFixture>());
        ch_cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut ch_app = Headless::start(ch_cfg).expect("start BeaconChannelFilterFixture");
        let dm_id = Uuid::from_u128(0x1111);
        let direct_id = Uuid::from_u128(0x2222);
        let pub_id = Uuid::from_u128(0x3333);

        // ShareChannel modal is open initially
        ch_app
            .wait_for(&format!("id:beacon-share-ch-{pub_id}"))
            .expect("public channel shown in ShareChannel picker");
        assert!(
            ch_app
                .screen()
                .layout(&format!("id:beacon-share-ch-{dm_id}"))
                .expect("query dm share")
                .is_none(),
            "kind=='dm' channel must NOT appear in ShareChannel picker"
        );
        assert!(
            ch_app
                .screen()
                .layout(&format!("id:beacon-share-ch-{direct_id}"))
                .expect("query direct share")
                .is_none(),
            "kind=='direct' channel must NOT appear in ShareChannel picker"
        );

        // Switch to AddNode modal and verify alert channel chips
        ch_app
            .press("id:beacon-share-cancel")
            .expect("close share modal");
        ch_app
            .press("id:open-add-node-test")
            .expect("open add node modal");
        ch_app
            .wait_for(&format!("id:beacon-add-ch-{pub_id}"))
            .expect("public channel shown in AddNode alert picker");
        assert!(
            ch_app
                .screen()
                .layout(&format!("id:beacon-add-ch-{dm_id}"))
                .expect("query dm add")
                .is_none(),
            "kind=='dm' channel must NOT appear in AddNode alert picker"
        );
        assert!(
            ch_app
                .screen()
                .layout(&format!("id:beacon-add-ch-{direct_id}"))
                .expect("query direct add")
                .is_none(),
            "kind=='direct' channel must NOT appear in AddNode alert picker"
        );

        // 4. Item #12: Alerts error state with empty incidents must NOT show green beaconAlertsEmpty.
        #[component]
        fn BeaconAlertsErrorNoEmptyFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.section.set(MonitorSection::Alerts);
            store.monitor.incidents.set(Vec::new());
            store.monitor.alerts_loaded.set(false);
            store.monitor.alerts_loading.set(false);
            store
                .monitor
                .alerts_error
                .set(Some("Initial alerts request failed".to_string()));
            monitor_pane_view(store)
        }

        let mut err_cfg = EngineConfig::new(windowed_root::<BeaconAlertsErrorNoEmptyFixture>());
        err_cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut err_app = Headless::start(err_cfg).expect("start BeaconAlertsErrorNoEmptyFixture");
        err_app
            .wait_for("id:beacon-alerts-error")
            .expect("alerts error card visible");
        assert!(
            err_app
                .screen()
                .layout("id:beacon-alerts-empty")
                .expect("query alerts empty banner")
                .is_none(),
            "green beaconAlertsEmpty banner must NOT render when alerts_error is present"
        );
    }

    #[test]
    fn beacon_round3_loading_empty_fleet_and_new_node_explicit_target_stay_stable() {
        // Item #6: empty overview + loading=true must render Loading instead of Populated ("All 0 servers healthy").
        #[component]
        fn BeaconEmptyLoadingFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.overview.update(|ov| {
                if let Some(o) = ov {
                    o.nodes.clear();
                    o.online_count = 0;
                    o.warn_count = 0;
                    o.offline_count = 0;
                }
            });
            store.monitor.loading.set(true);
            store.monitor.section.set(MonitorSection::Fleet);
            monitor_pane_view(store)
        }

        let mut load_cfg = EngineConfig::new(windowed_root::<BeaconEmptyLoadingFixture>());
        load_cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut load_app = Headless::start(load_cfg).expect("start BeaconEmptyLoadingFixture");
        load_app
            .wait_for("id:beacon-monitor-pane")
            .expect("monitor pane mounted");
        assert!(
            load_app
                .screen()
                .layout("id:beacon-fleet-search")
                .expect("query fleet search during empty loading")
                .is_none(),
            "empty overview with loading=true must stay in Loading state and not flash fleet search/summary"
        );

        // Item #5: stale cached overview missing newly-added node must not overwrite active_node_id
        // when detail_loading or matched node_detail is active (desktop + mobile Level-4 header).
        #[component]
        fn BeaconNewNodeExplicitTargetFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            let mut new_node = store
                .monitor
                .overview
                .get_untracked()
                .unwrap()
                .nodes
                .first()
                .unwrap()
                .clone();
            new_node.id = "node-teammate-new".to_string();
            new_node.name = "prod-teammate-99".to_string();
            store.monitor.active_node_id.set(Some(new_node.id.clone()));
            store
                .monitor
                .node_detail
                .set(Some(oarchat_protocol::MonitorNodeDetailResponse {
                    node: new_node,
                    period: "1h".to_string(),
                    series: Vec::new(),
                    partitions: Vec::new(),
                    containers: Vec::new(),
                    processes: Vec::new(),
                    probes: Vec::new(),
                }));
            store.monitor.section.set(MonitorSection::NodeDetail);
            store.monitor.mobile_node_open.set(true);
            monitor_mobile_node_screen(store)
        }

        let mut mob_cfg = EngineConfig::new(windowed_root::<BeaconNewNodeExplicitTargetFixture>());
        mob_cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mob_app =
            Headless::start(mob_cfg).expect("start BeaconNewNodeExplicitTargetFixture");
        mob_app
            .wait_for("prod-teammate-99")
            .expect("mobile Level-4 header must display newly added node name from matched node_detail instead of stale overview fallback");
    }

    #[test]
    fn beacon_audit_ui_resolve_rule_crud_probe_delete_container_pills_and_untruncated_channels() {
        #[component]
        fn BeaconAuditUiFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);

            // Seed 16 non-direct channels to verify neither .take(5) nor .take(12) truncates them
            let mut chs = Vec::new();
            for idx in 1..=16 {
                chs.push(crate::state::ChannelItem::new_basic(
                    Uuid::from_u128(0x9000 + idx as u128),
                    format!("ops-chan-{idx:02}"),
                    "",
                    "public",
                ));
            }
            store.channels.set(chs);

            // Inject an info-severity incident + stopped & oomkilled containers + active probe
            store.monitor.incidents.update(|list| {
                list.push(oarchat_protocol::MonitorIncidentDto {
                    id: "inc-info-ssl".into(),
                    workspace_id: ws,
                    node_id: "node-prod-db-tokyo-01".into(),
                    node_name: "prod-db-tokyo-01".into(),
                    region: "Tokyo".into(),
                    rule_id: Some("mrule-ssl".into()),
                    severity: "info".into(),
                    status: "acked".into(),
                    title: "SSL certificate expiring in 12d".into(),
                    detail: "api.acme.dev: 12d left".into(),
                    channel_id: None,
                    channel_name: None,
                    acked_by: None,
                    acked_by_name: Some("Alice".into()),
                    acked_at: None,
                    muted_until: None,
                    triggered_at: chrono::Utc::now(),
                    resolved_at: None,
                });
            });
            store.monitor.node_detail.update(|det| {
                if let Some(d) = det {
                    d.containers = vec![
                        oarchat_protocol::MonitorContainerDto {
                            container_id: "c1".into(),
                            name: "db-migrate-oneshot".into(),
                            image: "migrate:v1".into(),
                            status: "stopped".into(),
                            cpu_pct: 0.0,
                            mem_used_mb: 0.0,
                            mem_limit_mb: 512.0,
                            net_in_mbps: 0.0,
                            net_out_mbps: 0.0,
                            uptime_text: "Exited (0) 2h ago".into(),
                            restart_count: 0,
                        },
                        oarchat_protocol::MonitorContainerDto {
                            container_id: "c2".into(),
                            name: "worker-crash".into(),
                            image: "worker:v1".into(),
                            status: "oomkilled".into(),
                            cpu_pct: 0.0,
                            mem_used_mb: 1024.0,
                            mem_limit_mb: 1024.0,
                            net_in_mbps: 4.2,
                            net_out_mbps: 1.8,
                            uptime_text: "Exited (137)".into(),
                            restart_count: 3,
                        },
                    ];
                    d.probes = vec![oarchat_protocol::MonitorProbeDto {
                        id: "probe-del-1".into(),
                        name: "Primary HTTPS".into(),
                        target: "https://api.acme.dev/healthz".into(),
                        probe_kind: "https".into(),
                        latency_ms: Some(18.5),
                        uptime_pct: 100.0,
                        ssl_days_left: Some(45),
                        status: "ok".into(),
                        bars: vec![1, 1, 1],
                    }];
                }
            });

            monitor_pane_view(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconAuditUiFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start BeaconAuditUiFixture");

        // 1. 30d period button & General group filter exist on desktop
        app.wait_for("id:beacon-period-30d")
            .expect("30d period button rendered");
        app.wait_for("id:beacon-f-gen")
            .expect("General group filter chip rendered");

        // 2. AddNode modal renders 16th channel (no .take(5) truncation) and General group chip
        app.press("id:beacon-add-node-btn")
            .expect("open AddNode modal");
        let ch16_id = Uuid::from_u128(0x9010);
        app.wait_for(&format!("id:beacon-add-ch-{ch16_id}"))
            .expect("16th channel rendered in AddNode picker without .take(5) truncation");
        app.wait_for("id:beacon-grp-other")
            .expect("General (other) group chip rendered in AddNode modal");
        app.press("id:beacon-add-close")
            .expect("close AddNode modal");

        // 3. Alerts tab: Info severity label, Resolve button, and Add/Edit/Delete rule controls
        app.press("id:beacon-tab-alerts").expect("open Alerts tab");
        app.wait_for("Info")
            .expect("info severity rendered as Info");
        let alerts_texts = app.screen().texts().join(" ");
        assert!(
            alerts_texts.contains("Acked by Alice"),
            "incident acked_by_name must be rendered: {alerts_texts}"
        );
        assert!(
            alerts_texts.contains("Threshold 85%"),
            "rule threshold unit (%) must be rendered: {alerts_texts}"
        );
        app.press("id:beacon-inc-resolve-inc-info-ssl")
            .expect("resolve incident manually");
        let texts_after_resolve = app.screen().texts().join(" ");
        assert!(
            !texts_after_resolve.contains("SSL certificate expiring in 12d"),
            "resolved incident must be removed from active list: {texts_after_resolve}"
        );

        app.press("id:beacon-add-rule-btn")
            .expect("open AddRule modal");
        app.wait_for("id:beacon-edit-rule-dialog")
            .expect("rule modal rendered");
        app.wait_for("id:beacon-rule-kind-probe_down")
            .expect("probe_down metric chip available");
        app.wait_for(&format!("id:beacon-rule-ch-{ch16_id}"))
            .expect("16th channel available in rule channel picker");
        app.press("id:beacon-rule-cancel")
            .expect("close AddRule modal");

        // 4. Node detail: Docker container semantic pills ("Stopped" & "OOM Killed") + Probe delete + Edit node
        app.press("id:beacon-tab-node").expect("open NodeDetail");
        app.wait_for("id:beacon-detail-edit")
            .expect("Edit Server button rendered");
        app.press("id:beacon-sub-docker").expect("open Docker tab");
        app.wait_for("Stopped")
            .expect("cleanly exited container shows neutral Stopped pill");
        app.wait_for("OOM Killed")
            .expect("OOM container shows OOM Killed pill");
        let docker_texts = app.screen().texts().join(" ");
        assert!(
            docker_texts.contains("3 restarts") && docker_texts.contains("1024/1024\u{00A0}MB"),
            "container restart count and mem limit must be rendered: {docker_texts}"
        );

        app.press("id:beacon-sub-probes").expect("open Probes tab");
        app.press("id:beacon-del-probe-probe-del-1")
            .expect("click delete probe");
        app.wait_for("id:beacon-delete-probe-confirm")
            .expect("delete probe confirmation dialog rendered");
        app.press("id:beacon-delete-probe-confirm-confirm")
            .expect("confirm delete probe");
        app.wait_for("No uptime probes configured for this host yet")
            .expect("probe deleted cleanly");

        // 5. AddProbe reactive placeholder switches between HTTPS URL and TCP host:port
        app.press("id:beacon-add-probe-btn")
            .expect("open AddProbe modal");
        app.wait_for("text:https://api.example.com/healthz")
            .expect("HTTPS placeholder rendered initially");
        app.press("id:beacon-probe-tcp")
            .expect("switch probe kind to TCP");
        app.wait_for("text:db.example.com:5432")
            .expect("TCP placeholder updated reactively without unmounting input");
        assert!(
            app.screen()
                .layout("text:https://api.example.com/healthz")
                .expect("query old HTTPS placeholder")
                .is_none(),
            "old HTTPS placeholder must be replaced when TCP is selected"
        );
    }

    #[test]
    fn beacon_poller_seq_generation_and_inactive_guest_card_scrub_isolation() {
        #[component]
        fn BeaconPollerAndScrubIsolationFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            let active_ws = store.active_workspace_id.get_untracked();
            let inactive_guest_ws = Uuid::new_v4();

            // 1. Verify poller_seq deduplicates within same generation and invalidates across
            //    reset() (workspace switch) and clear_for_guest_downgrade() (idempotent convergence).
            store.live_mode.set(true);
            store.rail_view.set(RailView::Apps);
            store.active_workspace_app.set(Some(WorkspaceAppId::Beacon));
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), None);

            monitor_api::ensure_monitor_poller(store);
            let seq1 = store.monitor.poller_seq.get_untracked();
            assert_eq!(seq1, 1);
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), Some(1));

            // Second call in same workspace must deduplicate without bumping poller_seq
            monitor_api::ensure_monitor_poller(store);
            assert_eq!(store.monitor.poller_seq.get_untracked(), 1);
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), Some(1));

            // Workspace switch (reset) bumps poller_seq and clears poller_active_seq so old timer exits
            store.monitor.reset();
            assert_eq!(store.monitor.poller_seq.get_untracked(), 2);
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), None);

            monitor_api::ensure_monitor_poller(store);
            assert_eq!(store.monitor.poller_seq.get_untracked(), 3);
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), Some(3));

            // Guest downgrade bumps poller_seq once and converges idempotently on repeat calls
            store.monitor.clear_for_guest_downgrade();
            let seq_after_guest = store.monitor.poller_seq.get_untracked();
            assert_eq!(seq_after_guest, 4);
            assert_eq!(store.monitor.poller_active_seq.get_untracked(), None);
            store.monitor.clear_for_guest_downgrade();
            assert_eq!(
                store.monitor.poller_seq.get_untracked(),
                seq_after_guest,
                "clear_for_guest_downgrade must converge idempotently without bumping poller_seq again"
            );
            store.live_mode.set(false);

            // 2. Verify scrubbing an INACTIVE guest workspace never redacts active workspace's
            //    in-memory monitor_cards / analytics_cards, while scrubbing ACTIVE workspace does.
            let msg_key = Uuid::new_v4();
            store.monitor_cards.update(|m| {
                m.insert(
                    msg_key,
                    MonitorCardDto {
                        redacted: false,
                        node_id: Some("node-active-1".into()),
                        node_name: Some("prod-active-01".into()),
                        region: Some("Tokyo".into()),
                        card_kind: "snapshot".into(),
                        severity: "ok".into(),
                        title: "Active Workspace Card".into(),
                        badge: Some("ONLINE".into()),
                        summary: "CPU 24%".into(),
                        cpu_pct: Some(24.0),
                        ram_pct: Some(40.0),
                        disk_pct: Some(50.0),
                        net_in_mbps: Some(10.0),
                        incident_id: None,
                        target_tab: Some("node".into()),
                        generated_at: None,
                    },
                );
            });

            store.scrub_restricted_cards_for_guest_downgrade(inactive_guest_ws);
            let card_after_inactive = store
                .monitor_cards
                .with_untracked(|m| m.get(&msg_key).cloned())
                .expect("card still present");
            assert!(
                !card_after_inactive.redacted
                    && card_after_inactive.node_name.as_deref() == Some("prod-active-01"),
                "scrubbing an inactive guest workspace must NOT clobber active workspace monitor_cards"
            );

            store.scrub_restricted_cards_for_guest_downgrade(active_ws);
            let card_after_active = store
                .monitor_cards
                .with_untracked(|m| m.get(&msg_key).cloned())
                .expect("redacted card entry");
            assert!(
                card_after_active.redacted && card_after_active.node_name.is_none(),
                "scrubbing the active workspace on guest downgrade must redact in-memory monitor_cards"
            );

            view().child(text("poller-and-scrub-isolation-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconPollerAndScrubIsolationFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start BeaconPollerAndScrubIsolationFixture");
        app.wait_for("poller-and-scrub-isolation-ok")
            .expect("poller generation and inactive guest scrub isolation verified");
    }
}
