//! 2-Layer 60fps Interactive Trend Chart for OarChat Pulse v2 (Quiet Precision v5.0).
//!
//! Architecture:
//! - Layer 1 (Static cached SVG layers via `ImageSrc::svg_markup` using `currentColor`):
//!   - Optional comparison layer (`Prev` previous-period dashed curve or `Total` PV ghost curve,
//!     tinted `P::ink3()`).
//!   - Primary metric layer (monotone-clamped smooth area spline with Plausible-style dashed
//!     in-progress tail, or crisp vertical bars, tinted `P::accent()` / `P::purple()`).
//!     Rasterized ONLY when `series`, `metric`, `style`, or `compare` changes — NEVER on hover!
//! - Layer 2 (Native NSH Y-axis ticks, X-axis labels, live readout bar, and hover/tap hit
//!   columns with crisp `1px` crosshair): runs at 60fps with ZERO SVG re-rasterization and
//!   zero text distortion.

use crate::analytics_state::{AnalyticsChartCompare, AnalyticsChartMetric, AnalyticsChartStyle};
use crate::state::ClientStore;
use nsh_core::element::ImageSrc;
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use oarchat_protocol::AnalyticsSeriesPointDto;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{TideAdaptivePalette as P, ui_col, ui_row, ui_txt};

pub(crate) fn metric_value(p: &AnalyticsSeriesPointDto, metric: AnalyticsChartMetric) -> i64 {
    match metric {
        AnalyticsChartMetric::Uv => p.uv,
        AnalyticsChartMetric::Sessions => p.sessions,
        AnalyticsChartMetric::CleanPv => p.clean_pv,
        AnalyticsChartMetric::RiskPv => p.risk_pv,
    }
}

pub(crate) fn prev_metric_value(p: &AnalyticsSeriesPointDto, metric: AnalyticsChartMetric) -> i64 {
    match metric {
        AnalyticsChartMetric::Uv => p.prev_uv,
        AnalyticsChartMetric::Sessions => p.prev_sessions,
        AnalyticsChartMetric::CleanPv => p.prev_clean_pv,
        AnalyticsChartMetric::RiskPv => p.prev_risk_pv,
    }
}

fn ghost_value(
    p: &AnalyticsSeriesPointDto,
    metric: AnalyticsChartMetric,
    compare: AnalyticsChartCompare,
) -> i64 {
    match compare {
        AnalyticsChartCompare::Total if metric == AnalyticsChartMetric::CleanPv => p.pv,
        AnalyticsChartCompare::Prev => prev_metric_value(p, metric),
        _ => 0,
    }
}

/// Computes crisp integer Y-axis upper bound & evenly spaced reference ticks (zero ugly decimals).
pub(crate) fn compute_nice_scale(raw_max: i64) -> (i64, Vec<i64>) {
    let m = raw_max.max(1);
    if m <= 4 {
        return (4, vec![0, 1, 2, 3, 4]);
    }
    if m <= 6 {
        return (6, vec![0, 2, 4, 6]);
    }
    if m <= 8 {
        return (8, vec![0, 2, 4, 6, 8]);
    }
    let rough = (m as f64) / 3.0;
    let mag = 10_f64.powf(rough.log10().floor());
    let norm = rough / mag;
    let nice_norm = if norm <= 1.0 {
        1.0
    } else if norm <= 2.0 {
        2.0
    } else if norm <= 2.5 {
        2.5
    } else if norm <= 5.0 {
        5.0
    } else {
        10.0
    };
    let step = (nice_norm * mag).round().max(1.0) as i64;
    let count = ((m + step - 1) / step).max(3);
    let y_max = count * step;
    let ticks = (0..=count).map(|i| i * step).collect();
    (y_max, ticks)
}

pub(crate) fn format_compact_num(n: i64) -> String {
    let abs = n.abs();
    if abs >= 1_000_000 {
        let v = (n as f64) / 1_000_000.0;
        if (v.fract()).abs() < 0.05 {
            format!("{:.0}M", v)
        } else {
            format!("{:.1}M", v)
        }
    } else if abs >= 10_000 {
        let v = (n as f64) / 1_000.0;
        if (v.fract()).abs() < 0.05 {
            format!("{:.0}K", v)
        } else {
            format!("{:.1}K", v)
        }
    } else {
        format_with_commas(n)
    }
}

