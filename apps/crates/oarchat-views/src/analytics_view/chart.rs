//! 2-Layer 60fps Interactive Trend Chart for OarChat Pulse (P1-10).
//!
//! Architecture:
//! - Layer 1 (Static cached SVG via `ImageSrc::svg_markup` using `currentColor` -> `P::accent()` / `P::red()`):
//!   rasterized ONLY when `series` or `metric` changes, NEVER on mouse/touch hover!
//! - Layer 2 (Native NSH flex columns & hover/press hit zones): renders active column highlight
//!   and instant live readout bar at 60fps with ZERO SVG re-rasterization!

use crate::analytics_state::AnalyticsChartMetric;
use crate::state::ClientStore;
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use oarchat_protocol::AnalyticsSeriesPointDto;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{TideAdaptivePalette as P, ui_col, ui_row, ui_txt};

fn metric_value(p: &AnalyticsSeriesPointDto, metric: AnalyticsChartMetric) -> i64 {
    match metric {
        AnalyticsChartMetric::CleanPv => p.clean_pv,
        AnalyticsChartMetric::Uv => p.uv,
        AnalyticsChartMetric::RiskPv => p.risk_pv,
    }
}

/// Builds a crisp SVG polyline + subtle area fill using `currentColor` (zero hardcoded hex!).
fn build_series_svg_src(
    series: &[AnalyticsSeriesPointDto],
    metric: AnalyticsChartMetric,
) -> ImageSrc {
    let w = 640.0_f32;
    let h = 156.0_f32;
    let pad_y = 14.0_f32;
    let max_v = series
        .iter()
        .map(|p| metric_value(p, metric))
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    let markup = if series.len() == 1 {
        // Single data point: render a clean flat level band + centered marker instead of a sloped ramp (Item #50).
        let val = metric_value(&series[0], metric) as f32;
        let y = h - pad_y - (val / max_v) * (h - pad_y * 2.0);
        let cx = w * 0.5;
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><rect x="0" y="{y:.1}" width="{w}" height="{band:.1}" fill="currentColor" fill-opacity="0.10"/><line x1="0" y1="{y:.1}" x2="{w}" y2="{y:.1}" stroke="currentColor" stroke-width="2.0" stroke-dasharray="4 4"/><circle cx="{cx:.1}" cy="{y:.1}" r="4.5" fill="currentColor"/></svg>"#,
            band = (h - y).max(0.0),
        )
    } else {
        let step_x = w / ((series.len() - 1) as f32);
        let mut pts = String::new();
        let mut area = format!("M 0 {h:.1} ");
        for (idx, p) in series.iter().enumerate() {
            let x = (idx as f32) * step_x;
            let val = metric_value(p, metric) as f32;
            let y = h - pad_y - (val / max_v) * (h - pad_y * 2.0);
            if idx > 0 {
                pts.push(' ');
            }
            pts.push_str(&format!("{x:.1},{y:.1}"));
            area.push_str(&format!("L {x:.1} {y:.1} "));
        }
        area.push_str(&format!("L {w:.1} {h:.1} Z"));
        format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {w} {h}" preserveAspectRatio="none"><path d="{area}" fill="currentColor" fill-opacity="0.12"/><polyline fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round" points="{pts}"/></svg>"#
        )
    };
    ImageSrc::svg_markup(&markup)
}

pub fn render_trend_chart(
    store: ClientStore,
    series: Vec<AnalyticsSeriesPointDto>,
    metric: AnalyticsChartMetric,
    is_touch: bool,
) -> View {
    if series.is_empty() {
        return view()
            .w_full()
            .h(px(120.0))
            .items_center()
            .justify_center()
            .rounded(px(R::MD))
            .bg(P::subtle())
            .child(ui_txt("—", T::SUBHEAD, FontWeight::MEDIUM, P::ink3()));
    }

    let an = store.analytics;
    let stroke_color = match metric {
        AnalyticsChartMetric::RiskPv => P::red(),
        AnalyticsChartMetric::Uv => P::green(),
        AnalyticsChartMetric::CleanPv => P::accent(),
    };

    // Layer 1: Static vector polyline (never regenerated on hover)
    let chart_src = build_series_svg_src(&series, metric);
    let svg_layer = view()
        .absolute()
        .inset_0()
        .text_color(stroke_color)
        .child(svg(chart_src).w_full().h_full());

    // Layer 2: Native 60fps interactive hover / tap overlay columns
    let len = series.len();
    let series_for_bar = series.clone();
    let readout = dynamic(move || {
        let idx = an
            .chart_hover_idx
            .get()
            .filter(|&i| i < series_for_bar.len())
            .unwrap_or_else(|| series_for_bar.len().saturating_sub(1));
        let pt = &series_for_bar[idx];
        let val = metric_value(pt, metric);
        ui_row(10.0)
            .items_center()
            .child(ui_txt(
                pt.label.clone(),
                T::CAPTION,
                FontWeight::SEMIBOLD,
                P::ink2(),
            ))
            .child(
                ui_txt(
                    format!("{val}"),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    stroke_color,
                )
                .tabular_nums(),
            )
            .child(
                ui_txt(
                    format!("PV {} · UV {}", pt.pv, pt.uv),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .tabular_nums(),
            )
    });

    let mut cols = view().relative().w_full().h(px(156.0)).flex_row();
    let max_v = series
        .iter()
        .map(|p| metric_value(p, metric))
        .max()
        .unwrap_or(1)
        .max(1) as f32;

    let bar_pad = if len > 30 { 0.0 } else { 2.0 };
    let bar_w = if len > 45 {
        2.0
    } else if len > 16 {
        4.0
    } else {
        8.0
    };
    for (idx, pt) in series.iter().enumerate() {
        let ratio = (metric_value(pt, metric) as f32 / max_v).clamp(0.06, 1.0);
        let col_bar = view()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .flex_col()
            .justify_end()
            .items_center()
            .px(px(bar_pad))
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
                view()
                    .w(px(bar_w))
                    .h(px((ratio * 124.0).max(6.0)))
                    .rounded(px(2.0))
                    .bg(move || {
                        if an.chart_hover_idx.get() == Some(idx) {
                            stroke_color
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
        .h(px(156.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(svg_layer)
        .child(cols);

    // Compact X-axis labels (first, middle, last)
    let first_lbl = series.first().map(|p| p.label.clone()).unwrap_or_default();
    let mid_lbl = series
        .get(len / 2)
        .map(|p| p.label.clone())
        .unwrap_or_default();
    let last_lbl = series.last().map(|p| p.label.clone()).unwrap_or_default();
    let axis = view()
        .w_full()
        .flex_row()
        .justify_between()
        .px(px(2.0))
        .child(ui_txt(first_lbl, T::CAPTION, FontWeight::NORMAL, P::ink3()))
        .child(ui_txt(mid_lbl, T::CAPTION, FontWeight::NORMAL, P::ink3()))
        .child(ui_txt(last_lbl, T::CAPTION, FontWeight::NORMAL, P::ink3()));

    ui_col(8.0)
        .w_full()
        .child(readout)
        .child(plot_box)
        .child(axis)
}
