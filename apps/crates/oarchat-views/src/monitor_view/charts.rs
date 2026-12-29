//! 2-Layer 60fps Interactive Vector Charts & Sparklines for OarChat Beacon.
//!
//! Strictly uses `currentColor` inside cached SVG markup (zero hardcoded colors)
//! paired with native NSH hit columns so hovering/scrubbing never re-rasterizes SVGs.

use crate::state::ClientStore;
use chrono::{DateTime, Local, Utc};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use oarchat_protocol::MonitorMetricPointDto;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{TideAdaptivePalette as P, ui_card, ui_row, ui_txt};

pub(crate) fn format_ts_local_label(ts: DateTime<Utc>, period: &str) -> String {
    let local = ts.with_timezone(&Local);
    if matches!(period, "7d" | "30d") {
        local.format("%m-%d %H:%M").to_string()
    } else {
        local.format("%H:%M").to_string()
    }
}

pub(crate) fn format_chart_local_label(pt: &MonitorMetricPointDto, period: &str) -> String {
    format_ts_local_label(pt.ts, period)
}

pub(crate) fn compute_outage_gap_ratio(
    series: &[MonitorMetricPointDto],
    period: &str,
    is_offline: bool,
    now: DateTime<Utc>,
) -> Option<f32> {
    if !is_offline || series.is_empty() {
        return None;
    }
    let first_ts = series.first()?.ts;
    let last_ts = series.last()?.ts;
    let trailing_secs = (now - last_ts).num_seconds().max(0);
    let min_gap_secs = match period {
        "1h" => 5 * 60,
        "6h" => 15 * 60,
        "24h" => 30 * 60,
        _ => 2 * 3600,
    };
    if trailing_secs < min_gap_secs {
        return None;
    }
    let total_secs = (now - first_ts).num_seconds().max(trailing_secs).max(1);
    let ratio = (trailing_secs as f32 / total_secs as f32).clamp(0.08, 0.78);
    Some(ratio)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorChartKind {
    CpuLoad,
    RamSwap,
    NetIo,
    DiskIo,
}

fn extract_pair(p: &MonitorMetricPointDto, kind: MonitorChartKind) -> (f64, f64) {
    match kind {
        MonitorChartKind::CpuLoad => (p.cpu_pct, p.load_1),
        MonitorChartKind::RamSwap => (p.ram_pct, p.swap_pct),
        MonitorChartKind::NetIo => (p.net_in_mbps, p.net_out_mbps),
        MonitorChartKind::DiskIo => (p.disk_read_mbps, p.disk_write_mbps),
    }
}

fn sanitize_metric_value(v: f64) -> f64 {
    if v.is_finite() { v.max(0.0) } else { 0.0 }
}

fn compute_finite_peak(values: &[f64], max_override: Option<f64>) -> f64 {
    if let Some(ov) = max_override
        && ov.is_finite()
        && ov > 0.0
    {
        return ov.max(1.0);
    }
    let max_val = values
        .iter()
        .copied()
        .filter(|v| v.is_finite() && *v > 0.0)
        .fold(0.0_f64, f64::max);
    let scaled = max_val * 1.15;
    if scaled.is_finite() && scaled > 1.0 {
        scaled
    } else if max_val.is_finite() && max_val > 1.0 {
        max_val
    } else {
        1.0
    }
}

pub(crate) fn build_line_svg_markup(
    values: &[f64],
    max_override: Option<f64>,
    w: f32,
    h: f32,
    filled: bool,
) -> String {
    let wf = if w.is_finite() && w > 1.0 {
        f64::from(w)
    } else {
        1.0
    };
    let hf = if h.is_finite() && h > 1.0 {
        f64::from(h)
    } else {
        1.0
    };
    let pad_y = (hf * 0.10).max(2.0).min(hf * 0.45);
    let y_min = pad_y;
    let y_max = (hf - pad_y).max(y_min);
    let span_y = (y_max - y_min).max(0.0);
    let peak = compute_finite_peak(values, max_override);

    let norm_y = |raw: f64| -> f64 {
        let v = sanitize_metric_value(raw);
        let ratio = if peak.is_finite() && peak > 0.0 {
            (v / peak).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let y = y_max - ratio * span_y;
        if y.is_finite() {
            y.clamp(y_min, y_max)
        } else {
            y_max
        }
    };

    if values.len() <= 1 {
        let val = values.first().copied().unwrap_or(0.0);
        let y = norm_y(val);
        let cx = wf * 0.5;
        let band = (hf - y).max(0.0);
        if filled {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><rect x="0" y="{y:.1}" width="{wf:.1}" height="{band:.1}" fill="currentColor" fill-opacity="0.10"/><line x1="0" y1="{y:.1}" x2="{wf:.1}" y2="{y:.1}" stroke="currentColor" stroke-width="1.8" stroke-dasharray="4 4"/><circle cx="{cx:.1}" cy="{y:.1}" r="3.5" fill="currentColor"/></svg>"#
            )
        } else {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><line x1="0" y1="{y:.1}" x2="{wf:.1}" y2="{y:.1}" stroke="currentColor" stroke-width="1.6"/></svg>"#
            )
        }
    } else {
        let step_x = wf / ((values.len() - 1) as f64);
        let mut pts = String::new();
        let mut area = format!("M 0 {hf:.1} ");
        for (idx, &v) in values.iter().enumerate() {
            let x_raw = (idx as f64) * step_x;
            let x = if x_raw.is_finite() {
                x_raw.clamp(0.0, wf)
            } else {
                0.0
            };
            let y = norm_y(v);
            if idx > 0 {
                pts.push(' ');
            }
            pts.push_str(&format!("{x:.1},{y:.1}"));
            area.push_str(&format!("L {x:.1} {y:.1} "));
        }
        area.push_str(&format!("L {wf:.1} {hf:.1} Z"));
        if filled {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><path d="{area}" fill="currentColor" fill-opacity="0.12"/><polyline fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" points="{pts}"/></svg>"#
            )
        } else {
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><polyline fill="none" stroke="currentColor" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round" points="{pts}"/></svg>"#
            )
        }
    }
}