pub(crate) fn format_tick_num(n: i64) -> String {
    if n >= 1_000_000 {
        let v = (n as f64) / 1_000_000.0;
        if (v.fract()).abs() < 0.05 {
            format!("{:.0}M", v)
        } else {
            format!("{:.1}M", v)
        }
    } else if n >= 1_000 {
        let v = (n as f64) / 1_000.0;
        if n % 1_000 == 0 {
            format!("{}K", n / 1_000)
        } else {
            format!("{:.1}K", v)
        }
    } else {
        n.to_string()
    }
}

fn format_with_commas(n: i64) -> String {
    let neg = n < 0;
    let s = n.unsigned_abs().to_string();
    let bytes = s.as_bytes();
    let mut out = String::with_capacity(s.len() + s.len() / 3 + usize::from(neg));
    if neg {
        out.push('-');
    }
    for (i, &b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(b as char);
    }
    out
}

/// Builds monotone-clamped cubic Bezier SVG path so curves never overshoot below 0 or above peaks.
fn smooth_svg_path(coords: &[(f32, f32)]) -> String {
    if coords.is_empty() {
        return String::new();
    }
    let mut d = format!("M {:.1} {:.1}", coords[0].0, coords[0].1);
    if coords.len() == 1 {
        return d;
    }
    for i in 0..(coords.len() - 1) {
        let p0 = coords[i.saturating_sub(1)];
        let p1 = coords[i];
        let p2 = coords[i + 1];
        let p3 = coords[(i + 2).min(coords.len() - 1)];
        let cp1x = p1.0 + (p2.0 - p0.0) / 6.0;
        let cp2x = p2.0 - (p3.0 - p1.0) / 6.0;
        let min_y = p1.1.min(p2.1);
        let max_y = p1.1.max(p2.1);
        let cp1y = (p1.1 + (p2.1 - p0.1) / 6.0).clamp(min_y, max_y);
        let cp2y = (p2.1 - (p3.1 - p1.1) / 6.0).clamp(min_y, max_y);
        d.push_str(&format!(
            " C {cp1x:.1} {cp1y:.1}, {cp2x:.1} {cp2y:.1}, {:.1} {:.1}",
            p2.0, p2.1
        ));
    }
    d
}

