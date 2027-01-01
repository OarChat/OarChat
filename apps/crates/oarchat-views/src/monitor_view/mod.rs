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

use crate::apps_view::{apps_header_pin_button, build_apps_switcher};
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
use chrono::{DateTime, Utc};
use nsh_core::element::{ClipboardWrite, input};
use nsh_core::prelude::*;
use oarchat_protocol::{
    MonitorCardDto, MonitorContainerDto, MonitorNodeDetailResponse, MonitorNodeSummaryDto,
};
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_button, oarchat_filter_chip, oarchat_switch, oarchat_tooltip,
    tide_icon, ui_card, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn is_actively_muted(muted_until: Option<DateTime<Utc>>) -> bool {
    muted_until.is_some_and(|m| m > Utc::now())
}

fn format_relative_ago(store: ClientStore, ts: DateTime<Utc>) -> String {
    let secs = (Utc::now() - ts).num_seconds().max(0);
    if secs < 60 {
        store.tr("beaconAgoJustNow")
    } else if secs < 3600 {
        store.tr_args("beaconAgoMins", &[("n", &(secs / 60).to_string())])
    } else if secs < 86_400 {
        store.tr_args("beaconAgoHours", &[("n", &(secs / 3600).to_string())])
    } else {
        store.tr_args("beaconAgoDays", &[("n", &(secs / 86_400).to_string())])
    }
}

fn format_node_hw_meta(n: &MonitorNodeSummaryDto) -> String {
    let mut parts = Vec::new();
    if !n.region.trim().is_empty() {
        parts.push(n.region.trim().to_string());
    }
    if n.vcpu_count > 0 && n.ram_total_gb > 0.0 {
        parts.push(format!(
            "{} vCPU / {:.0}\u{00A0}GB",
            n.vcpu_count, n.ram_total_gb
        ));
    } else if n.vcpu_count > 0 {
        parts.push(format!("{} vCPU", n.vcpu_count));
    } else if n.ram_total_gb > 0.0 {
        parts.push(format!("{:.0}\u{00A0}GB", n.ram_total_gb));
    }
    if parts.is_empty() && !n.ip_addr.trim().is_empty() {
        parts.push(n.ip_addr.trim().to_string());
    }
    parts.join(" · ")
}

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
    full_width: bool,
) -> View {
    let mon = store.monitor;
    let cur_period = mon.period.get();
    let label_sz = T::scaled(T::CAPTION, vp.text_scale);
    let label_lh = T::scaled_line_height(T::CAPTION_LINE_HEIGHT_PX, vp.text_scale);
    let seg_h = if vp.is_touch {
        44.0
    } else if full_width {
        28.0
    } else {
        26.0
    };
    let mut p_row = ui_row(2.0)
        .test_id(id_prefix)
        .p(px(2.5))
        .rounded(px(9.0))
        .bg(P::well())
        .border_1()
        .border_color(P::line());
    if full_width {
        p_row = p_row.w_full();
    }
    for p in ["1h", "6h", "24h", "7d", "30d"] {
        let active = cur_period == p;
        let mut btn = ui_pressable(&format!("{id_prefix}-{p}"), move || {
            mon.chart_hover_idx.set(None);
            mon.auto_period_hint.set(false);
            mon.period.set(p.to_string());
            if let Some(nid) = mon.active_node_id.get_untracked() {
                monitor_api::fetch_node_detail(store, nid);
            }
        })
        .min_h(px(seg_h))
        .px(px(if full_width { 4.0 } else { 10.0 }))
        .py(px(4.0))
        .rounded(px(6.5))
        .items_center()
        .justify_center()
        .bg(if active {
            P::surface()
        } else {
            P::transparent()
        })
        .hover(move |s| s.bg(if active { P::surface() } else { P::subtle() }));
        if full_width {
            btn = btn.flex_1().min_w(px(0.0));
        }
        if active {
            btn = btn.shadow_2xs();
        }
        p_row = p_row.child(
            btn.child(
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
                .line_height(px(label_lh))
                .tabular_nums(),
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
        let empty_fleet_primary_in_body =
            stage == FleetDataStage::Empty && mon.section.get() == MonitorSection::Fleet;

        let header = render_header(store, vp, is_compact, is_admin, empty_fleet_primary_in_body);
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

        let base_pad = if is_compact { 14.0 } else { 24.0 };
        let mut sc_inner = ui_col(16.0)
            .w_full()
            .pt(px(if is_compact { 12.0 } else { 20.0 }))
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
            .min_w(px(0.0))
            .min_h(px(0.0))
            .flex_col()
            .bg(if vf.is_compact_shell {
                P::canvas()
            } else {
                P::surface()
            })
            .child(header)
            .child(tab_bar)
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

    view()
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(root)
        .child(modal_layer)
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
        let (node_id, node_name, node_status) = if prefer_explicit_active {
            let nid = explicit_active_id.clone().unwrap_or_default();
            let fallback_node = matched_detail_node.or_else(|| {
                mon.overview.with(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == nid))
                        .cloned()
                })
            });
            let name = fallback_node
                .as_ref()
                .map(|n| n.name.clone())
                .unwrap_or_else(|| store.tr("beaconTabNode"));
            let st = fallback_node
                .map(|n| n.status)
                .unwrap_or_else(|| "online".to_string());
            (nid, name, st)
        } else {
            let node_opt = mon.active_node();
            let nid = node_opt.as_ref().map(|n| n.id.clone()).unwrap_or_default();
            let name = node_opt
                .as_ref()
                .map(|n| n.name.clone())
                .unwrap_or_else(|| store.tr("beaconTabNode"));
            let st = node_opt
                .map(|n| n.status)
                .unwrap_or_else(|| "online".to_string());
            (nid, name, st)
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
            if !nid_sheet.is_empty() {
                mon.modal.set(MonitorModal::MobileNodeSheet {
                    node_id: nid_sheet.clone(),
                });
            }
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
                ui_row(6.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(status_dot(&node_status))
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
                    ),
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
                    .map(|d| is_actively_muted(d.node.muted_until))
            })
            .or_else(|| {
                mon.overview.with(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == node_id))
                        .map(|n| is_actively_muted(n.muted_until))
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
        let share_var = if mon.modal.get() != MonitorModal::None || store.overlay.get().is_some() {
            V::Secondary
        } else {
            V::Primary
        };
        thumb_bar = thumb_bar.child(
            oarchat_button(
                "beacon-mobile-thumb-share",
                store.tr("beaconShareToChannel"),
                share_var,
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
    empty_fleet_primary_in_body: bool,
) -> View {
    let mon = store.monitor;
    let vf = store.viewport_flags_memo.get();
    let in_apps_shell = store.rail_view.get() == RailView::Apps;
    let min_h = vp.control_height();

    let mut left_row = ui_row(8.0).items_center().flex_1().min_w(px(0.0));
    let mut switcher_menu_host: Option<View> = None;
    let show_desktop_app_switcher = !vf.is_compact_shell && in_apps_shell;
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
    } else if show_desktop_app_switcher {
        let (switcher_btn, menu_host) =
            build_apps_switcher(store, WorkspaceAppId::Beacon, false, vp);
        let pin_btn = apps_header_pin_button(store, WorkspaceAppId::Beacon, false, vp);
        switcher_menu_host = Some(menu_host);
        left_row = left_row.child(switcher_btn).child(pin_btn);
        if mon.section.get() == MonitorSection::NodeDetail {
            left_row = left_row.child(ui_txt("/", T::SUBHEAD, FontWeight::NORMAL, P::ink4()));
        }
    }

    if !vf.is_compact_shell && mon.section.get() == MonitorSection::NodeDetail {
        let explicit_id = mon.active_node_id.get();
        let cur = explicit_id
            .as_deref()
            .and_then(|eid| {
                mon.node_detail.with(|det| {
                    det.as_ref()
                        .filter(|d| d.node.id == eid)
                        .map(|d| d.node.clone())
                })
            })
            .or_else(|| mon.active_node());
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
        if !show_desktop_app_switcher {
            left_row = left_row
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(30.0))
                        .h(px(30.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Server, 15.0, P::accent())),
                )
                .child(
                    ui_txt(
                        store.tr("beaconTitle"),
                        T::TITLE,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .letter_spacing(px(T::TRACKING_TITLE_PX))
                    .truncate(),
                );
        }
        if !is_compact {
            let status_summary_pill = dynamic(move || {
                mon.overview.with(|ov| {
                    let Some(o) = ov else {
                        return view().into_element();
                    };
                    if o.total_count == 0 {
                        return view().into_element();
                    }
                    let (fg, bg) = if o.online_count == 0 && o.offline_count > 0 {
                        (P::red_text(), P::red_soft())
                    } else if o.offline_count > 0 || o.warn_count > 0 {
                        (P::amber_text(), P::amber_soft())
                    } else if o.online_count == 0 {
                        (P::ink2(), P::well())
                    } else {
                        (P::green_text(), P::green_soft())
                    };
                    semantic_pill(format!("{} / {}", o.online_count, o.total_count), fg, bg)
                        .into_element()
                })
            });
            left_row = left_row.child(status_summary_pill);
        }
    }

    let is_desktop_detail = !vf.is_compact_shell && mon.section.get() == MonitorSection::NodeDetail;
    let is_desktop_alerts = !vf.is_compact_shell && mon.section.get() == MonitorSection::Alerts;
    let mut right_row = ui_row(8.0).items_center().flex_shrink_0();

    right_row = right_row.child(
        ui_pressable("beacon-refresh-btn", move || {
            monitor_api::refresh_monitor_manual(store);
        })
        .min_w(px(min_h))
        .min_h(px(min_h))
        .rounded(px(if vf.is_compact_shell { R::MD } else { R::SM }))
        .border_1()
        .border_color(if vf.is_compact_shell {
            P::transparent()
        } else {
            P::line_strong()
        })
        .items_center()
        .justify_center()
        .hover(|s| s.bg(P::subtle()))
        .tooltip(oarchat_tooltip(store.t("beaconRefresh")))
        .child(tide_icon(
            I::RefreshCw,
            if vf.is_compact_shell { 17.0 } else { 14.0 },
            P::ink2(),
        )),
    );

    if is_desktop_detail {
        let cur_node = mon.active_node().or_else(|| {
            mon.node_detail
                .with(|det| det.as_ref().map(|d| d.node.clone()))
        });
        if let Some(node) = cur_node {
            let is_node_muted = is_actively_muted(node.muted_until);
            let nid_m = node.id.clone();
            let nname_m = node.name.clone();
            let node_edit = node.clone();
            let nid_s = node.id.clone();
            if is_admin {
                right_row = right_row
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
                    ))
                    .child(oarchat_button(
                        "beacon-detail-edit",
                        store.tr("beaconEditNode"),
                        V::Secondary,
                        vp,
                        move || mon.open_edit_node_modal(&node_edit),
                    ));
            }
            let detail_share_var =
                if mon.modal.get() != MonitorModal::None || store.overlay.get().is_some() {
                    V::Secondary
                } else {
                    V::Primary
                };
            right_row = right_row.child(oarchat_button(
                "beacon-detail-share",
                store.tr("beaconShareToChannel"),
                detail_share_var,
                vp,
                move || open_share_modal(store, Some(nid_s.clone())),
            ));
        }
        right_row = right_row.child(
            ui_pressable("beacon-more-btn", move || {
                mon.host_menu_open.set(false);
                mon.more_menu_open.update(|v| *v = !*v);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line_strong())
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::subtle()))
            .tooltip(oarchat_tooltip(store.t("beaconMoreActions")))
            .child(tide_icon(I::MoreHoriz, 15.0, P::ink2())),
        );
    } else {
        right_row = right_row.child(
            ui_pressable("beacon-more-btn", move || {
                mon.host_menu_open.set(false);
                mon.more_menu_open.update(|v| *v = !*v);
            })
            .min_w(px(min_h))
            .min_h(px(min_h))
            .rounded(px(if vf.is_compact_shell { R::MD } else { R::SM }))
            .border_1()
            .border_color(if vf.is_compact_shell {
                P::transparent()
            } else {
                P::line_strong()
            })
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::subtle()))
            .tooltip(oarchat_tooltip(store.t("beaconMoreActions")))
            .child(tide_icon(
                I::MoreHoriz,
                if vf.is_compact_shell { 18.0 } else { 15.0 },
                P::ink2(),
            )),
        );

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
            } else if is_desktop_alerts {
                let rule_var =
                    if mon.modal.get() != MonitorModal::None || store.overlay.get().is_some() {
                        V::Secondary
                    } else {
                        V::Primary
                    };
                right_row = right_row.child(oarchat_button(
                    "beacon-add-rule-btn",
                    store.tr("beaconAddRule"),
                    rule_var,
                    vp,
                    move || mon.open_add_rule_modal(),
                ));
            } else {
                // Reserve `V::Primary` for at most one CTA per viewport: when the 0-node empty state
                // renders `beacon-empty-add-btn` as `V::Primary`, or when a modal/overlay is open,
                // step the header button down to Secondary.
                let add_var = if empty_fleet_primary_in_body
                    || mon.modal.get() != MonitorModal::None
                    || store.overlay.get().is_some()
                {
                    V::Secondary
                } else {
                    V::Primary
                };
                right_row = right_row.child(oarchat_button(
                    "beacon-add-node-btn",
                    store.tr("beaconAddNode"),
                    add_var,
                    vp,
                    move || open_add_node_modal(store),
                ));
            }
        }
    }

    let mut hdr = ui_row(10.0)
        .w_full()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .pt(px(if vf.is_compact_shell {
            vp.chrome.safe_top + 6.0
        } else {
            12.0
        }))
        .pb(px(if vf.is_compact_shell { 8.0 } else { 12.0 }))
        .pl(px(if vf.is_compact_shell {
            8.0 + vp.chrome.safe_left
        } else {
            24.0
        }))
        .pr(px(if vf.is_compact_shell {
            8.0 + vp.chrome.safe_right
        } else {
            24.0
        }))
        .items_center()
        .justify_between()
        .child(left_row)
        .child(right_row);
    if !vf.is_compact_shell {
        hdr = hdr.flex_wrap();
    }
    if let Some(menu_host) = switcher_menu_host {
        view()
            .relative()
            .w_full()
            .flex_shrink_0()
            .child(hdr)
            .child(menu_host)
    } else {
        hdr
    }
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
                                .overflow_hidden()
                                .child(status_dot(&n.status))
                                .child(
                                    ui_txt(
                                        n.name.clone(),
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    )
                                    .flex_1()
                                    .min_w(px(0.0))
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
                .oarchat_vertical_scroll(false)
                .child(col);
            let host_card = view()
                .test_id("beacon-host-popover")
                .absolute()
                .top(px(50.0))
                .left(px(116.0))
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
                        mon.modal.set(MonitorModal::ConfirmRotateToken {
                            node_id: nid_rot.clone(),
                            node_name: nname_rot.clone(),
                        });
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

        let more_scroll = scroll()
            .w_full()
            .max_h(px(320.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .child(menu);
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
            .child(more_scroll);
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

    // Mobile Level-3: Prominent 2-segment primary control (`Fleet | Alerts`) so Alerts is
    // ALWAYS 1 tap away and never buried off-screen in a horizontal chip strip.
    if vf.is_compact_shell {
        let on_alerts = active_sec == MonitorSection::Alerts;
        let seg_btn = |id: &str,
                       label: String,
                       count: u32,
                       alert_tone: bool,
                       active: bool,
                       cb: Box<dyn Fn()>| {
            ui_pressable(id, cb)
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(36.0))
                .px(px(10.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .bg(if active {
                    P::surface()
                } else {
                    P::transparent()
                })
                .child(ui_txt(
                    label,
                    T::SUBHEAD,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::ink() } else { P::ink2() },
                ))
                .child(
                    view()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(R::FULL))
                        .bg(if alert_tone { P::red_soft() } else { P::well() })
                        .child(
                            ui_txt(
                                count.to_string(),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                if alert_tone { P::red_text() } else { P::ink2() },
                            )
                            .tabular_nums(),
                        ),
                )
        };
        let seg = ui_row(3.0)
            .w_full()
            .p(px(3.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(seg_btn(
                "beacon-mob-tab-fleet",
                store.tr("beaconMobTabFleet"),
                total,
                false,
                !on_alerts,
                Box::new(move || mon.section.set(MonitorSection::Fleet)),
            ))
            .child(seg_btn(
                "beacon-mob-pill-alerts",
                store.tr("beaconMobTabAlerts"),
                inc_cnt,
                inc_cnt > 0,
                on_alerts,
                Box::new(move || {
                    mon.alert_node_filter.set(None);
                    mon.section.set(MonitorSection::Alerts);
                    monitor_api::fetch_alerts(store);
                }),
            ));
        return view()
            .w_full()
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .px(px(14.0))
            .py(px(8.0))
            .child(seg);
    }

    let tab_min_h = if vp.is_touch { 44.0 } else { 38.0 };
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
                    T::SUBHEAD,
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
                        .bg(if alert { P::red_soft() } else { P::subtle() })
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
                match sec {
                    MonitorSection::NodeDetail => {
                        let target = mon
                            .active_node_id
                            .get_untracked()
                            .or_else(|| mon.active_node().map(|n| n.id));
                        if let Some(nid) = target {
                            monitor_api::open_node_detail(store, nid, false);
                        } else {
                            mon.section.set(MonitorSection::NodeDetail);
                        }
                    }
                    MonitorSection::Alerts => {
                        mon.alert_node_filter.set(None);
                        mon.section.set(MonitorSection::Alerts);
                        monitor_api::fetch_alerts(store);
                    }
                    MonitorSection::Fleet => {
                        mon.section.set(MonitorSection::Fleet);
                    }
                }
            })
            .min_h(px(tab_min_h))
            .px(px(10.0))
            .items_center()
            .justify_center()
            .border_b_1()
            .border_color(if active {
                P::accent()
            } else {
                P::transparent()
            })
            .child(row)
        };

    let tabs_strip = ui_row(4.0)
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
    let tabs_scroll = scroll()
        .flex_1()
        .min_w(px(0.0))
        .horizontal()
        .bounces(false)
        .oarchat_horizontal_scroll()
        .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
        .child(tabs_strip);
    let mut row = ui_row(8.0)
        .w_full()
        .px(px(if is_compact { 14.0 } else { 24.0 }))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .child(tabs_scroll);
    if !is_compact {
        let sync_label = mon.overview.with(|ov| {
            ov.as_ref().map(|o| {
                let secs = (Utc::now() - o.synced_at).num_seconds().max(0);
                if secs < 60 {
                    store.tr("beaconSyncedJustNow")
                } else {
                    let ago = format_relative_ago(store, o.synced_at);
                    store.tr_args("beaconSyncedAgo", &[("ago", &ago)])
                }
            })
        });
        if let Some(lbl) = sync_label {
            row = row.child(ui_txt(lbl, T::MICRO, FontWeight::NORMAL, P::ink3()).flex_shrink_0());
        }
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
        let empty_var =
            if store.monitor.modal.get() != MonitorModal::None || store.overlay.get().is_some() {
                V::Secondary
            } else {
                V::Primary
            };
        col = col.child(oarchat_button(
            "beacon-empty-add-btn",
            store.tr("beaconAddNode"),
            empty_var,
            vp,
            move || open_add_node_modal(store),
        ));
    }
    col
}