fn build_dashed_line_svg_markup(
    values: &[f64],
    max_override: Option<f64>,
    w: f32,
    h: f32,
) -> String {
    let wf = if w.is_finite() && w > 1.0 {
        f64::from(w)
    } else {
        1.0
    };
    let hf = if h.is_finite() && h > 1.0 {
        f64::from(h)
    } else {
        1.0
    };
    let pad_y = (hf * 0.10).max(2.0).min(hf * 0.45);
    let y_min = pad_y;
    let y_max = (hf - pad_y).max(y_min);
    let span_y = (y_max - y_min).max(0.0);
    let peak = compute_finite_peak(values, max_override);

    let norm_y = |raw: f64| -> f64 {
        let v = sanitize_metric_value(raw);
        let ratio = if peak.is_finite() && peak > 0.0 {
            (v / peak).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let y = y_max - ratio * span_y;
        if y.is_finite() {
            y.clamp(y_min, y_max)
        } else {
            y_max
        }
    };

    if values.len() <= 1 {
        let val = values.first().copied().unwrap_or(0.0);
        let y = norm_y(val);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><line x1="0" y1="{y:.1}" x2="{wf:.1}" y2="{y:.1}" stroke="currentColor" stroke-width="1.5" stroke-dasharray="5 3.5" stroke-opacity="0.88"/></svg>"#
        )
    } else {
        let step_x = wf / ((values.len() - 1) as f64);
        let mut pts = String::new();
        for (idx, &v) in values.iter().enumerate() {
            let x_raw = (idx as f64) * step_x;
            let x = if x_raw.is_finite() {
                x_raw.clamp(0.0, wf)
            } else {
                0.0
            };
            let y = norm_y(v);
            if idx > 0 {
                pts.push(' ');
            }
            pts.push_str(&format!("{x:.1},{y:.1}"));
        }
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><polyline fill="none" stroke="currentColor" stroke-width="1.6" stroke-dasharray="5 3.5" stroke-linecap="round" stroke-linejoin="round" stroke-opacity="0.88" points="{pts}"/></svg>"#
        )
    }
}

fn build_line_svg(
    values: &[f64],
    max_override: Option<f64>,
    w: f32,
    h: f32,
    filled: bool,
) -> ImageSrc {
    let markup = build_line_svg_markup(values, max_override, w, h, filled);
    ImageSrc::svg_markup(&markup)
}

fn build_dashed_line_svg(values: &[f64], max_override: Option<f64>, w: f32, h: f32) -> ImageSrc {
    let markup = build_dashed_line_svg_markup(values, max_override, w, h);
    ImageSrc::svg_markup(&markup)
}