fn build_primary_svg_src(
    series: &[AnalyticsSeriesPointDto],
    metric: AnalyticsChartMetric,
    style: AnalyticsChartStyle,
    compare: AnalyticsChartCompare,
    y_max: i64,
) -> ImageSrc {
    let w = 640.0_f32;
    let h = 168.0_f32;
    let pad_t = 10.0_f32;
    let pad_b = 4.0_f32;
    let plot_h = h - pad_t - pad_b;
    let max_f = y_max.max(1) as f32;
    let y_for = |v: i64| -> f32 { pad_t + plot_h - ((v.max(0) as f32) / max_f) * plot_h };

    let markup = if style == AnalyticsChartStyle::Bar {
        let n = series.len().max(1);
        let slot_w = w / (n as f32);
        let has_prev_pair = compare == AnalyticsChartCompare::Prev;
        let bar_w = if has_prev_pair {
            (slot_w * 0.32).clamp(4.0, 22.0)
        } else {
            (slot_w * 0.44).clamp(6.0, 28.0)
        };
        let mut rects = String::new();
        for (idx, p) in series.iter().enumerate() {
            let cx = slot_w * (idx as f32 + 0.5);
            let bx = if has_prev_pair {
                cx + 1.5
            } else {
                cx - bar_w * 0.5
            };
            let val = metric_value(p, metric);
            let opacity = if p.partial { "0.52" } else { "0.88" };
            if val > 0 {
                let bh = ((val as f32) / max_f * plot_h).max(3.0);
                let by = pad_t + plot_h - bh;
                rects.push_str(&format!(
                    r#"<rect x="{bx:.1}" y="{by:.1}" width="{bar_w:.1}" height="{bh:.1}" rx="3" fill="currentColor" fill-opacity="{opacity}"/>"#
                ));
            } else {
                let by = pad_t + plot_h - 1.5;
                rects.push_str(&format!(
                    r#"<rect x="{bx:.1}" y="{by:.1}" width="{bar_w:.1}" height="1.5" rx="0.75" fill="currentColor" fill-opacity="0.22"/>"#
                ));
            }
        }
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none">{rects}</svg>"#
        )
    } else if series.len() == 1 {
        let val = metric_value(&series[0], metric);
        let y = y_for(val);
        let band = (pad_t + plot_h - y).max(0.0);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><rect x="0" y="{y:.1}" width="{w}" height="{band:.1}" fill="currentColor" fill-opacity="0.10"/><line x1="0" y1="{y:.1}" x2="{w}" y2="{y:.1}" stroke="currentColor" stroke-width="2.0" stroke-dasharray="4 4"/></svg>"#
        )
    } else {
        let n = series.len();
        let step_x = w / ((n - 1) as f32);
        let coords: Vec<(f32, f32)> = series
            .iter()
            .enumerate()
            .map(|(i, p)| ((i as f32) * step_x, y_for(metric_value(p, metric))))
            .collect();
        let has_tail = n >= 2 && series[n - 1].partial;
        let full_line = smooth_svg_path(&coords);
        let solid_line = if has_tail {
            smooth_svg_path(&coords[..(n - 1)])
        } else {
            full_line.clone()
        };
        let baseline = pad_t + plot_h;
        let area = format!(
            "{full_line} L {:.1} {baseline:.1} L {:.1} {baseline:.1} Z",
            coords[n - 1].0,
            coords[0].0
        );
        let tail_svg = if has_tail {
            let a = coords[n - 2];
            let b = coords[n - 1];
            format!(
                r#"<path d="M {:.1} {:.1} L {:.1} {:.1}" fill="none" stroke="currentColor" stroke-width="2.1" stroke-dasharray="5 5" stroke-opacity="0.72" stroke-linecap="round"/>"#,
                a.0, a.1, b.0, b.1
            )
        } else {
            String::new()
        };
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><defs><linearGradient id="pg" x1="0" y1="0" x2="0" y2="1"><stop offset="0%" stop-color="currentColor" stop-opacity="0.16"/><stop offset="100%" stop-color="currentColor" stop-opacity="0.01"/></linearGradient></defs><path d="{area}" fill="url(#pg)"/><path d="{solid_line}" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/>{tail_svg}</svg>"#
        )
    };
    ImageSrc::svg_markup(&markup)
}