fn render_fleet_section(store: ClientStore, vp: ViewportProfile, is_compact: bool) -> View {
    let mon = store.monitor;
    let vf_init = store.viewport_flags_memo.get_untracked();

    // 1. Calm Ceramic 4-Core KPI Grid + Secondary Telemetry Strip (reactive inner dynamic so
    // telemetry refreshes never unmount the search input toolbar below).
    let summary_block = dynamic(move || {
        let Some(ov) = mon.overview.get() else {
            return view();
        };
        let inc_cnt = mon.active_incident_count();
        let has_online = ov.online_count > 0;
        let online_ram_total: f64 = ov
            .nodes
            .iter()
            .filter(|n| n.status == "online" || n.status == "warn")
            .map(|n| n.ram_total_gb)
            .sum();

        let kpi_box = |label: String,
                       value: String,
                       sub: String,
                       val_col: AdaptiveColor,
                       badge: Option<View>| {
            let mut top = ui_row(6.0).w_full().items_center().justify_between().child(
                ui_txt(label, T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                    .letter_spacing(px(T::TRACKING_EYEBROW_PX))
                    .truncate(),
            );
            if let Some(b) = badge {
                top = top.child(b);
            }
            ui_col(4.0)
                .flex_1()
                .min_w(px(0.0))
                .p(px(if is_compact { 12.0 } else { 14.0 }))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(top)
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

        let (online_val_col, online_dot_st, online_sub) = if !has_online && ov.offline_count > 0 {
            (
                P::red_text(),
                "offline",
                store.tr_args(
                    "beaconKpiOnlineOffline",
                    &[("count", &ov.offline_count.to_string())],
                ),
            )
        } else if ov.offline_count > 0 && ov.warn_count > 0 {
            (
                P::amber_text(),
                "warn",
                store.tr_args(
                    "beaconKpiOnlineOfflineDetail",
                    &[
                        ("offline", &ov.offline_count.to_string()),
                        ("warn", &ov.warn_count.to_string()),
                    ],
                ),
            )
        } else if ov.offline_count > 0 {
            (
                P::amber_text(),
                "warn",
                store.tr_args(
                    "beaconKpiOnlineOffline",
                    &[("count", &ov.offline_count.to_string())],
                ),
            )
        } else if ov.warn_count > 0 {
            (
                P::amber_text(),
                "warn",
                store.tr_args(
                    "beaconKpiOnlineWarn",
                    &[("count", &ov.warn_count.to_string())],
                ),
            )
        } else if !has_online {
            (P::ink2(), "pending", store.tr("beaconKpiOnlinePending"))
        } else {
            (P::green_text(), "online", store.tr("beaconKpiOnlineAllOk"))
        };

        // Peak CPU strictly considers online/warn nodes so offline 0% nodes never appear as "peak".
        let peak_node = ov
            .nodes
            .iter()
            .filter(|n| n.status == "online" || n.status == "warn")
            .max_by(|a, b| {
                a.cpu_pct
                    .partial_cmp(&b.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        let (cpu_val, cpu_val_col, cpu_sub) = if has_online {
            let sub = peak_node
                .map(|n| {
                    store.tr_args(
                        "beaconKpiPeakNode",
                        &[("name", &n.name), ("pct", &format!("{:.0}", n.cpu_pct))],
                    )
                })
                .unwrap_or_default();
            (format!("{:.1}%", ov.avg_cpu_pct), P::ink(), sub)
        } else {
            (
                "—".to_string(),
                P::ink3(),
                store.tr("beaconKpiNoOnlineTelemetry"),
            )
        };

        let (ram_val, ram_val_col, ram_sub) = if has_online {
            (
                format!("{:.1}%", ov.avg_ram_pct),
                P::ink(),
                store.tr_args(
                    "beaconKpiRamOnlineQuota",
                    &[
                        ("used", &format!("{:.1}", ov.used_ram_gb)),
                        ("total", &format!("{:.0}", online_ram_total)),
                    ],
                ),
            )
        } else {
            (
                "—".to_string(),
                P::ink3(),
                store.tr_args(
                    "beaconKpiRamAllOffline",
                    &[("total", &format!("{:.0}", ov.total_ram_gb))],
                ),
            )
        };

        let kpi_online = kpi_box(
            store.tr("beaconKpiOnline"),
            format!("{} / {}", ov.online_count, ov.total_count),
            online_sub,
            online_val_col,
            Some(status_dot(online_dot_st)),
        );
        let kpi_cpu = kpi_box(
            store.tr("beaconKpiAvgCpu"),
            cpu_val,
            cpu_sub,
            cpu_val_col,
            None,
        );
        let kpi_ram = kpi_box(
            store.tr("beaconKpiAvgRam"),
            ram_val,
            ram_sub,
            ram_val_col,
            None,
        );
        let kpi_alerts = ui_pressable("beacon-kpi-alerts", move || {
            mon.alert_node_filter.set(None);
            mon.alerts_sub_tab.set("all".to_string());
            mon.section.set(MonitorSection::Alerts);
            monitor_api::fetch_alerts(store);
        })
        .flex_1()
        .min_w(px(0.0))
        .hover(|s| s.opacity(0.92))
        .child(kpi_box(
            store.tr("beaconKpiActiveAlerts"),
            inc_cnt.to_string(),
            if inc_cnt > 0 {
                store.tr("beaconKpiAlertsAction")
            } else {
                store.tr("beaconKpiAlertsZero")
            },
            if inc_cnt > 0 {
                P::red_text()
            } else {
                P::green_text()
            },
            Some(if inc_cnt > 0 {
                semantic_pill(store.tr("beaconSevCrit"), P::red_text(), P::red_soft())
            } else {
                status_dot("online")
            }),
        ));

        // 2x2 grid on compact / narrow desktop (< 840px) prevents orphan wrapping; 4-up equal
        // stretched row on full desktop.
        let use_two_by_two = is_compact || vp.width < 840.0;
        let kpi_grid = if use_two_by_two {
            ui_col(8.0)
                .w_full()
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_stretch()
                        .gap(px(8.0))
                        .child(kpi_online)
                        .child(kpi_alerts),
                )
                .child(
                    view()
                        .w_full()
                        .flex_row()
                        .items_stretch()
                        .gap(px(8.0))
                        .child(kpi_cpu)
                        .child(kpi_ram),
                )
        } else {
            view()
                .w_full()
                .flex_row()
                .items_stretch()
                .gap(px(12.0))
                .child(kpi_online)
                .child(kpi_cpu)
                .child(kpi_ram)
                .child(kpi_alerts)
        };

        // 2. Compact Secondary Telemetry Strip (Desktop)
        let mut col = ui_col(12.0).w_full().child(kpi_grid);
        if !is_compact {
            let down_txt = if has_online {
                format!("{:.0}\u{00A0}Mbps", ov.total_net_in_mbps)
            } else {
                "—".to_string()
            };
            let up_txt = if has_online {
                format!("{:.0}\u{00A0}Mbps", ov.total_net_out_mbps)
            } else {
                "—".to_string()
            };
            let ctr_txt = if has_online {
                ov.total_containers.to_string()
            } else {
                "—".to_string()
            };
            let disk_txt = if has_online {
                format!("{:.0}%", ov.max_disk_pct)
            } else if ov.max_disk_pct > 0.0 {
                format!(
                    "{:.0}% ({})",
                    ov.max_disk_pct,
                    store.tr("beaconStripMaxDiskStale")
                )
            } else {
                "—".to_string()
            };
            let lat_txt = ov
                .avg_latency_ms
                .map(|v| format!("{v:.1}\u{00A0}ms"))
                .unwrap_or_else(|| "—".to_string());

            let stat_pair = |k: String, v: String, v_col: AdaptiveColor| {
                ui_row(5.0)
                    .items_center()
                    .child(ui_txt(k, T::CAPTION, FontWeight::NORMAL, P::ink3()))
                    .child(ui_txt(v, T::CAPTION, FontWeight::SEMIBOLD, v_col).tabular_nums())
            };

            let strip = ui_row(16.0)
                .w_full()
                .flex_wrap()
                .px(px(14.0))
                .py(px(9.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(stat_pair(
                    store.tr("beaconStripDown"),
                    down_txt,
                    if has_online { P::ink() } else { P::ink3() },
                ))
                .child(stat_pair(
                    store.tr("beaconStripUp"),
                    up_txt,
                    if has_online { P::ink() } else { P::ink3() },
                ))
                .child(stat_pair(
                    store.tr("beaconStripContainers"),
                    ctr_txt,
                    if has_online { P::ink() } else { P::ink3() },
                ))
                .child(stat_pair(
                    store.tr("beaconStripMaxDisk"),
                    disk_txt,
                    if has_online && ov.max_disk_pct >= 85.0 {
                        P::red_text()
                    } else if has_online {
                        P::ink()
                    } else {
                        P::ink3()
                    },
                ))
                .child(stat_pair(
                    store.tr("beaconStripLatency"),
                    lat_txt,
                    if ov.avg_latency_ms.is_some() {
                        P::ink()
                    } else {
                        P::ink3()
                    },
                ));
            col = col.child(strip);
        }
        col
    });

    let mut root_col = ui_col(16.0).w_full().child(summary_block);

    // 3. Filter, Search, Sort & View Mode Toolbar — statically mounted outside any dynamic
    // closure reading `search_query` so typing (including CJK IME composition) never unmounts
    // the input or drops focus. Rendered across Desktop, Tablet, AND Mobile!
    let search_h = vp.control_height();
    let search_rad = [R::SM, R::MD][vp.is_touch as usize];
    let search_font_sz = T::scaled(
        if vp.is_touch {
            T::BODY_MOBILE
        } else {
            T::SUBHEAD
        },
        vp.text_scale,
    );
    let clear_search_btn = when(
        move || !mon.search_query.with(|q| q.is_empty()),
        move || {
            let clear_sz = if vp.is_touch { 32.0 } else { 20.0 };
            ui_pressable("beacon-fleet-search-clear", move || {
                mon.search_query.set(String::new());
            })
            .flex_shrink_0()
            .w(px(clear_sz))
            .h(px(clear_sz))
            .rounded(px(R::FULL))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::subtle()))
            .tooltip(oarchat_tooltip(store.t("beaconClearSearch")))
            .child(tide_icon(I::Close, 12.0, P::ink3()))
        },
    );
    let mut search_box = ui_row(7.0)
        .h(px(search_h))
        .px(px(10.0))
        .rounded(px(search_rad))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .transition()
        .hover(|s| s.border_color(P::ink4()))
        .focus_within(|s| s.border_color(P::accent()))
        .items_center()
        .child(tide_icon(I::Search, 14.0, P::ink3()))
        .child(
            input()
                .test_id("beacon-fleet-search")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .bg(P::transparent())
                .value(move || mon.search_query.get())
                .placeholder(move || store.tr("beaconSearchPlaceholder"))
                .text_size(px(search_font_sz))
                .text_color(P::ink())
                .on_change(move |next: &str| mon.search_query.set(next.to_string())),
        )
        .child(clear_search_btn);
    if is_compact {
        search_box = search_box.flex_1().min_w(px(0.0));
    } else {
        search_box = search_box.w(px(224.0));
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

    let filter_specs = if vf_init.is_compact_shell {
        [
            (
                "beacon-mob-pill-all",
                "beaconFilterAll",
                MonitorGroupFilter::All,
            ),
            (
                "beacon-mob-pill-abn",
                "beaconFilterAbnormal",
                MonitorGroupFilter::Abnormal,
            ),
            (
                "beacon-mob-pill-prod",
                "beaconFilterProd",
                MonitorGroupFilter::Prod,
            ),
            (
                "beacon-mob-pill-db",
                "beaconFilterDb",
                MonitorGroupFilter::Db,
            ),
            (
                "beacon-mob-pill-edge",
                "beaconFilterEdge",
                MonitorGroupFilter::Edge,
            ),
            (
                "beacon-mob-pill-gen",
                "beaconFilterGeneral",
                MonitorGroupFilter::General,
            ),
        ]
    } else {
        [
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
        ]
    };

    if is_compact {
        let mut chip_strip = ui_row(6.0).items_center();
        for (id, key, group) in filter_specs {
            let sel = signal(mon.group_filter.get_untracked() == group);
            effect(move || {
                let next = mon.group_filter.get() == group;
                if sel.get_untracked() != next {
                    sel.set(next);
                }
            });
            chip_strip =
                chip_strip.child(oarchat_filter_chip(id, store.tr(key), sel, vp, move || {
                    mon.group_filter.set(group)
                }));
        }
        root_col = root_col.child(
            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .child(search_box)
                        .child(sort_btn),
                )
                .child(
                    scroll()
                        .w_full()
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
                        .child(chip_strip),
                ),
        );
    } else {
        let mut filter_row = ui_row(6.0).items_center().flex_wrap().child(search_box);
        for (id, key, group) in filter_specs {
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

        let view_toggle = ui_row(2.0)
            .p(px(2.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_pressable("beacon-view-cards", move || {
                    mon.fleet_view_mode.set(MonitorFleetViewMode::Cards);
                })
                .min_h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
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
                .min_h(px(26.0))
                .px(px(9.0))
                .rounded(px(6.0))
                .items_center()
                .justify_center()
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
                    ui_row(8.0)
                        .items_center()
                        .child(sort_btn)
                        .child(view_toggle),
                ),
        );
    }

    // 4. Filtered & Sorted Responsive Equal-Height Host Cards or High-Density Table
    let host_list = dynamic(move || {
        let Some(ov) = mon.overview.get() else {
            return view();
        };
        let vf = store.viewport_flags_memo.get();
        let cur_vp = store.viewport.get();
        let gf = mon.group_filter.get();
        let sort = mon.sort_order.get();
        let vm = mon.fleet_view_mode.get();
        let q = mon.search_query.get().trim().to_lowercase();
        let incidents = mon.incidents.get();

        let mut nodes: Vec<MonitorNodeSummaryDto> = ov
            .nodes
            .into_iter()
            .filter(|n| {
                let group_ok = match gf {
                    MonitorGroupFilter::All => true,
                    // Exclude freshly created `pending` nodes from Abnormal filter.
                    MonitorGroupFilter::Abnormal => n.status == "offline" || n.status == "warn",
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
                    || n.group_label.to_lowercase().contains(&q)
            })
            .collect();

        let is_live_node = |s: &str| s == "online" || s == "warn";
        nodes.sort_by(|a, b| match sort {
            MonitorSortOrder::Cpu => is_live_node(&b.status)
                .cmp(&is_live_node(&a.status))
                .then_with(|| {
                    b.cpu_pct
                        .partial_cmp(&a.cpu_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.name.cmp(&b.name)),
            MonitorSortOrder::Ram => is_live_node(&b.status)
                .cmp(&is_live_node(&a.status))
                .then_with(|| {
                    b.ram_pct
                        .partial_cmp(&a.ram_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.name.cmp(&b.name)),
            MonitorSortOrder::Disk => is_live_node(&b.status)
                .cmp(&is_live_node(&a.status))
                .then_with(|| {
                    b.disk_pct
                        .partial_cmp(&a.disk_pct)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| a.name.cmp(&b.name)),
            MonitorSortOrder::Status => {
                let rank = |s: &str| match s {
                    "offline" => 0,
                    "warn" => 1,
                    "online" => 2,
                    _ => 3,
                };
                rank(&a.status)
                    .cmp(&rank(&b.status))
                    .then_with(|| {
                        b.cpu_pct
                            .partial_cmp(&a.cpu_pct)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
                    .then_with(|| a.name.cmp(&b.name))
            }
        });

        if nodes.is_empty() {
            return ui_col(10.0)
                .w_full()
                .py(px(48.0))
                .items_center()
                .child(ui_txt(
                    store.tr("beaconNoMatchingNodes"),
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ))
                .child(oarchat_button(
                    "beacon-reset-filters",
                    store.tr("beaconResetFilters"),
                    V::Secondary,
                    cur_vp,
                    move || {
                        mon.search_query.set(String::new());
                        mon.group_filter.set(MonitorGroupFilter::All);
                    },
                ));
        }

        let open_alerts_for = |nid: &str| -> usize {
            incidents
                .iter()
                .filter(|i| i.node_id == nid && i.status == "open")
                .count()
        };

        if is_compact || vm == MonitorFleetViewMode::Cards {
            let sidebar_visible = store.active_workspace_app_has_canvas_sidebar()
                && !store.apps_sidebar_collapsed.get()
                && !vf.sidebar_as_drawer;
            let chrome_w = if vf.is_compact_shell {
                0.0
            } else if sidebar_visible {
                if cur_vp.width < 900.0 { 296.0 } else { 308.0 }
            } else {
                88.0
            };
            let island_w = (cur_vp.width - chrome_w).max(320.0);
            let cols = if is_compact || island_w < 680.0 {
                1usize
            } else if island_w >= 1120.0 && nodes.len() >= 3 {
                3usize
            } else {
                2usize
            };

            let mut grid = ui_col(if is_compact { 10.0 } else { 14.0 }).w_full();
            for chunk in nodes.chunks(cols) {
                let mut row = view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(if is_compact { 10.0 } else { 14.0 }));
                for n in chunk {
                    let alert_cnt = open_alerts_for(&n.id);
                    row = row.child(render_host_card(
                        store,
                        n.clone(),
                        is_compact,
                        vf.is_compact_shell,
                        alert_cnt,
                    ));
                }
                for _ in chunk.len()..cols {
                    row = row.child(view().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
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
    open_alert_count: usize,
) -> View {
    let off = n.status == "offline";
    let pending = n.status == "pending";
    let no_live = off || pending;
    let nid = n.id.clone();

    // Calm ceramic surface (`P::surface()`) with restrained 3px left semantic stripe instead of
    // pink/yellow background flood.
    let stripe_col = match n.status.as_str() {
        "offline" => Some(P::red()),
        "warn" => Some(P::amber()),
        "pending" => Some(P::ink4()),
        _ => None,
    };

    let hw_meta = format_node_hw_meta(&n);
    let head = ui_row(8.0)
        .w_full()
        .items_start()
        .justify_between()
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(
                    ui_row(7.0)
                        .w_full()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .items_center()
                        .child(status_dot(&n.status))
                        .child(
                            ui_txt(n.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                        ),
                )
                .child(if hw_meta.is_empty() {
                    view().into_element()
                } else {
                    ui_txt(hw_meta, T::MICRO, FontWeight::NORMAL, P::ink3())
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                        .into_element()
                }),
        )
        .child({
            let mut pill_row = ui_row(4.0).items_center().flex_shrink_0();
            if is_actively_muted(n.muted_until) {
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

    let bar_line = |lbl: String, pct: f64, hide_val: bool, stale_val: bool| {
        let val_str = if hide_val {
            "—".to_string()
        } else if stale_val {
            format!("{pct:.0}% {}", store.tr("beaconStaleTag"))
        } else {
            format!("{pct:.0}%")
        };
        let muted = hide_val || stale_val;
        ui_row(8.0)
            .w_full()
            .items_center()
            .child(
                ui_txt(lbl, T::MICRO, FontWeight::MEDIUM, P::ink3())
                    .w(px(34.0))
                    .flex_shrink_0(),
            )
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .child(render_progress_bar(if hide_val { 0.0 } else { pct }, muted)),
            )
            .child(
                ui_txt(
                    val_str,
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    metric_value_color(pct, muted),
                )
                .min_w(px(46.0))
                .text_right()
                .tabular_nums()
                .flex_shrink_0(),
            )
    };

    let bars = if is_compact {
        let tri = |lbl: String, pct: f64, hide_val: bool, stale_val: bool| {
            let val_str = if hide_val {
                "—".to_string()
            } else {
                format!("{pct:.0}%")
            };
            let muted = hide_val || stale_val;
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
                                metric_value_color(pct, muted),
                            )
                            .tabular_nums(),
                        ),
                )
                .child(render_progress_bar(if hide_val { 0.0 } else { pct }, muted))
        };
        ui_row(10.0)
            .w_full()
            .child(tri(store.tr("beaconMetricCpu"), n.cpu_pct, no_live, false))
            .child(tri(store.tr("beaconMetricRam"), n.ram_pct, no_live, false))
            .child(tri(store.tr("beaconMetricDisk"), n.disk_pct, pending, off))
    } else {
        ui_col(8.0)
            .w_full()
            .flex_1()
            .child(bar_line(
                store.tr("beaconMetricCpu"),
                n.cpu_pct,
                no_live,
                false,
            ))
            .child(bar_line(
                store.tr("beaconMetricRam"),
                n.ram_pct,
                no_live,
                false,
            ))
            .child(bar_line(
                store.tr("beaconMetricDisk"),
                n.disk_pct,
                pending,
                off,
            ))
    };

    // Actionable footer separated via proximity spacing (NO inner decorative hairline divider).
    let foot_left = if off {
        if let Some(ts) = n.last_seen_at {
            let ago = format_relative_ago(store, ts);
            store.tr_args("beaconLastSeen", &[("ago", &ago)])
        } else {
            store.tr("beaconStatusOffline")
        }
    } else if pending {
        store.tr("beaconPendingWait")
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

    let foot_right = if off {
        if open_alert_count > 0 {
            semantic_pill(
                store.tr_args(
                    "beaconNodeAlertsCount",
                    &[("count", &open_alert_count.to_string())],
                ),
                P::red_text(),
                P::red_soft(),
            )
        } else {
            view()
        }
    } else if pending {
        view()
    } else {
        let trailing_txt = n
            .latency_ms
            .map(|l| format!("{l:.1}\u{00A0}ms"))
            .unwrap_or_else(|| format_uptime(store, n.uptime_secs, false));
        ui_row(6.0)
            .items_center()
            .flex_shrink_0()
            .child(render_sparkline(&n.spark_cpu, &n.status, 56.0, 16.0))
            .child(ui_txt(trailing_txt, T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums())
    };

    let foot = ui_row(8.0)
        .w_full()
        .pt(px(2.0))
        .overflow_hidden()
        .items_center()
        .justify_between()
        .child(
            ui_txt(foot_left, T::MICRO, FontWeight::NORMAL, P::ink3())
                .flex_1()
                .min_w(px(0.0))
                .tabular_nums()
                .truncate(),
        )
        .child(foot_right);

    let inner = ui_col(12.0)
        .flex_1()
        .min_w(px(0.0))
        .py(px(if is_compact { 13.0 } else { 16.0 }))
        .pl(px(if stripe_col.is_some() { 14.0 } else { 16.0 }))
        .pr(px(16.0))
        .child(head)
        .child(bars)
        .child(foot);

    let mut card = ui_pressable(&format!("beacon-host-card-{}", n.id), move || {
        monitor_api::open_node_detail(store, nid.clone(), mobile_push);
    })
    .flex_1()
    .min_w(px(0.0))
    .rounded(px(R::LG))
    .bg(P::surface())
    .border_1()
    .border_color(P::line())
    .shadow_2xs()
    .overflow_hidden()
    .flex_row()
    .items_stretch()
    .hover(|s| s.border_color(P::line_strong()));

    if let Some(scol) = stripe_col {
        card = card.child(
            view()
                .flex_shrink_0()
                .w(px(3.0))
                .my(px(10.0))
                .rounded(px(2.0))
                .bg(scol),
        );
    }
    card.child(inner)
}

fn render_host_table(store: ClientStore, nodes: Vec<MonitorNodeSummaryDto>) -> View {
    let header = ui_row(8.0)
        .w_full()
        .min_w(px(740.0))
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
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
            .w(px(74.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricCpu"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(116.0)),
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
            .w(px(92.0)),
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
            .w(px(100.0))
            .text_right(),
        );

    let total_rows = nodes.len();
    let mut tbl = ui_col(0.0)
        .test_id("beacon-fleet-table-inner")
        .w_full()
        .min_w(px(740.0))
        .child(header);

    for (idx, n) in nodes.into_iter().enumerate() {
        let off = n.status == "offline";
        let pending = n.status == "pending";
        let no_live = off || pending;
        let is_last = idx + 1 == total_rows;
        let nid = n.id.clone();

        let mini_cell = |pct: f64, hide_val: bool, stale_val: bool, col_w: f32| {
            let muted = hide_val || stale_val;
            ui_row(6.0)
                .w(px(col_w))
                .items_center()
                .child(
                    view()
                        .w(px(36.0))
                        .child(render_progress_bar(if hide_val { 0.0 } else { pct }, muted)),
                )
                .child(
                    ui_txt(
                        if hide_val {
                            "—".to_string()
                        } else if stale_val {
                            format!("{pct:.0}% {}", store.tr("beaconStaleTag"))
                        } else {
                            format!("{pct:.0}%")
                        },
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        metric_value_color(pct, muted),
                    )
                    .tabular_nums(),
                )
        };

        let cpu_cell = if no_live {
            ui_row(6.0)
                .w(px(116.0))
                .items_center()
                .child(ui_txt("—", T::CAPTION, FontWeight::MEDIUM, P::ink3()).tabular_nums())
        } else {
            ui_row(6.0)
                .w(px(116.0))
                .items_center()
                .child(
                    ui_txt(
                        format!("{:.0}%", n.cpu_pct),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        metric_value_color(n.cpu_pct, false),
                    )
                    .w(px(34.0))
                    .tabular_nums(),
                )
                .child(render_sparkline(&n.spark_cpu, &n.status, 52.0, 14.0))
        };

        let sub_meta = [n.region.trim(), n.ip_addr.trim()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");

        let uptime_txt = if off {
            n.last_seen_at
                .map(|ts| format_relative_ago(store, ts))
                .unwrap_or_else(|| "—".to_string())
        } else {
            format_uptime(store, n.uptime_secs, no_live)
        };

        let mut row = ui_pressable(&format!("beacon-table-row-{}", n.id), move || {
            monitor_api::open_node_detail(store, nid.clone(), false);
        })
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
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
                        .child(if sub_meta.is_empty() {
                            view().into_element()
                        } else {
                            ui_txt(sub_meta, T::MICRO, FontWeight::NORMAL, P::ink3())
                                .truncate()
                                .into_element()
                        }),
                ),
        )
        .child(view().w(px(74.0)).child(status_pill(store, &n.status)))
        .child(cpu_cell)
        .child(mini_cell(n.ram_pct, no_live, false, 84.0))
        .child(mini_cell(n.disk_pct, pending, off, 92.0))
        .child(
            ui_txt(
                if no_live {
                    "—".to_string()
                } else {
                    format!("↓{:.0}/↑{:.0}M", n.net_in_mbps, n.net_out_mbps)
                },
                T::CAPTION,
                FontWeight::NORMAL,
                if no_live { P::ink3() } else { P::ink2() },
            )
            .w(px(96.0))
            .text_right()
            .tabular_nums(),
        )
        .child(
            ui_txt(uptime_txt, T::CAPTION, FontWeight::NORMAL, P::ink3())
                .w(px(100.0))
                .text_right()
                .truncate(),
        );
        if !is_last {
            row = row.border_b_1().border_color(P::line());
        }
        tbl = tbl.child(row);
    }

    view()
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(
            scroll()
                .test_id("beacon-fleet-table-scroll")
                .w_full()
                .horizontal()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                .child(tbl),
        )
}

fn copy_host_ip(store: ClientStore, ip: String) {
    let ip_toast = ip.clone();
    let write = set_clipboard_text(ip);
    crate::live_api::spawn_app(async move {
        if !matches!(write.await, ClipboardWrite::Failed) {
            store.show_toast(
                store.tr_args("beaconIpCopiedToast", &[("ip", &ip_toast)]),
                OpsToastTone::Info,
            );
        }
    });
}

fn is_abnormal_container(c: &MonitorContainerDto) -> bool {
    !c.status.eq_ignore_ascii_case("running") || c.restart_count > 0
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

    let is_node_muted = is_actively_muted(node.muted_until);
    let node_is_off = node.status == "offline";
    let node_is_pending = node.status == "pending";
    let no_live = node_is_off || node_is_pending;

    let cpu_spec_val = match (node.vcpu_count > 0, !node.cpu_model.trim().is_empty()) {
        (true, true) => format!("{} vCPU · {}", node.vcpu_count, node.cpu_model.trim()),
        (true, false) => format!("{} vCPU", node.vcpu_count),
        (false, true) => node.cpu_model.trim().to_string(),
        (false, false) => "—".to_string(),
    };
    let ram_spec_val = if node.ram_total_gb > 0.0 {
        if no_live {
            format!("{:.0}\u{00A0}GB", node.ram_total_gb)
        } else {
            format!(
                "{:.1} / {:.0}\u{00A0}GB",
                node.ram_used_gb, node.ram_total_gb
            )
        }
    } else {
        "—".to_string()
    };
    let disk_spec_val = if node.disk_total_gb > 0.0 {
        format!(
            "{:.0} / {:.0}\u{00A0}GB",
            node.disk_used_gb, node.disk_total_gb
        )
    } else {
        "—".to_string()
    };
    let load_spec_val = if no_live {
        "—".to_string()
    } else {
        format!(
            "{:.2} / {:.2} / {:.2}",
            node.load_1, node.load_5, node.load_15
        )
    };
    let os_spec_val = if node.os_name.trim().is_empty() {
        "—".to_string()
    } else {
        node.os_name.trim().to_string()
    };

    let spec_cell = |lbl: String, val: String| {
        ui_col(2.0)
            .flex_1()
            .min_w(px(110.0))
            .child(
                ui_txt(lbl, T::MICRO, FontWeight::MEDIUM, P::ink3())
                    .letter_spacing(px(T::TRACKING_EYEBROW_PX))
                    .truncate(),
            )
            .child(
                ui_txt(val, T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                    .tabular_nums()
                    .truncate(),
            )
    };

    // 1. Host Identity & Structured Hardware Spec Card
    let spec_card = if is_mobile_screen {
        let expanded = mon.mobile_specs_expanded.get();
        let hw_brief = if node_is_off {
            node.last_seen_at
                .map(|ts| {
                    let ago = format_relative_ago(store, ts);
                    store.tr_args("beaconLastSeen", &[("ago", &ago)])
                })
                .unwrap_or_else(|| format_node_hw_meta(node))
        } else {
            format_node_hw_meta(node)
        };
        let mut top_left = ui_row(6.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .flex_wrap()
            .child(status_pill(store, &node.status));
        if is_node_muted {
            top_left = top_left.child(semantic_pill(
                store.tr("beaconMutedBadge"),
                P::ink2(),
                P::well(),
            ));
        }
        if !hw_brief.is_empty() {
            top_left = top_left.child(
                ui_txt(
                    hw_brief,
                    T::MICRO,
                    FontWeight::MEDIUM,
                    if node_is_off {
                        P::red_text()
                    } else {
                        P::ink3()
                    },
                )
                .truncate(),
            );
        }
        let toggle_btn = ui_pressable("beacon-mob-specs-toggle", move || {
            mon.mobile_specs_expanded.update(|v| *v = !*v);
        })
        .flex_shrink_0()
        .min_h(px(32.0))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(ui_txt(
            store.tr(if expanded {
                "beaconMobSpecsHide"
            } else {
                "beaconMobSpecsShow"
            }),
            T::MICRO,
            FontWeight::MEDIUM,
            P::ink2(),
        ))
        .child(tide_icon(
            if expanded {
                I::ChevronUp
            } else {
                I::ChevronDown
            },
            13.0,
            P::ink3(),
        ));

        let mut card = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                ui_row(8.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .items_center()
                    .justify_between()
                    .child(top_left)
                    .child(toggle_btn),
            );
        if expanded {
            let ip_str = node.ip_addr.trim().to_string();
            let ip_copy_el: AnyElement = if ip_str.is_empty() {
                ui_txt("—", T::CAPTION, FontWeight::MEDIUM, P::ink3()).into_element()
            } else {
                let ip_for_cb = ip_str.clone();
                ui_pressable("beacon-detail-copy-ip", move || {
                    copy_host_ip(store, ip_for_cb.clone());
                })
                .min_h(px(28.0))
                .px(px(7.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    ui_txt(ip_str, T::MICRO, FontWeight::SEMIBOLD, P::ink())
                        .tabular_nums()
                        .truncate(),
                )
                .child(tide_icon(I::Copy, 11.0, P::ink3()))
                .into_element()
            };
            let mut drawer = ui_col(10.0)
                .test_id("beacon-mob-specs-drawer")
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .bg(P::subtle())
                .border_t_1()
                .border_color(P::line())
                .child(
                    ui_row(10.0)
                        .w_full()
                        .child(spec_cell(store.tr("beaconSpecOs"), os_spec_val.clone()))
                        .child(spec_cell(store.tr("beaconSpecCpu"), cpu_spec_val.clone())),
                )
                .child(
                    ui_row(10.0)
                        .w_full()
                        .child(spec_cell(store.tr("beaconSpecRam"), ram_spec_val.clone()))
                        .child(spec_cell(store.tr("beaconSpecLoad"), load_spec_val.clone())),
                );
            let mut foot_meta = ui_row(8.0)
                .w_full()
                .items_center()
                .flex_wrap()
                .child(ip_copy_el);
            if !node.agent_version.trim().is_empty() {
                foot_meta = foot_meta.child(semantic_pill(
                    format!("agent {}", node.agent_version.trim()),
                    P::ink2(),
                    P::well(),
                ));
            }
            if !node.group_label.trim().is_empty() {
                foot_meta = foot_meta.child(semantic_pill(
                    node.group_label.clone(),
                    P::ink2(),
                    P::well(),
                ));
            }
            drawer = drawer.child(foot_meta);
            card = card.child(drawer);
        }
        card
    } else {
        let mut tier1_left = ui_row(6.0)
            .items_center()
            .flex_wrap()
            .flex_1()
            .min_w(px(0.0));
        if !node.region.trim().is_empty() {
            tier1_left = tier1_left.child(
                ui_row(4.0)
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .child(tide_icon(I::Globe, 11.5, P::ink3()))
                    .child(ui_txt(
                        node.region.trim().to_string(),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
            );
        }
        if !node.group_label.trim().is_empty() {
            tier1_left = tier1_left.child(semantic_pill(
                node.group_label.clone(),
                P::ink2(),
                P::well(),
            ));
        }
        if !node.ip_addr.trim().is_empty() {
            let ip_clean = node.ip_addr.trim().to_string();
            let ip_cb = ip_clean.clone();
            tier1_left = tier1_left.child(
                ui_pressable("beacon-detail-copy-ip", move || {
                    copy_host_ip(store, ip_cb.clone());
                })
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.bg(P::well()))
                .tooltip(oarchat_tooltip(store.t("beaconCopyIpTooltip")))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    ui_txt(
                        format!("IP {ip_clean}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )
                    .tabular_nums(),
                )
                .child(tide_icon(I::Copy, 11.0, P::ink3())),
            );
        }
        if !node.agent_version.trim().is_empty() {
            tier1_left = tier1_left.child(semantic_pill(
                format!("agent {}", node.agent_version.trim()),
                P::ink3(),
                P::subtle(),
            ));
        }
        if is_node_muted {
            tier1_left = tier1_left.child(semantic_pill(
                store.tr("beaconMutedBadge"),
                P::ink2(),
                P::well(),
            ));
        }

        let mut tier1_right = ui_row(10.0).items_center().flex_shrink_0();
        if node_is_off {
            if let Some(ts) = node.last_seen_at {
                let ago = format_relative_ago(store, ts);
                tier1_right = tier1_right.child(
                    ui_row(5.0)
                        .items_center()
                        .child(tide_icon(I::AlertCircle, 13.0, P::red_text()))
                        .child(ui_txt(
                            store.tr_args("beaconLastSeen", &[("ago", &ago)]),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::red_text(),
                        )),
                );
            }
        } else if node_is_pending {
            tier1_right = tier1_right.child(ui_txt(
                store.tr("beaconPendingWait"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        } else {
            tier1_right = tier1_right.child(
                ui_txt(
                    format!(
                        "{} {}",
                        store.tr("beaconMetricUptime"),
                        format_uptime(store, node.uptime_secs, false)
                    ),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .tabular_nums(),
            );
            if let Some(temp) = node.temp_c {
                tier1_right = tier1_right.child(semantic_pill(
                    format!("{} {:.0}°C", store.tr("beaconTempLabel"), temp),
                    if temp >= 80.0 {
                        P::amber_text()
                    } else {
                        P::ink2()
                    },
                    if temp >= 80.0 {
                        P::amber_soft()
                    } else {
                        P::subtle()
                    },
                ));
            }
        }

        let tier2 = ui_row(14.0)
            .w_full()
            .flex_wrap()
            .px(px(16.0))
            .py(px(10.0))
            .bg(P::subtle())
            .border_t_1()
            .border_color(P::line())
            .child(spec_cell(store.tr("beaconSpecOs"), os_spec_val))
            .child(spec_cell(store.tr("beaconSpecCpu"), cpu_spec_val))
            .child(spec_cell(store.tr("beaconSpecRam"), ram_spec_val))
            .child(spec_cell(store.tr("beaconSpecDisk"), disk_spec_val))
            .child(spec_cell(store.tr("beaconSpecLoad"), load_spec_val));

        ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                ui_row(10.0)
                    .w_full()
                    .flex_wrap()
                    .px(px(16.0))
                    .py(px(10.0))
                    .items_center()
                    .justify_between()
                    .child(tier1_left)
                    .child(tier1_right),
            )
            .child(tier2)
    };

    // 2. Inline Per-Host Active Alerts Strip (actionable right on Node Detail)
    let mut host_incidents: Vec<_> = mon.incidents.with(|list| {
        list.iter()
            .filter(|i| i.node_id == node.id && i.status != "resolved")
            .cloned()
            .collect()
    });
    host_incidents.sort_by(|a, b| {
        let st_rank = |s: &str| match s {
            "open" => 0,
            "acked" => 1,
            _ => 2,
        };
        let sev_rank = |s: &str| match s {
            "crit" => 0,
            "warn" => 1,
            _ => 2,
        };
        st_rank(&a.status)
            .cmp(&st_rank(&b.status))
            .then_with(|| sev_rank(&a.severity).cmp(&sev_rank(&b.severity)))
            .then_with(|| b.triggered_at.cmp(&a.triggered_at))
    });
    let host_alerts_strip: Option<View> = host_incidents.first().map(|top| {
        let count_str = host_incidents.len().to_string();
        let top_id = top.id.clone();
        let top_acked = top.status == "acked";
        let (stripe_col, badge_fg, badge_bg) = match top.severity.as_str() {
            "crit" => (P::red(), P::red_text(), P::red_soft()),
            "info" => (P::accent(), P::accent(), P::accent_soft()),
            _ => (P::amber(), P::amber_text(), P::amber_soft()),
        };
        let filter_nid = node.id.clone();
        let filter_nname = node.name.clone();
        let view_all_cb = move || {
            mon.alert_node_filter
                .set(Some((filter_nid.clone(), filter_nname.clone())));
            mon.alerts_sub_tab.set("all".to_string());
            if is_mobile_screen {
                store.pop_mobile_screen(move || {
                    mon.mobile_node_open.set(false);
                    mon.section.set(MonitorSection::Alerts);
                });
            } else {
                mon.section.set(MonitorSection::Alerts);
            }
            monitor_api::fetch_alerts(store);
        };
        let ack_btn = oarchat_button(
            "beacon-detail-ack-top",
            store.tr(if top_acked {
                "beaconAckedBadge"
            } else {
                "beaconAckBtn"
            }),
            V::Secondary,
            vp,
            move || {
                monitor_api::act_on_incident(
                    store,
                    top_id.clone(),
                    if top_acked { "unack" } else { "ack" },
                );
            },
        );
        let all_btn = oarchat_button(
            "beacon-detail-view-alerts",
            store.tr_args("beaconHostAlertsViewAll", &[("count", &count_str)]),
            V::Ghost,
            vp,
            view_all_cb,
        );

        view()
            .test_id("beacon-host-alerts-strip")
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_row()
            .items_stretch()
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(3.0))
                    .my(px(8.0))
                    .rounded(px(2.0))
                    .bg(stripe_col),
            )
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_wrap()
                    .px(px(14.0))
                    .py(px(10.0))
                    .items_center()
                    .justify_between()
                    .child(
                        ui_col(3.0)
                            .flex_1()
                            .min_w(px(180.0))
                            .child(
                                ui_row(6.0)
                                    .items_center()
                                    .flex_wrap()
                                    .child(semantic_pill(
                                        store.tr_args(
                                            "beaconHostAlertsBadge",
                                            &[("count", &count_str)],
                                        ),
                                        badge_fg,
                                        badge_bg,
                                    ))
                                    .child(
                                        ui_txt(
                                            top.title.clone(),
                                            T::CAPTION,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        )
                                        .truncate(),
                                    ),
                            )
                            .child(
                                ui_txt(top.detail.clone(), T::MICRO, FontWeight::NORMAL, P::ink3())
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui_row(6.0)
                            .items_center()
                            .flex_shrink_0()
                            .child(ack_btn)
                            .child(all_btn),
                    ),
            )
    });

    // 3. 4-Card Host Vital Signs Strip
    let vital_card = |label: String,
                      value: String,
                      sub: String,
                      val_col: AdaptiveColor,
                      badge: Option<View>,
                      bar_pct: Option<(f64, bool)>| {
        let mut head = ui_row(6.0).w_full().items_center().justify_between().child(
            ui_txt(label, T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                .letter_spacing(px(T::TRACKING_EYEBROW_PX))
                .truncate(),
        );
        if let Some(b) = badge {
            head = head.child(b);
        }
        let mut col = ui_col(5.0)
            .flex_1()
            .min_w(px(0.0))
            .p(px(if is_compact { 11.0 } else { 13.0 }))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .child(head)
            .child(
                ui_txt(
                    value,
                    if is_compact { T::TITLE } else { T::TITLE_LG },
                    FontWeight::BOLD,
                    val_col,
                )
                .tabular_nums()
                .truncate(),
            );
        if let Some((pct, muted)) = bar_pct {
            col = col.child(render_progress_bar(pct, muted));
        }
        col.child(
            ui_txt(sub, T::MICRO, FontWeight::NORMAL, P::ink3())
                .tabular_nums()
                .truncate(),
        )
    };

    let v_cpu = vital_card(
        store.tr("beaconVitalCpu"),
        if no_live {
            "—".to_string()
        } else {
            format!("{:.1}%", node.cpu_pct)
        },
        if node_is_off {
            store.tr("beaconVitalOfflineSub")
        } else if node_is_pending {
            store.tr("beaconVitalPendingSub")
        } else {
            format!(
                "{} {:.2} · {} vCPU",
                store.tr("beaconLoadLabel"),
                node.load_1,
                node.vcpu_count
            )
        },
        metric_value_color(node.cpu_pct, no_live),
        None,
        Some((if no_live { 0.0 } else { node.cpu_pct }, no_live)),
    );
    let v_ram = vital_card(
        store.tr("beaconVitalRam"),
        if no_live {
            "—".to_string()
        } else {
            format!("{:.1}%", node.ram_pct)
        },
        if no_live {
            format!("{:.0}\u{00A0}GB", node.ram_total_gb)
        } else {
            format!(
                "{:.1}/{:.0}\u{00A0}GB · {} {:.0}%",
                node.ram_used_gb,
                node.ram_total_gb,
                store.tr("beaconMetricSwap"),
                node.swap_pct
            )
        },
        metric_value_color(node.ram_pct, no_live),
        None,
        Some((if no_live { 0.0 } else { node.ram_pct }, no_live)),
    );
    let v_disk = vital_card(
        store.tr("beaconVitalDisk"),
        if node_is_pending {
            "—".to_string()
        } else {
            format!("{:.0}%", node.disk_pct)
        },
        if node_is_pending {
            store.tr("beaconVitalPendingSub")
        } else {
            format!(
                "{:.0} / {:.0}\u{00A0}GB",
                node.disk_used_gb, node.disk_total_gb
            )
        },
        metric_value_color(node.disk_pct, no_live),
        if node_is_off {
            Some(semantic_pill(
                store.tr("beaconStaleTag"),
                P::ink3(),
                P::well(),
            ))
        } else {
            None
        },
        Some((if node_is_pending { 0.0 } else { node.disk_pct }, no_live)),
    );
    let down_probes = detail.probes.iter().filter(|p| p.status == "down").count();
    let (net_val, net_val_col) = if down_probes > 0 {
        (
            store.tr_args(
                "beaconVitalProbesDown",
                &[("count", &down_probes.to_string())],
            ),
            P::red_text(),
        )
    } else if no_live {
        ("—".to_string(), P::ink3())
    } else {
        (
            format!(
                "↓{:.0} / ↑{:.0}\u{00A0}Mbps",
                node.net_in_mbps, node.net_out_mbps
            ),
            P::ink(),
        )
    };
    let net_sub = if let Some(lat) = node.latency_ms {
        format!(
            "{lat:.1}\u{00A0}ms · {} ({})",
            store.tr("beaconSubProbes"),
            detail.probes.len()
        )
    } else if !detail.probes.is_empty() {
        format!("{} ({})", store.tr("beaconSubProbes"), detail.probes.len())
    } else if node_is_off {
        store.tr("beaconVitalOfflineSub")
    } else {
        store.tr("beaconVitalPendingSub")
    };
    let v_net = vital_card(
        store.tr("beaconVitalNetProbe"),
        net_val,
        net_sub,
        net_val_col,
        if down_probes > 0 {
            Some(status_dot("offline"))
        } else {
            None
        },
        None,
    );

    let vitals_grid = if is_compact || vp.width < 860.0 {
        ui_col(8.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(v_cpu)
                    .child(v_ram),
            )
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_stretch()
                    .gap(px(8.0))
                    .child(v_disk)
                    .child(v_net),
            )
    } else {
        view()
            .w_full()
            .flex_row()
            .items_stretch()
            .gap(px(10.0))
            .child(v_cpu)
            .child(v_ram)
            .child(v_disk)
            .child(v_net)
    };

    // 4. Sub-tabs: Metrics / Docker / Top Processes / Probes & SSL
    let sub_chips = ui_row(6.0)
        .items_center()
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

    let sub_row = if is_compact {
        scroll()
            .w_full()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
            .child(sub_chips)
            .into_element()
    } else {
        let mut r = ui_row(10.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(sub_chips.flex_wrap());
        if sub == MonitorNodeSubTab::Metrics {
            let mut p_wrap = ui_row(8.0).items_center();
            if mon.auto_period_hint.get() {
                p_wrap = p_wrap.child(
                    semantic_pill(
                        store.tr("beaconAutoPeriodHint"),
                        P::accent(),
                        P::accent_soft(),
                    )
                    .test_id("beacon-auto-period-hint"),
                );
            }
            p_wrap = p_wrap.child(render_period_switcher(store, "beacon-period", vp, false));
            r = r.child(p_wrap);
        }
        r.into_element()
    };

    let body = match sub {
        MonitorNodeSubTab::Metrics => {
            render_node_metrics_subtab(store, &detail, vp, is_compact, is_admin)
        }
        MonitorNodeSubTab::Docker => render_node_docker_subtab(store, &detail, vp, is_compact),
        MonitorNodeSubTab::Processes => render_node_procs_subtab(store, &detail, vp, is_compact),
        MonitorNodeSubTab::Probes => {
            render_node_probes_subtab(store, &detail, vp, is_compact, is_admin)
        }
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
    if is_mobile_screen {
        // Mobile Level-4 inverted pyramid: active host alert -> 2x2 vitals -> collapsible specs -> subtabs
        if let Some(alert_strip) = host_alerts_strip {
            col = col.child(alert_strip);
        }
        col.child(vitals_grid)
            .child(spec_card)
            .child(sub_row)
            .child(body)
    } else {
        col = col.child(spec_card);
        if let Some(alert_strip) = host_alerts_strip {
            col = col.child(alert_strip);
        }
        col.child(vitals_grid).child(sub_row).child(body)
    }
}

/// Picks the narrowest historical period (`"24h"`, `"7d"`, `"30d"`) wider than
/// `current_period` that comfortably covers `last_seen_at` for an offline host.
/// Returns `None` for online/pending hosts or when `current_period` is already `"30d"`.
fn recommended_history_period(
    node_offline: bool,
    current_period: &str,
    last_seen_at: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
) -> Option<&'static str> {
    if !node_offline || current_period == "30d" {
        return None;
    }
    let elapsed_secs = last_seen_at
        .map(|ts| now.signed_duration_since(ts).num_seconds().max(0))
        .unwrap_or(0);
    let ideal = if elapsed_secs <= 18 * 3600 {
        "24h"
    } else if elapsed_secs <= 6 * 86400 {
        "7d"
    } else {
        "30d"
    };
    let rank = |p: &str| match p {
        "1h" => 0,
        "6h" => 1,
        "24h" => 2,
        "7d" => 3,
        "30d" => 4,
        _ => 0,
    };
    if rank(ideal) > rank(current_period) {
        Some(ideal)
    } else {
        match current_period {
            "1h" | "6h" => Some("24h"),
            "24h" => Some("7d"),
            "7d" => Some("30d"),
            _ => None,
        }
    }
}

/// Secondary compact range chips shown beside/below the focal empty-state CTA.
fn other_quick_periods(
    node_offline: bool,
    current_period: &str,
    recommended: Option<&'static str>,
) -> Vec<&'static str> {
    if node_offline && current_period == "30d" {
        return Vec::new();
    }
    let candidates: &[&'static str] = if !node_offline {
        &["6h", "24h", "7d"]
    } else if recommended == Some("7d") || recommended == Some("30d") {
        &["24h", "7d", "30d"]
    } else {
        &["6h", "24h", "7d", "30d"]
    };
    candidates
        .iter()
        .copied()
        .filter(|&p| p != current_period && Some(p) != recommended)
        .collect()
}

fn render_node_metrics_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_compact: bool,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let node_off = detail.node.status == "offline";

    let charts_layout = if detail.series.is_empty() {
        let now = chrono::Utc::now();
        let rec_period =
            recommended_history_period(node_off, &detail.period, detail.node.last_seen_at, now);
        let quick_periods = other_quick_periods(node_off, &detail.period, rec_period);

        let status_label = if node_off {
            if let Some(ts) = detail.node.last_seen_at {
                let ago = format_relative_ago(store, ts);
                store.tr_args("beaconEmptyStatusOffline", &[("ago", &ago)])
            } else {
                store.tr("beaconEmptyStatusOfflineNoTime")
            }
        } else {
            store.tr("beaconEmptyStatusPending")
        };
        let (pill_bg, pill_bd, pill_fg, badge_icon) = if node_off {
            (P::red_soft(), P::danger_border(), P::red_text(), I::WifiOff)
        } else {
            (
                P::accent_soft(),
                P::accent_border(),
                P::accent(),
                I::Activity,
            )
        };
        let status_pill = ui_row(6.0)
            .test_id("beacon-empty-status-pill")
            .px(px(10.0))
            .py(px(3.0))
            .rounded(px(R::FULL))
            .bg(pill_bg)
            .border_1()
            .border_color(pill_bd)
            .items_center()
            .child(
                view()
                    .w(px(6.5))
                    .h(px(6.5))
                    .rounded(px(R::FULL))
                    .bg(pill_fg),
            )
            .child(
                ui_txt(status_label, T::MICRO, FontWeight::SEMIBOLD, pill_fg)
                    .line_height(px(15.0))
                    .tabular_nums(),
            );

        let sub_msg = if node_off {
            if let Some(target) = rec_period {
                store.tr_args("beaconEmptyWindowOfflineRecSub", &[("target", target)])
            } else {
                store.tr_args(
                    "beaconEmptyWindowOfflineMaxSub",
                    &[("period", &detail.period)],
                )
            }
        } else {
            store.tr("beaconEmptyWindowPendingSub")
        };

        let make_jump_cb = |target: &'static str| {
            let nid = detail.node.id.clone();
            move || {
                mon.chart_hover_idx.set(None);
                mon.auto_period_hint.set(false);
                mon.period.set(target.to_string());
                monitor_api::fetch_node_detail(store, nid.clone());
            }
        };
        let nid_refresh = detail.node.id.clone();
        let make_refresh_cb = move || {
            mon.chart_hover_idx.set(None);
            monitor_api::fetch_node_detail(store, nid_refresh.clone());
        };

        // Focal CTA: soft-accent on desktop (keeps viewport single-Primary discipline),
        // full-width brand fill on Mobile L4 Node Detail (where header has no Primary CTA).
        let focal_btn = if let Some(target) = rec_period {
            let lbl = store.tr_args("beaconEmptyViewHistoryCta", &[("period", target)]);
            let mut b = ui_pressable(
                &format!("beacon-jump-period-{target}"),
                make_jump_cb(target),
            )
            .px(px(14.0))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .active(|s| s.opacity(0.86));
            if is_compact {
                b = b
                    .w_full()
                    .h(px(44.0))
                    .rounded(px(10.0))
                    .bg(P::brand_surface())
                    .hover(|s| s.bg(P::brand_surface_deep()))
                    .child(tide_icon(I::RotateCcw, 15.0, P::on_brand()))
                    .child(
                        ui_txt(lbl, T::BODY_DESKTOP, FontWeight::SEMIBOLD, P::on_brand())
                            .tabular_nums(),
                    );
            } else {
                b = b
                    .h(px(34.0))
                    .rounded(px(9.0))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .hover(|s| s.bg(P::accent_soft_hover()))
                    .child(tide_icon(I::RotateCcw, 14.0, P::accent()))
                    .child(
                        ui_txt(lbl, T::CAPTION, FontWeight::SEMIBOLD, P::accent()).tabular_nums(),
                    );
            }
            b
        } else {
            let lbl = store.tr("beaconEmptyRefreshNowCta");
            let mut b = ui_pressable("beacon-empty-refresh", make_refresh_cb.clone())
                .px(px(14.0))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .active(|s| s.opacity(0.86));
            if is_compact {
                b = b
                    .w_full()
                    .h(px(44.0))
                    .rounded(px(10.0))
                    .bg(P::brand_surface())
                    .hover(|s| s.bg(P::brand_surface_deep()))
                    .child(tide_icon(I::RefreshCw, 15.0, P::on_brand()))
                    .child(ui_txt(
                        lbl,
                        T::BODY_DESKTOP,
                        FontWeight::SEMIBOLD,
                        P::on_brand(),
                    ));
            } else {
                b = b
                    .h(px(34.0))
                    .rounded(px(9.0))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .hover(|s| s.bg(P::accent_soft_hover()))
                    .child(tide_icon(I::RefreshCw, 14.0, P::accent()))
                    .child(ui_txt(lbl, T::CAPTION, FontWeight::SEMIBOLD, P::accent()));
            }
            b
        };

        // Compact secondary range pills (eliminates 3 verbose repeated buttons)
        let quick_strip = if quick_periods.is_empty() {
            None
        } else {
            let mut q_row = ui_row(6.0).items_center().justify_center();
            if is_compact {
                q_row = q_row.w_full();
            } else {
                q_row = q_row.flex_wrap().child(ui_txt(
                    store.tr("beaconEmptyOtherRangesLabel"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            for p in quick_periods {
                let chip_lbl = if is_compact {
                    store.tr_args("beaconEmptyCompactRangeChip", &[("period", p)])
                } else {
                    p.to_string()
                };
                if is_compact {
                    let pill_inner = view()
                        .w_full()
                        .h(px(36.0))
                        .rounded(px(9.0))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(chip_lbl, T::CAPTION, FontWeight::SEMIBOLD, P::ink2())
                                .tabular_nums(),
                        );
                    let chip = ui_pressable(&format!("beacon-jump-period-{p}"), make_jump_cb(p))
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(if vp.is_touch { 44.0 } else { 36.0 }))
                        .items_center()
                        .justify_center()
                        .active(|s| s.opacity(0.84))
                        .child(pill_inner);
                    q_row = q_row.child(chip);
                } else {
                    let chip = ui_pressable(&format!("beacon-jump-period-{p}"), make_jump_cb(p))
                        .min_h(px(if vp.is_touch { 44.0 } else { 28.0 }))
                        .px(px(10.0))
                        .rounded(px(R::FULL))
                        .items_center()
                        .justify_center()
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .hover(|s| s.bg(P::accent_soft()).border_color(P::accent_border()))
                        .active(|s| s.opacity(0.84))
                        .child(
                            ui_txt(chip_lbl, T::CAPTION, FontWeight::SEMIBOLD, P::ink2())
                                .tabular_nums(),
                        );
                    q_row = q_row.child(chip);
                }
            }
            Some(q_row)
        };

        let mut action_block = ui_col(10.0).w_full().items_center().mt(px(6.0));
        if is_compact {
            action_block = action_block.child(focal_btn);
            if let Some(q) = quick_strip {
                action_block = action_block.child(q);
            }
        } else {
            let mut primary_row = ui_row(10.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_center()
                .child(focal_btn);
            if let Some(q) = quick_strip {
                primary_row = primary_row.child(q);
            }
            action_block = action_block.child(primary_row);
        }

        // Separated utility footer (safe refresh + clearly labeled admin token rotation)
        let show_footer_refresh = rec_period.is_some();
        let show_footer_rotate = node_off && is_admin;
        let footer_util = if show_footer_refresh || show_footer_rotate {
            let mut f_row = ui_row(12.0)
                .w_full()
                .mt(px(6.0))
                .pt(px(12.0))
                .border_t_1()
                .border_color(P::line())
                .flex_wrap()
                .items_center()
                .justify_center();
            if show_footer_refresh {
                f_row = f_row.child(
                    ui_pressable("beacon-empty-refresh", make_refresh_cb)
                        .min_h(px(if vp.is_touch { 44.0 } else { 26.0 }))
                        .px(px(8.0))
                        .rounded(px(6.0))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .hover(|s| s.bg(P::subtle()))
                        .active(|s| s.opacity(0.80))
                        .child(tide_icon(I::RefreshCw, 13.0, P::ink3()))
                        .child(ui_txt(
                            store.tr("beaconEmptyRefreshWindowBtn"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                );
            }
            if show_footer_refresh && show_footer_rotate {
                f_row = f_row.child(view().w(px(1.0)).h(px(12.0)).bg(P::line_strong()));
            }
            if show_footer_rotate {
                let nid_rot = detail.node.id.clone();
                let nname_rot = detail.node.name.clone();
                f_row = f_row.child(
                    ui_pressable("beacon-empty-troubleshoot", move || {
                        mon.dismiss_popovers();
                        mon.modal.set(MonitorModal::ConfirmRotateToken {
                            node_id: nid_rot.clone(),
                            node_name: nname_rot.clone(),
                        });
                    })
                    .min_h(px(if vp.is_touch { 44.0 } else { 26.0 }))
                    .px(px(8.0))
                    .rounded(px(6.0))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .hover(|s| s.bg(P::red_soft()))
                    .active(|s| s.opacity(0.80))
                    .child(tide_icon(I::KeyRound, 13.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("beaconTroubleshootAgentBtn"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
                );
            }
            Some(f_row)
        } else {
            None
        };

        let mut card = ui_card(if is_compact { 18.0 } else { 24.0 }, R::MD)
            .test_id("beacon-empty-series-card")
            .w_full()
            .items_center()
            .gap(px(10.0))
            .child(status_pill)
            .child(
                view()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::MD))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(pill_bd)
                    .items_center()
                    .justify_center()
                    .child(tide_icon(badge_icon, 20.0, pill_fg)),
            )
            .child(
                ui_txt(
                    store.tr_args("beaconEmptyWindowTitle", &[("period", &detail.period)]),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .text_center(),
            )
            .child(
                view().w_full().max_w(px(420.0)).items_center().child(
                    ui_txt(sub_msg, T::CAPTION, FontWeight::NORMAL, P::ink3())
                        .line_height(px(19.0))
                        .text_center(),
                ),
            )
            .child(action_block);
        if let Some(footer) = footer_util {
            card = card.child(footer);
        }
        card
    } else {
        let ch_h = if is_compact { 114.0 } else { 142.0 };
        let is_touch = vp.is_touch;
        let c_cpu = render_metric_chart(
            store,
            &detail.series,
            &detail.period,
            node_off,
            MonitorChartKind::CpuLoad,
            store.tr("beaconChartCpuLoad").into(),
            ch_h,
            is_touch,
        );
        let c_ram = render_metric_chart(
            store,
            &detail.series,
            &detail.period,
            node_off,
            MonitorChartKind::RamSwap,
            store.tr("beaconChartRamSwap").into(),
            ch_h,
            is_touch,
        );
        let c_net = render_metric_chart(
            store,
            &detail.series,
            &detail.period,
            node_off,
            MonitorChartKind::NetIo,
            store.tr("beaconChartNetIo").into(),
            ch_h,
            is_touch,
        );
        let c_disk = render_metric_chart(
            store,
            &detail.series,
            &detail.period,
            node_off,
            MonitorChartKind::DiskIo,
            store.tr("beaconChartDiskIo").into(),
            ch_h,
            is_touch,
        );
        if is_compact {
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
        }
    };

    // Responsive 2-column (Desktop) / 1-column (Mobile) Partition Capacity Card
    let render_part_tile = |p: &oarchat_protocol::MonitorDiskPartitionDto| {
        let free_gb = (p.total_gb - p.used_gb).max(0.0);
        let mut left_meta =
            ui_row(6.0).flex_1().min_w(px(0.0)).items_center().child(
                ui_txt(p.mount.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink()).truncate(),
            );
        if !p.fs.trim().is_empty() {
            left_meta = left_meta.child(semantic_pill(p.fs.clone(), P::ink2(), P::well()));
        }
        ui_col(6.0)
            .flex_1()
            .min_w(px(0.0))
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(left_meta)
                    .child(
                        ui_txt(
                            format!("{:.0}%", p.pct),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            metric_value_color(p.pct, node_off),
                        )
                        .tabular_nums()
                        .flex_shrink_0(),
                    ),
            )
            .child(render_progress_bar(p.pct, node_off))
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(
                        ui_txt(
                            format!("{:.0} / {:.0}\u{00A0}GB", p.used_gb, p.total_gb),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .tabular_nums(),
                    )
                    .child(
                        ui_txt(
                            store.tr_args(
                                "beaconPartitionFree",
                                &[("free", &format!("{free_gb:.0}"))],
                            ),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .tabular_nums(),
                    ),
            )
    };

    let mut parts_col = ui_col(10.0).w_full();
    if detail.partitions.is_empty() {
        parts_col = parts_col.child(ui_txt(
            store.tr("beaconPartitionsEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));
    } else if !is_compact && detail.partitions.len() > 1 {
        for chunk in detail.partitions.chunks(2) {
            let mut row = view().w_full().flex_row().items_stretch().gap(px(10.0));
            for p in chunk {
                row = row.child(render_part_tile(p));
            }
            if chunk.len() == 1 {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            parts_col = parts_col.child(row);
        }
    } else {
        for p in &detail.partitions {
            parts_col = parts_col.child(render_part_tile(p));
        }
    }

    let mut parts_header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(ui_txt(
            store.tr("beaconPartitionsTitle"),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        ));
    if node_off && !detail.partitions.is_empty() {
        parts_header = parts_header.child(semantic_pill(
            store.tr("beaconPartitionsStaleSub"),
            P::ink3(),
            P::well(),
        ));
    }

    let parts_card = ui_card(14.0, R::MD)
        .w_full()
        .gap(px(10.0))
        .child(parts_header)
        .child(parts_col);

    let mut out_col = ui_col(12.0).w_full();
    if is_compact {
        if mon.auto_period_hint.get() {
            out_col = out_col.child(
                ui_row(6.0).w_full().items_center().child(
                    semantic_pill(
                        store.tr("beaconAutoPeriodHint"),
                        P::accent(),
                        P::accent_soft(),
                    )
                    .test_id("beacon-auto-period-hint"),
                ),
            );
        }
        out_col = out_col.child(render_period_switcher(
            store,
            "beacon-compact-period",
            vp,
            true,
        ));
    }
    out_col.child(charts_layout).child(parts_card)
}

fn render_node_docker_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_compact: bool,
) -> View {
    let mon = store.monitor;
    if detail.containers.is_empty() {
        let empty_key = if detail.node.status == "offline" {
            "beaconDockerOfflineEmpty"
        } else {
            "beaconContainersEmpty"
        };
        return ui_card(24.0, R::MD)
            .test_id("beacon-docker-empty")
            .w_full()
            .items_center()
            .gap(px(8.0))
            .child(tide_icon(I::Layers, 18.0, P::ink3()))
            .child(ui_txt(
                store.tr(empty_key),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
    }

    let abn_only = mon.docker_abnormal_only.get();
    let total_cnt = detail.containers.len();
    let running_cnt = detail
        .containers
        .iter()
        .filter(|c| c.status.eq_ignore_ascii_case("running"))
        .count();
    let abn_cnt = detail
        .containers
        .iter()
        .filter(|c| is_abnormal_container(c))
        .count();
    let total_mem_gb: f64 = detail
        .containers
        .iter()
        .map(|c| c.mem_used_mb.max(0.0))
        .sum::<f64>()
        / 1024.0;

    let mut summary_left = ui_row(6.0).items_center().flex_wrap().child(semantic_pill(
        store.tr_args(
            "beaconDockerSummaryRunning",
            &[("count", &running_cnt.to_string())],
        ),
        P::green_text(),
        P::green_soft(),
    ));
    if abn_cnt > 0 {
        summary_left = summary_left.child(semantic_pill(
            store.tr_args(
                "beaconDockerSummaryAbnormal",
                &[("count", &abn_cnt.to_string())],
            ),
            P::red_text(),
            P::red_soft(),
        ));
    }
    if total_mem_gb > 0.0 {
        summary_left = summary_left.child(semantic_pill(
            store.tr_args(
                "beaconDockerSummaryMem",
                &[("gb", &format!("{total_mem_gb:.1}"))],
            ),
            P::ink2(),
            P::subtle(),
        ));
    }
    let filter_right = ui_row(6.0)
        .items_center()
        .child(oarchat_filter_chip(
            "beacon-docker-filter-all",
            store.tr_args(
                "beaconDockerFilterAll",
                &[("count", &total_cnt.to_string())],
            ),
            signal(!abn_only),
            vp,
            move || mon.docker_abnormal_only.set(false),
        ))
        .child(oarchat_filter_chip(
            "beacon-docker-filter-abn",
            store.tr_args(
                "beaconDockerFilterAbnormal",
                &[("count", &abn_cnt.to_string())],
            ),
            signal(abn_only),
            vp,
            move || mon.docker_abnormal_only.set(true),
        ));
    let toolbar = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(summary_left)
        .child(filter_right);

    let mut items: Vec<&MonitorContainerDto> = detail
        .containers
        .iter()
        .filter(|c| !abn_only || is_abnormal_container(c))
        .collect();
    items.sort_by(|a, b| {
        is_abnormal_container(b)
            .cmp(&is_abnormal_container(a))
            .then_with(|| {
                b.cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    if items.is_empty() {
        return ui_col(10.0).w_full().child(toolbar).child(
            ui_card(20.0, R::MD).w_full().items_center().child(ui_txt(
                store.tr("beaconContainersEmpty"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            )),
        );
    }

    if is_compact {
        let mut cards = ui_col(8.0).w_full().child(toolbar);
        for c in items {
            let abn = is_abnormal_container(c);
            let is_unreachable = c.status.eq_ignore_ascii_case("unreachable");
            let mem_pct = if !is_unreachable && c.mem_limit_mb > 0.0 {
                (c.mem_used_mb / c.mem_limit_mb * 100.0).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let mem_txt = if is_unreachable && c.mem_used_mb <= 0.0 {
                "—".to_string()
            } else if c.mem_limit_mb > 0.0 {
                format!("{:.0}/{:.0}\u{00A0}MB", c.mem_used_mb, c.mem_limit_mb)
            } else {
                format!("{:.0}\u{00A0}MB", c.mem_used_mb)
            };
            let live_ctr = c.status.eq_ignore_ascii_case("running")
                || c.status.eq_ignore_ascii_case("restarting");
            let cpu_txt = if live_ctr {
                format!("CPU {:.1}%", c.cpu_pct)
            } else {
                "CPU —".to_string()
            };
            let mut meta_foot = ui_row(8.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .child(
                    ui_txt(
                        format!("{cpu_txt} · {mem_txt}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )
                    .tabular_nums(),
                );
            let mut right_meta = ui_row(6.0).items_center();
            if c.restart_count > 0 {
                right_meta = right_meta.child(semantic_pill(
                    store.tr_args(
                        "beaconContainerRestarts",
                        &[("count", &c.restart_count.to_string())],
                    ),
                    P::amber_text(),
                    P::amber_soft(),
                ));
            }
            if !c.uptime_text.is_empty() {
                right_meta = right_meta.child(ui_txt(
                    c.uptime_text.clone(),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            meta_foot = meta_foot.child(right_meta);

            let mut card = view()
                .w_full()
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .flex_row()
                .items_stretch();
            if abn {
                card = card.child(
                    view()
                        .flex_shrink_0()
                        .w(px(3.0))
                        .my(px(8.0))
                        .rounded(px(2.0))
                        .bg(if c.status.eq_ignore_ascii_case("oomkilled") {
                            P::red()
                        } else {
                            P::amber()
                        }),
                );
            }
            let mut inner = ui_col(6.0).flex_1().min_w(px(0.0)).p(px(12.0)).child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_col(1.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                ui_txt(c.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())
                                    .truncate(),
                            )
                            .child(
                                ui_txt(c.image.clone(), T::MICRO, FontWeight::NORMAL, P::ink3())
                                    .truncate(),
                            ),
                    )
                    .child(container_status_pill(store, &c.status)),
            );
            if !is_unreachable && c.mem_limit_mb > 0.0 {
                inner = inner.child(render_progress_bar(mem_pct, false));
            }
            inner = inner.child(meta_foot);
            cards = cards.child(card.child(inner));
        }
        return cards;
    }

    // Desktop aligned table with Memory Quota Bar, Net I/O & Restarts
    let header = ui_row(8.0)
        .w_full()
        .min_w(px(760.0))
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .child(
            ui_txt(
                store.tr("beaconDockerColContainer"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .flex_1()
            .min_w(px(180.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconColStatus"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(96.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricCpu"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(64.0))
            .text_right(),
        )
        .child(
            ui_txt(
                store.tr("beaconDockerColMem"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(148.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricNet"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(98.0))
            .text_right(),
        )
        .child(
            ui_txt(
                store.tr("beaconDockerColRestarts"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(86.0))
            .text_right(),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricUptime"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(110.0))
            .text_right(),
        );

    let total_rows = items.len();
    let mut tbl = ui_col(0.0).w_full().min_w(px(760.0)).child(header);
    for (idx, c) in items.into_iter().enumerate() {
        let is_unreachable = c.status.eq_ignore_ascii_case("unreachable");
        let mem_pct = if !is_unreachable && c.mem_limit_mb > 0.0 {
            (c.mem_used_mb / c.mem_limit_mb * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };
        let mem_txt = if is_unreachable && c.mem_used_mb <= 0.0 {
            "—".to_string()
        } else if c.mem_limit_mb > 0.0 {
            format!("{:.0}/{:.0}\u{00A0}MB", c.mem_used_mb, c.mem_limit_mb)
        } else {
            format!("{:.0}\u{00A0}MB", c.mem_used_mb)
        };
        let net_txt = if c.net_in_mbps > 0.0 || c.net_out_mbps > 0.0 {
            format!("↓{:.1}/↑{:.1}M", c.net_in_mbps, c.net_out_mbps)
        } else {
            "—".to_string()
        };
        let restart_el: AnyElement = if c.restart_count > 0 {
            view()
                .w(px(86.0))
                .flex_row()
                .justify_end()
                .child(semantic_pill(
                    store.tr_args(
                        "beaconContainerRestarts",
                        &[("count", &c.restart_count.to_string())],
                    ),
                    P::amber_text(),
                    P::amber_soft(),
                ))
                .into_element()
        } else {
            ui_txt("0", T::CAPTION, FontWeight::NORMAL, P::ink3())
                .w(px(86.0))
                .text_right()
                .tabular_nums()
                .into_element()
        };
        let mut row = ui_row(8.0)
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .items_center()
            .hover(|s| s.bg(P::subtle()))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(180.0))
                    .child(
                        ui_txt(c.name.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                            .truncate(),
                    )
                    .child(
                        ui_txt(c.image.clone(), T::MICRO, FontWeight::NORMAL, P::ink3()).truncate(),
                    ),
            )
            .child(
                view()
                    .w(px(96.0))
                    .child(container_status_pill(store, &c.status)),
            )
            .child({
                let live_ctr = c.status.eq_ignore_ascii_case("running")
                    || c.status.eq_ignore_ascii_case("restarting");
                ui_txt(
                    if live_ctr {
                        format!("{:.1}%", c.cpu_pct)
                    } else {
                        "—".to_string()
                    },
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    metric_value_color(c.cpu_pct, !live_ctr),
                )
                .w(px(64.0))
                .text_right()
                .tabular_nums()
            })
            .child(
                ui_col(4.0)
                    .w(px(148.0))
                    .child(
                        ui_txt(
                            mem_txt,
                            T::MICRO,
                            FontWeight::MEDIUM,
                            metric_value_color(mem_pct, c.mem_limit_mb <= 0.0),
                        )
                        .tabular_nums()
                        .truncate(),
                    )
                    .child(if !is_unreachable && c.mem_limit_mb > 0.0 {
                        render_progress_bar(mem_pct, false).into_element()
                    } else {
                        view().h(px(0.0)).into_element()
                    }),
            )
            .child(
                ui_txt(net_txt, T::MICRO, FontWeight::NORMAL, P::ink2())
                    .w(px(98.0))
                    .text_right()
                    .tabular_nums(),
            )
            .child(restart_el)
            .child(
                ui_txt(
                    if c.uptime_text.is_empty() {
                        "—".to_string()
                    } else {
                        c.uptime_text.clone()
                    },
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .w(px(110.0))
                .text_right()
                .truncate(),
            );
        if idx + 1 < total_rows {
            row = row.border_b_1().border_color(P::line());
        }
        tbl = tbl.child(row);
    }

    ui_col(10.0).w_full().child(toolbar).child(
        view()
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                scroll()
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(tbl),
            ),
    )
}

fn render_node_procs_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_compact: bool,
) -> View {
    let mon = store.monitor;
    if detail.processes.is_empty() {
        let empty_key = if detail.node.status == "offline" {
            "beaconProcsOfflineEmpty"
        } else {
            "beaconProcsEmpty"
        };
        return ui_card(24.0, R::MD)
            .test_id("beacon-procs-empty")
            .w_full()
            .items_center()
            .gap(px(8.0))
            .child(tide_icon(I::Terminal, 18.0, P::ink3()))
            .child(ui_txt(
                store.tr(empty_key),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
    }

    let sort_mem = mon.proc_sort_by_mem.get();
    let toolbar = ui_row(6.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(ui_txt(
            format!(
                "{} ({})",
                store.tr("beaconSubProcs"),
                detail.processes.len()
            ),
            T::CAPTION,
            FontWeight::SEMIBOLD,
            P::ink2(),
        ))
        .child(
            ui_row(6.0)
                .items_center()
                .child(oarchat_filter_chip(
                    "beacon-proc-sort-cpu",
                    store.tr("beaconProcSortCpu"),
                    signal(!sort_mem),
                    vp,
                    move || mon.proc_sort_by_mem.set(false),
                ))
                .child(oarchat_filter_chip(
                    "beacon-proc-sort-mem",
                    store.tr("beaconProcSortMem"),
                    signal(sort_mem),
                    vp,
                    move || mon.proc_sort_by_mem.set(true),
                )),
        );

    let mut procs = detail.processes.clone();
    procs.sort_by(|a, b| {
        let primary = if sort_mem {
            b.mem_pct
                .partial_cmp(&a.mem_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        } else {
            b.cpu_pct
                .partial_cmp(&a.cpu_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        };
        primary
            .then_with(|| {
                b.rss_mb
                    .partial_cmp(&a.rss_mb)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.pid.cmp(&b.pid))
    });

    if is_compact {
        let mut col = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden();
        let len = procs.len();
        for (idx, p) in procs.into_iter().enumerate() {
            let mut sub_bits = vec![
                format!("PID {}", p.pid),
                p.user.clone(),
                format!("RSS {:.0}\u{00A0}MB", p.rss_mb),
            ];
            if !p.state.trim().is_empty() {
                sub_bits.push(p.state.trim().to_string());
            }
            let (lead_txt, lead_col) = if sort_mem {
                (
                    format!("{} {:.1}%", store.tr("beaconMetricRam"), p.mem_pct),
                    metric_value_color(p.mem_pct, false),
                )
            } else {
                (
                    format!("{} {:.1}%", store.tr("beaconMetricCpu"), p.cpu_pct),
                    metric_value_color(p.cpu_pct, false),
                )
            };
            let secondary_txt = if sort_mem {
                format!("{} {:.1}%", store.tr("beaconMetricCpu"), p.cpu_pct)
            } else {
                format!("{} {:.1}%", store.tr("beaconMetricRam"), p.mem_pct)
            };
            let mut row = ui_row(10.0)
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .items_center()
                .justify_between()
                .child(
                    ui_col(3.0)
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
                                sub_bits.join(" · "),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .tabular_nums()
                            .truncate(),
                        ),
                )
                .child(
                    ui_col(2.0)
                        .items_end()
                        .flex_shrink_0()
                        .child(
                            ui_txt(lead_txt, T::CAPTION, FontWeight::SEMIBOLD, lead_col)
                                .tabular_nums(),
                        )
                        .child(
                            ui_txt(secondary_txt, T::MICRO, FontWeight::NORMAL, P::ink3())
                                .tabular_nums(),
                        ),
                );
            if idx + 1 < len {
                row = row.border_b_1().border_color(P::line());
            }
            col = col.child(row);
        }
        return ui_col(10.0).w_full().child(toolbar).child(col);
    }

    // Desktop aligned table
    let header = ui_row(8.0)
        .w_full()
        .min_w(px(700.0))
        .px(px(14.0))
        .py(px(9.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .child(
            ui_txt("PID", T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                .w(px(62.0))
                .tabular_nums(),
        )
        .child(
            ui_txt(
                store.tr("beaconProcColCommand"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .flex_1()
            .min_w(px(180.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconProcColUser"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(84.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconProcColState"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )
            .w(px(56.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricCpu"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                if !sort_mem { P::accent() } else { P::ink3() },
            )
            .w(px(108.0)),
        )
        .child(
            ui_txt(
                store.tr("beaconMetricRam"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                if sort_mem { P::accent() } else { P::ink3() },
            )
            .w(px(108.0)),
        )
        .child(
            ui_txt("RSS", T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                .w(px(80.0))
                .text_right(),
        );

    let len = procs.len();
    let mut tbl = ui_col(0.0).w_full().min_w(px(700.0)).child(header);
    for (idx, p) in procs.into_iter().enumerate() {
        let metric_cell = |pct: f64| {
            ui_row(6.0)
                .w(px(108.0))
                .items_center()
                .child(
                    view()
                        .w(px(42.0))
                        .child(render_progress_bar(pct.clamp(0.0, 100.0), false)),
                )
                .child(
                    ui_txt(
                        format!("{pct:.1}%"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        metric_value_color(pct, false),
                    )
                    .tabular_nums(),
                )
        };
        let mut row = ui_row(8.0)
            .w_full()
            .px(px(14.0))
            .py(px(9.0))
            .items_center()
            .hover(|s| s.bg(P::subtle()))
            .child(
                ui_txt(p.pid.to_string(), T::MICRO, FontWeight::MEDIUM, P::ink3())
                    .w(px(62.0))
                    .tabular_nums(),
            )
            .child(
                ui_txt(
                    p.command.clone(),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .flex_1()
                .min_w(px(180.0))
                .truncate(),
            )
            .child(
                ui_txt(p.user.clone(), T::MICRO, FontWeight::NORMAL, P::ink2())
                    .w(px(84.0))
                    .truncate(),
            )
            .child(view().w(px(56.0)).child(if p.state.trim().is_empty() {
                ui_txt("—", T::MICRO, FontWeight::NORMAL, P::ink3()).into_element()
            } else {
                semantic_pill(p.state.trim().to_string(), P::ink2(), P::well()).into_element()
            }))
            .child(metric_cell(p.cpu_pct))
            .child(metric_cell(p.mem_pct))
            .child(
                ui_txt(
                    format!("{:.0}\u{00A0}MB", p.rss_mb),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink2(),
                )
                .w(px(80.0))
                .text_right()
                .tabular_nums(),
            );
        if idx + 1 < len {
            row = row.border_b_1().border_color(P::line());
        }
        tbl = tbl.child(row);
    }

    ui_col(10.0).w_full().child(toolbar).child(
        view()
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                scroll()
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(tbl),
            ),
    )
}

fn render_node_probes_subtab(
    store: ClientStore,
    detail: &MonitorNodeDetailResponse,
    vp: ViewportProfile,
    is_compact: bool,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let nid = detail.node.id.clone();

    let ok_cnt = detail.probes.iter().filter(|p| p.status == "ok").count();
    let warn_cnt = detail.probes.iter().filter(|p| p.status == "warn").count();
    let down_cnt = detail.probes.iter().filter(|p| p.status == "down").count();
    let min_ssl_days = detail.probes.iter().filter_map(|p| p.ssl_days_left).min();

    let mut left_hdr = ui_row(8.0).items_center().flex_wrap().child(ui_txt(
        store.tr("beaconSubProbes"),
        T::SUBHEAD,
        FontWeight::SEMIBOLD,
        P::ink(),
    ));
    if !detail.probes.is_empty() {
        left_hdr = left_hdr.child(semantic_pill(
            store.tr_args("beaconProbeSummaryOk", &[("count", &ok_cnt.to_string())]),
            P::green_text(),
            P::green_soft(),
        ));
        if warn_cnt > 0 {
            left_hdr = left_hdr.child(semantic_pill(
                store.tr_args(
                    "beaconProbeSummaryWarn",
                    &[("count", &warn_cnt.to_string())],
                ),
                P::amber_text(),
                P::amber_soft(),
            ));
        }
        if down_cnt > 0 {
            left_hdr = left_hdr.child(semantic_pill(
                store.tr_args(
                    "beaconProbeSummaryDown",
                    &[("count", &down_cnt.to_string())],
                ),
                P::red_text(),
                P::red_soft(),
            ));
        }
        if let Some(days) = min_ssl_days {
            let (fg, bg) = if days <= 0 {
                (P::red_text(), P::red_soft())
            } else if days <= 14 {
                (P::amber_text(), P::amber_soft())
            } else {
                (P::ink2(), P::subtle())
            };
            left_hdr = left_hdr.child(semantic_pill(
                store.tr_args("beaconProbeSummarySsl", &[("days", &days.to_string())]),
                fg,
                bg,
            ));
        }
    }

    let mut header = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(left_hdr);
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
        return list.child(ui_card(24.0, R::MD).w_full().items_center().child(ui_txt(
            store.tr("beaconProbesEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        )));
    }

    let render_probe_card = |pr: &oarchat_protocol::MonitorProbeDto| {
        let is_pending = pr.status == "pending" || pr.bars.is_empty();
        let latency_txt = if is_pending {
            "—".to_string()
        } else {
            pr.latency_ms
                .map(|l| format!("{l:.1}\u{00A0}ms"))
                .unwrap_or_else(|| "—".to_string())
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
        let mut right_actions = ui_row(6.0).items_center().flex_shrink_0().child(badge);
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
                .tooltip(oarchat_tooltip(store.t("beaconProbeDeleteConfirm")))
                .child(tide_icon(I::Trash, 13.5, P::ink3())),
            );
        }
        let kind_badge = pr.probe_kind.trim().to_ascii_uppercase();
        let mut title_row =
            ui_row(6.0).items_center().flex_1().min_w(px(0.0)).child(
                ui_txt(pr.name.clone(), T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()).truncate(),
            );
        if !kind_badge.is_empty() {
            title_row = title_row.child(semantic_pill(kind_badge, P::accent(), P::accent_soft()));
        }

        let target_line =
            ui_txt(pr.target.clone(), T::MICRO, FontWeight::NORMAL, P::ink3()).truncate();
        let mut metrics_row = ui_row(10.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .child(ui_txt(latency_txt, T::MICRO, FontWeight::MEDIUM, P::ink2()).tabular_nums());
        if let Some(days) = pr.ssl_days_left {
            let (ssl_fg, ssl_bg) = if days <= 0 {
                (P::red_text(), P::red_soft())
            } else if days <= 14 {
                (P::amber_text(), P::amber_soft())
            } else {
                (P::ink2(), P::subtle())
            };
            metrics_row = metrics_row.child(semantic_pill(
                store.tr_args("beaconSslDays", &[("days", &days.to_string())]),
                ssl_fg,
                ssl_bg,
            ));
        }

        let history_axis = ui_row(8.0)
            .w_full()
            .justify_between()
            .child(ui_txt(
                store.tr("beaconProbeHistoryStart"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink4(),
            ))
            .child(ui_txt(
                store.tr("beaconProbeHistoryNow"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink4(),
            ));

        ui_card(14.0, R::MD)
            .flex_1()
            .min_w(px(0.0))
            .gap(px(8.0))
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(title_row)
                    .child(right_actions),
            )
            .child(target_line)
            .child(metrics_row)
            .child(
                ui_col(4.0)
                    .w_full()
                    .child(render_uptime_bars(&pr.bars))
                    .child(history_axis),
            )
    };

    if !is_compact && detail.probes.len() > 1 {
        for chunk in detail.probes.chunks(2) {
            let mut row = view().w_full().flex_row().items_stretch().gap(px(12.0));
            for pr in chunk {
                row = row.child(render_probe_card(pr));
            }
            if chunk.len() == 1 {
                row = row.child(view().flex_1().min_w(px(0.0)));
            }
            list = list.child(row);
        }
    } else {
        for pr in &detail.probes {
            list = list.child(render_probe_card(pr));
        }
    }
    list
}

fn render_alerts_section(
    store: ClientStore,
    vp: ViewportProfile,
    is_compact: bool,
    is_admin: bool,
) -> View {
    let mon = store.monitor;
    let vf = store.viewport_flags_memo.get();
    let incidents = mon.incidents.get();
    let rules = mon.rules.get();
    let alerts_err = mon.alerts_error.get();
    let alerts_loading = mon.alerts_loading.get();
    let alerts_loaded = mon.alerts_loaded.get();
    let af = mon.alert_filter.get();
    let sub_tab = mon.alerts_sub_tab.get();
    let node_filter = mon.alert_node_filter.get();

    let scoped_incidents: Vec<_> = incidents
        .iter()
        .filter(|i| {
            node_filter
                .as_ref()
                .is_none_or(|(nid, _)| i.node_id == *nid)
        })
        .cloned()
        .collect();
    let open_cnt = scoped_incidents
        .iter()
        .filter(|i| i.status == "open")
        .count();

    // Top sub-view segmented bar (`All` default | `Incidents` | `Rules`) + Batch Ack All
    let sub_view_row = ui_row(6.0)
        .items_center()
        .flex_wrap()
        .child(oarchat_filter_chip(
            "beacon-alerts-view-all",
            store.tr("beaconAlertsViewAll"),
            signal(sub_tab == "all"),
            vp,
            move || mon.alerts_sub_tab.set("all".to_string()),
        ))
        .child(oarchat_filter_chip(
            "beacon-alerts-view-inc",
            store.tr_args(
                "beaconAlertsViewIncidents",
                &[("count", &scoped_incidents.len().to_string())],
            ),
            signal(sub_tab == "incidents"),
            vp,
            move || mon.alerts_sub_tab.set("incidents".to_string()),
        ))
        .child(oarchat_filter_chip(
            "beacon-alerts-view-rules",
            store.tr_args(
                "beaconAlertsViewRules",
                &[("count", &rules.len().to_string())],
            ),
            signal(sub_tab == "rules"),
            vp,
            move || mon.alerts_sub_tab.set("rules".to_string()),
        ));

    let mut top_bar = ui_row(10.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(sub_view_row);
    if open_cnt > 1 && sub_tab != "rules" {
        let ack_node_scope = node_filter.as_ref().map(|(nid, _)| nid.clone());
        top_bar = top_bar.child(oarchat_button(
            "beacon-inc-ack-all",
            store.tr_args("beaconAckAllBtn", &[("count", &open_cnt.to_string())]),
            V::Secondary,
            vp,
            move || monitor_api::ack_all_open_incidents(store, ack_node_scope.clone()),
        ));
    }

    let mut af_row = ui_row(6.0).items_center().flex_wrap();
    if let Some((_, ref filter_name)) = node_filter {
        let chip_lbl = format!("{filter_name} ×");
        af_row = af_row.child(oarchat_filter_chip(
            "beacon-af-node-clear",
            chip_lbl,
            signal(true),
            vp,
            move || mon.alert_node_filter.set(None),
        ));
    }
    for (id, key, val) in [
        ("beacon-af-all", "beaconAlertFilterAll", "all"),
        ("beacon-af-open", "beaconAlertFilterOpen", "open"),
        ("beacon-af-acked", "beaconAlertFilterAcked", "acked"),
        ("beacon-af-muted", "beaconAlertFilterMuted", "muted"),
    ] {
        let sel = signal(af == val);
        let lbl = if val == "open" && open_cnt > 0 {
            format!("{} ({open_cnt})", store.tr(key))
        } else {
            store.tr(key)
        };
        af_row = af_row.child(oarchat_filter_chip(id, lbl, sel, vp, move || {
            mon.alert_filter.set(val.to_string());
        }));
    }

    let mut inc_col = ui_col(10.0).w_full().child(
        ui_row(10.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .child(ui_txt(
                store.tr("beaconAlertsActiveTitle"),
                T::SUBHEAD,
                FontWeight::SEMIBOLD,
                P::ink(),
            ))
            .child(af_row),
    );

    let has_alerts_err = alerts_err.is_some();
    if let Some(msg) = alerts_err {
        inc_col = inc_col.child(
            ui_card(14.0, R::MD)
                .test_id("beacon-alerts-error")
                .w_full()
                .bg(P::surface())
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

    let filtered_incidents: Vec<_> = incidents
        .iter()
        .filter(|i| {
            let status_ok = af == "all" || i.status == af;
            let host_ok = node_filter
                .as_ref()
                .is_none_or(|(nid, _)| i.node_id == *nid);
            status_ok && host_ok
        })
        .cloned()
        .collect();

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
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(tide_icon(I::CheckCircle, 16.0, P::green_text()))
                .child(ui_txt(
                    store.tr("beaconAlertsEmpty"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )),
        );
    } else if filtered_incidents.is_empty() && !has_alerts_err {
        inc_col = inc_col.child(ui_card(16.0, R::MD).w_full().items_center().child(ui_txt(
            store.tr("beaconAlertsFilteredEmpty"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        )));
    } else {
        let loc = store.locale.get_untracked();
        for inc in filtered_incidents {
            let iid_ack = inc.id.clone();
            let iid_mute = inc.id.clone();
            let iid_res = inc.id.clone();
            let nid = inc.node_id.clone();
            let nid_iss = inc.node_id.clone();
            let nname_iss = inc.node_name.clone();
            let title_iss = inc.title.clone();
            let detail_iss = inc.detail.clone();
            let is_acked = inc.status == "acked";
            let is_muted = inc.status == "muted";
            let stripe_col = if is_acked || is_muted {
                P::ink4()
            } else {
                match inc.severity.as_str() {
                    "crit" => P::red(),
                    "info" => P::accent(),
                    _ => P::amber(),
                }
            };
            let (sev_key, sev_fg, sev_bg) = match inc.severity.as_str() {
                "crit" => ("beaconSevCrit", P::red_text(), P::red_soft()),
                "info" => ("beaconSevInfo", P::accent(), P::accent_soft()),
                _ => ("beaconSevWarn", P::amber_text(), P::amber_soft()),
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

            // Quiet Precision action hierarchy: Ack is the primary workflow step (`V::Secondary`);
            // Inspect / Mute / Resolve step down to `V::Ghost` so 4 boxes never fight for focus.
            let actions = ui_row(6.0)
                .flex_wrap()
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
                    &format!("beacon-inc-inspect-{}", inc.id),
                    store.tr("beaconInspectNode"),
                    V::Ghost,
                    vp,
                    move || monitor_api::open_node_detail(store, nid.clone(), vf.is_compact_shell),
                ))
                .child(oarchat_button(
                    &format!("beacon-inc-mute-{}", inc.id),
                    store.tr(if is_muted {
                        "beaconUnmute"
                    } else {
                        "beaconMute1h"
                    }),
                    V::Ghost,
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
                    V::Ghost,
                    vp,
                    move || {
                        monitor_api::act_on_incident(store, iid_res.clone(), "resolve");
                    },
                ))
                .child(oarchat_button(
                    &format!("beacon-inc-issue-{}", inc.id),
                    store.tr("issuesEscalateToIssue"),
                    V::Ghost,
                    vp,
                    move || {
                        crate::issues_api::open_escalate_from_beacon(
                            store,
                            nid_iss.clone(),
                            nname_iss.clone(),
                            title_iss.clone(),
                            detail_iss.clone(),
                        );
                    },
                ));

            let mut head_row = ui_row(6.0)
                .items_center()
                .flex_wrap()
                .child(semantic_pill(store.tr(sev_key), sev_fg, sev_bg))
                .child(ui_txt(
                    inc.node_name.clone(),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ));
            if is_acked {
                head_row = head_row.child(semantic_pill(
                    store.tr("beaconAckedBadge"),
                    P::green_text(),
                    P::green_soft(),
                ));
            } else if is_muted {
                head_row = head_row.child(semantic_pill(
                    store.tr("beaconMutedBadge"),
                    P::ink2(),
                    P::well(),
                ));
            }
            if let Some(ref ch) = inc.channel_name
                && !ch.trim().is_empty()
            {
                head_row = head_row.child(semantic_pill(
                    format!("#{ch}"),
                    P::accent(),
                    P::accent_soft(),
                ));
            }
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
                view()
                    .w_full()
                    .rounded(px(R::MD))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .flex_row()
                    .items_stretch()
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(3.0))
                            .my(px(10.0))
                            .rounded(px(2.0))
                            .bg(stripe_col),
                    )
                    .child(
                        ui_col(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .p(px(14.0))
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
                    ),
            );
        }
    }

    let rules_card: View = if rules.is_empty() {
        view()
            .w_full()
            .p(px(18.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .items_center()
            .child(ui_txt(
                store.tr("beaconRulesEmpty"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ))
    } else if is_compact {
        let mut card = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden();
        let rules_len = rules.len();
        for (r_idx, r) in rules.into_iter().enumerate() {
            let rid = r.id.clone();
            let rule_for_edit = r.clone();
            let rid_del = r.id.clone();
            let rname_del = r.name.clone();
            let checked = signal(r.enabled);
            let ch_lbl = r
                .channel_name
                .as_deref()
                .map(str::trim)
                .filter(|c| !c.is_empty())
                .map(|c| format!("#{c}"))
                .unwrap_or_else(|| {
                    if r.channel_redacted {
                        store.tr("beaconPrivateChannelRedacted")
                    } else {
                        store.tr("beaconRuleChannelUnbound")
                    }
                });
            let th_lbl = format_rule_threshold(store, &r.metric_kind, r.threshold);
            let dur_lbl = if r.duration_secs <= 0 {
                store.tr("beaconRuleImmediate")
            } else {
                format!("{} {}s", store.tr("beaconRuleDuration"), r.duration_secs)
            };
            let cd_lbl = store.tr_args(
                "beaconRuleCooldownShort",
                &[("secs", &r.cooldown_secs.to_string())],
            );
            let sub = format!(
                "{} {} · {} · {} · {}",
                store.tr("beaconRuleThreshold"),
                th_lbl,
                dur_lbl,
                cd_lbl,
                ch_lbl
            );
            let (rsev_key, rsev_fg, rsev_bg) = match r.severity.as_str() {
                "crit" => ("beaconSevCrit", P::red_text(), P::red_soft()),
                "info" => ("beaconSevInfo", P::accent(), P::accent_soft()),
                _ => ("beaconSevWarn", P::amber_text(), P::amber_soft()),
            };
            let mut row = ui_row(10.0)
                .w_full()
                .px(px(14.0))
                .py(px(11.0))
                .items_center()
                .justify_between()
                .child(
                    ui_col(3.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .flex_wrap()
                                .child(
                                    ui_txt(
                                        r.name.clone(),
                                        T::SUBHEAD,
                                        FontWeight::SEMIBOLD,
                                        P::ink(),
                                    )
                                    .truncate(),
                                )
                                .child(semantic_pill(store.tr(rsev_key), rsev_fg, rsev_bg)),
                        )
                        .child(
                            ui_txt(sub, T::MICRO, FontWeight::NORMAL, P::ink3())
                                .tabular_nums()
                                .truncate(),
                        ),
                );
            if is_admin {
                let btn_sz = if vp.is_touch { 44.0 } else { 28.0 };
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
                        .tooltip(oarchat_tooltip(store.t("beaconEditRule")))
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
                        .tooltip(oarchat_tooltip(store.t("beaconDeleteRule")))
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
            if r_idx + 1 < rules_len {
                row = row.border_b_1().border_color(P::line());
            }
            card = card.child(row);
        }
        card
    } else {
        // Desktop aligned 6-column Alert Rules table
        let tbl_hdr = ui_row(8.0)
            .w_full()
            .min_w(px(740.0))
            .px(px(14.0))
            .py(px(9.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .child(
                ui_txt(
                    store.tr("beaconRuleColName"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .flex_1()
                .min_w(px(170.0)),
            )
            .child(
                ui_txt(
                    store.tr("beaconRuleColSeverity"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .w(px(72.0)),
            )
            .child(
                ui_txt(
                    store.tr("beaconRuleColCondition"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .w(px(184.0)),
            )
            .child(
                ui_txt(
                    store.tr("beaconRuleColCooldown"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .w(px(88.0)),
            )
            .child(
                ui_txt(
                    store.tr("beaconRuleColChannel"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .w(px(116.0)),
            )
            .child(
                ui_txt(
                    store.tr("beaconRuleColStatus"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .w(px(120.0))
                .text_right(),
            );

        let rules_len = rules.len();
        let mut tbl = ui_col(0.0).w_full().min_w(px(740.0)).child(tbl_hdr);
        for (r_idx, r) in rules.into_iter().enumerate() {
            let rid = r.id.clone();
            let rule_for_edit = r.clone();
            let rid_del = r.id.clone();
            let rname_del = r.name.clone();
            let checked = signal(r.enabled);
            let th_lbl = format_rule_threshold(store, &r.metric_kind, r.threshold);
            let dur_lbl = if r.duration_secs <= 0 {
                store.tr("beaconRuleImmediate")
            } else {
                format!("{} {}s", store.tr("beaconRuleDuration"), r.duration_secs)
            };
            let cond_txt = format!(
                "{} {} · {}",
                store.tr("beaconRuleThreshold"),
                th_lbl,
                dur_lbl
            );
            let cd_lbl = store.tr_args(
                "beaconRuleCooldownShort",
                &[("secs", &r.cooldown_secs.to_string())],
            );
            let (rsev_key, rsev_fg, rsev_bg) = match r.severity.as_str() {
                "crit" => ("beaconSevCrit", P::red_text(), P::red_soft()),
                "info" => ("beaconSevInfo", P::accent(), P::accent_soft()),
                _ => ("beaconSevWarn", P::amber_text(), P::amber_soft()),
            };
            let ch_el: AnyElement = if let Some(ref c) = r.channel_name
                && !c.trim().is_empty()
            {
                semantic_pill(format!("#{c}"), P::accent(), P::accent_soft()).into_element()
            } else if r.channel_redacted {
                semantic_pill(
                    store.tr("beaconPrivateChannelRedacted"),
                    P::ink2(),
                    P::well(),
                )
                .into_element()
            } else {
                ui_txt(
                    store.tr("beaconRuleChannelUnbound"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .truncate()
                .into_element()
            };
            let status_cell: AnyElement = if is_admin {
                ui_row(6.0)
                    .w(px(120.0))
                    .items_center()
                    .justify_end()
                    .child(
                        ui_pressable(&format!("beacon-rule-edit-{}", r.id), move || {
                            mon.open_edit_rule_modal(&rule_for_edit);
                        })
                        .min_w(px(28.0))
                        .min_h(px(28.0))
                        .px(px(5.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(P::subtle()))
                        .tooltip(oarchat_tooltip(store.t("beaconEditRule")))
                        .child(tide_icon(I::Edit, 13.5, P::ink2())),
                    )
                    .child(
                        ui_pressable(&format!("beacon-rule-del-{}", r.id), move || {
                            mon.modal.set(MonitorModal::ConfirmDeleteRule {
                                rule_id: rid_del.clone(),
                                rule_name: rname_del.clone(),
                            });
                        })
                        .min_w(px(28.0))
                        .min_h(px(28.0))
                        .px(px(5.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(P::red_soft()))
                        .tooltip(oarchat_tooltip(store.t("beaconDeleteRule")))
                        .child(tide_icon(I::Trash, 13.5, P::ink3())),
                    )
                    .child(oarchat_switch(
                        &format!("beacon-rule-sw-{}", r.id),
                        checked,
                        move |next| monitor_api::toggle_alert_rule(store, rid.clone(), next),
                    ))
                    .into_element()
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
                view()
                    .w(px(120.0))
                    .flex_row()
                    .justify_end()
                    .child(semantic_pill(lbl, fg, bg))
                    .into_element()
            };

            let mut row = ui_row(8.0)
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .items_center()
                .hover(|s| s.bg(P::subtle()))
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(170.0))
                        .child(
                            ui_txt(r.name.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        )
                        .child(
                            ui_txt(
                                r.metric_kind.clone(),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .truncate(),
                        ),
                )
                .child(view().w(px(72.0)).child(semantic_pill(
                    store.tr(rsev_key),
                    rsev_fg,
                    rsev_bg,
                )))
                .child(
                    ui_txt(cond_txt, T::MICRO, FontWeight::MEDIUM, P::ink2())
                        .w(px(184.0))
                        .tabular_nums()
                        .truncate(),
                )
                .child(
                    ui_txt(cd_lbl, T::MICRO, FontWeight::NORMAL, P::ink3())
                        .w(px(88.0))
                        .tabular_nums()
                        .truncate(),
                )
                .child(view().w(px(116.0)).child(ch_el))
                .child(status_cell);
            if r_idx + 1 < rules_len {
                row = row.border_b_1().border_color(P::line());
            }
            tbl = tbl.child(row);
        }

        view()
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(
                scroll()
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(tbl),
            )
    };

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
    // On Desktop Alerts, `beacon-add-rule-btn` lives in the top header as the sole `V::Primary` CTA.
    if is_admin && vf.is_compact_shell {
        rules_header = rules_header.child(oarchat_button(
            "beacon-add-rule-btn",
            store.tr("beaconAddRule"),
            V::Secondary,
            vp,
            move || mon.open_add_rule_modal(),
        ));
    }

    let mut root = ui_col(16.0).w_full().child(top_bar);
    if sub_tab != "rules" {
        root = root.child(inc_col);
    }
    if sub_tab != "incidents" {
        root = root.child(ui_col(10.0).w_full().child(rules_header).child(rules_card));
    }
    root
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

fn parse_legacy_fleet_counts(summary: &str) -> Option<(u32, u32, u32, u32)> {
    // Back-compat parser for legacy English fleet summary cards:
    // "{online} online · {warn} elevated load · {offline} offline across {total} monitored server(s)"
    let (p1, rest) = summary.split_once(" online")?;
    let online: u32 = p1.trim().parse().ok()?;
    let after_dot1 = rest.split_once('·')?.1;
    let (p2, rest2) = after_dot1.split_once(" elevated")?;
    let warn: u32 = p2.trim().parse().ok()?;
    let after_dot2 = rest2.split_once('·')?.1;
    let (p3, rest3) = after_dot2.split_once(" offline")?;
    let offline: u32 = p3.trim().parse().ok()?;
    let after_across = rest3.split_once("across ")?.1;
    let total: u32 = after_across.split_whitespace().next()?.parse().ok()?;
    Some((online, warn, offline, total))
}

fn localize_beacon_card_badge(store: ClientStore, raw: &str) -> String {
    match raw.trim().to_ascii_uppercase().as_str() {
        "HEALTHY" | "ONLINE" => store.tr("beaconCardStatusHealthy"),
        "WARN" | "WARNING" => store.tr("beaconStatusWarn"),
        "OFFLINE" => store.tr("beaconStatusOffline"),
        "PENDING" => store.tr("beaconStatusPending"),
        "CRITICAL" | "CRIT" => store.tr("beaconSevCrit"),
        "CONTAINER" => store.tr("beaconCardBadgeContainer"),
        "PROBE" => store.tr("beaconCardBadgeProbe"),
        "SSL" => store.tr("beaconCardBadgeSsl"),
        _ => raw.to_string(),
    }
}

fn localize_beacon_group_key(store: ClientStore, group_key: &str) -> String {
    match group_key {
        "prod" => store.tr("beaconFilterProd"),
        "db" => store.tr("beaconFilterDb"),
        "edge" => store.tr("beaconFilterEdge"),
        _ => store.tr("beaconFilterGeneral"),
    }
}

pub(crate) fn render_monitor_card_view(
    store: ClientStore,
    card: &MonitorCardDto,
    touch: bool,
) -> View {
    use crate::stream_cards::{
        ShareCardTone, share_card_footer, share_card_footer_link, share_card_metric_bar_tile,
        share_card_palette, share_card_redacted, share_card_shell, share_card_stat_tile,
        share_card_status_pill,
    };

    // Defense in depth: strictly hide telemetry when Guest or redacted!
    if card.redacted || store.is_workspace_guest() {
        return share_card_redacted(
            "monitor-card-redacted",
            store.tr("beaconCardRedactedTitle"),
            store.tr("beaconCardRedactedSub"),
        );
    }

    let tone = match card.severity.as_str() {
        "crit" => ShareCardTone::Danger,
        "warn" => ShareCardTone::Warning,
        "ok" => ShareCardTone::Success,
        _ => ShareCardTone::Accent,
    };
    let pal = share_card_palette(tone);
    let node_id = card.node_id.clone();
    let target_tab = card.target_tab.clone();
    let is_alert = card.card_kind == "alert";
    let is_fleet = card.card_kind == "fleet_summary";
    let fleet_counts = if is_fleet {
        match (
            card.online_count,
            card.warn_count,
            card.offline_count,
            card.total_count,
        ) {
            (Some(on), Some(wn), Some(off), Some(tot)) => Some((on, wn, off, tot)),
            _ => parse_legacy_fleet_counts(&card.summary),
        }
    } else {
        None
    };

    let (title_text, title_sub) = if let Some((online, _, _, total)) = fleet_counts {
        (
            store.tr("beaconCardFleetTitle"),
            Some(format!("{online}/{total}")),
        )
    } else if card.card_kind == "snapshot"
        && let Some(ref name) = card.node_name
        && !name.trim().is_empty()
    {
        (name.clone(), card.region.clone())
    } else {
        (card.title.clone(), None)
    };

    let lead_icon = if is_alert {
        I::AlertTriangle
    } else {
        I::Server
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
    if let Some(sub) = title_sub
        && !sub.trim().is_empty()
    {
        title_wrap = title_wrap.child(
            ui_txt(sub, 12.0, FontWeight::SEMIBOLD, P::ink3())
                .tabular_nums()
                .flex_shrink_0(),
        );
    }

    let badge_pill = if let Some((online, warn, offline, total)) = fleet_counts {
        if offline > 0 {
            Some(share_card_status_pill(
                store.tr_args(
                    "beaconCardStatusOfflineCount",
                    &[("count", &offline.to_string())],
                ),
                ShareCardTone::Danger,
                None,
                true,
            ))
        } else if warn > 0 {
            Some(share_card_status_pill(
                store.tr_args("beaconCardStatusWarnCount", &[("count", &warn.to_string())]),
                ShareCardTone::Warning,
                None,
                true,
            ))
        } else if total > 0 && online == 0 {
            Some(share_card_status_pill(
                store.tr("beaconStatusPending"),
                ShareCardTone::Accent,
                None,
                true,
            ))
        } else {
            Some(share_card_status_pill(
                store.tr("beaconCardStatusHealthy"),
                ShareCardTone::Success,
                None,
                true,
            ))
        }
    } else if card.card_kind == "snapshot"
        && card.badge.as_deref().is_some_and(|s| !s.trim().is_empty())
    {
        // Snapshot status pills localize directly from structured `severity` so a card shared
        // from a zh-CN client renders cleanly in English (and vice versa) with zero CJK leakage.
        let status_label = match card.severity.as_str() {
            "crit" => store.tr("beaconStatusOffline"),
            "warn" => store.tr("beaconStatusWarn"),
            "ok" => store.tr("beaconCardStatusHealthy"),
            _ => store.tr("beaconStatusPending"),
        };
        Some(share_card_status_pill(status_label, tone, None, true))
    } else {
        card.badge
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|raw| {
                share_card_status_pill(localize_beacon_card_badge(store, raw), tone, None, true)
            })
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

    if let Some((online, warn, offline, _total)) = fleet_counts {
        let stats = ui_row(7.0)
            .w_full()
            .child(share_card_stat_tile(
                store.tr("beaconStatusOnline"),
                Some(if online > 0 { P::green() } else { P::ink4() }),
                online.to_string(),
                if online > 0 { P::ink() } else { P::ink3() },
                if online > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                0.0,
            ))
            .child(share_card_stat_tile(
                store.tr("beaconStatusWarn"),
                Some(if warn > 0 { P::amber() } else { P::ink4() }),
                warn.to_string(),
                if warn > 0 { P::amber_text() } else { P::ink3() },
                if warn > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                0.0,
            ))
            .child(share_card_stat_tile(
                store.tr("beaconStatusOffline"),
                Some(if offline > 0 { P::red() } else { P::ink4() }),
                offline.to_string(),
                if offline > 0 {
                    P::red_text()
                } else {
                    P::ink3()
                },
                if offline > 0 {
                    FontWeight::BOLD
                } else {
                    FontWeight::SEMIBOLD
                },
                0.0,
            ));
        body = body.child(stats);
    } else if card.cpu_pct.is_some() || card.ram_pct.is_some() || card.disk_pct.is_some() {
        if is_alert && !card.summary.trim().is_empty() {
            body = body.child(
                text(card.summary.clone())
                    .text_size(px(12.0))
                    .line_height(px(18.0))
                    .text_color(P::ink2()),
            );
        }
        let metric_colors = |pct: f64| -> (AdaptiveColor, AdaptiveColor) {
            if pct >= 90.0 {
                (P::red(), P::red_text())
            } else if pct >= 80.0 {
                (P::amber(), P::amber_text())
            } else {
                (P::accent(), P::ink())
            }
        };
        let mut grid = view().w_full().flex_row().flex_wrap().gap(px(6.0));
        if let Some(cpu) = card.cpu_pct {
            let (bc, vc) = metric_colors(cpu);
            grid = grid.child(share_card_metric_bar_tile(
                store.tr("beaconMetricCpu"),
                format!("{cpu:.0}%"),
                Some(cpu),
                bc,
                vc,
                None,
            ));
        }
        if let Some(ram) = card.ram_pct {
            let (bc, vc) = metric_colors(ram);
            grid = grid.child(share_card_metric_bar_tile(
                store.tr("beaconMetricRam"),
                format!("{ram:.0}%"),
                Some(ram),
                bc,
                vc,
                None,
            ));
        }
        if let Some(disk) = card.disk_pct {
            let (bc, vc) = metric_colors(disk);
            grid = grid.child(share_card_metric_bar_tile(
                store.tr("beaconMetricDisk"),
                format!("{disk:.0}%"),
                Some(disk),
                bc,
                vc,
                None,
            ));
        }
        if let Some(net_in) = card.net_in_mbps {
            grid = grid.child(share_card_metric_bar_tile(
                store.tr("beaconCardMetricNetIn"),
                format!("{net_in:.0}"),
                None,
                P::accent(),
                P::ink(),
                Some("Mbps"),
            ));
        }
        body = body.child(grid);
    } else if !card.summary.trim().is_empty() {
        body = body.child(
            text(card.summary.clone())
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        );
    }

    let footer_meta = if let Some((_, _, _, total)) = fleet_counts {
        if total == 1 {
            store.tr("beaconCardFleetMetaSingle")
        } else {
            store.tr_args(
                "beaconCardFleetMetaPlural",
                &[("count", &total.to_string())],
            )
        }
    } else if is_alert {
        let mut parts = vec![store.tr("beaconCardAlertMeta")];
        if let Some(ref nn) = card.node_name
            && !nn.trim().is_empty()
        {
            parts.push(nn.clone());
        }
        if let Some(ref reg) = card.region
            && !reg.trim().is_empty()
        {
            parts.push(reg.clone());
        }
        parts.join(" · ")
    } else {
        let mut parts = Vec::new();
        if let Some(ref gk) = card.group_key {
            parts.push(localize_beacon_group_key(store, gk));
        }
        if let Some(cnt) = card.container_count {
            parts.push(if cnt == 1 {
                store.tr("beaconCardContainersRunningSingle")
            } else {
                store.tr_args(
                    "beaconCardContainersRunning",
                    &[("count", &cnt.to_string())],
                )
            });
        }
        if parts.is_empty() {
            store.tr("beaconCardSnapshotMeta")
        } else {
            parts.join(" · ")
        }
    };

    let (cta_label, link_tone) = match target_tab.as_deref() {
        Some("alerts") => (store.tr("beaconCardViewAlerts"), tone),
        Some("node") => (store.tr("beaconCardViewNode"), ShareCardTone::Accent),
        _ => (store.tr("beaconCardOpenBeacon"), ShareCardTone::Accent),
    };

    let open_link = share_card_footer_link(
        "monitor-card-open-beacon",
        cta_label,
        link_tone,
        touch,
        move || {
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
                        ov.as_ref().is_none_or(|o| {
                            o.nodes.is_empty() || !o.nodes.iter().any(|n| n.id == nid)
                        })
                    })
                });
            batch(|| {
                // Open Beacon first so offline demo seeding and mobile_node_open reset happen
                // before applying the card's target route/node state.
                store.open_workspace_app(WorkspaceAppId::Beacon);
                mon.dismiss_popovers();
                if let Some(ref nid) = node_id {
                    let switching = mon
                        .node_detail
                        .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id != *nid));
                    let auto_period = mon.overview.with_untracked(|ov| {
                        let node = ov.as_ref()?.nodes.iter().find(|n| n.id == *nid)?;
                        if node.status != "offline" {
                            return None;
                        }
                        let last_seen = node.last_seen_at?;
                        let age_secs = (Utc::now() - last_seen).num_seconds().max(0);
                        let cur = mon.period.get_untracked();
                        monitor_api::smart_offline_period_for_age(age_secs, &cur)
                    });
                    mon.active_node_id.set(Some(nid.clone()));
                    mon.chart_hover_idx.set(None);
                    if switching {
                        mon.node_detail.set(None);
                        mon.detail_error.set(None);
                        mon.docker_abnormal_only.set(false);
                        mon.mobile_specs_expanded.set(false);
                    }
                    if target == Some("node") {
                        if let Some(next_p) = auto_period {
                            mon.period.set(next_p.to_string());
                            mon.auto_period_hint.set(true);
                        } else {
                            mon.auto_period_hint.set(false);
                        }
                    }
                }
                match target {
                    Some("alerts") => {
                        mon.mobile_node_open.set(false);
                        mon.alert_node_filter.set(None);
                        mon.alerts_sub_tab.set("all".to_string());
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
        },
    );

    body = body.child(share_card_footer(footer_meta, open_link));
    share_card_shell(
        "monitor-card-live",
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
                online_count: None,
                warn_count: None,
                offline_count: None,
                total_count: None,
                group_key: None,
                container_count: None,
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
                online_count: None,
                warn_count: None,
                offline_count: None,
                total_count: None,
                group_key: None,
                container_count: None,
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
                online_count: None,
                warn_count: None,
                offline_count: None,
                total_count: None,
                group_key: None,
                container_count: None,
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

        // 1. Period switcher is NOT a placebo on Fleet; General group filter exists on desktop
        assert!(
            app.screen()
                .layout("id:beacon-period-30d")
                .expect("query fleet period switcher")
                .is_none(),
            "period switcher must not render as a placebo on Fleet tab"
        );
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

        // 4. Node detail: 30d period switcher renders on Metrics, Docker pills, Probe delete, Edit node
        app.press("id:beacon-tab-node").expect("open NodeDetail");
        app.wait_for("id:beacon-detail-edit")
            .expect("Edit Server button rendered");
        app.wait_for("id:beacon-period-30d")
            .expect("30d period button rendered on Node Detail Metrics");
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
                        online_count: None,
                        warn_count: None,
                        offline_count: None,
                        total_count: None,
                        group_key: None,
                        container_count: None,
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

    #[test]
    fn beacon_redesign_offline_honest_metrics_equal_grid_and_mobile_primary_tabs() {
        // 1. Desktop (1280x820) with 2 offline nodes:
        //    - Shows "—" instead of fake 0.0% CPU / fake offline peak node
        //    - Shows Last seen relative timestamp instead of duplicate Offline label
        //    - Renders equal-height 2-col responsive grid spanning flush with toolbar right edge
        #[component]
        fn BeaconOfflineDesktopFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            store.viewport_height.set(820.0);
            let ws_id = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws_id);
            store.monitor.overview.update(|ov| {
                if let Some(o) = ov {
                    o.nodes.truncate(2);
                    for (idx, n) in o.nodes.iter_mut().enumerate() {
                        n.id = if idx == 0 {
                            "ap-hk-api-01".to_string()
                        } else {
                            "us-va-db-01".to_string()
                        };
                        n.name = n.id.clone();
                        n.status = "offline".to_string();
                        n.cpu_pct = 0.0;
                        n.ram_pct = 0.0;
                        n.ram_used_gb = 0.0;
                        n.net_in_mbps = 0.0;
                        n.net_out_mbps = 0.0;
                        n.container_count = 0;
                        n.latency_ms = None;
                        n.spark_cpu.clear();
                        n.last_seen_at = Some(Utc::now() - chrono::Duration::minutes(28));
                        n.disk_pct = if idx == 0 { 54.0 } else { 76.0 };
                    }
                    monitor_api::recompute_overview_summary(o);
                }
            });
            monitor_pane_view(store)
        }

        let mut dcfg = EngineConfig::new(windowed_root::<BeaconOfflineDesktopFixture>());
        dcfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut dapp = Headless::start(dcfg).expect("start BeaconOfflineDesktopFixture");
        dapp.wait_for("id:beacon-host-card-ap-hk-api-01")
            .expect("first offline host card");
        dapp.wait_for("id:beacon-host-card-us-va-db-01")
            .expect("second offline host card");

        let dtexts = dapp.screen().texts().join(" ");
        assert!(
            dtexts.contains("No online telemetry") && !dtexts.contains("Peak us-va-db-01"),
            "all-offline fleet must show honest empty telemetry instead of fake offline peak: {dtexts}"
        );
        assert!(
            dtexts.contains("Last seen 28m ago"),
            "offline card must display relative last_seen_at timestamp: {dtexts}"
        );

        let pane_b = dapp
            .screen()
            .layout("id:beacon-monitor-pane")
            .unwrap()
            .expect("pane bounds")
            .bounds;
        let c1_b = dapp
            .screen()
            .layout("id:beacon-host-card-ap-hk-api-01")
            .unwrap()
            .expect("card 1 bounds")
            .bounds;
        let c2_b = dapp
            .screen()
            .layout("id:beacon-host-card-us-va-db-01")
            .unwrap()
            .expect("card 2 bounds")
            .bounds;
        assert!(
            (c1_b.origin.y.0 - c2_b.origin.y.0).abs() <= 0.5,
            "2-col cards must align on the same row (c1={c1_b:?}, c2={c2_b:?})"
        );
        assert!(
            (c1_b.size.height.0 - c2_b.size.height.0).abs() <= 0.5,
            "cards in the same row must have equal height (c1={c1_b:?}, c2={c2_b:?})"
        );
        assert!(
            ((c2_b.origin.x.0 + c2_b.size.width.0)
                - (pane_b.origin.x.0 + pane_b.size.width.0 - 24.0))
                .abs()
                <= 2.5,
            "trailing card must align flush with right padding instead of dead whitespace (c2={c2_b:?}, pane={pane_b:?})"
        );

        // 2. Mobile (375x812): Alerts primary segment & search bar are visible inside viewport!
        #[component]
        fn BeaconMobileRedesignFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            store.viewport_height.set(812.0);
            let ws_id = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws_id);
            monitor_pane_view(store)
        }

        let mut mcfg = EngineConfig::new(windowed_root::<BeaconMobileRedesignFixture>());
        mcfg.viewport = Size::new(Points(375.0), Points(812.0));
        let mut mapp = Headless::start(mcfg).expect("start BeaconMobileRedesignFixture");
        mapp.wait_for("id:beacon-mob-tab-fleet")
            .expect("mobile primary Fleet segment");
        mapp.wait_for("id:beacon-mob-pill-alerts")
            .expect("mobile primary Alerts segment");
        mapp.wait_for("id:beacon-fleet-search")
            .expect("mobile search input available");
        mapp.wait_for("id:beacon-kpi-alerts")
            .expect("mobile 2x2 Alerts KPI visible");

        let alerts_seg_b = mapp
            .screen()
            .layout("id:beacon-mob-pill-alerts")
            .unwrap()
            .expect("mobile alerts segment bounds")
            .bounds;
        assert!(
            alerts_seg_b.origin.x.0 >= 0.0
                && alerts_seg_b.origin.x.0 + alerts_seg_b.size.width.0 <= 375.5,
            "Mobile Alerts tab must fit completely inside 375px viewport (got {alerts_seg_b:?})"
        );
    }

    #[test]
    fn beacon_node_detail_subtabs_alerts_batch_ack_edit_rule_and_mobile_l4_specs() {
        // 1. Unit checks: smart offline period selection + local-timezone chart label formatter
        assert_eq!(
            monitor_api::smart_offline_period_for_age(4 * 60, "1h"),
            None
        );
        assert_eq!(
            monitor_api::smart_offline_period_for_age(3 * 3600, "1h"),
            Some("6h")
        );
        assert_eq!(
            monitor_api::smart_offline_period_for_age(6 * 3600, "1h"),
            Some("24h")
        );
        assert_eq!(
            monitor_api::smart_offline_period_for_age(3 * 86_400, "1h"),
            Some("7d")
        );
        assert_eq!(
            monitor_api::smart_offline_period_for_age(10 * 86_400, "24h"),
            Some("30d")
        );
        let sample_ts = Utc::now();
        let sample_pt = oarchat_protocol::MonitorMetricPointDto {
            ts: sample_ts,
            label: "00:00".to_string(),
            cpu_pct: 42.0,
            load_1: 1.5,
            ram_pct: 60.0,
            swap_pct: 2.0,
            net_in_mbps: 10.0,
            net_out_mbps: 5.0,
            disk_read_mbps: 8.0,
            disk_write_mbps: 4.0,
        };
        let expected_1h = sample_ts
            .with_timezone(&chrono::Local)
            .format("%H:%M")
            .to_string();
        let expected_7d = sample_ts
            .with_timezone(&chrono::Local)
            .format("%m-%d %H:%M")
            .to_string();
        assert_eq!(
            charts::format_chart_local_label(&sample_pt, "1h"),
            expected_1h
        );
        assert_eq!(
            charts::format_chart_local_label(&sample_pt, "7d"),
            expected_7d
        );
        let gap_series = vec![
            oarchat_protocol::MonitorMetricPointDto {
                ts: sample_ts - chrono::Duration::hours(24),
                ..sample_pt.clone()
            },
            oarchat_protocol::MonitorMetricPointDto {
                ts: sample_ts - chrono::Duration::hours(6),
                ..sample_pt.clone()
            },
        ];
        assert!(
            charts::compute_outage_gap_ratio(&gap_series, "24h", true, sample_ts)
                .is_some_and(|r| (0.20..=0.30).contains(&r)),
            "6h trailing outage inside 24h window must compute ~0.25 outage gap ratio"
        );
        assert_eq!(
            charts::compute_outage_gap_ratio(&gap_series, "24h", false, sample_ts),
            None
        );

        // 2. Desktop Node Detail offline empty window, host-scoped header, host alerts strip,
        //    Docker/Procs/Probes subtabs, Alerts sub-view/Ack All, and EditRule bound metric
        #[component]
        fn BeaconNodeDetailAndSubtabsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            store.viewport_height.set(860.0);
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.rules.update(|list| {
                if let Some(r) = list.iter_mut().find(|r| r.id == "mrule-offline") {
                    r.channel_id = None;
                    r.channel_name = None;
                    r.channel_redacted = true;
                }
            });
            store.monitor.overview.update(|ov| {
                if let Some(o) = ov
                    && let Some(n) = o.nodes.iter_mut().find(|n| n.id == "node-prod-edge-eu-02")
                {
                    n.alert_channel_id = None;
                    n.alert_channel_redacted = true;
                }
            });

            // Configure offline node with empty 1h window, 2 containers (1 running, 1 abnormal),
            // 2 processes, and 2 probes (1 healthy, 1 down).
            store.monitor.section.set(MonitorSection::NodeDetail);
            store
                .monitor
                .active_node_id
                .set(Some("node-prod-edge-eu-02".to_string()));
            let mut off_node = store
                .monitor
                .overview
                .get_untracked()
                .unwrap()
                .nodes
                .into_iter()
                .find(|n| n.id == "node-prod-edge-eu-02")
                .unwrap();
            off_node.last_seen_at = Some(Utc::now() - chrono::Duration::hours(6));
            store
                .monitor
                .node_detail
                .set(Some(oarchat_protocol::MonitorNodeDetailResponse {
                    node: off_node,
                    period: "1h".to_string(),
                    series: Vec::new(),
                    partitions: vec![
                        oarchat_protocol::MonitorDiskPartitionDto {
                            mount: "/".into(),
                            fs: "ext4".into(),
                            used_gb: 190.0,
                            total_gb: 350.0,
                            pct: 54.0,
                        },
                        oarchat_protocol::MonitorDiskPartitionDto {
                            mount: "/var/lib/data".into(),
                            fs: "xfs".into(),
                            used_gb: 81.0,
                            total_gb: 150.0,
                            pct: 46.0,
                        },
                    ],
                    containers: vec![
                        oarchat_protocol::MonitorContainerDto {
                            container_id: "c-ok".into(),
                            name: "edge-caddy".into(),
                            image: "caddy:2".into(),
                            status: "running".into(),
                            cpu_pct: 4.5,
                            mem_used_mb: 120.0,
                            mem_limit_mb: 512.0,
                            net_in_mbps: 12.0,
                            net_out_mbps: 10.0,
                            uptime_text: "14d".into(),
                            restart_count: 0,
                        },
                        oarchat_protocol::MonitorContainerDto {
                            container_id: "c-bad".into(),
                            name: "edge-worker".into(),
                            image: "worker:v2".into(),
                            status: "oomkilled".into(),
                            cpu_pct: 0.0,
                            mem_used_mb: 512.0,
                            mem_limit_mb: 512.0,
                            net_in_mbps: 0.0,
                            net_out_mbps: 0.0,
                            uptime_text: "Exited (137)".into(),
                            restart_count: 4,
                        },
                    ],
                    processes: vec![
                        oarchat_protocol::MonitorProcessDto {
                            pid: 101,
                            command: "nginx-worker".into(),
                            user: "www-data".into(),
                            cpu_pct: 42.0,
                            mem_pct: 5.0,
                            rss_mb: 128.0,
                            state: "R".into(),
                        },
                        oarchat_protocol::MonitorProcessDto {
                            pid: 202,
                            command: "postgres-main".into(),
                            user: "postgres".into(),
                            cpu_pct: 12.0,
                            mem_pct: 64.0,
                            rss_mb: 2048.0,
                            state: "S".into(),
                        },
                    ],
                    probes: vec![
                        oarchat_protocol::MonitorProbeDto {
                            id: "pr-ok".into(),
                            name: "Edge HTTPS".into(),
                            target: "https://edge.example.com/healthz".into(),
                            probe_kind: "https".into(),
                            latency_ms: Some(14.0),
                            uptime_pct: 99.98,
                            ssl_days_left: Some(60),
                            status: "ok".into(),
                            bars: vec![1; 24],
                        },
                        oarchat_protocol::MonitorProbeDto {
                            id: "pr-down".into(),
                            name: "Origin TCP".into(),
                            target: "origin.example.com:5432".into(),
                            probe_kind: "tcp".into(),
                            latency_ms: None,
                            uptime_pct: 82.0,
                            ssl_days_left: Some(5),
                            status: "down".into(),
                            bars: vec![1, 1, 0, 0],
                        },
                    ],
                }));
            let period_probe =
                computed(move || format!("cur-period:{}", store.monitor.period.get()));
            let open_probe =
                computed(move || format!("open-inc:{}", store.monitor.active_incident_count()));
            let offline_rule_probe = computed(move || {
                store.monitor.rules.with(|list| {
                    list.iter()
                        .find(|r| r.id == "mrule-offline")
                        .map(|r| format!("offline-rule:{:.0}:{}", r.threshold, r.channel_redacted))
                        .unwrap_or_default()
                })
            });
            let offline_node_probe = computed(move || {
                store.monitor.overview.with(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == "node-prod-edge-eu-02"))
                        .map(|n| format!("edge-node:{}:{}", n.region, n.alert_channel_redacted))
                        .unwrap_or_default()
                })
            });
            ui_col(0.0)
                .size_full()
                .child(
                    ui_row(8.0)
                        .child(text(move || period_probe.get()))
                        .child(text(move || open_probe.get()))
                        .child(text(move || offline_rule_probe.get()))
                        .child(text(move || offline_node_probe.get())),
                )
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(monitor_pane_view(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconNodeDetailAndSubtabsFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start BeaconNodeDetailAndSubtabsFixture");

        // Host-scoped header: share/edit/mute present, Fleet's Add Server hidden on NodeDetail
        app.wait_for("id:beacon-detail-share")
            .expect("host share CTA in desktop header");
        app.wait_for("id:beacon-detail-edit")
            .expect("host edit CTA in desktop header");
        app.wait_for("id:beacon-detail-copy-ip")
            .expect("copy IP pill rendered");
        assert!(
            app.screen()
                .layout("id:beacon-add-node-btn")
                .unwrap()
                .is_none(),
            "Fleet Add Server primary CTA must not appear on Desktop Node Detail header"
        );

        // Inline host alerts strip + unified empty-window card + offline troubleshoot CTA
        app.wait_for("id:beacon-host-alerts-strip")
            .expect("inline per-host alerts strip rendered");
        app.wait_for("id:beacon-empty-series-card")
            .expect("unified empty-window card rendered instead of 4 empty charts");
        app.wait_for("id:beacon-empty-troubleshoot")
            .expect("offline empty-window troubleshoot CTA rendered for admin");

        // Troubleshoot / Rotate Token opens destructive confirmation dialog before rotating
        app.press("id:beacon-empty-troubleshoot")
            .expect("press offline troubleshoot / rotate token CTA");
        app.wait_for("id:beacon-rotate-token-confirm")
            .expect("destructive rotate token confirmation dialog opened");
        assert!(
            app.screen()
                .layout("id:beacon-add-node-dialog")
                .unwrap()
                .is_none(),
            "token rotation must NOT execute before user confirms destructive dialog"
        );
        app.press("id:beacon-rotate-token-confirm-confirm")
            .expect("confirm token rotation");
        app.wait_for("id:beacon-add-node-dialog")
            .expect("rotated token dialog opened after confirmation");
        app.wait_for("Rotate Agent Token")
            .expect("rotated token dialog displays Rotate Agent Token title");
        app.press("id:beacon-add-close")
            .expect("close rotated token dialog");

        // Desktop more menu rotate also opens destructive confirmation dialog; EditNode preserves alert_channel_redacted
        app.press("id:beacon-more-btn")
            .expect("open desktop more menu");
        app.wait_for("id:beacon-menu-rotate")
            .expect("rotate token item visible in desktop more menu");
        app.press("id:beacon-menu-rotate")
            .expect("press desktop menu rotate token");
        app.wait_for("id:beacon-rotate-token-confirm")
            .expect("desktop menu rotate opens destructive confirmation dialog");
        app.press("id:beacon-rotate-token-confirm-cancel")
            .expect("cancel desktop menu rotate token");

        app.press("id:beacon-detail-edit")
            .expect("open EditNode modal for redacted-channel node");
        app.wait_for("id:beacon-edit-ch-redacted")
            .expect("EditNode modal shows selected Private channel chip when alert_channel_redacted is true");
        app.press("id:beacon-edit-submit")
            .expect("save EditNode without touching channel chips");
        app.wait_for("text:edge-node:Frankfurt · EU:true")
            .expect("saving EditNode without touching channel chips must preserve alert_channel_redacted == true");

        // Docker subtab filter + total mem summary: Abnormal-only hides healthy edge-caddy
        app.press("id:beacon-sub-docker").expect("open Docker tab");
        app.wait_for("edge-caddy")
            .expect("healthy container visible initially");
        app.wait_for("Container / Image")
            .expect("Docker container column header rendered");
        app.wait_for("Total Mem 0.6 GB")
            .expect("Docker total memory summary pill rendered");
        app.press("id:beacon-docker-filter-abn")
            .expect("filter abnormal containers");
        app.wait_for("edge-worker")
            .expect("abnormal container remains visible");
        assert!(
            !app.screen().texts().join(" ").contains("edge-caddy"),
            "healthy container must be hidden when Abnormal filter is active"
        );

        // Procs subtab localized headers + sort toggle
        app.press("id:beacon-sub-procs").expect("open Procs tab");
        app.wait_for("Command")
            .expect("Processes Command column header rendered");
        app.wait_for("User")
            .expect("Processes User column header rendered");
        app.wait_for("id:beacon-proc-sort-mem")
            .expect("memory sort chip rendered");
        app.press("id:beacon-proc-sort-mem")
            .expect("toggle sort by memory");
        app.wait_for("postgres-main")
            .expect("memory-heavy process rendered");

        // Probes subtab summary + nearest SSL + 24-check history footer
        app.press("id:beacon-sub-probes").expect("open Probes tab");
        app.wait_for("24 checks ago")
            .expect("probe history start label rendered");
        app.wait_for("1 down")
            .expect("probe summary down count rendered");
        app.wait_for("Nearest SSL 5d")
            .expect("probe summary nearest SSL pill rendered");

        // Return to Metrics and test 1-click jump from empty 1h window to 24h history
        app.press("id:beacon-sub-metrics")
            .expect("return to Metrics tab");
        app.wait_for("id:beacon-jump-period-24h")
            .expect("empty window 24h jump button visible");
        app.press("id:beacon-jump-period-24h")
            .expect("click 1-click jump to 24h history");
        app.wait_for("text:cur-period:24h")
            .expect("period switched cleanly to 24h");

        // Clicking "All 1 →" on Node Detail jumps to Alerts filtered to this host
        app.press("id:beacon-detail-view-alerts")
            .expect("jump from Node Detail host alerts strip to Alerts");
        app.wait_for("id:beacon-af-node-clear")
            .expect("host filter chip visible on Alerts after jumping from Node Detail");
        assert!(
            !app.screen().texts().join(" ").contains("prod-db-tokyo-01"),
            "host-filtered Alerts view must hide other hosts' incidents"
        );
        app.press("id:beacon-af-node-clear")
            .expect("clear host filter chip");
        app.wait_for("prod-db-tokyo-01")
            .expect("clearing host filter restores all workspace incidents");

        // Desktop Alerts header promotes Add Rule as sole Primary CTA (no Fleet Add Server)
        app.wait_for("id:beacon-add-rule-btn")
            .expect("Add Rule primary CTA rendered in Desktop Alerts header");
        assert!(
            app.screen()
                .layout("id:beacon-add-node-btn")
                .unwrap()
                .is_none(),
            "Fleet Add Server CTA must not appear on Desktop Alerts header"
        );

        // Batch Ack All + aligned 6-column Desktop Rules table + EditRule bound metric
        app.wait_for("id:beacon-inc-ack-all")
            .expect("Ack All button visible when > 1 open incidents");
        app.press("id:beacon-inc-ack-all")
            .expect("batch acknowledge all open incidents");
        app.wait_for("text:open-inc:0")
            .expect("Ack All must transition all open incidents to acked");

        app.press("id:beacon-alerts-view-rules")
            .expect("switch alerts sub-view to Rules only");
        app.wait_for("Condition")
            .expect("Desktop Rules aligned table Condition header rendered");
        app.wait_for("Cooldown")
            .expect("Desktop Rules aligned table Cooldown header rendered");
        app.wait_for("Private channel")
            .expect("Desktop Rules table displays Private channel pill for redacted rule");
        app.wait_for("id:beacon-rule-edit-mrule-offline")
            .expect("offline rule edit button visible");
        app.press("id:beacon-rule-edit-mrule-offline")
            .expect("open EditRule modal for offline rule");
        app.wait_for("id:beacon-rule-bound-metric")
            .expect("EditRule modal shows read-only bound metric pill");
        app.wait_for("Threshold (s)")
            .expect("EditRule modal shows dynamic unit label for offline rule");
        app.wait_for("id:beacon-rule-ch-redacted").expect(
            "EditRule modal shows selected Private channel chip when channel_redacted is true",
        );
        app.type_text("id:beacon-rule-threshold", "0")
            .expect("edit offline rule threshold from 60 to 600 without touching channel chips");
        app.press("id:beacon-rule-submit")
            .expect("save rule threshold edit");
        app.wait_for("text:offline-rule:600:true")
            .expect("saving threshold edit without touching channel chips must preserve channel_redacted == true");
        app.wait_for("Private channel")
            .expect("Private channel pill preserved in Rules table after threshold edit");

        // 3. Mobile Level-4 collapsible specs drawer
        #[component]
        fn BeaconMobileSpecsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.mobile_node_open.set(true);
            monitor_mobile_node_screen(store)
        }

        let mut mcfg = EngineConfig::new(windowed_root::<BeaconMobileSpecsFixture>());
        mcfg.viewport = Size::new(Points(375.0), Points(812.0));
        let mut mapp = Headless::start(mcfg).expect("start BeaconMobileSpecsFixture");
        mapp.wait_for("id:beacon-mob-specs-toggle")
            .expect("mobile specs toggle visible");
        assert!(
            mapp.screen()
                .layout("id:beacon-mob-specs-drawer")
                .unwrap()
                .is_none(),
            "mobile specs drawer must start collapsed"
        );
        mapp.press("id:beacon-mob-specs-toggle")
            .expect("expand mobile specs drawer");
        mapp.wait_for("id:beacon-mob-specs-drawer")
            .expect("mobile specs drawer expanded");
        mapp.wait_for("id:beacon-detail-copy-ip")
            .expect("copy IP button visible inside expanded mobile specs");
        mapp.press("id:beacon-mobile-node-more")
            .expect("open mobile node action sheet as admin");
        mapp.wait_for("id:beacon-mobile-node-sheet-rotate")
            .expect("mobile sheet rotate row visible for admin");
        mapp.press("id:beacon-mobile-node-sheet-rotate")
            .expect("press mobile sheet rotate token");
        mapp.wait_for("id:beacon-rotate-token-confirm")
            .expect("mobile sheet rotate replaces sheet with destructive confirmation dialog");
        mapp.press("id:beacon-rotate-token-confirm-cancel")
            .expect("cancel mobile rotate confirmation dialog");
    }

    #[test]
    fn beacon_empty_window_recommendation_and_compact_full_width_period_bar() {
        let now = Utc::now();
        // 1. Smart recommended history period covers all offline & pending cases.
        assert_eq!(
            recommended_history_period(true, "1h", Some(now - chrono::Duration::minutes(3)), now),
            Some("24h")
        );
        assert_eq!(
            recommended_history_period(true, "1h", Some(now - chrono::Duration::hours(6)), now),
            Some("24h")
        );
        assert_eq!(
            recommended_history_period(true, "1h", Some(now - chrono::Duration::days(3)), now),
            Some("7d")
        );
        assert_eq!(
            recommended_history_period(true, "7d", Some(now - chrono::Duration::days(3)), now),
            Some("30d")
        );
        assert_eq!(
            recommended_history_period(true, "1h", Some(now - chrono::Duration::days(10)), now),
            Some("30d")
        );
        assert_eq!(
            recommended_history_period(true, "30d", Some(now - chrono::Duration::days(35)), now),
            None
        );
        assert_eq!(
            recommended_history_period(false, "1h", Some(now - chrono::Duration::seconds(10)), now),
            None
        );

        // 2. Compact secondary quick ranges never repeat current or focal period.
        assert_eq!(
            other_quick_periods(true, "1h", Some("24h")),
            vec!["6h", "7d", "30d"]
        );
        assert_eq!(
            other_quick_periods(true, "1h", Some("7d")),
            vec!["24h", "30d"]
        );
        assert!(other_quick_periods(true, "30d", None).is_empty());
        assert_eq!(
            other_quick_periods(false, "1h", None),
            vec!["6h", "24h", "7d"]
        );

        // 3. Mobile Level-4 empty metrics state renders full-width period bar aligned with empty card.
        #[component]
        fn BeaconMobileEmptyMetricsFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 375.0,
                is_touch: true,
                reduce_motion: true,
                ..ViewportProfile::default()
            });
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            if let Some(mut det) = store.monitor.node_detail.get_untracked() {
                det.node.status = "offline".to_string();
                det.node.last_seen_at = Some(Utc::now() - chrono::Duration::minutes(3));
                det.period = "1h".to_string();
                det.series.clear();
                store.monitor.node_detail.set(Some(det));
            }
            store.monitor.period.set("1h".to_string());
            store.monitor.mobile_node_open.set(true);
            monitor_mobile_node_screen(store)
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconMobileEmptyMetricsFixture>());
        cfg.viewport = Size::new(Points(375.0), Points(812.0));
        let mut app = Headless::start(cfg).expect("start BeaconMobileEmptyMetricsFixture");
        app.wait_for("id:beacon-empty-series-card")
            .expect("empty metrics card rendered");
        app.wait_for("id:beacon-empty-status-pill")
            .expect("offline status pill rendered");
        app.wait_for("id:beacon-jump-period-24h")
            .expect("recommended 24h CTA rendered");
        app.wait_for("id:beacon-empty-refresh")
            .expect("refresh current window utility rendered");

        let period_b = app
            .screen()
            .layout("id:beacon-compact-period")
            .expect("query beacon-compact-period")
            .expect("period bar bounds")
            .bounds;
        let card_b = app
            .screen()
            .layout("id:beacon-empty-series-card")
            .expect("query beacon-empty-series-card")
            .expect("empty card bounds")
            .bounds;
        assert!(
            (period_b.size.width.0 - card_b.size.width.0).abs() <= 2.0,
            "mobile compact period bar width ({}) must align full-width with empty card ({})",
            period_b.size.width.0,
            card_b.size.width.0
        );
        assert!(
            (period_b.origin.x.0 - card_b.origin.x.0).abs() <= 2.0,
            "mobile compact period bar left ({}) must align flush with empty card ({})",
            period_b.origin.x.0,
            card_b.origin.x.0
        );
        for touch_id in [
            "id:beacon-compact-period-1h",
            "id:beacon-jump-period-6h",
            "id:beacon-empty-refresh",
        ] {
            let b = app
                .screen()
                .layout(touch_id)
                .unwrap_or_else(|e| panic!("query {touch_id}: {e}"))
                .unwrap_or_else(|| panic!("{touch_id} bounds missing"))
                .bounds;
            assert!(
                b.size.height.0 >= 44.0,
                "{touch_id} mobile touch hit-target must be >= 44pt, got {}",
                b.size.height.0
            );
        }
    }

    #[test]
    fn beacon_option_a_fleet_card_upgrades_legacy_english_summary_to_localized_stat_tiles() {
        assert_eq!(
            parse_legacy_fleet_counts(
                "1 online · 0 elevated load · 0 offline across 1 monitored servers"
            ),
            Some((1, 0, 0, 1))
        );
        assert_eq!(
            parse_legacy_fleet_counts(
                "3 online · 1 elevated load · 2 offline across 6 monitored servers"
            ),
            Some((3, 1, 2, 6))
        );
        assert_eq!(parse_legacy_fleet_counts("custom summary"), None);

        #[component]
        fn LegacyFleetCardZhFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_zh"));
            store.set_locale_preference(crate::LocalePreference::ZhCn);
            let legacy_card = MonitorCardDto {
                redacted: false,
                node_id: None,
                node_name: None,
                region: None,
                card_kind: "fleet_summary".to_string(),
                severity: "ok".to_string(),
                title: "Beacon Fleet Status (1/1 online)".to_string(),
                badge: Some("HEALTHY".to_string()),
                summary: "1 online · 0 elevated load · 0 offline across 1 monitored servers"
                    .to_string(),
                cpu_pct: None,
                ram_pct: None,
                disk_pct: None,
                net_in_mbps: None,
                online_count: None,
                warn_count: None,
                offline_count: None,
                total_count: None,
                group_key: None,
                container_count: None,
                incident_id: None,
                target_tab: Some("fleet".to_string()),
                generated_at: None,
            };
            render_monitor_card_view(store, &legacy_card, false)
        }

        let mut cfg = EngineConfig::new(windowed_root::<LegacyFleetCardZhFixture>());
        cfg.viewport = Size::new(Points(560.0), Points(260.0));
        let mut app = Headless::start(cfg).expect("start LegacyFleetCardZhFixture");
        app.wait_for("Beacon 节点概览")
            .expect("localized fleet title rendered");
        let texts: Vec<String> = app
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(texts.iter().any(|t| t == "运行正常"), "got {texts:?}");
        assert!(texts.iter().any(|t| t == "1/1"), "got {texts:?}");
        assert!(
            texts.iter().any(|t| t == "Beacon · 共监控 1 台服务器"),
            "got {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("monitored servers")),
            "legacy English summary must not leak in localized mode: {texts:?}"
        );
        let card_b = app
            .screen()
            .layout("id:monitor-card-live")
            .expect("query monitor-card-live")
            .expect("card bounds")
            .bounds;
        let stripe_b = app
            .screen()
            .layout("id:monitor-card-live-stripe")
            .expect("query monitor-card-live-stripe")
            .expect("stripe bounds")
            .bounds;
        assert!(
            stripe_b.size.height.0 >= 40.0,
            "left semantic stripe must stretch vertically inside flex_row, got h={}",
            stripe_b.size.height.0
        );
        assert!(
            card_b.size.width.0 <= 440.5,
            "desktop card max_w must stay <= 440px, got w={}",
            card_b.size.width.0
        );

        // Verify 320px mobile chat-row width (~260px card column) has ZERO horizontal overflow.
        let mut mcfg = EngineConfig::new(windowed_root::<LegacyFleetCardZhFixture>());
        mcfg.viewport = Size::new(Points(260.0), Points(320.0));
        let mut mapp = Headless::start(mcfg).expect("start mobile LegacyFleetCardZhFixture");
        mapp.wait_for("Beacon 节点概览")
            .expect("mobile fleet card rendered");
        let m_card_b = mapp
            .screen()
            .layout("id:monitor-card-live")
            .expect("query mobile monitor-card-live")
            .expect("mobile card bounds")
            .bounds;
        assert!(
            m_card_b.origin.x.0 + m_card_b.size.width.0 <= 260.5,
            "3-col Beacon fleet card must NOT overflow 260px mobile chat column (right={})",
            m_card_b.origin.x.0 + m_card_b.size.width.0
        );

        // Cross-locale check: a single-node snapshot shared from a zh-CN client carrying a Chinese
        // fallback `badge` must render localized English status in an en-US viewer (zero CJK leak).
        #[component]
        fn CrossLocaleZhSnapshotInEnViewer() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.set_locale_preference(crate::LocalePreference::En);
            let zh_snap = MonitorCardDto {
                redacted: false,
                node_id: Some("node-db-1".into()),
                node_name: Some("prod-db-tokyo-01".into()),
                region: Some("ap-northeast".into()),
                card_kind: "snapshot".into(),
                severity: "warn".into(),
                title: "prod-db-tokyo-01 · 数据库组".into(),
                badge: Some("负载偏高".into()),
                summary: "CPU 84% · 内存 62%".into(),
                cpu_pct: Some(84.0),
                ram_pct: Some(62.0),
                disk_pct: Some(48.0),
                net_in_mbps: Some(42.0),
                online_count: None,
                warn_count: None,
                offline_count: None,
                total_count: None,
                group_key: Some("db".into()),
                container_count: Some(6),
                incident_id: None,
                target_tab: Some("node".into()),
                generated_at: None,
            };
            render_monitor_card_view(store, &zh_snap, false)
        }

        let mut ecfg = EngineConfig::new(windowed_root::<CrossLocaleZhSnapshotInEnViewer>());
        ecfg.viewport = Size::new(Points(560.0), Points(260.0));
        let mut eapp = Headless::start(ecfg).expect("start CrossLocaleZhSnapshotInEnViewer");
        eapp.wait_for("High Load")
            .expect("zh snapshot badge localized to English High Load");
        let etexts: Vec<String> = eapp
            .screen()
            .texts()
            .into_iter()
            .map(ToString::to_string)
            .collect();
        assert!(
            !etexts.iter().any(|t| t.contains("负载偏高")),
            "English viewer must not show raw Chinese badge: {etexts:?}"
        );
    }

    #[test]
    fn beacon_wide_fleet_table_actually_scrolls_horizontally_on_narrow_viewport() {
        #[component]
        fn BeaconNarrowFleetProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 780.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(700.0);
            let ws = store.active_workspace_id.get_untracked();
            store.monitor.seed_demo_data(ws);
            store.monitor.section.set(MonitorSection::Fleet);
            store
                .monitor
                .fleet_view_mode
                .set(MonitorFleetViewMode::Table);
            view()
                .w(px(640.0))
                .h(px(700.0))
                .child(monitor_pane_view(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<BeaconNarrowFleetProbe>());
        cfg.viewport = Size::new(Points(640.0), Points(700.0));
        let mut app = Headless::start(cfg).expect("start BeaconNarrowFleetProbe");
        app.wait_for("id:beacon-fleet-table-scroll")
            .expect("beacon fleet horizontal scroll container mounted");
        let sc_bounds = app
            .screen()
            .layout("id:beacon-fleet-table-scroll")
            .expect("query beacon fleet scroll layout")
            .expect("beacon fleet scroll laid out")
            .bounds;
        assert!(
            sc_bounds.size.width.0 <= 640.5 && sc_bounds.size.width.0 >= 400.0,
            "nested horizontal table scroll inside vertical page scroll must stay bounded to 640px island width (got {:?})",
            sc_bounds
        );
        let tbl_x_before = app
            .screen()
            .layout("id:beacon-fleet-table-inner")
            .expect("query inner fleet table before scroll")
            .expect("inner fleet table laid out")
            .bounds
            .origin
            .x
            .0;
        app.scroll("id:beacon-fleet-table-scroll", Points(180.0))
            .expect("dispatch horizontal scroll on Beacon fleet table");
        let tbl_x_after = app
            .screen()
            .layout("id:beacon-fleet-table-inner")
            .expect("query inner fleet table after scroll")
            .expect("inner fleet table still laid out")
            .bounds
            .origin
            .x
            .0;
        assert!(
            tbl_x_after < tbl_x_before - 60.0,
            "Beacon 740pt fleet table must actually scroll horizontally inside 640px island (before={tbl_x_before}, after={tbl_x_after})"
        );
    }
}