/// Compact mini sparkline for fleet cards and compact rows.
/// Never renders a flat red bottom rule when offline/pending or when samples are empty.
pub fn render_sparkline(values: &[f64], status: &str, w: f32, h: f32) -> View {
    if values.len() < 2 || status == "offline" || status == "pending" {
        let wf = f64::from(w.max(1.0));
        let hf = f64::from(h.max(1.0));
        let mid_y = hf * 0.5;
        let muted_svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><line x1="0" y1="{mid_y:.1}" x2="{wf:.1}" y2="{mid_y:.1}" stroke="currentColor" stroke-width="1.2" stroke-dasharray="3 3" stroke-opacity="0.55"/></svg>"#
        );
        return view()
            .flex_shrink_0()
            .w(px(w))
            .h(px(h))
            .text_color(P::ink4())
            .child(svg(ImageSrc::svg_markup(&muted_svg)).w_full().h_full());
    }
    let color = match status {
        "warn" => P::amber(),
        _ => P::accent(),
    };
    let src = build_line_svg(values, Some(100.0), w, h, false);
    view()
        .flex_shrink_0()
        .w(px(w))
        .h(px(h))
        .text_color(color)
        .child(svg(src).w_full().h_full())
}

/// Full 2-layer interactive dual-series time-series chart with synchronized hover readout.
#[allow(clippy::too_many_arguments)]
pub fn render_metric_chart(
    store: ClientStore,
    series: &[MonitorMetricPointDto],
    period: &str,
    is_offline: bool,
    kind: MonitorChartKind,
    title: SharedString,
    height_pt: f32,
    is_touch: bool,
) -> View {
    if series.is_empty() {
        return ui_card(14.0, R::MD)
            .w_full()
            .gap(px(8.0))
            .child(ui_txt(title, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()))
            .child(
                view()
                    .w_full()
                    .h(px(height_pt))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .px(px(12.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("beaconChartEmptyHint"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
    }

    let mon = store.monitor;
    let primary_vals: Vec<f64> = series.iter().map(|p| extract_pair(p, kind).0).collect();
    let secondary_vals: Vec<f64> = series.iter().map(|p| extract_pair(p, kind).1).collect();

    let (primary_max, secondary_max, primary_color, secondary_color) = match kind {
        MonitorChartKind::CpuLoad => {
            let load_peak = compute_finite_peak(&secondary_vals, None).max(4.0);
            (Some(100.0), Some(load_peak), P::accent(), P::amber())
        }
        MonitorChartKind::RamSwap => (Some(100.0), Some(100.0), P::accent(), P::purple()),
        MonitorChartKind::NetIo => {
            let shared = compute_finite_peak(
                &primary_vals
                    .iter()
                    .chain(secondary_vals.iter())
                    .copied()
                    .collect::<Vec<_>>(),
                None,
            );
            (Some(shared), Some(shared), P::green(), P::accent())
        }
        MonitorChartKind::DiskIo => {
            let shared = compute_finite_peak(
                &primary_vals
                    .iter()
                    .chain(secondary_vals.iter())
                    .copied()
                    .collect::<Vec<_>>(),
                None,
            );
            (Some(shared), Some(shared), P::amber(), P::ink2())
        }
    };

    let primary_src = build_line_svg(&primary_vals, primary_max, 520.0, height_pt, true);
    let secondary_src = build_dashed_line_svg(&secondary_vals, secondary_max, 520.0, height_pt);

    let series_owned = series.to_vec();
    let period_owned = period.to_string();
    let period_readout = period_owned.clone();
    let readout = dynamic(move || {
        let idx = mon
            .chart_hover_idx
            .get()
            .filter(|&i| i < series_owned.len())
            .unwrap_or_else(|| series_owned.len().saturating_sub(1));
        let pt = &series_owned[idx];
        let local_lbl = format_chart_local_label(pt, &period_readout);
        let (a, b) = extract_pair(pt, kind);
        let (lbl_a, val_a, lbl_b, val_b) = match kind {
            MonitorChartKind::CpuLoad => (
                store.tr("beaconMetricCpu"),
                format!("{a:.1}%"),
                store.tr("beaconLoadLabel"),
                format!("{b:.2}"),
            ),
            MonitorChartKind::RamSwap => (
                store.tr("beaconMetricRam"),
                format!("{a:.1}%"),
                store.tr("beaconMetricSwap"),
                format!("{b:.1}%"),
            ),
            MonitorChartKind::NetIo => (
                store.tr("beaconChartLegendIn"),
                format!("{a:.1}\u{00A0}Mbps"),
                store.tr("beaconChartLegendOut"),
                format!("{b:.1}\u{00A0}Mbps"),
            ),
            MonitorChartKind::DiskIo => (
                store.tr("beaconChartLegendRead"),
                format!("{a:.1}\u{00A0}MB/s"),
                store.tr("beaconChartLegendWrite"),
                format!("{b:.1}\u{00A0}MB/s"),
            ),
        };
        ui_row(10.0)
            .items_center()
            .flex_wrap()
            .child(ui_txt(local_lbl, T::MICRO, FontWeight::MEDIUM, P::ink3()).tabular_nums())
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(8.0))
                            .h(px(2.5))
                            .rounded(px(2.0))
                            .bg(primary_color),
                    )
                    .child(
                        ui_txt(
                            format!("{lbl_a} {val_a}"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .tabular_nums(),
                    ),
            )
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(8.0))
                            .h(px(2.0))
                            .rounded(px(2.0))
                            .bg(secondary_color)
                            .opacity(0.85),
                    )
                    .child(
                        ui_txt(
                            format!("{lbl_b} {val_b}"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )
                        .tabular_nums(),
                    ),
            )
    });

    let primary_svg_layer = view()
        .absolute()
        .inset_0()
        .text_color(primary_color)
        .child(svg(primary_src).w_full().h_full());
    let secondary_svg_layer = view()
        .absolute()
        .inset_0()
        .text_color(secondary_color)
        .child(svg(secondary_src).w_full().h_full());

    let peak = compute_finite_peak(&primary_vals, primary_max);

    let mut cols = view().relative().w_full().h(px(height_pt)).flex_row();
    let bar_w = if series.len() > 40 { 2.0 } else { 4.0 };
    for (idx, pt) in series.iter().enumerate() {
        let (a_raw, b_raw) = extract_pair(pt, kind);
        let val = match kind {
            MonitorChartKind::NetIo | MonitorChartKind::DiskIo => {
                sanitize_metric_value(a_raw).max(sanitize_metric_value(b_raw))
            }
            _ => sanitize_metric_value(a_raw),
        };
        let ratio = if peak.is_finite() && peak > 0.0 {
            (val / peak).clamp(0.05, 1.0) as f32
        } else {
            0.05
        };
        let col_bar = view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_col()
            .justify_end()
            .items_center()
            .cursor_pointer()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !is_touch {
                    mon.chart_hover_idx.set(Some(idx));
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if !is_touch && mon.chart_hover_idx.get_untracked() == Some(idx) {
                    mon.chart_hover_idx.set(None);
                }
            })
            .on_press(move |_: &()| {
                if is_touch && mon.chart_hover_idx.get_untracked() == Some(idx) {
                    mon.chart_hover_idx.set(None);
                } else {
                    mon.chart_hover_idx.set(Some(idx));
                }
            })
            .child(
                view()
                    .w(px(bar_w))
                    .h(px((ratio * (height_pt - 18.0)).max(5.0)))
                    .rounded(px(2.0))
                    .bg(move || {
                        if mon.chart_hover_idx.get() == Some(idx) {
                            primary_color
                        } else {
                            P::transparent()
                        }
                    }),
            );
        cols = cols.child(col_bar);
    }

    let now = Utc::now();
    let outage_gap = compute_outage_gap_ratio(series, &period_owned, is_offline, now);

    let plot_box = if let Some(gap_ratio) = outage_gap {
        let data_grow = (1.0 - gap_ratio).max(0.22);
        let data_pane = view()
            .relative()
            .flex_grow(data_grow)
            .flex_shrink(0.0)
            .basis(px(0.0))
            .h_full()
            .child(secondary_svg_layer)
            .child(primary_svg_layer)
            .child(cols);
        let gap_pane = view()
            .test_id("beacon-chart-outage-gap")
            .flex_grow(gap_ratio)
            .flex_shrink(0.0)
            .basis(px(0.0))
            .h_full()
            .bg(P::red_soft())
            .border_l_1()
            .border_color(P::danger_border())
            .px(px(4.0))
            .items_center()
            .justify_center()
            .child(
                ui_txt(
                    store.tr("beaconChartOutageGap"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::red_text(),
                )
                .truncate(),
            );
        view()
            .relative()
            .w_full()
            .h(px(height_pt))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_row()
            .child(data_pane)
            .child(gap_pane)
    } else {
        view()
            .relative()
            .w_full()
            .h(px(height_pt))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(secondary_svg_layer)
            .child(primary_svg_layer)
            .child(cols)
    };

    let first_lbl = series
        .first()
        .map(|p| format_chart_local_label(p, &period_owned))
        .unwrap_or_default();
    let axis = if let Some(gap_ratio) = outage_gap {
        let data_grow = (1.0 - gap_ratio).max(0.22);
        let outage_start_lbl = series
            .last()
            .map(|p| format_chart_local_label(p, &period_owned))
            .unwrap_or_default();
        let now_lbl = format_ts_local_label(now, &period_owned);
        view()
            .w_full()
            .flex_row()
            .px(px(2.0))
            .child(
                view()
                    .flex_grow(data_grow)
                    .flex_shrink(0.0)
                    .basis(px(0.0))
                    .min_w(px(0.0))
                    .flex_row()
                    .justify_between()
                    .gap(px(4.0))
                    .pr(px(4.0))
                    .child(
                        ui_txt(first_lbl, T::MICRO, FontWeight::NORMAL, P::ink3())
                            .tabular_nums()
                            .truncate(),
                    )
                    .child(
                        ui_txt(outage_start_lbl, T::MICRO, FontWeight::NORMAL, P::ink3())
                            .tabular_nums()
                            .truncate(),
                    ),
            )
            .child(
                view()
                    .flex_grow(gap_ratio)
                    .flex_shrink(0.0)
                    .basis(px(0.0))
                    .min_w(px(0.0))
                    .flex_row()
                    .justify_end()
                    .pl(px(4.0))
                    .child(
                        ui_txt(now_lbl, T::MICRO, FontWeight::NORMAL, P::ink3())
                            .tabular_nums()
                            .truncate(),
                    ),
            )
    } else {
        let mid_lbl = series
            .get(series.len() / 2)
            .map(|p| format_chart_local_label(p, &period_owned))
            .unwrap_or_default();
        let last_lbl = series
            .last()
            .map(|p| format_chart_local_label(p, &period_owned))
            .unwrap_or_default();
        view()
            .w_full()
            .flex_row()
            .justify_between()
            .px(px(2.0))
            .child(ui_txt(first_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums())
            .child(ui_txt(mid_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums())
            .child(ui_txt(last_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums())
    };

    let header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(ui_txt(title, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()))
        .child(readout);

    ui_card(14.0, R::MD)
        .w_full()
        .gap(px(8.0))
        .child(header)
        .child(plot_box)
        .child(axis)
}

/// 24-slot availability history strip (`0` = down, `1` = ok, `2` = warn, `3` = unchecked/pending).
pub fn render_uptime_bars(bars: &[u8]) -> View {
    let mut row = ui_row(2.0).w_full().h(px(16.0)).items_center();
    let pad = 24usize.saturating_sub(bars.len());
    let mut slots = vec![3u8; pad];
    let tail = if bars.len() > 24 {
        &bars[bars.len() - 24..]
    } else {
        bars
    };
    slots.extend_from_slice(tail);
    for b in slots {
        let col = match b {
            0 => P::red(),
            1 => P::green(),
            2 => P::amber(),
            _ => P::well(),
        };
        row = row.child(
            view()
                .flex_1()
                .min_w(px(2.0))
                .h_full()
                .rounded(px(2.0))
                .bg(col),
        );
    }
    row
}

/// Clean proportional progress bar driven strictly by theme tokens.
pub fn render_progress_bar(pct: f64, offline: bool) -> View {
    let safe_pct = if pct.is_finite() { pct } else { 0.0 };
    let clamped = safe_pct.clamp(0.0, 100.0) as f32;
    let fill_col = if offline {
        P::ink4()
    } else if safe_pct >= 85.0 {
        P::red()
    } else if safe_pct >= 72.0 {
        P::amber()
    } else {
        P::brand_surface()
    };
    let fill_w = clamped.max(if clamped > 0.0 { 2.0 } else { 0.0 });
    let rem_w = (100.0 - fill_w).max(0.0);
    view()
        .w_full()
        .h(px(5.0))
        .rounded(px(R::FULL))
        .bg(P::well())
        .overflow_hidden()
        .flex_row()
        .child(
            view()
                .flex_grow(fill_w)
                .flex_shrink(0.0)
                .basis(px(0.0))
                .h_full()
                .rounded(px(R::FULL))
                .bg(fill_col),
        )
        .child(
            view()
                .flex_grow(rem_w)
                .flex_shrink(0.0)
                .basis(px(0.0))
                .h_full(),
        )
}