fn build_ghost_svg_src(
    series: &[AnalyticsSeriesPointDto],
    metric: AnalyticsChartMetric,
    style: AnalyticsChartStyle,
    compare: AnalyticsChartCompare,
    y_max: i64,
) -> Option<ImageSrc> {
    let show = match compare {
        AnalyticsChartCompare::None => false,
        AnalyticsChartCompare::Total => metric == AnalyticsChartMetric::CleanPv,
        AnalyticsChartCompare::Prev => series.iter().any(|p| prev_metric_value(p, metric) > 0),
    };
    if !show || series.is_empty() {
        return None;
    }
    let w = 640.0_f32;
    let h = 168.0_f32;
    let pad_t = 10.0_f32;
    let pad_b = 4.0_f32;
    let plot_h = h - pad_t - pad_b;
    let max_f = y_max.max(1) as f32;
    let y_for = |v: i64| -> f32 { pad_t + plot_h - ((v.max(0) as f32) / max_f) * plot_h };

    let markup = if style == AnalyticsChartStyle::Bar {
        let n = series.len().max(1);
        let slot_w = w / (n as f32);
        let is_prev_pair = compare == AnalyticsChartCompare::Prev;
        let bar_w = if is_prev_pair {
            (slot_w * 0.32).clamp(4.0, 22.0)
        } else {
            (slot_w * 0.44).clamp(6.0, 28.0)
        };
        let mut rects = String::new();
        for (idx, p) in series.iter().enumerate() {
            let val = ghost_value(p, metric, compare);
            if val <= 0 {
                continue;
            }
            let cx = slot_w * (idx as f32 + 0.5);
            let gx = if is_prev_pair {
                cx - bar_w - 1.5
            } else {
                cx - bar_w * 0.5
            };
            let gh = ((val as f32) / max_f * plot_h).max(2.0);
            let gy = pad_t + plot_h - gh;
            rects.push_str(&format!(
                r#"<rect x="{gx:.1}" y="{gy:.1}" width="{bar_w:.1}" height="{gh:.1}" rx="3" fill="currentColor" fill-opacity="0.24"/>"#
            ));
        }
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none">{rects}</svg>"#
        )
    } else if series.len() == 1 {
        let y = y_for(ghost_value(&series[0], metric, compare));
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><line x1="0" y1="{y:.1}" x2="{w}" y2="{y:.1}" stroke="currentColor" stroke-width="1.5" stroke-dasharray="4 4" stroke-opacity="0.48"/></svg>"#
        )
    } else {
        let n = series.len();
        let step_x = w / ((n - 1) as f32);
        let coords: Vec<(f32, f32)> = series
            .iter()
            .enumerate()
            .map(|(i, p)| ((i as f32) * step_x, y_for(ghost_value(p, metric, compare))))
            .collect();
        let path = smooth_svg_path(&coords);
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><path d="{path}" fill="none" stroke="currentColor" stroke-width="1.6" stroke-dasharray="4 4" stroke-opacity="0.48" stroke-linecap="round"/></svg>"#
        )
    };
    Some(ImageSrc::svg_markup(&markup))
}

fn format_delta_pct(cur: i64, prev: i64, invert_good: bool) -> Option<(String, bool)> {
    if prev <= 0 {
        return None;
    }
    let pct = ((cur - prev) as f64 / (prev as f64)) * 100.0;
    let rounded = pct.abs().round() as i64;
    if rounded == 0 && pct.abs() < 0.5 {
        return Some(("0%".to_string(), true));
    }
    let up = pct >= 0.0;
    let good = if invert_good { !up } else { up };
    let arrow = if up { "↑" } else { "↓" };
    Some((format!("{arrow}{}%", rounded.max(1)), good))
}

