//! 2-Layer 60fps Interactive Vector Charts & Sparklines for OarChat Beacon.
//!
//! Strictly uses `currentColor` inside cached SVG markup (zero hardcoded colors)
//! paired with native NSH hit columns so hovering/scrubbing never re-rasterizes SVGs.

use crate::state::ClientStore;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use oarchat_protocol::MonitorMetricPointDto;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{TideAdaptivePalette as P, ui_card, ui_row, ui_txt};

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

/// Compact mini sparkline for fleet cards and compact rows.
pub fn render_sparkline(values: &[f64], status: &str, w: f32, h: f32) -> View {
    let color = match status {
        "offline" => P::red(),
        "warn" => P::amber(),
        _ => P::accent(),
    };
    let pts: Vec<f64> = if values.is_empty() {
        vec![0.0, 0.0]
    } else {
        values.to_vec()
    };
    let src = build_line_svg(&pts, Some(100.0), w, h, false);
    view()
        .flex_shrink_0()
        .w(px(w))
        .h(px(h))
        .text_color(color)
        .child(svg(src).w_full().h_full())
}

/// Full 2-layer interactive time-series chart with synchronized hover readout.
pub fn render_metric_chart(
    store: ClientStore,
    series: &[MonitorMetricPointDto],
    kind: MonitorChartKind,
    title: SharedString,
    height_pt: f32,
    is_touch: bool,
) -> View {
    if series.is_empty() {
        return ui_card(12.0, R::MD)
            .w_full()
            .gap(px(8.0))
            .child(ui_txt(title, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink()))
            .child(
                view()
                    .w_full()
                    .h(px(height_pt))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .items_center()
                    .justify_center()
                    .child(ui_txt("—", T::SUBHEAD, FontWeight::MEDIUM, P::ink3())),
            );
    }

    let mon = store.monitor;
    let primary_vals: Vec<f64> = series.iter().map(|p| extract_pair(p, kind).0).collect();
    let max_override = match kind {
        MonitorChartKind::CpuLoad | MonitorChartKind::RamSwap => Some(100.0),
        MonitorChartKind::NetIo | MonitorChartKind::DiskIo => None,
    };
    let primary_color = P::accent();
    let chart_src = build_line_svg(&primary_vals, max_override, 520.0, height_pt, true);

    let series_owned = series.to_vec();
    let readout = dynamic(move || {
        let idx = mon
            .chart_hover_idx
            .get()
            .filter(|&i| i < series_owned.len())
            .unwrap_or_else(|| series_owned.len().saturating_sub(1));
        let pt = &series_owned[idx];
        let (a, b) = extract_pair(pt, kind);
        let summary = match kind {
            MonitorChartKind::CpuLoad => format!("CPU {a:.1}% · Load {b:.2}"),
            MonitorChartKind::RamSwap => format!("RAM {a:.1}% · Swap {b:.1}%"),
            MonitorChartKind::NetIo => format!("In {a:.1} · Out {b:.1}\u{00A0}Mbps"),
            MonitorChartKind::DiskIo => format!("R {a:.1} · W {b:.1}\u{00A0}MB/s"),
        };
        ui_row(8.0)
            .items_center()
            .child(ui_txt(
                pt.label.clone(),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::ink3(),
            ))
            .child(ui_txt(summary, T::CAPTION, FontWeight::SEMIBOLD, P::ink()).tabular_nums())
    });

    let svg_layer = view()
        .absolute()
        .inset_0()
        .text_color(primary_color)
        .child(svg(chart_src).w_full().h_full());

    let peak = compute_finite_peak(&primary_vals, max_override);

    let mut cols = view().relative().w_full().h(px(height_pt)).flex_row();
    let bar_w = if series.len() > 40 { 2.0 } else { 5.0 };
    for (idx, pt) in series.iter().enumerate() {
        let val = sanitize_metric_value(extract_pair(pt, kind).0);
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
                mon.chart_hover_idx.set(Some(idx));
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

    let plot_box = view()
        .relative()
        .w_full()
        .h(px(height_pt))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(svg_layer)
        .child(cols);

    let first_lbl = series.first().map(|p| p.label.clone()).unwrap_or_default();
    let mid_lbl = series
        .get(series.len() / 2)
        .map(|p| p.label.clone())
        .unwrap_or_default();
    let last_lbl = series.last().map(|p| p.label.clone()).unwrap_or_default();
    let axis = view()
        .w_full()
        .flex_row()
        .justify_between()
        .px(px(2.0))
        .child(ui_txt(first_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()))
        .child(ui_txt(mid_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()))
        .child(ui_txt(last_lbl, T::MICRO, FontWeight::NORMAL, P::ink3()));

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
        .h(px(6.0))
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