pub fn render_trend_chart(
    store: ClientStore,
    series: Vec<AnalyticsSeriesPointDto>,
    metric: AnalyticsChartMetric,
    style: AnalyticsChartStyle,
    compare: AnalyticsChartCompare,
    is_touch: bool,
) -> View {
    if series.is_empty() {
        return view()
            .w_full()
            .h(px(140.0))
            .items_center()
            .justify_center()
            .rounded(px(R::MD))
            .bg(P::subtle())
            .child(ui_txt("—", T::SUBHEAD, FontWeight::MEDIUM, P::ink3()));
    }

    let an = store.analytics;
    let stroke_color = match metric {
        AnalyticsChartMetric::RiskPv => P::purple(),
        _ => P::accent(),
    };
    let metric_lbl = store.tr(match metric {
        AnalyticsChartMetric::Uv => "pulseKpiVisitors",
        AnalyticsChartMetric::Sessions => "pulseChartSessions",
        AnalyticsChartMetric::CleanPv => "pulseKpiPageviews",
        AnalyticsChartMetric::RiskPv => "pulseChartRiskPv",
    });

    let raw_max = series
        .iter()
        .map(|p| metric_value(p, metric).max(ghost_value(p, metric, compare)))
        .max()
        .unwrap_or(1)
        .max(1);
    let (y_max, ticks) = compute_nice_scale(raw_max);

    // Layer 1: Static cached SVG layers (zero re-rasterization on hover!)
    let primary_src = build_primary_svg_src(&series, metric, style, compare, y_max);
    let ghost_src = build_ghost_svg_src(&series, metric, style, compare, y_max);

    let plot_h = if is_touch { 148.0 } else { 184.0 };
    let mut plot_layers = view().relative().flex_1().min_w(px(0.0)).h(px(plot_h));

    // Horizontal hairline reference gridlines aligned with Y-axis ticks
    let tick_count = ticks.len().max(2);
    let mut grid_col = view()
        .absolute()
        .inset_0()
        .pt(px(10.0))
        .pb(px(4.0))
        .flex_col()
        .justify_between();
    for i in 0..tick_count {
        let is_base = i == tick_count - 1;
        grid_col = grid_col.child(view().w_full().h(px(1.0)).bg(if is_base {
            P::line_strong()
        } else {
            P::line()
        }));
    }
    plot_layers = plot_layers.child(grid_col);

    if let Some(g_src) = ghost_src {
        plot_layers = plot_layers.child(
            view()
                .absolute()
                .inset_0()
                .text_color(P::ink3())
                .child(svg(g_src).w_full().h_full()),
        );
    }
    plot_layers = plot_layers.child(
        view()
            .absolute()
            .inset_0()
            .text_color(stroke_color)
            .child(svg(primary_src).w_full().h_full()),
    );

    // Layer 2: 60fps interactive hover / tap hit columns + crosshair
    let len = series.len();
    let series_for_bar = series.clone();
    let peak_idx = series
        .iter()
        .enumerate()
        .max_by_key(|(_, p)| metric_value(p, metric))
        .map(|(i, _)| i)
        .unwrap_or(0);
    let has_partial = series.last().is_some_and(|p| p.partial);
    let metric_lbl_c = metric_lbl.clone();

    let readout = dynamic(move || {
        let hover = an
            .chart_hover_idx
            .get()
            .filter(|&i| i < series_for_bar.len());
        match hover {
            Some(idx) => {
                let pt = &series_for_bar[idx];
                let val = metric_value(pt, metric);
                let prev_val = prev_metric_value(pt, metric);
                let mut row = ui_row(8.0)
                    .items_center()
                    .flex_wrap()
                    .child(
                        view()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(R::FULL))
                            .bg(stroke_color),
                    )
                    .child(
                        ui_txt(pt.label.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                            .tabular_nums(),
                    )
                    .child(
                        ui_txt(
                            format!("{} {}", metric_lbl_c, format_compact_num(val)),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            stroke_color,
                        )
                        .tabular_nums(),
                    );
                if let Some((d_txt, is_good)) =
                    format_delta_pct(val, prev_val, metric == AnalyticsChartMetric::RiskPv)
                {
                    row = row.child(
                        ui_txt(
                            d_txt,
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            if is_good {
                                P::green_text()
                            } else {
                                P::red_text()
                            },
                        )
                        .tabular_nums(),
                    );
                }
                if prev_val > 0 {
                    row = row.child(
                        ui_txt(
                            format!(
                                "({} {})",
                                store.tr("pulseChartPrevShort"),
                                format_compact_num(prev_val)
                            ),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .tabular_nums(),
                    );
                }
                row.child(
                    ui_txt(
                        format!(
                            "PV {} · UV {} · {} {}",
                            format_compact_num(pt.clean_pv),
                            format_compact_num(pt.uv),
                            store.tr("pulseChartTotalShort"),
                            format_compact_num(pt.pv)
                        ),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .tabular_nums(),
                )
            }
            None => {
                let peak = &series_for_bar[peak_idx];
                let peak_val = metric_value(peak, metric);
                let mut row = ui_row(8.0)
                    .items_center()
                    .flex_wrap()
                    .child(
                        view()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(R::FULL))
                            .bg(stroke_color),
                    )
                    .child(ui_txt(
                        metric_lbl_c.clone(),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(
                        ui_txt(
                            format!(
                                "· {} {} ({})",
                                store.tr("pulseChartPeak"),
                                peak.label,
                                format_compact_num(peak_val)
                            ),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink2(),
                        )
                        .tabular_nums(),
                    );
                if has_partial && !is_touch {
                    row = row.child(ui_txt(
                        format!("· {}", store.tr("pulseChartPartialHint")),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                }
                row
            }
        }
    });

    let mut cols = view().absolute().inset_0().flex_row();
    let max_f = y_max.max(1) as f32;
    for (idx, pt) in series.iter().enumerate() {
        let val = metric_value(pt, metric);
        let pct_from_bottom = ((val.max(0) as f32) / max_f).clamp(0.0, 1.0);
        let dot_y = 10.0 + (plot_h - 14.0) * (1.0 - pct_from_bottom);
        let col_hit = view()
            .relative()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .items_center()
            .cursor_pointer()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !is_touch {
                    an.chart_hover_idx.set(Some(idx));
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if !is_touch && an.chart_hover_idx.get_untracked() == Some(idx) {
                    an.chart_hover_idx.set(None);
                }
            })
            .on_press(move |_: &()| {
                an.chart_hover_idx.set(Some(idx));
            })
            .child(
                // 1px vertical crosshair line on active hover/tap
                view().w(px(1.0)).h_full().bg(move || {
                    if an.chart_hover_idx.get() == Some(idx) {
                        P::line_strong()
                    } else {
                        P::transparent()
                    }
                }),
            )
            .child(
                // Active ceramic-ringed data point marker
                view()
                    .absolute()
                    .top(px((dot_y - 4.0).clamp(2.0, plot_h - 10.0)))
                    .w(px(8.0))
                    .h(px(8.0))
                    .rounded(px(R::FULL))
                    .bg(move || {
                        if an.chart_hover_idx.get() == Some(idx) {
                            stroke_color
                        } else {
                            P::transparent()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if an.chart_hover_idx.get() == Some(idx) {
                            P::surface()
                        } else {
                            P::transparent()
                        }
                    }),
            );
        cols = cols.child(col_hit);
    }
    plot_layers = plot_layers.child(cols);

    // Left Y-axis ticks column (native text — zero SVG stretch distortion!)
    let mut y_axis = view()
        .w(px(34.0))
        .flex_shrink_0()
        .h(px(plot_h))
        .pt(px(3.0))
        .pb(px(1.0))
        .pr(px(6.0))
        .flex_col()
        .items_end()
        .justify_between();
    for &tv in ticks.iter().rev() {
        y_axis = y_axis.child(
            ui_txt(format_tick_num(tv), T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums(),
        );
    }

    let plot_row = view()
        .w_full()
        .flex_row()
        .items_stretch()
        .child(y_axis)
        .child(plot_layers);

    // Compact X-axis labels aligned with plot area (offset by Y-axis width)
    let mut axis = view().w_full().pl(px(34.0)).flex_row().justify_between();
    let mut x_indices: Vec<usize> = if len <= 1 {
        vec![0]
    } else if len <= 7 && !is_touch {
        (0..len).collect()
    } else if len <= 3 {
        vec![0, len - 1]
    } else {
        vec![0, len / 3, (len * 2) / 3, len - 1]
    };
    x_indices.dedup();
    for &xi in &x_indices {
        if let Some(p) = series.get(xi) {
            axis = axis.child(
                ui_txt(p.label.clone(), T::MICRO, FontWeight::NORMAL, P::ink3()).tabular_nums(),
            );
        }
    }

    // Reserve unused relative import warning cleanly
    let _ = relative(1.0);

    ui_col(8.0)
        .w_full()
        .child(readout)
        .child(plot_row)
        .child(axis)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn risk_pv_metric_excludes_benign_crawler_traffic() {
        let point = AnalyticsSeriesPointDto {
            label: "05-01".to_string(),
            bucket_start: Utc::now(),
            pv: 1_000,
            clean_pv: 700,
            uv: 400,
            sessions: 450,
            // 180 benign crawlers + 120 actual risk PV (suspect + bot)
            risk_pv: 120,
            partial: false,
            prev_pv: 900,
            prev_clean_pv: 650,
            prev_uv: 360,
            prev_sessions: 400,
            // 160 benign crawlers + 90 actual prev risk PV
            prev_risk_pv: 90,
        };
        assert_eq!(metric_value(&point, AnalyticsChartMetric::RiskPv), 120);
        assert_eq!(prev_metric_value(&point, AnalyticsChartMetric::RiskPv), 90);
    }
}
