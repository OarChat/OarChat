//! OarChat Pilot — Unified Pure Rust NSH View & Channel Pilot Card Renderer (Desktop + Mobile).
//!
//! Quiet Precision v5.0 & Paseo Alignment:
//! - Single-sidebar Desktop Island architecture: `pilot_desktop_sidebar` sits directly on
//!   `P::canvas()` beside the Left Icon Rail while `pilot_island_view` renders cleanly inside
//!   the pure ceramic Floating Island (zero duplicate sidebars!).
//! - Project-first collapsible Workspaces sidebar (`sidebar.rs`)
//! - Centered New Workspace canvas inside Main Floating Island (`new_workspace.rs`, never a popup)
//! - Clean Agent Session with Ed25519 permission confirmation, multi-agent tabs, Stop Turn & 12-key Terminal (`session.rs`)
//! - Right `Files / Changes / PR` panel with collapsible dir tree, diff filter, and line-anchored Steer (`changes_panel.rs`)
//! - Native Mobile 4-screen flow (`mobile.rs`, Level-4 `MobileRoute::PilotSession`)
//! - Centered `oarchat_confirm_dialog(..., destr: true)` for destructive archiving
//! - Channel `pilot_card` renderer with strict Guest redaction placeholder (Zero-Peek)

pub mod changes_panel;
pub mod mobile;
pub mod new_workspace;
pub mod session;
pub mod sidebar;

use crate::pilot_api::{self, PilotNativeFolderPurpose};
use crate::pilot_state::{
    PilotAddProjectTab, PilotAnchorRect, PilotGroupBy, PilotModal, PilotPopoverPlacement,
    PilotSurface,
};
use crate::row_hover_wash;
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use changes_panel::render_changes_panel;
pub use mobile::pilot_mobile_session_screen;
use mobile::render_pilot_mobile_list;
use new_workspace::render_new_workspace_canvas;
use nsh_core::element::{ClipboardWrite, input};
use nsh_core::prelude::*;
use oarchat_protocol::PilotCardDto;
use oarchat_theme::{OpsToastTone, TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    enter_modal_sheet, enter_popover, oarchat_button, oarchat_confirm_dialog, oarchat_input,
    oarchat_switch, tide_icon, ui_col, ui_heading, ui_pressable, ui_row, ui_txt,
};
use session::render_pilot_session;
pub use sidebar::pilot_desktop_sidebar;
use sidebar::{project_badge_colors, render_pilot_sidebar};
use std::rc::Rc;
use uuid::Uuid;

pub(crate) fn anchor_from_bounds(b: &Bounds<Points>) -> PilotAnchorRect {
    PilotAnchorRect {
        x: b.origin.x.0,
        y: b.origin.y.0,
        w: b.size.width.0,
        h: b.size.height.0,
    }
}

/// Interactive trigger button that captures exact root-window (`page`) anchor bounds on press
/// (synchronous `page_position - position` for pointer/touch presses, with `ElementRef::measure()`
/// fallback for keyboard activation) so Desktop anchored popovers never drift at any nesting depth.
pub(crate) fn pilot_anchor_pressable(
    id: &str,
    pilot: crate::pilot_state::PilotClientState,
    on_press_with_anchor: impl Fn(Option<PilotAnchorRect>) + 'static,
) -> View {
    let size_slot: Stored<(f32, f32)> = stored((0.0, 0.0));
    let el_ref = element_ref();
    let el_ref_press = el_ref.clone();
    let mut v = view()
        .element_ref(&el_ref)
        .role(AccessibilityRole::Button)
        .cursor_pointer()
        .window_drag(false)
        .transition()
        .duration(oarchat_theme::TideMotion::MICRO_MS)
        .ease_out()
        .active(|s| s.opacity(0.84))
        .on_layout(move |b: &Bounds<Points>| {
            if b.size.width.0 > 0.5 && b.size.height.0 > 0.5 {
                size_slot.replace((b.size.width.0, b.size.height.0));
            }
        })
        .on_press(move |ev: &PressEvent| {
            let (w, h) = size_slot.get();
            if (ev.page_position.x.0 > 0.0 || ev.page_position.y.0 > 0.0) && w > 0.5 && h > 0.5 {
                on_press_with_anchor(Some(PilotAnchorRect {
                    x: ev.page_position.x.0 - ev.position.x.0,
                    y: ev.page_position.y.0 - ev.position.y.0,
                    w,
                    h,
                }));
            } else {
                on_press_with_anchor(None);
                let ans = el_ref_press.measure();
                crate::live_api::spawn_app(async move {
                    if let Some(m) = ans.await {
                        pilot.popover_anchor.set(Some(PilotAnchorRect {
                            x: m.page.x.0,
                            y: m.page.y.0,
                            w: m.frame.size.width.0,
                            h: m.frame.size.height.0,
                        }));
                    }
                });
            }
        });
    if !id.is_empty() {
        v = v.test_id(id);
    }
    v
}

pub(crate) fn provider_icon_for(provider_id: &str) -> I {
    match provider_id {
        "antigravity" => I::ProviderAntigravity,
        "pi" | "omp" => I::ProviderPi,
        "claude" => I::ProviderClaude,
        "codex" => I::ProviderCodex,
        _ => I::Bot,
    }
}

pub(crate) fn mode_shield_icon(icon_key: &str, mode_id: &str, tier: &str) -> (I, AdaptiveColor) {
    match icon_key {
        "shield_off" => (I::ShieldOff, P::amber_text()),
        "shield_alert" => (I::ShieldAlert, P::amber_text()),
        "shield_plus" => (I::ShieldPlus, P::accent()),
        "shield_plan" => (I::FileText, P::ink3()),
        "shield" => (I::Shield, P::ink3()),
        _ => match mode_id {
            "full-access" | "allow-all" | "bypassPermissions" | "yolo" => {
                (I::ShieldOff, P::amber_text())
            }
            "auto" | "auto-approve" | "act" => (I::ShieldAlert, P::amber_text()),
            "accept-edits" | "acceptEdits" | "write-approval" | "smart-approve" => {
                (I::ShieldPlus, P::accent())
            }
            "plan" => (I::FileText, P::ink3()),
            _ => (
                I::Shield,
                if tier == "dangerous" {
                    P::amber_text()
                } else {
                    P::ink3()
                },
            ),
        },
    }
}

pub(crate) fn thinking_desc_key(option_id: &str) -> &'static str {
    match option_id.to_ascii_lowercase().as_str() {
        "off" | "none" => "pilotThinkingDescOff",
        "low" | "minimal" => "pilotThinkingDescLow",
        "medium" => "pilotThinkingDescMedium",
        "high" => "pilotThinkingDescHigh",
        "xhigh" | "extra" => "pilotThinkingDescExtra",
        "max" => "pilotThinkingDescMax",
        _ => "pilotModeDescThinking",
    }
}

fn mode_description_key(mode: &str) -> &'static str {
    match mode {
        "plan" => "pilotModeDescPlan",
        "auto" | "auto-approve" | "act" => "pilotModeDescAuto",
        "full-access" | "allow-all" | "bypassPermissions" | "yolo" => "pilotModeDescFullAccess",
        "accept-edits" | "acceptEdits" | "smart-approve" | "write-approval" => {
            "pilotModeDescAcceptEdits"
        }
        "ask" | "always-ask" => "pilotModeDescAsk",
        "build" => "pilotModeDescBuild",
        "low" | "medium" | "high" | "xhigh" => "pilotModeDescThinking",
        _ => "pilotModeDescDefault",
    }
}

#[derive(Clone)]
pub(crate) struct ResolvedActiveHarnessUi {
    pub has_installed: bool,
    pub provider_id: String,
    pub model_label: String,
    pub thinking_options: Vec<oarchat_protocol::PilotThinkingOptionDto>,
    pub active_thinking_label: Option<String>,
    pub mode_specs: Vec<oarchat_protocol::PilotModeSpecDto>,
    pub active_mode: Option<oarchat_protocol::PilotModeSpecDto>,
}

pub(crate) fn resolve_host_harnesses_slice<'a>(
    ov: Option<&'a oarchat_protocol::PilotOverviewResponse>,
    host_id: Option<&str>,
) -> &'a [oarchat_protocol::PilotHarnessCapabilityDto] {
    ov.and_then(|o| {
        host_id
            .and_then(|hid| o.hosts.iter().find(|h| h.id == hid))
            .or_else(|| o.hosts.iter().find(|h| h.status == "online"))
            .or_else(|| o.hosts.first())
            .map(|h| h.harnesses.as_slice())
    })
    .unwrap_or(&[])
}

pub(crate) fn resolve_active_harness_ui(
    ov: Option<&oarchat_protocol::PilotOverviewResponse>,
    host_id: Option<&str>,
    provider: &str,
    model: &str,
    thinking_id: Option<&str>,
    mode_id: &str,
) -> ResolvedActiveHarnessUi {
    let caps = resolve_host_harnesses_slice(ov, host_id);
    let installed: Vec<&oarchat_protocol::PilotHarnessCapabilityDto> =
        caps.iter().filter(|c| c.available).collect();

    if installed.is_empty() {
        return ResolvedActiveHarnessUi {
            has_installed: false,
            provider_id: provider.to_string(),
            model_label: String::new(),
            thinking_options: Vec::new(),
            active_thinking_label: None,
            mode_specs: Vec::new(),
            active_mode: None,
        };
    }

    let cap = installed
        .iter()
        .copied()
        .find(|c| c.provider_id == provider)
        .unwrap_or(installed[0]);
    let model_specs = cap.effective_model_specs();
    let mode_specs = cap.effective_mode_specs();

    let mod_spec = model_specs
        .iter()
        .find(|m| m.id == model)
        .or_else(|| model_specs.iter().find(|m| m.is_default))
        .or_else(|| model_specs.first())
        .cloned();

    let (model_label, thinking_options, default_think) = match mod_spec {
        Some(ms) => (ms.label, ms.thinking_options, ms.default_thinking_option_id),
        None => (
            oarchat_protocol::format_pilot_provider_name(&cap.provider_id),
            Vec::new(),
            None,
        ),
    };

    let active_thinking_label = if thinking_options.is_empty() {
        None
    } else {
        thinking_id
            .and_then(|tid| thinking_options.iter().find(|o| o.id == tid))
            .or_else(|| {
                default_think
                    .as_deref()
                    .and_then(|dt| thinking_options.iter().find(|o| o.id == dt))
            })
            .or_else(|| thinking_options.first())
            .map(|o| o.label.clone())
    };

    let active_mode = if mode_specs.is_empty() {
        None
    } else {
        mode_specs
            .iter()
            .find(|m| m.id == mode_id)
            .or_else(|| mode_specs.iter().find(|m| m.id == "full-access"))
            .or_else(|| mode_specs.first())
            .cloned()
    };

    ResolvedActiveHarnessUi {
        has_installed: true,
        provider_id: cap.provider_id.clone(),
        model_label,
        thinking_options,
        active_thinking_label,
        mode_specs,
        active_mode,
    }
}

#[derive(Clone)]
struct InstalledProviderGroup {
    provider_id: String,
    display_name: String,
    models: Vec<oarchat_protocol::PilotModelSpecDto>,
    modes: Vec<oarchat_protocol::PilotModeSpecDto>,
}

#[derive(Clone)]
struct UninstalledHarnessEntry {
    provider_id: String,
    display_name: String,
    install_cmd: &'static str,
}

fn collect_installed_groups_and_uninstalled(
    host_caps: &[oarchat_protocol::PilotHarnessCapabilityDto],
) -> (Vec<InstalledProviderGroup>, Vec<UninstalledHarnessEntry>) {
    let mut installed_groups = Vec::new();
    let mut installed_ids = std::collections::HashSet::<String>::new();

    for cap in host_caps.iter().filter(|c| c.available) {
        installed_ids.insert(cap.provider_id.clone());
        let models = cap.effective_model_specs();
        let modes = cap.effective_mode_specs();
        installed_groups.push(InstalledProviderGroup {
            provider_id: cap.provider_id.clone(),
            display_name: cap.display_name.clone(),
            models,
            modes,
        });
    }

    let mut uninstalled = Vec::new();
    let mut seen_uninstalled = std::collections::HashSet::<String>::new();
    for cap in host_caps.iter().filter(|c| !c.available) {
        if seen_uninstalled.insert(cap.provider_id.clone()) {
            uninstalled.push(UninstalledHarnessEntry {
                install_cmd: oarchat_protocol::pilot_harness_install_command(&cap.provider_id),
                provider_id: cap.provider_id.clone(),
                display_name: cap.display_name.clone(),
            });
        }
    }
    for spec in oarchat_protocol::PILOT_BUILTIN_HARNESSES
        .iter()
        .filter(|s| s.category == "native")
    {
        if !installed_ids.contains(spec.provider_id)
            && seen_uninstalled.insert(spec.provider_id.to_string())
        {
            uninstalled.push(UninstalledHarnessEntry {
                provider_id: spec.provider_id.to_string(),
                display_name: spec.display_name.to_string(),
                install_cmd: oarchat_protocol::pilot_harness_install_command(spec.provider_id),
            });
        }
    }

    (installed_groups, uninstalled)
}

fn centered_modal_shell(
    id: &str,
    title: String,
    vp: ViewportProfile,
    on_close: impl Fn() + 'static,
    body: View,
) -> View {
    let on_close_bg = Rc::new(on_close);
    let on_close_btn = Rc::clone(&on_close_bg);
    let card = ui_col(14.0)
        .test_id(id)
        .w_full()
        .max_w(px(460.0))
        .p(px(18.0))
        .rounded(px(R::LG))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(ui_heading(title, T::TITLE, P::ink()))
                .child(
                    ui_pressable(&format!("{id}-close"), move || on_close_btn())
                        .w(px(28.0))
                        .h(px(28.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(row_hover_wash()))
                        .child(tide_icon(I::Close, 15.0, P::ink3())),
                ),
        )
        .child(body);

    view()
        .test_id(&format!("{id}-backdrop"))
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .items_center()
        .justify_center()
        .p(px(16.0))
        .on_press(move |_: &()| on_close_bg())
        .child(enter_popover(card, vp.reduce_motion))
}

#[allow(clippy::too_many_arguments)]
fn desktop_anchored_popover_shell(
    id: &str,
    title: String,
    subtitle: Option<String>,
    pop_w: f32,
    est_min_h: f32,
    anchor: Option<PilotAnchorRect>,
    placement: PilotPopoverPlacement,
    container: Option<PilotAnchorRect>,
    vp: ViewportProfile,
    on_close: impl Fn() + 'static,
    body: View,
) -> View {
    let on_close_bg = Rc::new(on_close);
    let on_close_btn = Rc::clone(&on_close_bg);

    let (ox, oy, cw, ch) = match container {
        Some(c) if c.w > 10.0 && c.h > 10.0 => (c.x, c.y, c.w, c.h),
        _ => {
            let ww = window().width.0;
            let wh = window().height.0;
            (
                0.0,
                0.0,
                if ww > 10.0 { ww } else { vp.width.max(960.0) },
                if wh > 10.0 { wh } else { 820.0 },
            )
        }
    };

    let eff_w = pop_w.min((cw - 24.0).max(220.0));
    let mut header_left = ui_col(1.5).flex_1().min_w(px(0.0)).child(
        ui_txt(title, 12.5, FontWeight::SEMIBOLD, P::ink2())
            .line_height(px(16.0))
            .truncate(),
    );
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        header_left = header_left.child(
            ui_txt(sub, T::MICRO, FontWeight::NORMAL, P::ink4())
                .line_height(px(14.0))
                .truncate(),
        );
    }

    let mut card = ui_col(0.0)
        .test_id(id)
        .w(px(eff_w))
        .rounded(px(R::LG))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .overflow_hidden()
        .on_press(|_: &()| {})
        .child(
            ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .pt(px(9.0))
                .pb(px(6.0))
                .items_center()
                .justify_between()
                .child(header_left)
                .child(
                    ui_pressable(&format!("{id}-close"), move || on_close_btn())
                        .w(px(24.0))
                        .h(px(24.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(row_hover_wash()))
                        .child(tide_icon(I::Close, 13.0, P::ink3())),
                ),
        )
        .child(
            ui_col(0.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .px(px(10.0))
                .pt(px(2.0))
                .pb(px(10.0))
                .child(body),
        );

    if let Some(a) = anchor {
        let ax = a.x - ox;
        let ay = a.y - oy;
        let raw_left = match placement {
            PilotPopoverPlacement::BelowStart | PilotPopoverPlacement::AboveStart => ax,
            PilotPopoverPlacement::BelowEnd | PilotPopoverPlacement::AboveEnd => ax + a.w - eff_w,
        };
        let left = raw_left.clamp(12.0, (cw - eff_w - 12.0).max(12.0));

        let space_below = ch - (ay + a.h + 6.0) - 12.0;
        let space_above = ay - 6.0 - 12.0;
        let prefer_above = matches!(
            placement,
            PilotPopoverPlacement::AboveStart | PilotPopoverPlacement::AboveEnd
        );
        let place_above = if prefer_above {
            space_above >= 140.0 || space_above >= space_below
        } else {
            space_below < est_min_h && space_above > space_below
        };

        if place_above {
            let bottom_px = (ch - ay + 6.0).clamp(12.0, (ch - 120.0).max(12.0));
            let max_card_h = (ch - bottom_px - 12.0).clamp(160.0, 500.0);
            card = card
                .absolute()
                .left(px(left))
                .bottom(px(bottom_px))
                .max_h(px(max_card_h));
        } else {
            let top_px = (ay + a.h + 6.0).clamp(12.0, (ch - 160.0).max(12.0));
            let max_card_h = (ch - top_px - 12.0).clamp(160.0, 500.0);
            card = card
                .absolute()
                .left(px(left))
                .top(px(top_px))
                .max_h(px(max_card_h));
        }
    } else {
        let fallback_left = ((cw - eff_w) * 0.5).max(12.0);
        card = card
            .absolute()
            .left(px(fallback_left))
            .top(px(64.0))
            .max_h(px((ch - 88.0).clamp(200.0, 500.0)));
    }

    // Transparent click-outside backdrop — ZERO fullscreen dark dimming on Desktop popovers!
    view()
        .test_id(&format!("{id}-backdrop"))
        .absolute()
        .inset_0()
        .on_press(move |_: &()| on_close_bg())
        .child(enter_popover(card, vp.reduce_motion))
}

fn mobile_bottom_sheet_shell(
    store: ClientStore,
    id: &str,
    title: String,
    subtitle: Option<String>,
    vp: ViewportProfile,
    on_close: impl Fn() + 'static,
    body: View,
) -> View {
    let on_close_bg = Rc::new(on_close);
    let on_close_btn = Rc::clone(&on_close_bg);
    let safe_bottom = store.viewport_chrome_memo.get_untracked().safe_bottom;
    let wh = window().height.0;
    let max_sheet_h = if wh > 10.0 {
        (wh * 0.84).clamp(300.0, 680.0)
    } else {
        640.0
    };

    let grabber = view()
        .w_full()
        .pt(px(8.0))
        .pb(px(4.0))
        .items_center()
        .justify_center()
        .child(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::line_strong()),
        );

    let mut hdr_left = ui_col(1.5).flex_1().min_w(px(0.0)).child(
        ui_txt(title, T::TITLE, FontWeight::SEMIBOLD, P::ink())
            .line_height(px(21.0))
            .truncate(),
    );
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        hdr_left = hdr_left.child(
            ui_txt(sub, T::CAPTION, FontWeight::NORMAL, P::ink3())
                .line_height(px(16.0))
                .truncate(),
        );
    }

    let sheet = ui_col(0.0)
        .test_id(id)
        .w_full()
        .max_h(px(max_sheet_h))
        .rounded_t(px(20.0))
        .bg(P::sheet_canvas())
        .border_t_1()
        .border_color(P::sheet_card_border())
        .shadow_lg()
        .overflow_hidden()
        .on_press(|_: &()| {})
        .child(grabber)
        .child(
            ui_row(8.0)
                .w_full()
                .px(px(16.0))
                .pt(px(4.0))
                .pb(px(10.0))
                .items_center()
                .justify_between()
                .child(hdr_left)
                .child(
                    ui_pressable(&format!("{id}-close"), move || on_close_btn())
                        .w(px(36.0))
                        .h(px(36.0))
                        .rounded(px(R::FULL))
                        .bg(P::sheet_close_bg())
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(P::sheet_close_hover()))
                        .child(tide_icon(I::Close, 15.0, P::ink2())),
                ),
        )
        .child(
            ui_col(0.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .px(px(14.0))
                .pt(px(2.0))
                .pb(px(16.0 + safe_bottom))
                .child(body),
        );

    view()
        .test_id(&format!("{id}-backdrop"))
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .flex_col()
        .justify_end()
        .on_press(move |_: &()| on_close_bg())
        .child(enter_modal_sheet(sheet, vp.reduce_motion))
}

#[allow(clippy::too_many_arguments)]
fn adaptive_picker_shell(
    store: ClientStore,
    is_mobile_sheet: bool,
    id: &str,
    title: String,
    subtitle: Option<String>,
    pop_w: f32,
    est_min_h: f32,
    anchor: Option<PilotAnchorRect>,
    placement: PilotPopoverPlacement,
    container: Option<PilotAnchorRect>,
    vp: ViewportProfile,
    on_close: impl Fn() + 'static,
    body: View,
) -> View {
    if is_mobile_sheet {
        mobile_bottom_sheet_shell(store, id, title, subtitle, vp, on_close, body)
    } else {
        desktop_anchored_popover_shell(
            id, title, subtitle, pop_w, est_min_h, anchor, placement, container, vp, on_close, body,
        )
    }
}

/// Top-level Pilot overlay host mounted on `desktop_island_shell` so Desktop anchored popovers
/// from BOTH `pilot_desktop_sidebar` and `pilot_island_view` float seamlessly above the entire
/// window without clipping against sidebar edges.
pub fn pilot_overlay_layer(store: ClientStore) -> View {
    let container_rect: Stored<Option<PilotAnchorRect>> = stored(None);
    let is_pilot_active = computed(move || {
        store.rail_view.get() == RailView::Apps
            && store.active_workspace_app.get() == Some(WorkspaceAppId::Pilot)
            && !store.is_workspace_guest()
    });
    let overlay_key = computed(move || {
        if !is_pilot_active.get() {
            return (PilotModal::None, false, store.locale.get());
        }
        (
            store.pilot.modal.get(),
            store.viewport_flags_memo.get().is_compact_shell,
            store.locale.get(),
        )
    });
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .on_layout(move |b: &Bounds<Points>| {
            if b.size.width.0 > 1.0 && b.size.height.0 > 1.0 {
                container_rect.replace(Some(anchor_from_bounds(b)));
            }
        })
        .child(dynamic(move || {
            let (modal, is_compact, _loc) = overlay_key.get();
            if modal == PilotModal::None {
                return view().key("pilot-ov-none");
            }
            let key = format!("pilot-ov-{modal:?}-{is_compact}");
            untracked(|| {
                render_pilot_modal_content(store, modal, is_compact, container_rect.get(), false)
            })
            .key(key)
        }))
}

pub(crate) fn render_pilot_modal_overlay(store: ClientStore) -> View {
    render_pilot_modal_overlay_for(store, false)
}

pub(crate) fn render_pilot_modal_overlay_for(
    store: ClientStore,
    is_mobile_session_screen: bool,
) -> View {
    let container_rect: Stored<Option<PilotAnchorRect>> = stored(None);
    let overlay_key = computed(move || {
        let is_compact = store.viewport_flags_memo.get().is_compact_shell;
        if !is_mobile_session_screen && is_compact && store.pilot.mobile_session_open.get() {
            return (PilotModal::None, is_compact, store.locale.get());
        }
        (store.pilot.modal.get(), is_compact, store.locale.get())
    });
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .on_layout(move |b: &Bounds<Points>| {
            if b.size.width.0 > 1.0 && b.size.height.0 > 1.0 {
                container_rect.replace(Some(anchor_from_bounds(b)));
            }
        })
        .child(dynamic(move || {
            let (modal, is_compact, _loc) = overlay_key.get();
            if modal == PilotModal::None {
                return view().key("pilot-ov-none");
            }
            let key = format!("pilot-ov-{modal:?}-{is_compact}-{is_mobile_session_screen}");
            untracked(|| {
                render_pilot_modal_content(
                    store,
                    modal,
                    is_compact,
                    container_rect.get(),
                    is_mobile_session_screen,
                )
            })
            .key(key)
        }))
}

/// Builds a stable, non-flickering Pilot modal or popover shell.
///
/// Always invoked inside `untracked(|| ...)` keyed strictly by `(modal, is_compact, locale)` so
/// background `pilot.overview` polling, tab switching, host switching, and row clicks NEVER tear
/// down the shell or replay `enter_popover` / `enter_modal_sheet`. All dynamic state lives inside
/// fine-grained child `dynamic(...)` blocks.
fn render_pilot_modal_content(
    store: ClientStore,
    modal: PilotModal,
    is_compact: bool,
    container_rect: Option<PilotAnchorRect>,
    is_mobile_session_screen: bool,
) -> View {
    let pilot = store.pilot;
    if modal == PilotModal::None {
        return view();
    }
    let vp = store.viewport.get_untracked();
    let is_mobile_sheet = is_mobile_session_screen || vp.is_touch || is_compact;
    let row_min_h = if is_mobile_sheet { 44.0 } else { 36.0 };
    let anchor = pilot.popover_anchor.get_untracked();
    let placement = pilot.popover_placement.get_untracked();

    on_key_with(
        "Escape",
        KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        },
        move |_| {
            if !store.is_escape_consumed_untracked()
                && pilot.modal.get_untracked() != PilotModal::None
            {
                pilot.close_modal();
                store.mark_escape_consumed();
            }
        },
    );

    match modal {
        PilotModal::None => view(),
        PilotModal::ConfirmArchive {
            pilot_workspace_id,
            title,
        } => {
            let pws_id = pilot_workspace_id.clone();
            let keeps_dir_on_disk = pilot
                .overview
                .with_untracked(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.workspaces.iter().find(|w| w.id == pilot_workspace_id))
                        .map(|w| w.isolation_mode != "worktree")
                })
                .or_else(|| {
                    pilot.detail.with_untracked(|d| {
                        d.as_ref()
                            .filter(|x| x.workspace.id == pilot_workspace_id)
                            .map(|x| x.workspace.isolation_mode != "worktree")
                    })
                })
                .unwrap_or(false);
            let body_key = if keeps_dir_on_disk {
                "pilotArchiveConfirmBodyKeepDir"
            } else {
                "pilotArchiveConfirmBody"
            };
            let msg = format!("{title} — {}", store.tr(body_key));
            oarchat_confirm_dialog(
                "pilot-confirm-archive-dialog",
                &store.tr("pilotArchiveConfirmTitle"),
                &msg,
                &store.tr("pilotCancel"),
                &store.tr("pilotArchiveConfirmCta"),
                true,
                vp,
                move || pilot.close_modal(),
                move || pilot_api::archive_pilot_workspace_action(store, pws_id.clone()),
            )
        }
        PilotModal::DisplayPrefs => {
            let body = view().w_full().child(dynamic(move || {
                let gb = pilot.group_by.get();
                let active_host_filter = pilot.host_filter_id.get();
                let hosts = pilot
                    .overview
                    .with(|ov| ov.as_ref().map(|o| o.hosts.clone()).unwrap_or_default());

                let group_btn = |id: &'static str, mode: PilotGroupBy, key: &'static str| {
                    let sel = gb == mode;
                    ui_pressable(id, move || pilot.group_by.set(mode))
                        .flex_1()
                        .min_h(px(if is_mobile_sheet { 38.0 } else { 30.0 }))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .bg(if sel { P::active_pill() } else { P::subtle() })
                        .border_1()
                        .border_color(if sel { P::line_strong() } else { P::line() })
                        .child(ui_txt(
                            store.tr(key),
                            T::CAPTION,
                            if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if sel { P::ink() } else { P::ink3() },
                        ))
                };

                let mut host_pills = ui_row(6.0).w_full().flex_wrap();
                let all_sel = active_host_filter.is_none();
                host_pills = host_pills.child(
                    ui_pressable("pilot-pref-host-all", move || {
                        pilot.host_filter_id.set(None);
                    })
                    .min_h(px(if is_mobile_sheet { 34.0 } else { 28.0 }))
                    .px(px(10.0))
                    .rounded(px(R::FULL))
                    .bg(if all_sel {
                        P::accent_soft()
                    } else {
                        P::subtle()
                    })
                    .border_1()
                    .border_color(if all_sel {
                        P::accent_border()
                    } else {
                        P::line()
                    })
                    .child(ui_txt(
                        store.tr("pilotFilterAllHosts"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        if all_sel { P::accent() } else { P::ink2() },
                    )),
                );
                for h in hosts {
                    let hid = h.id.clone();
                    let sel = active_host_filter.as_deref() == Some(h.id.as_str());
                    host_pills = host_pills.child(
                        ui_pressable(&format!("pilot-pref-host-{}", h.id), move || {
                            pilot.host_filter_id.set(Some(hid.clone()));
                        })
                        .min_h(px(if is_mobile_sheet { 34.0 } else { 28.0 }))
                        .px(px(10.0))
                        .rounded(px(R::FULL))
                        .bg(if sel { P::accent_soft() } else { P::subtle() })
                        .border_1()
                        .border_color(if sel { P::accent_border() } else { P::line() })
                        .child(ui_txt(
                            h.name,
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            if sel { P::accent() } else { P::ink2() },
                        )),
                    );
                }

                ui_col(12.0)
                    .w_full()
                    .child(
                        ui_col(6.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("pilotGroupByLabel"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            ))
                            .child(
                                ui_row(5.0)
                                    .w_full()
                                    .child(group_btn(
                                        "pilot-pref-proj",
                                        PilotGroupBy::Project,
                                        "pilotGroupByProject",
                                    ))
                                    .child(group_btn(
                                        "pilot-pref-status",
                                        PilotGroupBy::Status,
                                        "pilotGroupByStatus",
                                    ))
                                    .child(group_btn(
                                        "pilot-pref-flat",
                                        PilotGroupBy::Flat,
                                        "pilotGroupByFlat",
                                    )),
                            ),
                    )
                    .child(
                        ui_col(6.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("pilotHostsLabel"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            ))
                            .child(host_pills),
                    )
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .pt(px(2.0))
                            .justify_between()
                            .child(ui_txt(
                                store.tr("pilotShowDiffStats"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink(),
                            ))
                            .child(oarchat_switch(
                                "pilot-pref-diff-toggle",
                                pilot.show_diff_stats_in_sidebar,
                                move |next| pilot.show_diff_stats_in_sidebar.set(next),
                            )),
                    )
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-display-prefs-modal",
                store.tr("pilotDisplayPrefs"),
                None,
                268.0,
                220.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::CreateProject => {
            // Paseo-aligned modal keyboard navigation: ArrowUp/ArrowDown + Ctrl+1..3
            if !is_mobile_sheet {
                on_key_with(
                    "ArrowDown",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        ..Default::default()
                    },
                    move |_| {
                        if pilot.add_proj_tab.get_untracked() == PilotAddProjectTab::Existing {
                            let count = pilot_api::filter_discovered_folders(
                                &pilot.discovered_folders.get_untracked(),
                                &pilot.add_proj_search.get_untracked(),
                            )
                            .len();
                            if count > 0 {
                                pilot.add_proj_selected_idx.update(|i| {
                                    *i = (*i + 1).min(count.saturating_sub(1));
                                });
                            }
                        }
                    },
                );
                on_key_with(
                    "ArrowUp",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        ..Default::default()
                    },
                    move |_| {
                        if pilot.add_proj_tab.get_untracked() == PilotAddProjectTab::Existing {
                            pilot.add_proj_selected_idx.update(|i| {
                                *i = i.saturating_sub(1);
                            });
                        }
                    },
                );
                for (chord, tab) in [
                    ("ctrl+1", PilotAddProjectTab::Existing),
                    ("ctrl+2", PilotAddProjectTab::Clone),
                    ("ctrl+3", PilotAddProjectTab::NewFolder),
                ] {
                    on_key_with(
                        chord,
                        KeyOptions {
                            when: nsh_core::keymap::When::Always,
                            ..Default::default()
                        },
                        move |_| pilot.add_proj_tab.set(tab),
                    );
                }
            }

            // Fine-grained host pill: updates on host/overview changes WITHOUT flickering the modal!
            let host_pill_dyn = dynamic(move || {
                let selected_host_id = pilot.add_proj_host_id.get();
                let hosts = pilot
                    .overview
                    .with(|ov| ov.as_ref().map(|o| o.hosts.clone()).unwrap_or_default());
                let current_host = selected_host_id
                    .as_deref()
                    .and_then(|hid| hosts.iter().find(|h| h.id == hid))
                    .or_else(|| hosts.first())
                    .cloned();
                let host_label = current_host
                    .as_ref()
                    .map(|h| h.name.clone())
                    .unwrap_or_else(|| store.tr("pilotThisDevice"));
                let host_online = current_host.as_ref().is_none_or(|h| h.status == "online");
                let hosts_for_cycle = hosts.clone();

                ui_pressable("pilot-add-proj-host-cycle", move || {
                    if hosts_for_cycle.len() > 1 {
                        let cur = pilot.add_proj_host_id.get_untracked();
                        let next_idx = cur
                            .as_deref()
                            .and_then(|cid| hosts_for_cycle.iter().position(|h| h.id == cid))
                            .map(|i| (i + 1) % hosts_for_cycle.len())
                            .unwrap_or(0);
                        pilot
                            .add_proj_host_id
                            .set(Some(hosts_for_cycle[next_idx].id.clone()));
                        pilot_api::load_local_discovered_folders(store);
                    }
                })
                .h(px(28.0))
                .px(px(9.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(row_hover_wash()))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .relative()
                        .w(px(15.0))
                        .h(px(15.0))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Laptop, 14.0, P::ink3()))
                        .child(
                            view()
                                .absolute()
                                .right(px(-1.0))
                                .bottom(px(-1.0))
                                .w(px(6.5))
                                .h(px(6.5))
                                .rounded(px(R::FULL))
                                .bg(if host_online {
                                    P::green_dot()
                                } else {
                                    P::ink4()
                                })
                                .border_1()
                                .border_color(P::menu_surface()),
                        ),
                )
                .child(ui_txt(host_label, T::CAPTION, FontWeight::MEDIUM, P::ink2()).truncate())
                .child(if hosts.len() > 1 {
                    tide_icon(I::ChevronDown, 11.5, P::ink3())
                } else {
                    view()
                })
            });

            // Fine-grained 3-segment pill bar: instant tab highlight with zero card remount!
            let tabs_bar_dyn = dynamic(move || {
                let active_tab = pilot.add_proj_tab.get();
                let seg_tab =
                    |id: &'static str, tab: PilotAddProjectTab, icon: I, key: &'static str| {
                        let sel = active_tab == tab;
                        ui_pressable(id, move || pilot.add_proj_tab.set(tab))
                            .flex_1()
                            .min_h(px(if is_mobile_sheet { 36.0 } else { 31.0 }))
                            .px(px(8.0))
                            .rounded(px(R::FULL))
                            .bg(if sel { P::surface() } else { P::transparent() })
                            .border_1()
                            .border_color(if sel { P::line() } else { P::transparent() })
                            .flex_row()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .child(tide_icon(
                                icon,
                                13.5,
                                if sel { P::ink() } else { P::ink3() },
                            ))
                            .child(ui_txt(
                                store.tr(key),
                                T::CAPTION,
                                if sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if sel { P::ink() } else { P::ink3() },
                            ))
                    };

                ui_row(3.0)
                    .w_full()
                    .p(px(3.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(seg_tab(
                        "pilot-add-proj-tab-existing",
                        PilotAddProjectTab::Existing,
                        I::Folder,
                        "pilotAddProjTabExisting",
                    ))
                    .child(seg_tab(
                        "pilot-add-proj-tab-clone",
                        PilotAddProjectTab::Clone,
                        I::BrandGithub,
                        "pilotAddProjTabClone",
                    ))
                    .child(seg_tab(
                        "pilot-add-proj-tab-new",
                        PilotAddProjectTab::NewFolder,
                        I::Plus,
                        "pilotAddProjTabNewFolder",
                    ))
            });

            // Pixel-locked fixed body height (`274px` Desktop / `276px` Mobile) so switching between
            // Existing / Clone / New folder or filtering folders NEVER changes the modal size!
            let body_h = if is_mobile_sheet { 276.0 } else { 274.0 };
            let browse_visible_memo = computed(move || {
                let host_id = pilot.add_proj_host_id.get();
                !is_mobile_sheet && pilot_api::is_host_local_desktop(store, host_id.as_deref())
            });

            let tab_body_dyn = view().w_full().h(px(body_h)).child(dynamic(move || {
                let active_tab = pilot.add_proj_tab.get();
                let show_native_browse = browse_visible_memo.get();
                match active_tab {
                    PilotAddProjectTab::Existing => {
                        let search_field = ui_row(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(if is_mobile_sheet { 40.0 } else { 38.0 }))
                            .px(px(12.0))
                            .rounded(px(10.0))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .child(tide_icon(I::Search, 14.5, P::ink3()))
                            .child(
                                input()
                                    .test_id("pilot-add-proj-search")
                                    .value(move || pilot.add_proj_search.get())
                                    .placeholder(store.tr("pilotAddProjSearchPlaceholder"))
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .h_full()
                                    .bg(P::transparent())
                                    .text_size(px(if is_mobile_sheet {
                                        T::BODY_MOBILE
                                    } else {
                                        13.5
                                    }))
                                    .text_color(P::ink())
                                    .on_change(move |v: &str| {
                                        batch(|| {
                                            pilot.add_proj_search.set(v.to_string());
                                            pilot.add_proj_selected_idx.set(0);
                                        });
                                    })
                                    .on_submit(move |_: &str| {
                                        pilot_api::submit_add_project_modal_action(store);
                                    }),
                            );

                        let mut top_row = ui_row(8.0).flex_shrink_0().w_full().child(search_field);
                        if show_native_browse {
                            top_row = top_row.child(
                                ui_pressable("pilot-add-proj-browse", move || {
                                    pilot_api::browse_project_folder_native_action(
                                        store,
                                        PilotNativeFolderPurpose::AddProjectExisting,
                                    );
                                })
                                .flex_shrink_0()
                                .h(px(38.0))
                                .px(px(14.0))
                                .rounded(px(R::FULL))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .child(tide_icon(I::Folder, 14.0, P::ink2()))
                                .child(ui_txt(
                                    store.tr("pilotAddProjBrowse"),
                                    T::SUBHEAD,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                )),
                            );
                        }

                        // Scoped reactive folder list so typing in `pilot-add-proj-search` never remounts the input!
                        let list_rows_dyn = dynamic(move || {
                            let search_q = pilot.add_proj_search.get();
                            let sel_idx = pilot.add_proj_selected_idx.get();
                            let all_folders = pilot.discovered_folders.get();
                            let filtered_folders =
                                pilot_api::filter_discovered_folders(&all_folders, &search_q);
                            let clamped_idx = if filtered_folders.is_empty() {
                                0
                            } else {
                                sel_idx.min(filtered_folders.len() - 1)
                            };

                            let mut list_rows = ui_col(0.0).w_full();
                            if filtered_folders.is_empty() {
                                list_rows = list_rows.child(
                                    view().w_full().px(px(14.0)).py(px(18.0)).child(ui_txt(
                                        store.tr("pilotAddProjNoFolders"),
                                        T::CAPTION,
                                        FontWeight::NORMAL,
                                        P::ink3(),
                                    )),
                                );
                            } else {
                                for (idx, folder) in filtered_folders.iter().enumerate() {
                                    let is_sel = idx == clamped_idx;
                                    let f_name = folder.name.clone();
                                    let f_path = folder.path.clone();
                                    let f_branch = folder.default_branch.clone();
                                    let display_path = folder.display_path.clone();

                                    let mut meta_col = ui_col(1.5).flex_1().min_w(px(0.0)).child(
                                        ui_txt(
                                            folder.name.clone(),
                                            T::SUBHEAD,
                                            FontWeight::MEDIUM,
                                            P::ink(),
                                        )
                                        .truncate(),
                                    );
                                    if !display_path.is_empty() {
                                        meta_col = meta_col.child(
                                            ui_txt(
                                                display_path,
                                                T::MICRO,
                                                FontWeight::NORMAL,
                                                P::ink3(),
                                            )
                                            .font_family(TideFontFamilies::MONO)
                                            .truncate(),
                                        );
                                    }

                                    let mut row = ui_pressable(
                                        &format!("pilot-add-proj-folder-{idx}"),
                                        move || {
                                            if pilot.add_proj_selected_idx.get_untracked() == idx {
                                                pilot_api::create_pilot_project_with_details(
                                                    store,
                                                    f_name.clone(),
                                                    f_path.clone(),
                                                    f_branch.clone(),
                                                );
                                            } else {
                                                pilot.add_proj_selected_idx.set(idx);
                                            }
                                        },
                                    )
                                    .w_full()
                                    .h(px(56.0))
                                    .px(px(14.0))
                                    .bg(if is_sel { P::subtle() } else { P::surface() })
                                    .hover(|s| s.bg(row_hover_wash()))
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .child(
                                        ui_row(11.0)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(tide_icon(I::Folder, 15.5, P::ink3()))
                                            .child(meta_col),
                                    );
                                    if idx > 0 {
                                        row = row.border_t_1().border_color(P::line());
                                    }
                                    if is_sel {
                                        row = row.child(
                                            view()
                                                .flex_shrink_0()
                                                .w(px(24.0))
                                                .h(px(22.0))
                                                .rounded(px(R::XS))
                                                .bg(P::keycap_bg())
                                                .border_1()
                                                .border_color(P::line())
                                                .items_center()
                                                .justify_center()
                                                .child(tide_icon(
                                                    I::CornerDownLeft,
                                                    11.5,
                                                    P::ink3(),
                                                )),
                                        );
                                    }
                                    list_rows = list_rows.child(row);
                                }
                            }
                            list_rows
                        });

                        // Fills exact remaining `224px` (4 full `56px` rows — zero clipped 5th-row sliver!)
                        let list_card = view()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .rounded(px(12.0))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .overflow_hidden()
                            .child(scroll().size_full().bounces(false).child(list_rows_dyn));

                        ui_col(12.0).size_full().child(top_row).child(list_card)
                    }
                    PilotAddProjectTab::Clone => {
                        let mut dest_row = ui_row(8.0).w_full().child(
                            oarchat_input(
                                "pilot-add-proj-dest-dir",
                                pilot.add_proj_dest_dir,
                                "~/dev",
                                vp,
                                false,
                            )
                            .flex_1()
                            .on_change(move |v: &str| pilot.add_proj_dest_dir.set(v.to_string())),
                        );
                        if show_native_browse {
                            dest_row = dest_row.child(
                                ui_pressable("pilot-add-proj-browse-dest", move || {
                                    pilot_api::browse_project_folder_native_action(
                                        store,
                                        PilotNativeFolderPurpose::AddProjectDestDir,
                                    );
                                })
                                .flex_shrink_0()
                                .h(px(36.0))
                                .px(px(12.0))
                                .rounded(px(R::FULL))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .hover(|s| s.bg(row_hover_wash()))
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(tide_icon(I::Folder, 13.5, P::ink2()))
                                .child(ui_txt(
                                    store.tr("pilotAddProjBrowse"),
                                    T::CAPTION,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                )),
                            );
                        }

                        let preview_dyn = dynamic(move || {
                            let clone_url = pilot.add_proj_clone_url.get();
                            let dest_dir = pilot.add_proj_dest_dir.get();
                            if clone_url.trim().is_empty() {
                                return view();
                            }
                            let preview_repo = pilot_api::derive_repo_name_from_url(&clone_url);
                            let dest_clean = if dest_dir.trim().is_empty() {
                                "~/dev"
                            } else {
                                dest_dir.trim()
                            };
                            ui_row(6.0)
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(R::SM))
                                .bg(P::subtle())
                                .child(tide_icon(I::Folder, 12.5, P::ink3()))
                                .child(
                                    ui_txt(
                                        format!(
                                            "{}/{}",
                                            dest_clean.trim_end_matches(['/', '\\']),
                                            preview_repo
                                        ),
                                        T::MICRO,
                                        FontWeight::MEDIUM,
                                        P::ink2(),
                                    )
                                    .font_family(TideFontFamilies::MONO)
                                    .truncate(),
                                )
                        });

                        ui_col(14.0)
                            .size_full()
                            .child(
                                ui_col(5.0)
                                    .w_full()
                                    .child(ui_txt(
                                        store.tr("pilotAddProjCloneUrlLabel"),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::ink2(),
                                    ))
                                    .child(
                                        oarchat_input(
                                            "pilot-add-proj-clone-url",
                                            pilot.add_proj_clone_url,
                                            &store.tr("pilotAddProjCloneUrlPlaceholder"),
                                            vp,
                                            false,
                                        )
                                        .w_full()
                                        .on_change(move |v: &str| {
                                            pilot.add_proj_clone_url.set(v.to_string());
                                        })
                                        .on_submit(
                                            move |_: &str| {
                                                pilot_api::submit_add_project_modal_action(store);
                                            },
                                        ),
                                    ),
                            )
                            .child(
                                ui_col(5.0)
                                    .w_full()
                                    .child(ui_txt(
                                        store.tr("pilotAddProjDestLabel"),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::ink2(),
                                    ))
                                    .child(dest_row),
                            )
                            .child(preview_dyn)
                    }
                    PilotAddProjectTab::NewFolder => {
                        let mut parent_row = ui_row(8.0).w_full().child(
                            oarchat_input(
                                "pilot-add-proj-parent-dir",
                                pilot.add_proj_dest_dir,
                                "~/dev",
                                vp,
                                false,
                            )
                            .flex_1()
                            .on_change(move |v: &str| pilot.add_proj_dest_dir.set(v.to_string())),
                        );
                        if show_native_browse {
                            parent_row = parent_row.child(
                                ui_pressable("pilot-add-proj-browse-dest", move || {
                                    pilot_api::browse_project_folder_native_action(
                                        store,
                                        PilotNativeFolderPurpose::AddProjectDestDir,
                                    );
                                })
                                .flex_shrink_0()
                                .h(px(36.0))
                                .px(px(12.0))
                                .rounded(px(R::FULL))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .hover(|s| s.bg(row_hover_wash()))
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(tide_icon(I::Folder, 13.5, P::ink2()))
                                .child(ui_txt(
                                    store.tr("pilotAddProjBrowse"),
                                    T::CAPTION,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                )),
                            );
                        }

                        let preview_dyn = dynamic(move || {
                            let new_folder_name = pilot.add_proj_new_folder_name.get();
                            let dest_dir = pilot.add_proj_dest_dir.get();
                            if new_folder_name.trim().is_empty() {
                                return view();
                            }
                            let parent_clean = if dest_dir.trim().is_empty() {
                                "~/dev"
                            } else {
                                dest_dir.trim()
                            };
                            ui_row(6.0)
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(R::SM))
                                .bg(P::subtle())
                                .child(tide_icon(I::Folder, 12.5, P::ink3()))
                                .child(
                                    ui_txt(
                                        format!(
                                            "{}/{}",
                                            parent_clean.trim_end_matches(['/', '\\']),
                                            new_folder_name.trim()
                                        ),
                                        T::MICRO,
                                        FontWeight::MEDIUM,
                                        P::ink2(),
                                    )
                                    .font_family(TideFontFamilies::MONO)
                                    .truncate(),
                                )
                        });

                        ui_col(14.0)
                            .size_full()
                            .child(
                                ui_col(5.0)
                                    .w_full()
                                    .child(ui_txt(
                                        store.tr("pilotAddProjParentLabel"),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::ink2(),
                                    ))
                                    .child(parent_row),
                            )
                            .child(
                                ui_col(5.0)
                                    .w_full()
                                    .child(ui_txt(
                                        store.tr("pilotAddProjFolderNameLabel"),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::ink2(),
                                    ))
                                    .child(
                                        oarchat_input(
                                            "pilot-add-proj-folder-name",
                                            pilot.add_proj_new_folder_name,
                                            &store.tr("pilotAddProjFolderNamePlaceholder"),
                                            vp,
                                            false,
                                        )
                                        .w_full()
                                        .on_change(move |v: &str| {
                                            pilot.add_proj_new_folder_name.set(v.to_string());
                                        })
                                        .on_submit(
                                            move |_: &str| {
                                                pilot_api::submit_add_project_modal_action(store);
                                            },
                                        ),
                                    ),
                            )
                            .child(preview_dyn)
                    }
                }
            }));

            let submit_btn_dyn = dynamic(move || {
                let cta_label = match pilot.add_proj_tab.get() {
                    PilotAddProjectTab::Existing => store.tr("pilotAddProjOpenCta"),
                    PilotAddProjectTab::Clone => store.tr("pilotAddProjCloneCta"),
                    PilotAddProjectTab::NewFolder => store.tr("pilotAddProjCreateFolderCta"),
                };
                let btn =
                    oarchat_button("pilot-proj-submit", cta_label, V::Primary, vp, move || {
                        pilot_api::submit_add_project_modal_action(store);
                    });
                if is_mobile_sheet {
                    btn.w_full()
                } else {
                    btn.rounded(px(R::FULL))
                }
            });

            if is_mobile_sheet {
                let sheet_body = ui_col(12.0)
                    .w_full()
                    .child(tabs_bar_dyn)
                    .child(tab_body_dyn)
                    .child(submit_btn_dyn);
                mobile_bottom_sheet_shell(
                    store,
                    "pilot-create-project-modal",
                    store.tr("pilotAddProjectTitle"),
                    None,
                    vp,
                    move || pilot.close_modal(),
                    sheet_body,
                )
            } else {
                let keycap = |lbl: &'static str| {
                    view()
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(R::XS))
                        .bg(P::keycap_bg())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(lbl, 10.5, FontWeight::MEDIUM, P::ink3())
                                .font_family(TideFontFamilies::MONO),
                        )
                };

                let footer_hints = ui_row(12.0)
                    .child(
                        ui_row(5.0)
                            .child(
                                view()
                                    .h(px(22.0))
                                    .px(px(5.0))
                                    .rounded(px(R::XS))
                                    .bg(P::keycap_bg())
                                    .border_1()
                                    .border_color(P::line())
                                    .items_center()
                                    .justify_center()
                                    .child(tide_icon(I::ArrowUpDown, 11.0, P::ink3())),
                            )
                            .child(ui_txt(
                                store.tr("pilotAddProjHintMove"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    )
                    .child(ui_row(5.0).child(keycap("Ctrl+1–3")).child(ui_txt(
                        store.tr("pilotAddProjHintSwitch"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )));

                let card = ui_col(0.0)
                    .test_id("pilot-create-project-modal")
                    .w_full()
                    .max_w(px(528.0))
                    .rounded(px(16.0))
                    .bg(P::menu_surface())
                    .border_1()
                    .border_color(P::menu_border())
                    .shadow_lg()
                    .overflow_hidden()
                    .on_press(|_: &()| {})
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .px(px(20.0))
                            .pt(px(18.0))
                            .pb(px(14.0))
                            .border_b_1()
                            .border_color(P::line())
                            .justify_between()
                            .child(ui_heading(
                                store.tr("pilotAddProjectTitle"),
                                T::TITLE,
                                P::ink(),
                            ))
                            .child(
                                ui_row(6.0).child(host_pill_dyn).child(
                                    ui_pressable("pilot-create-project-modal-close", move || {
                                        pilot.close_modal();
                                    })
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded(px(R::SM))
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(row_hover_wash()))
                                    .child(tide_icon(
                                        I::Close,
                                        15.0,
                                        P::ink3(),
                                    )),
                                ),
                            ),
                    )
                    .child(
                        ui_col(14.0)
                            .w_full()
                            .px(px(20.0))
                            .pt(px(16.0))
                            .pb(px(16.0))
                            .child(tabs_bar_dyn)
                            .child(tab_body_dyn),
                    )
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .px(px(20.0))
                            .py(px(13.0))
                            .border_t_1()
                            .border_color(P::line())
                            .justify_between()
                            .child(footer_hints)
                            .child(submit_btn_dyn),
                    );

                view()
                    .test_id("pilot-create-project-modal-backdrop")
                    .absolute()
                    .inset_0()
                    .bg(P::backdrop())
                    .items_center()
                    .justify_center()
                    .p(px(16.0))
                    .on_press(move |_: &()| pilot.close_modal())
                    .child(enter_popover(card, vp.reduce_motion))
            }
        }
        PilotModal::IsolationPicker => {
            let list_dyn = view().w_full().child(dynamic(move || {
                let active_iso = pilot.nw_isolation_mode.get();
                let live_wts = pilot.live_project_worktrees.get();
                let is_git = live_wts.as_ref().is_none_or(|r| r.is_git_repo);
                let linked_count = live_wts
                    .as_ref()
                    .map(|r| r.worktrees.iter().filter(|w| !w.is_main).count());

                let opts = [
                    (
                        "worktree",
                        "pilot-iso-worktree",
                        I::GitBranch,
                        "pilotNwIsoWorktreeFull",
                        "pilotNwIsoWorktreeDesc",
                    ),
                    (
                        "existing",
                        "pilot-iso-existing",
                        I::Folder,
                        "pilotNwIsoExistingFull",
                        "pilotNwIsoExistingDesc",
                    ),
                    (
                        "local",
                        "pilot-iso-local",
                        I::Laptop,
                        "pilotNwIsoLocalFull",
                        "pilotNwIsoLocalDesc",
                    ),
                ];
                let mut list = ui_col(3.0).w_full();
                for (val, tid, icon, title_key, desc_key) in opts {
                    let sel = active_iso == val;
                    let disabled = !is_git && val != "local";
                    let anchor_pass = anchor;
                    let row_press = ui_pressable(tid, move || {
                        if disabled {
                            store.show_toast(
                                store.tr("pilotExistingWtDisabledNonGit"),
                                OpsToastTone::Info,
                            );
                            return;
                        }
                        if val == "existing" {
                            batch(|| {
                                pilot.nw_isolation_mode.set("existing".to_string());
                                pilot.nw_pr_number.set(None);
                            });
                            pilot_api::fetch_pilot_project_worktrees_action(store);
                            pilot.open_popover(
                                PilotModal::ExistingWorktreePicker,
                                if is_mobile_sheet { None } else { anchor_pass },
                                PilotPopoverPlacement::BelowStart,
                            );
                        } else {
                            batch(|| {
                                pilot.nw_isolation_mode.set(val.to_string());
                                if val == "local" {
                                    pilot.nw_pr_number.set(None);
                                }
                                pilot.close_modal();
                            });
                        }
                    });
                    let title_row = if val == "existing" && is_git {
                        if let Some(cnt) = linked_count {
                            ui_row(6.0)
                                .w_full()
                                .child(ui_txt(
                                    store.tr(title_key),
                                    T::SUBHEAD,
                                    if sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    P::ink(),
                                ))
                                .child(
                                    view()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(R::FULL))
                                        .bg(if cnt > 0 {
                                            P::accent_soft()
                                        } else {
                                            P::subtle()
                                        })
                                        .child(ui_txt(
                                            format!(
                                                "{cnt} {}",
                                                store.tr("pilotExistingWtCountAvailable")
                                            ),
                                            10.5,
                                            FontWeight::MEDIUM,
                                            if cnt > 0 { P::accent() } else { P::ink3() },
                                        )),
                                )
                        } else {
                            ui_row(6.0).w_full().child(ui_txt(
                                store.tr(title_key),
                                T::SUBHEAD,
                                if sel {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                P::ink(),
                            ))
                        }
                    } else {
                        ui_row(6.0).w_full().child(ui_txt(
                            store.tr(title_key),
                            T::SUBHEAD,
                            if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if disabled { P::ink4() } else { P::ink() },
                        ))
                    };

                    list = list.child(
                        row_press
                            .w_full()
                            .min_h(px(if is_mobile_sheet { 54.0 } else { 46.0 }))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(R::SM))
                            .bg(if sel {
                                P::active_pill()
                            } else {
                                P::transparent()
                            })
                            .hover(move |s| if disabled { s } else { s.bg(row_hover_wash()) })
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                ui_row(9.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_start()
                                    .child(view().pt(px(2.0)).child(tide_icon(
                                        icon,
                                        14.0,
                                        if disabled {
                                            P::ink4()
                                        } else if sel {
                                            P::accent()
                                        } else {
                                            P::ink3()
                                        },
                                    )))
                                    .child(
                                        ui_col(1.5).flex_1().min_w(px(0.0)).child(title_row).child(
                                            ui_txt(
                                                store.tr(if disabled {
                                                    "pilotExistingWtDisabledNonGit"
                                                } else {
                                                    desc_key
                                                }),
                                                T::MICRO,
                                                FontWeight::NORMAL,
                                                if disabled { P::ink4() } else { P::ink3() },
                                            ),
                                        ),
                                    ),
                            )
                            .child(if sel {
                                tide_icon(I::Check, 14.0, P::accent())
                            } else {
                                view()
                            }),
                    );
                }
                list
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-isolation-picker-modal",
                store.tr("pilotPickIsolationTitle"),
                None,
                332.0,
                210.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                list_dyn,
            )
        }
        PilotModal::ExistingWorktreePicker => {
            // Stable search input mounted OUTSIDE the filtered list dynamic so typing never drops focus!
            let search_bar_slot = dynamic(move || {
                let has_linked = pilot.live_project_worktrees.with(|opt| {
                    opt.as_ref()
                        .is_some_and(|r| r.is_git_repo && r.worktrees.iter().any(|w| !w.is_main))
                });
                if !has_linked {
                    return view();
                }
                ui_row(7.0)
                    .w_full()
                    .h(px(if is_mobile_sheet { 38.0 } else { 32.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(tide_icon(I::Search, 13.5, P::ink4()))
                    .child(
                        input()
                            .test_id("pilot-existing-wt-search")
                            .value(move || pilot.existing_wt_search.get())
                            .placeholder(store.tr("pilotExistingWtSearchPlaceholder"))
                            .flex_1()
                            .min_w(px(0.0))
                            .h(px(26.0))
                            .bg(P::transparent())
                            .text_size(px(12.5))
                            .text_color(P::ink())
                            .on_change(move |v: &str| pilot.existing_wt_search.set(v.to_string())),
                    )
            });

            let wt_content_dyn = dynamic(move || {
                let proj_id = pilot.nw_project_id.get();
                let host_id = pilot.nw_host_id.get();
                let loading = pilot.live_worktrees_loading.get();
                let live_resp = pilot.live_project_worktrees.get();
                let query = pilot.existing_wt_search.get().trim().to_ascii_lowercase();
                let selected_path = pilot.nw_existing_path.get();
                let show_native_browse = !is_mobile_sheet
                    && pilot_api::desktop_native_folder_dialog_supported(store)
                    && pilot_api::is_host_local_desktop(store, host_id.as_deref());

                let (proj_name, def_branch) = pilot.overview.with(|ov| {
                    ov.as_ref()
                        .and_then(|o| {
                            proj_id
                                .as_deref()
                                .and_then(|pid| o.projects.iter().find(|p| p.id == pid))
                                .map(|p| {
                                    (
                                        p.name.clone(),
                                        if p.default_branch.is_empty() {
                                            "main".to_string()
                                        } else {
                                            p.default_branch.clone()
                                        },
                                    )
                                })
                        })
                        .unwrap_or_else(|| (String::new(), "main".to_string()))
                });

                let browse_external_btn = || {
                    ui_pressable("pilot-wt-browse-external", move || {
                        pilot_api::browse_project_folder_native_action(
                            store,
                            pilot_api::PilotNativeFolderPurpose::NewWorkspaceExisting,
                        );
                    })
                    .w_full()
                    .min_h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_row(7.0)
                            .child(tide_icon(I::Folder, 13.5, P::ink3()))
                            .child(ui_txt(
                                store.tr("pilotExistingWtBrowseExternal"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )),
                    )
                    .child(ui_txt(
                        store.tr("pilotExistingWtBrowseHint"),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink4(),
                    ))
                };

                let safety_footer_note = || {
                    ui_row(6.0)
                        .w_full()
                        .px(px(4.0))
                        .pt(px(2.0))
                        .items_start()
                        .child(
                            view()
                                .pt(px(1.5))
                                .child(tide_icon(I::Shield, 12.0, P::ink4())),
                        )
                        .child(
                            ui_txt(
                                store.tr("pilotExistingWtSafetyNote"),
                                11.0,
                                FontWeight::NORMAL,
                                P::ink4(),
                            )
                            .flex_1(),
                        )
                };

                // Case 1: No project selected (still show already-picked external folder if user browsed one!)
                if proj_id.is_none() {
                    let mut col = ui_col(10.0).w_full();
                    if !selected_path.trim().is_empty() {
                        let sel_branch = pilot.nw_existing_branch.get();
                        let sel_disp = live_resp
                            .as_ref()
                            .and_then(|r| r.worktrees.iter().find(|w| w.path == selected_path))
                            .filter(|w| !w.display_path.is_empty())
                            .map(|w| w.display_path.clone())
                            .unwrap_or_else(|| selected_path.clone());
                        col = col.child(
                            ui_row(8.0)
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(R::SM))
                                .bg(P::active_pill())
                                .border_1()
                                .border_color(P::line_strong())
                                .justify_between()
                                .child(
                                    ui_row(8.0)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .items_start()
                                        .child(view().pt(px(2.0)).child(tide_icon(
                                            I::Folder,
                                            14.0,
                                            P::accent(),
                                        )))
                                        .child(
                                            ui_col(2.0)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(
                                                    ui_txt(
                                                        if sel_branch.is_empty() {
                                                            pilot_api::derive_folder_name_from_path(
                                                                &selected_path,
                                                            )
                                                        } else {
                                                            sel_branch
                                                        },
                                                        T::SUBHEAD,
                                                        FontWeight::MEDIUM,
                                                        P::ink(),
                                                    )
                                                    .font_family(TideFontFamilies::MONO)
                                                    .truncate(),
                                                )
                                                .child(
                                                    ui_txt(
                                                        sel_disp,
                                                        11.0,
                                                        FontWeight::NORMAL,
                                                        P::ink3(),
                                                    )
                                                    .font_family(TideFontFamilies::MONO)
                                                    .truncate(),
                                                ),
                                        ),
                                )
                                .child(tide_icon(I::Check, 14.5, P::accent())),
                        );
                    }
                    col = col.child(
                        ui_col(6.0)
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(R::MD))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(ui_txt(
                                store.tr("pilotExistingWtNoProjectTitle"),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("pilotExistingWtNoProjectDesc"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    );
                    if show_native_browse {
                        col = col
                            .child(view().w_full().h(px(1.0)).bg(P::line()))
                            .child(browse_external_btn());
                    }
                    col = col.child(safety_footer_note());
                    return col;
                }

                // Case 2: Initial loading state
                if loading && live_resp.is_none() {
                    return ui_row(8.0)
                        .w_full()
                        .py(px(20.0))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("pilotExistingWtLoading"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ));
                }

                let Some(resp) = live_resp else {
                    let mut col = ui_col(10.0).w_full().child(
                        ui_col(8.0)
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(R::MD))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(ui_txt(
                                store.tr("pilotExistingWtEmptyTitle"),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("pilotExistingWtEmptyDesc"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            ))
                            .child(
                                ui_col(6.0)
                                    .w_full()
                                    .child(
                                        ui_pressable("pilot-wt-retry", move || {
                                            pilot_api::fetch_pilot_project_worktrees_action(store);
                                        })
                                        .w_full()
                                        .min_h(px(if is_mobile_sheet { 40.0 } else { 34.0 }))
                                        .px(px(12.0))
                                        .rounded(px(R::SM))
                                        .bg(P::accent_soft())
                                        .border_1()
                                        .border_color(P::accent_border())
                                        .hover(|s| s.bg(row_hover_wash()))
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            store.tr("pilotExistingWtRetry"),
                                            T::CAPTION,
                                            FontWeight::SEMIBOLD,
                                            P::accent(),
                                        )),
                                    )
                                    .child(
                                        ui_pressable("pilot-wt-fallback-worktree", move || {
                                            batch(|| {
                                                pilot.nw_isolation_mode.set("worktree".to_string());
                                                pilot.close_modal();
                                            });
                                        })
                                        .w_full()
                                        .min_h(px(if is_mobile_sheet { 40.0 } else { 34.0 }))
                                        .px(px(12.0))
                                        .rounded(px(R::SM))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(P::line())
                                        .hover(|s| s.bg(row_hover_wash()))
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            store.tr("pilotExistingWtFallbackNew"),
                                            T::CAPTION,
                                            FontWeight::MEDIUM,
                                            P::ink2(),
                                        )),
                                    )
                                    .child(
                                        ui_pressable("pilot-wt-fallback-local", move || {
                                            batch(|| {
                                                pilot.nw_isolation_mode.set("local".to_string());
                                                pilot.close_modal();
                                            });
                                        })
                                        .w_full()
                                        .min_h(px(if is_mobile_sheet { 40.0 } else { 34.0 }))
                                        .px(px(12.0))
                                        .rounded(px(R::SM))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(P::line())
                                        .hover(|s| s.bg(row_hover_wash()))
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            format!(
                                                "{} ({def_branch})",
                                                store.tr("pilotExistingWtFallbackLocal")
                                            ),
                                            T::CAPTION,
                                            FontWeight::MEDIUM,
                                            P::ink2(),
                                        )),
                                    ),
                            ),
                    );
                    if show_native_browse {
                        col = col
                            .child(view().w_full().h(px(1.0)).bg(P::line()))
                            .child(browse_external_btn());
                    }
                    return col;
                };

                // Case 3: Non-Git folder -> zero dead end, 1-click switch to Project directory!
                if !resp.is_git_repo {
                    return ui_col(10.0)
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_row(9.0)
                                .items_start()
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(28.0))
                                        .h(px(28.0))
                                        .rounded(px(8.0))
                                        .bg(P::amber_soft())
                                        .items_center()
                                        .justify_center()
                                        .child(tide_icon(I::AlertCircle, 14.5, P::amber_text())),
                                )
                                .child(
                                    ui_col(3.0)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(ui_txt(
                                            if proj_name.is_empty() {
                                                store.tr("pilotExistingWtNonGitTitle")
                                            } else {
                                                format!(
                                                    "{proj_name} · {}",
                                                    store.tr("pilotExistingWtNonGitTitle")
                                                )
                                            },
                                            T::SUBHEAD,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        ))
                                        .child(ui_txt(
                                            store.tr("pilotExistingWtNonGitDesc"),
                                            T::CAPTION,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        )),
                                ),
                        )
                        .child(
                            ui_pressable("pilot-wt-fallback-local", move || {
                                batch(|| {
                                    pilot.nw_isolation_mode.set("local".to_string());
                                    pilot.close_modal();
                                });
                            })
                            .w_full()
                            .min_h(px(36.0))
                            .px(px(12.0))
                            .rounded(px(R::SM))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border())
                            .hover(|s| s.bg(row_hover_wash()))
                            .items_center()
                            .justify_center()
                            .child(ui_txt(
                                store.tr("pilotExistingWtFallbackLocal"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )),
                        );
                }

                let linked: Vec<_> = resp
                    .worktrees
                    .iter()
                    .filter(|w| !w.is_main)
                    .cloned()
                    .collect();
                let main_wt = resp.worktrees.iter().find(|w| w.is_main).cloned();

                // Case 4: Valid Git repo with 0 extra linked worktrees (e.g. `bj` / `OpenNavo`!)
                if linked.is_empty() {
                    let mut col = ui_col(10.0).w_full().child(
                        ui_col(10.0)
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(R::MD))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                ui_row(9.0)
                                    .items_start()
                                    .child(
                                        view()
                                            .flex_shrink_0()
                                            .w(px(28.0))
                                            .h(px(28.0))
                                            .rounded(px(8.0))
                                            .bg(P::accent_soft())
                                            .items_center()
                                            .justify_center()
                                            .child(tide_icon(I::GitBranch, 14.5, P::accent())),
                                    )
                                    .child(
                                        ui_col(3.0)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(ui_txt(
                                                store.tr("pilotExistingWtEmptyTitle"),
                                                T::SUBHEAD,
                                                FontWeight::SEMIBOLD,
                                                P::ink(),
                                            ))
                                            .child(ui_txt(
                                                store.tr("pilotExistingWtEmptyDesc"),
                                                T::CAPTION,
                                                FontWeight::NORMAL,
                                                P::ink3(),
                                            )),
                                    ),
                            )
                            .child(
                                ui_col(6.0)
                                    .w_full()
                                    .child(
                                        ui_pressable("pilot-wt-fallback-worktree", move || {
                                            batch(|| {
                                                pilot.nw_isolation_mode.set("worktree".to_string());
                                                pilot.close_modal();
                                            });
                                        })
                                        .w_full()
                                        .min_h(px(if is_mobile_sheet { 40.0 } else { 34.0 }))
                                        .px(px(12.0))
                                        .rounded(px(R::SM))
                                        .bg(P::accent_soft())
                                        .border_1()
                                        .border_color(P::accent_border())
                                        .hover(|s| s.bg(row_hover_wash()))
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            store.tr("pilotExistingWtFallbackNew"),
                                            T::CAPTION,
                                            FontWeight::SEMIBOLD,
                                            P::accent(),
                                        )),
                                    )
                                    .child(
                                        ui_pressable("pilot-wt-fallback-local", move || {
                                            batch(|| {
                                                pilot.nw_isolation_mode.set("local".to_string());
                                                pilot.close_modal();
                                            });
                                        })
                                        .w_full()
                                        .min_h(px(if is_mobile_sheet { 40.0 } else { 34.0 }))
                                        .px(px(12.0))
                                        .rounded(px(R::SM))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(P::line())
                                        .hover(|s| s.bg(row_hover_wash()))
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            format!(
                                                "{} ({def_branch})",
                                                store.tr("pilotExistingWtFallbackLocal")
                                            ),
                                            T::CAPTION,
                                            FontWeight::MEDIUM,
                                            P::ink2(),
                                        )),
                                    ),
                            ),
                    );
                    if show_native_browse {
                        col = col
                            .child(view().w_full().h(px(1.0)).bg(P::line()))
                            .child(browse_external_btn());
                    }
                    return col;
                }

                // Case 5: Real Git worktrees discovered -> searchable sectioned list + badges + safe footer!
                let matches_q = |w: &oarchat_protocol::PilotWorktreeEntryDto| -> bool {
                    query.is_empty()
                        || w.branch.to_ascii_lowercase().contains(&query)
                        || w.display_path.to_ascii_lowercase().contains(&query)
                        || w.path.to_ascii_lowercase().contains(&query)
                };
                let filtered_linked: Vec<_> = linked.into_iter().filter(&matches_q).collect();
                let show_main = main_wt.filter(&matches_q);

                let render_wt_row = |idx: usize, w: oarchat_protocol::PilotWorktreeEntryDto| {
                    let sel = selected_path == w.path;
                    let w_path = w.path.clone();
                    let w_branch = if w.branch.is_empty() {
                        pilot_api::derive_folder_name_from_path(&w.path)
                    } else {
                        w.branch.clone()
                    };
                    let w_branch_click = w_branch.clone();
                    let w_disp = if w.display_path.is_empty() {
                        w.path.clone()
                    } else {
                        w.display_path.clone()
                    };
                    let source_key = if w.is_main {
                        "pilotExistingWtTagMain"
                    } else if w.source == "paseo" {
                        "pilotExistingWtTagPaseo"
                    } else if w.source == "managed" {
                        "pilotExistingWtTagManaged"
                    } else {
                        "pilotExistingWtTagExternal"
                    };
                    let is_ext = !w.is_main && w.source == "external";

                    let mut badges = ui_row(4.0).w_full().flex_wrap();
                    badges = badges.child(
                        view()
                            .px(px(5.5))
                            .py(px(1.0))
                            .rounded(px(R::XS))
                            .bg(if is_ext { P::green_soft() } else { P::subtle() })
                            .child(ui_txt(
                                store.tr(source_key),
                                10.0,
                                FontWeight::MEDIUM,
                                if is_ext { P::green_text() } else { P::ink3() },
                            )),
                    );
                    if w.is_dirty {
                        badges = badges.child(
                            ui_row(4.0)
                                .px(px(5.5))
                                .py(px(1.0))
                                .rounded(px(R::XS))
                                .bg(P::amber_soft())
                                .child(
                                    view()
                                        .w(px(5.0))
                                        .h(px(5.0))
                                        .rounded(px(R::FULL))
                                        .bg(P::amber()),
                                )
                                .child(ui_txt(
                                    format!(
                                        "{} {}",
                                        store.tr("pilotExistingWtTagDirty"),
                                        w.dirty_count
                                    ),
                                    10.0,
                                    FontWeight::MEDIUM,
                                    P::amber_text(),
                                )),
                        );
                    }
                    if w.active_workspaces > 0 {
                        badges = badges.child(
                            view()
                                .px(px(5.5))
                                .py(px(1.0))
                                .rounded(px(R::XS))
                                .bg(P::accent_soft())
                                .child(ui_txt(
                                    format!(
                                        "{} · {} {}",
                                        store.tr("pilotExistingWtTagShared"),
                                        w.active_workspaces,
                                        store.tr("pilotExistingWtActiveUnit")
                                    ),
                                    10.0,
                                    FontWeight::MEDIUM,
                                    P::accent(),
                                )),
                        );
                    }
                    if w.locked {
                        badges = badges.child(
                            ui_row(3.0)
                                .px(px(5.5))
                                .py(px(1.0))
                                .rounded(px(R::XS))
                                .bg(P::subtle())
                                .child(tide_icon(I::Lock, 9.5, P::ink3()))
                                .child(ui_txt(
                                    store.tr("pilotExistingWtTagLocked"),
                                    10.0,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                )),
                        );
                    }

                    let tid = if w.is_main {
                        "pilot-pick-wt-main".to_string()
                    } else {
                        format!("pilot-pick-wt-{idx}")
                    };
                    let mut title_line = ui_row(6.0).w_full().child(
                        ui_txt(w_branch, T::SUBHEAD, FontWeight::MEDIUM, P::ink())
                            .font_family(TideFontFamilies::MONO)
                            .truncate(),
                    );
                    if !w.head_sha.is_empty() {
                        title_line = title_line.child(
                            ui_txt(w.head_sha, 10.5, FontWeight::NORMAL, P::ink4())
                                .font_family(TideFontFamilies::MONO),
                        );
                    }

                    ui_pressable(&tid, move || {
                        batch(|| {
                            pilot.nw_isolation_mode.set("existing".to_string());
                            pilot.nw_existing_path.set(w_path.clone());
                            pilot.nw_existing_branch.set(w_branch_click.clone());
                            pilot.close_modal();
                        });
                    })
                    .w_full()
                    .min_h(px(if is_mobile_sheet { 60.0 } else { 54.0 }))
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(R::SM))
                    .bg(if sel {
                        P::active_pill()
                    } else {
                        P::transparent()
                    })
                    .border_1()
                    .border_color(if sel {
                        P::line_strong()
                    } else {
                        P::transparent()
                    })
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_row(9.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_start()
                            .child(view().pt(px(2.5)).child(tide_icon(
                                I::GitBranch,
                                14.0,
                                if sel { P::accent() } else { P::ink3() },
                            )))
                            .child(
                                ui_col(3.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(title_line)
                                    .child(
                                        ui_txt(w_disp, 11.0, FontWeight::NORMAL, P::ink3())
                                            .font_family(TideFontFamilies::MONO)
                                            .truncate(),
                                    )
                                    .child(badges),
                            ),
                    )
                    .child(if sel {
                        tide_icon(I::Check, 14.5, P::accent())
                    } else {
                        view()
                    })
                };

                let mut list = ui_col(3.0).w_full();
                let mut has_any = false;
                if !filtered_linked.is_empty() {
                    has_any = true;
                    let cnt = filtered_linked.len();
                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(6.0))
                            .pt(px(2.0))
                            .pb(px(3.0))
                            .justify_between()
                            .child(ui_txt(
                                store.tr("pilotExistingWtSectionLinked"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            ))
                            .child(
                                ui_txt(format!("{cnt}"), T::MICRO, FontWeight::MEDIUM, P::ink4())
                                    .font_family(TideFontFamilies::MONO),
                            ),
                    );
                    for (idx, wt) in filtered_linked.into_iter().enumerate() {
                        list = list.child(render_wt_row(idx, wt));
                    }
                }
                if let Some(mwt) = show_main {
                    has_any = true;
                    list = list
                        .child(
                            ui_row(6.0)
                                .w_full()
                                .px(px(6.0))
                                .pt(px(6.0))
                                .pb(px(3.0))
                                .child(ui_txt(
                                    store.tr("pilotExistingWtSectionMain"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::ink3(),
                                )),
                        )
                        .child(render_wt_row(999, mwt));
                }
                if !has_any {
                    list = list.child(
                        ui_txt(
                            store.tr("pilotExistingWtNoMatch"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .px(px(10.0))
                        .py(px(16.0)),
                    );
                }

                let mut footer = ui_col(5.0).w_full().flex_shrink_0();
                if show_native_browse {
                    footer = footer.child(browse_external_btn());
                }
                footer = footer.child(safety_footer_note());

                ui_col(8.0)
                    .w_full()
                    .flex_shrink(1.0)
                    .min_h(px(0.0))
                    .child(
                        scroll()
                            .flex_shrink(1.0)
                            .min_h(px(0.0))
                            .max_h(px(if is_mobile_sheet { 300.0 } else { 252.0 }))
                            .w_full()
                            .bounces(false)
                            .child(list),
                    )
                    .child(view().flex_shrink_0().w_full().h(px(1.0)).bg(P::line()))
                    .child(footer)
            });

            let body = ui_col(8.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(view().w_full().flex_shrink_0().child(search_bar_slot))
                .child(
                    view()
                        .w_full()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .child(wt_content_dyn),
                );

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-existing-wt-picker-modal",
                store.tr("pilotPickExistingWtTitle"),
                None,
                404.0,
                420.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::LaunchKindPicker => {
            let list_dyn = view().w_full().child(dynamic(move || {
                let active_launch = pilot.nw_launch_mode.get();
                let opts = [
                    (
                        "chat",
                        "pilot-nw-launch-chat",
                        I::Chat,
                        "pilotNwLaunchChat",
                        "pilotLaunchChatDesc",
                    ),
                    (
                        "terminal",
                        "pilot-nw-launch-terminal",
                        I::Terminal,
                        "pilotNwLaunchTerminal",
                        "pilotLaunchTerminalDesc",
                    ),
                ];
                let mut list = ui_col(3.0).w_full();
                for (val, tid, icon, title_key, desc_key) in opts {
                    let sel = active_launch == val;
                    list = list.child(
                        ui_pressable(tid, move || {
                            batch(|| {
                                pilot.nw_launch_mode.set(val.to_string());
                                pilot.close_modal();
                            });
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 52.0 } else { 44.0 }))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_row(9.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_start()
                                .child(view().pt(px(2.0)).child(tide_icon(
                                    icon,
                                    14.0,
                                    if sel { P::accent() } else { P::ink3() },
                                )))
                                .child(
                                    ui_col(1.5)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(ui_txt(
                                            store.tr(title_key),
                                            T::SUBHEAD,
                                            if sel {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            },
                                            P::ink(),
                                        ))
                                        .child(ui_txt(
                                            store.tr(desc_key),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        )),
                                ),
                        )
                        .child(if sel {
                            tide_icon(I::Check, 14.0, P::accent())
                        } else {
                            view()
                        }),
                    );
                }
                list
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-launch-kind-picker-modal",
                store.tr("pilotPickLaunchTitle"),
                None,
                288.0,
                148.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                list_dyn,
            )
        }
        PilotModal::ComposerPlusMenu => {
            let body = view().w_full().child(dynamic(move || {
                let show_title = pilot.nw_show_title.get();
                let mut list = ui_col(3.0).w_full();
                if pilot_api::desktop_native_folder_dialog_supported(store) {
                    list = list.child(
                        ui_pressable("pilot-plus-attach-file", move || {
                            pilot_api::attach_pilot_context_file_native_action(store);
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 50.0 } else { 44.0 }))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_start()
                        .gap(px(9.0))
                        .child(
                            view()
                                .pt(px(2.0))
                                .child(tide_icon(I::Paperclip, 14.0, P::ink3())),
                        )
                        .child(
                            ui_col(1.5)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.tr("pilotPlusAttachFile"),
                                    T::SUBHEAD,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                ))
                                .child(ui_txt(
                                    store.tr("pilotPlusAttachFileDesc"),
                                    T::MICRO,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                )),
                        ),
                    );
                }
                list = list.child(
                    ui_pressable("pilot-nw-toggle-title", move || {
                        batch(|| {
                            pilot.nw_show_title.update(|v| *v = !*v);
                            pilot.close_modal();
                        });
                    })
                    .w_full()
                    .min_h(px(if is_mobile_sheet { 50.0 } else { 44.0 }))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_start()
                    .gap(px(9.0))
                    .child(
                        view()
                            .pt(px(2.0))
                            .child(tide_icon(I::Edit, 14.0, P::ink3())),
                    )
                    .child(
                        ui_col(1.5)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(
                                store.tr(if show_title {
                                    "pilotPlusHideTitle"
                                } else {
                                    "pilotNwCustomTitle"
                                }),
                                T::SUBHEAD,
                                FontWeight::MEDIUM,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("pilotPlusCustomTitleDesc"),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    ),
                );
                list
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-composer-plus-modal",
                store.tr("pilotPlusAttachFile"),
                None,
                276.0,
                128.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::RefPicker => {
            // Scoped draft tab (`"branch_off" | "checkout" | "prs"`): peeking another tab and
            // pressing Escape / clicking outside NEVER mutates or corrupts the committed ref!
            let initial_tab = if pilot.nw_pr_number.get_untracked().is_some() {
                "prs"
            } else if pilot.nw_ref_mode.get_untracked() == "checkout" {
                "checkout"
            } else {
                "branch_off"
            };
            let draft_tab = signal(initial_tab.to_string());

            let collect_project_prs_untracked = move || -> Vec<oarchat_protocol::PilotPrRefDto> {
                let proj_id = pilot.nw_project_id.get_untracked();
                let mut prs: Vec<oarchat_protocol::PilotPrRefDto> = pilot
                    .live_project_refs
                    .with_untracked(|lr| lr.as_ref().map(|r| r.prs.clone()).unwrap_or_default());
                pilot.overview.with_untracked(|ov| {
                    if let Some(o) = ov.as_ref() {
                        for w in &o.workspaces {
                            if proj_id.is_some()
                                && w.project_id.is_some()
                                && w.project_id != proj_id
                            {
                                continue;
                            }
                            if let Some(num) = w.pr_number
                                && !prs.iter().any(|p| p.number == num)
                            {
                                prs.push(oarchat_protocol::PilotPrRefDto {
                                    number: num,
                                    branch: w.branch.clone(),
                                    title: w.title.clone(),
                                    base_branch: w.base_ref.clone(),
                                    author: String::new(),
                                    is_draft: w.pr_status.as_deref() == Some("draft"),
                                    updated_at: String::new(),
                                });
                            }
                        }
                    }
                });
                prs
            };

            let apply_custom = move || {
                let raw = pilot.nw_custom_ref.get_untracked().trim().to_string();
                if raw.is_empty() {
                    return;
                }
                let cur_tab = draft_tab.get_untracked();
                if cur_tab == "prs" {
                    let prs = collect_project_prs_untracked();
                    let cleaned = raw.trim_start_matches('#');
                    if let Ok(num) = cleaned.parse::<u32>()
                        && num > 0
                    {
                        let real_br = prs
                            .iter()
                            .find(|p| p.number == num)
                            .map(|p| p.branch.clone())
                            .filter(|b| !b.is_empty())
                            .unwrap_or_else(|| format!("pr/{num}"));
                        batch(|| {
                            pilot.nw_ref_tab.set("prs".to_string());
                            pilot.nw_ref_mode.set("checkout".to_string());
                            pilot.nw_base_ref.set(real_br);
                            pilot.nw_pr_number.set(Some(num));
                            pilot.nw_custom_ref.set(String::new());
                            pilot.close_modal();
                        });
                        return;
                    }
                    let q = raw.to_ascii_lowercase();
                    let matched: Vec<_> = prs
                        .into_iter()
                        .filter(|p| {
                            format!("#{} {} {} {}", p.number, p.title, p.branch, p.author)
                                .to_ascii_lowercase()
                                .contains(&q)
                        })
                        .collect();
                    if matched.len() == 1 {
                        let pr = &matched[0];
                        let br = if pr.branch.is_empty() {
                            format!("pr/{}", pr.number)
                        } else {
                            pr.branch.clone()
                        };
                        batch(|| {
                            pilot.nw_ref_tab.set("prs".to_string());
                            pilot.nw_ref_mode.set("checkout".to_string());
                            pilot.nw_base_ref.set(br);
                            pilot.nw_pr_number.set(Some(pr.number));
                            pilot.nw_custom_ref.set(String::new());
                            pilot.close_modal();
                        });
                    }
                    return;
                }

                // Branch tab (`branch_off` or `checkout`): respect worktree occupancy in checkout mode!
                let is_checkout = cur_tab == "checkout";
                let exact_match = pilot.live_project_refs.with_untracked(|lr| {
                    lr.as_ref().and_then(|r| {
                        r.branch_details
                            .iter()
                            .find(|b| b.name.eq_ignore_ascii_case(&raw))
                            .cloned()
                    })
                });
                if is_checkout
                    && let Some(ref br_dto) = exact_match
                    && let Some(full_wt) = br_dto
                        .checked_out_path
                        .clone()
                        .or_else(|| br_dto.checked_out_worktree.clone())
                {
                    let br_name = br_dto.name.clone();
                    batch(|| {
                        pilot.nw_isolation_mode.set("existing".to_string());
                        pilot.nw_existing_path.set(full_wt);
                        pilot.nw_existing_branch.set(br_name);
                        pilot.nw_pr_number.set(None);
                        pilot.nw_new_branch_name.set(String::new());
                        pilot.nw_show_new_branch_input.set(false);
                        pilot.nw_custom_ref.set(String::new());
                        pilot.close_modal();
                    });
                    pilot_api::fetch_pilot_project_worktrees_action(store);
                    return;
                }
                let final_ref = exact_match.map(|b| b.name).unwrap_or(raw);
                batch(|| {
                    pilot.nw_ref_tab.set("branches".to_string());
                    pilot.nw_ref_mode.set(if is_checkout {
                        "checkout".to_string()
                    } else {
                        "branch_off".to_string()
                    });
                    pilot.nw_base_ref.set(final_ref);
                    pilot.nw_pr_number.set(None);
                    pilot.nw_custom_ref.set(String::new());
                    pilot.close_modal();
                });
            };

            // 1. Single-row Paseo 3-segment mode control (`New branch` | `Checkout branch` | `Checkout PR`)
            let seg_bar_dyn = dynamic(move || {
                let cur_tab = draft_tab.get();
                let live_refs = pilot.live_project_refs.get();
                let proj_id = pilot.nw_project_id.get();
                let pr_count = pilot.overview.with(|ov| {
                    let mut nums: Vec<u32> = live_refs
                        .as_ref()
                        .map(|lr| lr.prs.iter().map(|p| p.number).collect())
                        .unwrap_or_default();
                    if let Some(o) = ov.as_ref() {
                        for w in &o.workspaces {
                            if proj_id.is_some()
                                && w.project_id.is_some()
                                && w.project_id != proj_id
                            {
                                continue;
                            }
                            if let Some(n) = w.pr_number
                                && !nums.contains(&n)
                            {
                                nums.push(n);
                            }
                        }
                    }
                    nums.len()
                });

                let is_branch_off = cur_tab == "branch_off";
                let is_checkout_br = cur_tab == "checkout";
                let is_pr = cur_tab == "prs";

                let seg_btn = |id: &'static str,
                               sel: bool,
                               label: String,
                               badge_count: Option<usize>,
                               on_click: Box<dyn Fn()>| {
                    let mut btn = ui_pressable(id, move || on_click())
                        .flex_1()
                        .min_h(px(if is_mobile_sheet { 34.0 } else { 29.0 }))
                        .px(px(6.0))
                        .rounded(px(7.0))
                        .bg(if sel { P::surface() } else { P::transparent() })
                        .border_1()
                        .border_color(if sel { P::line() } else { P::transparent() })
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .gap(px(5.0))
                        .child(ui_txt(
                            label,
                            T::CAPTION,
                            if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if sel { P::ink() } else { P::ink3() },
                        ));
                    if let Some(cnt) = badge_count.filter(|&c| c > 0) {
                        btn = btn.child(
                            view()
                                .px(px(5.0))
                                .py(px(0.5))
                                .rounded(px(R::FULL))
                                .bg(P::accent_soft())
                                .child(
                                    ui_txt(
                                        format!("{cnt}"),
                                        10.0,
                                        FontWeight::SEMIBOLD,
                                        P::accent(),
                                    )
                                    .font_family(TideFontFamilies::MONO),
                                ),
                        );
                    }
                    btn
                };

                let helper_key = if is_pr {
                    "pilotRefHelperPr"
                } else if is_checkout_br {
                    "pilotRefHelperCheckout"
                } else {
                    "pilotRefHelperBranchOff"
                };

                ui_col(6.0)
                    .w_full()
                    .child(
                        ui_row(2.0)
                            .w_full()
                            .p(px(3.0))
                            .rounded(px(10.0))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(seg_btn(
                                "pilot-refmode-off",
                                is_branch_off,
                                store.tr("pilotRefModeNewBranch"),
                                None,
                                Box::new(move || {
                                    batch(|| {
                                        draft_tab.set("branch_off".to_string());
                                        pilot.nw_custom_ref.set(String::new());
                                    });
                                }),
                            ))
                            .child(seg_btn(
                                "pilot-refmode-co",
                                is_checkout_br,
                                store.tr("pilotRefModeCheckoutBranch"),
                                None,
                                Box::new(move || {
                                    batch(|| {
                                        draft_tab.set("checkout".to_string());
                                        pilot.nw_custom_ref.set(String::new());
                                    });
                                }),
                            ))
                            .child(seg_btn(
                                "pilot-reftab-pr",
                                is_pr,
                                store.tr("pilotRefModeCheckoutPr"),
                                Some(pr_count),
                                Box::new(move || {
                                    batch(|| {
                                        draft_tab.set("prs".to_string());
                                        pilot.nw_custom_ref.set(String::new());
                                    });
                                }),
                            )),
                    )
                    .child(
                        ui_txt(store.tr(helper_key), 11.0, FontWeight::NORMAL, P::ink3())
                            .px(px(4.0)),
                    )
            });

            // 2. Stable Unified Search / Custom Ref Box (mounted outside list so typing NEVER drops focus!)
            let search_placeholder = computed(move || {
                let _loc = store.locale.get();
                if draft_tab.get() == "prs" {
                    store.tr("pilotRefSearchPrsPlaceholder")
                } else {
                    store.tr("pilotRefSearchBranchesPlaceholder")
                }
            });
            let search_box = ui_row(7.0)
                .w_full()
                .flex_shrink_0()
                .h(px(if is_mobile_sheet { 38.0 } else { 33.0 }))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tide_icon(I::Search, 13.5, P::ink4()))
                .child(
                    input()
                        .test_id("pilot-custom-ref-input")
                        .value(move || pilot.nw_custom_ref.get())
                        .placeholder(move || search_placeholder.get())
                        .flex_1()
                        .min_w(px(0.0))
                        .h(px(26.0))
                        .bg(P::transparent())
                        .text_size(px(12.5))
                        .text_color(P::ink())
                        .on_change(move |v: &str| pilot.nw_custom_ref.set(v.to_string()))
                        .on_submit(move |_: &str| apply_custom()),
                )
                .child(dynamic(move || {
                    if pilot.nw_custom_ref.with(|s| s.is_empty()) {
                        return view();
                    }
                    ui_pressable("pilot-ref-search-clear", move || {
                        pilot.nw_custom_ref.set(String::new());
                    })
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(R::XS))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tide_icon(I::Close, 11.0, P::ink4()))
                }));

            // 3. Scrollable List Body (Grouped Branches / Rich PRs / Smart Empty States / Custom Ref Row)
            let items_dyn = dynamic(move || {
                let cur_tab = draft_tab.get();
                let loading = pilot.live_refs_loading.get();
                let live_refs = pilot.live_project_refs.get();
                let selected_base = pilot.nw_base_ref.get();
                let selected_pr = pilot.nw_pr_number.get();
                let committed_mode = pilot.nw_ref_mode.get();
                let raw_query = pilot.nw_custom_ref.get();
                let q = raw_query.trim().to_ascii_lowercase();
                let proj_id = pilot.nw_project_id.get();

                if loading && live_refs.is_none() {
                    return ui_row(8.0)
                        .w_full()
                        .py(px(20.0))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("pilotRefLoading"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ));
                }

                // ---- TAB A: CHECKOUT PR ----
                if cur_tab == "prs" {
                    let gh_available = live_refs.as_ref().is_none_or(|lr| lr.gh_available);
                    let mut prs: Vec<oarchat_protocol::PilotPrRefDto> = live_refs
                        .as_ref()
                        .map(|lr| lr.prs.clone())
                        .unwrap_or_default();
                    pilot.overview.with(|ov| {
                        if let Some(o) = ov.as_ref() {
                            for w in &o.workspaces {
                                if proj_id.is_some()
                                    && w.project_id.is_some()
                                    && w.project_id != proj_id
                                {
                                    continue;
                                }
                                if let Some(num) = w.pr_number
                                    && !prs.iter().any(|p| p.number == num)
                                {
                                    prs.push(oarchat_protocol::PilotPrRefDto {
                                        number: num,
                                        branch: w.branch.clone(),
                                        title: w.title.clone(),
                                        base_branch: w.base_ref.clone(),
                                        author: String::new(),
                                        is_draft: w.pr_status.as_deref() == Some("draft"),
                                        updated_at: String::new(),
                                    });
                                }
                            }
                        }
                    });

                    let parsed_pr_num = q
                        .trim_start_matches('#')
                        .parse::<u32>()
                        .ok()
                        .filter(|&n| n > 0);
                    let direct_pr_row = |num: u32| {
                        ui_pressable("pilot-ref-custom-apply", move || {
                            batch(|| {
                                pilot.nw_ref_tab.set("prs".to_string());
                                pilot.nw_ref_mode.set("checkout".to_string());
                                pilot.nw_base_ref.set(format!("pr/{num}"));
                                pilot.nw_pr_number.set(Some(num));
                                pilot.nw_custom_ref.set(String::new());
                                pilot.close_modal();
                            });
                        })
                        .w_full()
                        .min_h(px(38.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            format!("{} #{num}", store.tr("pilotRefFetchPrDirect")),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        ))
                        .child(
                            ui_txt("↵", 11.0, FontWeight::MEDIUM, P::accent())
                                .font_family(TideFontFamilies::MONO),
                        )
                    };

                    if prs.is_empty() {
                        let mut empty_col = ui_col(8.0).w_full();
                        if let Some(num) = parsed_pr_num {
                            empty_col = empty_col.child(direct_pr_row(num));
                        }
                        if !gh_available {
                            empty_col = empty_col.child(
                                ui_col(10.0)
                                    .w_full()
                                    .p(px(12.0))
                                    .rounded(px(R::MD))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(
                                        ui_row(9.0)
                                            .items_start()
                                            .child(
                                                view()
                                                    .flex_shrink_0()
                                                    .w(px(28.0))
                                                    .h(px(28.0))
                                                    .rounded(px(8.0))
                                                    .bg(P::amber_soft())
                                                    .items_center()
                                                    .justify_center()
                                                    .child(tide_icon(
                                                        I::GitPullRequest,
                                                        14.0,
                                                        P::amber_text(),
                                                    )),
                                            )
                                            .child(
                                                ui_col(3.0)
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .child(ui_txt(
                                                        store.tr("pilotRefGhMissingTitle"),
                                                        T::SUBHEAD,
                                                        FontWeight::SEMIBOLD,
                                                        P::ink(),
                                                    ))
                                                    .child(ui_txt(
                                                        store.tr("pilotRefGhMissingDesc"),
                                                        T::CAPTION,
                                                        FontWeight::NORMAL,
                                                        P::ink3(),
                                                    )),
                                            ),
                                    )
                                    .child(
                                        ui_row(6.0)
                                            .w_full()
                                            .child(
                                                ui_pressable("pilot-ref-copy-gh", move || {
                                                    store.copy_text_with_toast(
                                                        "gh auth login".to_string(),
                                                        store.tr("pilotRefGhLoginCopied"),
                                                    );
                                                })
                                                .flex_1()
                                                .min_h(px(34.0))
                                                .px(px(10.0))
                                                .rounded(px(R::SM))
                                                .bg(P::accent_soft())
                                                .border_1()
                                                .border_color(P::accent_border())
                                                .hover(|s| s.bg(row_hover_wash()))
                                                .items_center()
                                                .justify_center()
                                                .child(ui_txt(
                                                    store.tr("pilotRefCopyGhLogin"),
                                                    T::CAPTION,
                                                    FontWeight::SEMIBOLD,
                                                    P::accent(),
                                                )),
                                            )
                                            .child(
                                                ui_pressable(
                                                    "pilot-ref-switch-branchoff",
                                                    move || {
                                                        batch(|| {
                                                            draft_tab.set("branch_off".to_string());
                                                            pilot.nw_custom_ref.set(String::new());
                                                        });
                                                    },
                                                )
                                                .min_h(px(34.0))
                                                .px(px(10.0))
                                                .rounded(px(R::SM))
                                                .bg(P::surface())
                                                .border_1()
                                                .border_color(P::line())
                                                .hover(|s| s.bg(row_hover_wash()))
                                                .items_center()
                                                .justify_center()
                                                .child(ui_txt(
                                                    store.tr("pilotRefModeNewBranch"),
                                                    T::CAPTION,
                                                    FontWeight::MEDIUM,
                                                    P::ink2(),
                                                )),
                                            ),
                                    ),
                            );
                        } else {
                            empty_col = empty_col.child(
                                ui_col(10.0)
                                    .w_full()
                                    .p(px(12.0))
                                    .rounded(px(R::MD))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(
                                        ui_row(9.0)
                                            .items_start()
                                            .child(
                                                view()
                                                    .flex_shrink_0()
                                                    .w(px(28.0))
                                                    .h(px(28.0))
                                                    .rounded(px(8.0))
                                                    .bg(P::accent_soft())
                                                    .items_center()
                                                    .justify_center()
                                                    .child(tide_icon(
                                                        I::GitPullRequest,
                                                        14.0,
                                                        P::accent(),
                                                    )),
                                            )
                                            .child(
                                                ui_col(3.0)
                                                    .flex_1()
                                                    .min_w(px(0.0))
                                                    .child(ui_txt(
                                                        store.tr("pilotRefPrEmptyTitle"),
                                                        T::SUBHEAD,
                                                        FontWeight::SEMIBOLD,
                                                        P::ink(),
                                                    ))
                                                    .child(ui_txt(
                                                        store.tr("pilotRefPrEmptyDesc"),
                                                        T::CAPTION,
                                                        FontWeight::NORMAL,
                                                        P::ink3(),
                                                    )),
                                            ),
                                    )
                                    .child(
                                        ui_row(6.0)
                                            .w_full()
                                            .child(
                                                ui_pressable(
                                                    "pilot-ref-switch-branchoff",
                                                    move || {
                                                        batch(|| {
                                                            draft_tab.set("branch_off".to_string());
                                                            pilot.nw_custom_ref.set(String::new());
                                                        });
                                                    },
                                                )
                                                .flex_1()
                                                .min_h(px(34.0))
                                                .px(px(10.0))
                                                .rounded(px(R::SM))
                                                .bg(P::accent_soft())
                                                .border_1()
                                                .border_color(P::accent_border())
                                                .hover(|s| s.bg(row_hover_wash()))
                                                .items_center()
                                                .justify_center()
                                                .child(ui_txt(
                                                    store.tr("pilotRefModeNewBranch"),
                                                    T::CAPTION,
                                                    FontWeight::SEMIBOLD,
                                                    P::accent(),
                                                )),
                                            )
                                            .child(
                                                ui_pressable(
                                                    "pilot-ref-switch-checkout",
                                                    move || {
                                                        batch(|| {
                                                            draft_tab.set("checkout".to_string());
                                                            pilot.nw_custom_ref.set(String::new());
                                                        });
                                                    },
                                                )
                                                .flex_1()
                                                .min_h(px(34.0))
                                                .px(px(10.0))
                                                .rounded(px(R::SM))
                                                .bg(P::surface())
                                                .border_1()
                                                .border_color(P::line())
                                                .hover(|s| s.bg(row_hover_wash()))
                                                .items_center()
                                                .justify_center()
                                                .child(ui_txt(
                                                    store.tr("pilotRefModeCheckoutBranch"),
                                                    T::CAPTION,
                                                    FontWeight::MEDIUM,
                                                    P::ink2(),
                                                )),
                                            ),
                                    ),
                            );
                        }
                        return empty_col;
                    }

                    let filtered: Vec<_> = prs
                        .into_iter()
                        .filter(|p| {
                            q.is_empty()
                                || format!("#{} {} {} {}", p.number, p.title, p.branch, p.author)
                                    .to_ascii_lowercase()
                                    .contains(&q)
                        })
                        .collect();

                    let mut list = ui_col(3.0).w_full();
                    if !filtered.is_empty() {
                        list = list.child(
                            ui_row(6.0)
                                .w_full()
                                .px(px(6.0))
                                .pt(px(2.0))
                                .pb(px(3.0))
                                .justify_between()
                                .child(ui_txt(
                                    store.tr("pilotRefSectionOpenPrs"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::ink3(),
                                ))
                                .child(
                                    ui_txt(
                                        format!("{}", filtered.len()),
                                        T::MICRO,
                                        FontWeight::MEDIUM,
                                        P::ink4(),
                                    )
                                    .font_family(TideFontFamilies::MONO),
                                ),
                        );
                        for pr in &filtered {
                            let num = pr.number;
                            let br = pr.branch.clone();
                            let sel = selected_pr == Some(num);
                            let mut meta_row = ui_row(5.0).w_full().flex_wrap().child(
                                view()
                                    .px(px(5.5))
                                    .py(px(0.5))
                                    .rounded(px(R::XS))
                                    .bg(if pr.is_draft {
                                        P::subtle()
                                    } else {
                                        P::green_soft()
                                    })
                                    .child(ui_txt(
                                        store.tr(if pr.is_draft {
                                            "pilotRefBadgeDraft"
                                        } else {
                                            "pilotRefBadgeOpen"
                                        }),
                                        10.0,
                                        FontWeight::MEDIUM,
                                        if pr.is_draft {
                                            P::ink3()
                                        } else {
                                            P::green_text()
                                        },
                                    )),
                            );
                            if !pr.branch.is_empty() {
                                meta_row = meta_row.child(
                                    ui_txt(pr.branch.clone(), 11.0, FontWeight::NORMAL, P::ink3())
                                        .font_family(TideFontFamilies::MONO)
                                        .max_w(px(176.0))
                                        .truncate(),
                                );
                            }
                            if !pr.author.is_empty() {
                                meta_row = meta_row.child(ui_txt(
                                    format!("@{}", pr.author),
                                    11.0,
                                    FontWeight::NORMAL,
                                    P::ink4(),
                                ));
                            }

                            list = list.child(
                                ui_pressable(&format!("pilot-ref-pr-{num}"), move || {
                                    batch(|| {
                                        pilot.nw_ref_tab.set("prs".to_string());
                                        pilot.nw_ref_mode.set("checkout".to_string());
                                        pilot.nw_base_ref.set(br.clone());
                                        pilot.nw_pr_number.set(Some(num));
                                        pilot.close_modal();
                                    });
                                })
                                .w_full()
                                .min_h(px(if is_mobile_sheet { 56.0 } else { 50.0 }))
                                .px(px(10.0))
                                .py(px(6.0))
                                .rounded(px(R::SM))
                                .bg(if sel {
                                    P::active_pill()
                                } else {
                                    P::transparent()
                                })
                                .border_1()
                                .border_color(if sel {
                                    P::line_strong()
                                } else {
                                    P::transparent()
                                })
                                .hover(|s| s.bg(row_hover_wash()))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    ui_row(8.0)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .items_start()
                                        .child(view().pt(px(2.5)).child(tide_icon(
                                            I::GitPullRequest,
                                            14.0,
                                            if pr.is_draft {
                                                P::ink4()
                                            } else {
                                                P::green_text()
                                            },
                                        )))
                                        .child(
                                            ui_col(2.5)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .child(
                                                    ui_row(5.0)
                                                        .w_full()
                                                        .child(
                                                            ui_txt(
                                                                format!("#{num}"),
                                                                T::SUBHEAD,
                                                                FontWeight::SEMIBOLD,
                                                                P::ink2(),
                                                            )
                                                            .font_family(TideFontFamilies::MONO),
                                                        )
                                                        .child(
                                                            ui_txt(
                                                                pr.title.clone(),
                                                                T::SUBHEAD,
                                                                FontWeight::MEDIUM,
                                                                P::ink(),
                                                            )
                                                            .flex_1()
                                                            .truncate(),
                                                        ),
                                                )
                                                .child(meta_row),
                                        ),
                                )
                                .child(if sel {
                                    tide_icon(I::Check, 14.0, P::accent())
                                } else {
                                    view()
                                }),
                            );
                        }
                    }

                    if let Some(num) = parsed_pr_num
                        && !filtered.iter().any(|p| p.number == num)
                    {
                        list = list.child(direct_pr_row(num));
                    } else if filtered.is_empty() {
                        list = list.child(
                            ui_txt(
                                store.tr("pilotRefNoPrMatch"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .px(px(10.0))
                            .py(px(16.0)),
                        );
                    }
                    return list;
                }

                // ---- TAB B: NEW BRANCH (branch_off) & CHECKOUT BRANCH (checkout) ----
                let is_checkout = cur_tab == "checkout";
                let mut details: Vec<oarchat_protocol::PilotBranchRefDto> = live_refs
                    .as_ref()
                    .map(|lr| lr.branch_details.clone())
                    .unwrap_or_default();

                // Fallback ONLY from real project default branch / live branch names (zero fake `develop`!)
                if details.is_empty() {
                    let def_br = live_refs
                        .as_ref()
                        .map(|lr| lr.default_branch.clone())
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            pilot.overview.with(|ov| {
                                ov.as_ref().and_then(|o| {
                                    proj_id
                                        .as_deref()
                                        .and_then(|pid| o.projects.iter().find(|p| p.id == pid))
                                        .map(|p| p.default_branch.clone())
                                        .filter(|s| !s.is_empty())
                                })
                            })
                        })
                        .unwrap_or_else(|| "main".to_string());
                    let mut names: Vec<String> = live_refs
                        .as_ref()
                        .map(|lr| lr.branches.clone())
                        .unwrap_or_default();
                    if !names.iter().any(|n| n == &def_br) {
                        names.insert(0, def_br.clone());
                    }
                    for n in names {
                        let is_remote = n.starts_with("origin/") || n.starts_with("upstream/");
                        let is_default = n == def_br || n == format!("origin/{def_br}");
                        details.push(oarchat_protocol::PilotBranchRefDto {
                            name: n,
                            is_remote,
                            is_default,
                            head_sha: String::new(),
                            updated_at: String::new(),
                            checked_out_worktree: None,
                            checked_out_path: None,
                        });
                    }
                }

                let matches_q = |b: &oarchat_protocol::PilotBranchRefDto| -> bool {
                    q.is_empty()
                        || b.name.to_ascii_lowercase().contains(&q)
                        || b.head_sha.to_ascii_lowercase().contains(&q)
                };
                // In `branch_off` mode: remote-first default (`origin/main`, `main`) leads Recommended base.
                // In `checkout` mode: only local default branch sits under Default branch so `origin/main`
                // stays clearly grouped under Remote branches.
                let rec: Vec<_> = details
                    .iter()
                    .filter(|b| b.is_default && (!is_checkout || !b.is_remote) && matches_q(b))
                    .cloned()
                    .collect();
                let locals: Vec<_> = details
                    .iter()
                    .filter(|b| !b.is_default && !b.is_remote && matches_q(b))
                    .cloned()
                    .collect();
                let remotes: Vec<_> = details
                    .iter()
                    .filter(|b| b.is_remote && (is_checkout || !b.is_default) && matches_q(b))
                    .cloned()
                    .collect();

                let render_branch_row = |b: oarchat_protocol::PilotBranchRefDto| {
                    let sel = selected_pr.is_none()
                        && selected_base == b.name
                        && ((is_checkout && committed_mode == "checkout")
                            || (!is_checkout && committed_mode != "checkout"));
                    let occupied_disp = if is_checkout {
                        b.checked_out_worktree.clone()
                    } else {
                        None
                    };
                    let occupied_full = if is_checkout {
                        b.checked_out_path
                            .clone()
                            .or_else(|| b.checked_out_worktree.clone())
                    } else {
                        None
                    };
                    let b_name = b.name.clone();
                    let b_name_occ = b.name.clone();
                    let occ_path_row = occupied_full.clone();

                    let mut title_line = ui_row(6.0).w_full().child(
                        ui_txt(b.name.clone(), T::SUBHEAD, FontWeight::MEDIUM, P::ink())
                            .font_family(TideFontFamilies::MONO)
                            .truncate(),
                    );
                    if b.is_default && b.is_remote && !is_checkout {
                        title_line = title_line.child(
                            view()
                                .px(px(5.5))
                                .py(px(0.5))
                                .rounded(px(R::XS))
                                .bg(P::accent_soft())
                                .child(ui_txt(
                                    store.tr("pilotRefBadgeRemoteLatest"),
                                    10.0,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                        );
                    } else if b.is_default && !b.is_remote {
                        title_line = title_line.child(
                            view()
                                .px(px(5.5))
                                .py(px(0.5))
                                .rounded(px(R::XS))
                                .bg(P::subtle())
                                .child(ui_txt(
                                    store.tr("pilotRefBadgeDefault"),
                                    10.0,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                )),
                        );
                    }
                    if !b.head_sha.is_empty() {
                        title_line = title_line.child(
                            ui_txt(b.head_sha.clone(), 10.5, FontWeight::NORMAL, P::ink4())
                                .font_family(TideFontFamilies::MONO),
                        );
                    }

                    let sub_line = if let Some(ref disp) = occupied_disp {
                        ui_row(5.0)
                            .w_full()
                            .child(
                                view()
                                    .px(px(5.5))
                                    .py(px(0.5))
                                    .rounded(px(R::XS))
                                    .bg(P::amber_soft())
                                    .child(ui_txt(
                                        store.tr("pilotRefBadgeOccupied"),
                                        10.0,
                                        FontWeight::MEDIUM,
                                        P::amber_text(),
                                    )),
                            )
                            .child(
                                ui_txt(disp.clone(), 10.5, FontWeight::NORMAL, P::ink3())
                                    .font_family(TideFontFamilies::MONO)
                                    .truncate(),
                            )
                    } else {
                        let scope_lbl = store.tr(if b.is_remote {
                            "pilotRefBadgeRemote"
                        } else {
                            "pilotRefBadgeLocal"
                        });
                        let txt = if b.updated_at.is_empty() {
                            scope_lbl
                        } else {
                            format!("{scope_lbl} · {}", b.updated_at)
                        };
                        ui_row(4.0)
                            .w_full()
                            .child(ui_txt(txt, 11.0, FontWeight::NORMAL, P::ink3()).truncate())
                    };

                    let right_slot = if let Some(full_wt_path) = occupied_full {
                        let br_switch = b.name.clone();
                        ui_pressable(&format!("pilot-ref-use-existing-{}", b.name), move || {
                            batch(|| {
                                pilot.nw_isolation_mode.set("existing".to_string());
                                pilot.nw_existing_path.set(full_wt_path.clone());
                                pilot.nw_existing_branch.set(br_switch.clone());
                                pilot.nw_pr_number.set(None);
                                pilot.nw_new_branch_name.set(String::new());
                                pilot.nw_show_new_branch_input.set(false);
                                pilot.close_modal();
                            });
                            pilot_api::fetch_pilot_project_worktrees_action(store);
                        })
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(3.0))
                        .rounded(px(R::XS))
                        .bg(P::accent_soft())
                        .hover(|s| s.bg(row_hover_wash()))
                        .child(ui_txt(
                            store.tr("pilotRefUseExistingWtCta"),
                            10.5,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        ))
                    } else if sel {
                        tide_icon(I::Check, 14.0, P::accent())
                    } else {
                        view()
                    };

                    ui_pressable(&format!("pilot-ref-br-{}", b.name), move || {
                        if let Some(ref full_wt) = occ_path_row {
                            batch(|| {
                                pilot.nw_isolation_mode.set("existing".to_string());
                                pilot.nw_existing_path.set(full_wt.clone());
                                pilot.nw_existing_branch.set(b_name_occ.clone());
                                pilot.nw_pr_number.set(None);
                                pilot.nw_new_branch_name.set(String::new());
                                pilot.nw_show_new_branch_input.set(false);
                                pilot.close_modal();
                            });
                            pilot_api::fetch_pilot_project_worktrees_action(store);
                        } else {
                            batch(|| {
                                pilot.nw_ref_tab.set("branches".to_string());
                                pilot.nw_ref_mode.set(if is_checkout {
                                    "checkout".to_string()
                                } else {
                                    "branch_off".to_string()
                                });
                                pilot.nw_base_ref.set(b_name.clone());
                                pilot.nw_pr_number.set(None);
                                pilot.close_modal();
                            });
                        }
                    })
                    .w_full()
                    .min_h(px(if is_mobile_sheet { 54.0 } else { 48.0 }))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(R::SM))
                    .bg(if sel {
                        P::active_pill()
                    } else {
                        P::transparent()
                    })
                    .border_1()
                    .border_color(if sel {
                        P::line_strong()
                    } else {
                        P::transparent()
                    })
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_row(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_start()
                            .child(view().pt(px(2.5)).child(tide_icon(
                                I::GitBranch,
                                13.5,
                                if sel { P::accent() } else { P::ink3() },
                            )))
                            .child(
                                ui_col(2.5)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(title_line)
                                    .child(sub_line),
                            ),
                    )
                    .child(right_slot)
                };

                let mut list = ui_col(3.0).w_full();
                let mut has_any = false;
                if !rec.is_empty() {
                    has_any = true;
                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(6.0))
                            .pt(px(2.0))
                            .pb(px(3.0))
                            .child(ui_txt(
                                store.tr(if is_checkout {
                                    "pilotRefSectionDefault"
                                } else {
                                    "pilotRefSectionRecommended"
                                }),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            )),
                    );
                    for b in rec {
                        list = list.child(render_branch_row(b));
                    }
                }
                if !locals.is_empty() {
                    has_any = true;
                    let cnt = locals.len();
                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(6.0))
                            .pt(px(6.0))
                            .pb(px(3.0))
                            .justify_between()
                            .child(ui_txt(
                                store.tr("pilotRefSectionLocal"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            ))
                            .child(
                                ui_txt(format!("{cnt}"), T::MICRO, FontWeight::MEDIUM, P::ink4())
                                    .font_family(TideFontFamilies::MONO),
                            ),
                    );
                    for b in locals {
                        list = list.child(render_branch_row(b));
                    }
                }
                if !remotes.is_empty() {
                    has_any = true;
                    let cnt = remotes.len();
                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(6.0))
                            .pt(px(6.0))
                            .pb(px(3.0))
                            .justify_between()
                            .child(ui_txt(
                                store.tr("pilotRefSectionRemote"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            ))
                            .child(
                                ui_txt(format!("{cnt}"), T::MICRO, FontWeight::MEDIUM, P::ink4())
                                    .font_family(TideFontFamilies::MONO),
                            ),
                    );
                    for b in remotes {
                        list = list.child(render_branch_row(b));
                    }
                }

                let trimmed_q = raw_query.trim().to_string();
                let exact_match = !trimmed_q.is_empty()
                    && details
                        .iter()
                        .any(|b| b.name.eq_ignore_ascii_case(&trimmed_q));
                if !trimmed_q.is_empty() && !exact_match {
                    let custom_for_click = trimmed_q.clone();
                    list = list.child(
                        ui_pressable("pilot-ref-custom-apply", move || {
                            batch(|| {
                                pilot.nw_ref_tab.set("branches".to_string());
                                pilot.nw_ref_mode.set(if is_checkout {
                                    "checkout".to_string()
                                } else {
                                    "branch_off".to_string()
                                });
                                pilot.nw_base_ref.set(custom_for_click.clone());
                                pilot.nw_pr_number.set(None);
                                pilot.nw_custom_ref.set(String::new());
                                pilot.close_modal();
                            });
                        })
                        .w_full()
                        .min_h(px(38.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_txt(
                                format!(
                                    "{} \"{}\"",
                                    store.tr("pilotRefUseCustomPrefix"),
                                    trimmed_q
                                ),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )
                            .truncate(),
                        )
                        .child(
                            ui_txt("↵", 11.0, FontWeight::MEDIUM, P::accent())
                                .font_family(TideFontFamilies::MONO),
                        ),
                    );
                } else if !has_any {
                    list = list.child(
                        ui_txt(
                            store.tr("pilotRefNoBranchMatch"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .px(px(10.0))
                        .py(px(16.0)),
                    );
                }

                list
            });

            // 4. Optional Collapsible New Branch Name Footer (shown ONLY in `branch_off` mode!)
            let show_nb_footer_memo = computed(move || draft_tab.get() == "branch_off");
            let show_nb_input_memo = computed(move || pilot.nw_show_new_branch_input.get());
            let nb_footer_slot = dynamic(move || {
                if !show_nb_footer_memo.get() {
                    return view();
                }
                let header_row = dynamic(move || {
                    let nb_val = pilot.nw_new_branch_name.get();
                    let expanded = pilot.nw_show_new_branch_input.get();
                    let display_val = if nb_val.trim().is_empty() {
                        store.tr("pilotRefNewBranchAuto")
                    } else {
                        nb_val.trim().to_string()
                    };
                    ui_row(6.0)
                        .w_full()
                        .justify_between()
                        .child(
                            ui_row(4.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.tr("pilotRefNewBranchLabel"),
                                    11.5,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                ))
                                .child(
                                    ui_txt(display_val, 11.5, FontWeight::MEDIUM, P::ink())
                                        .font_family(TideFontFamilies::MONO)
                                        .truncate(),
                                ),
                        )
                        .child(
                            ui_pressable("pilot-ref-toggle-new-branch", move || {
                                pilot.nw_show_new_branch_input.update(|v| *v = !*v);
                            })
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(R::XS))
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(ui_txt(
                                store.tr(if expanded {
                                    "pilotHide"
                                } else {
                                    "pilotRefNewBranchCustomize"
                                }),
                                11.5,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )),
                        )
                });

                let nb_input_slot = dynamic(move || {
                    if !show_nb_input_memo.get() {
                        return view();
                    }
                    view().w_full().child(
                        input()
                            .test_id("pilot-ref-new-branch-input")
                            .value(move || pilot.nw_new_branch_name.get())
                            .placeholder(store.tr("pilotRefNewBranchPlaceholder"))
                            .w_full()
                            .h(px(30.0))
                            .px(px(9.0))
                            .rounded(px(R::SM))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .font_family(TideFontFamilies::MONO)
                            .text_size(px(11.5))
                            .text_color(P::ink())
                            .on_change(move |v: &str| pilot.nw_new_branch_name.set(v.to_string()))
                            .on_submit(move |_: &str| pilot.nw_show_new_branch_input.set(false)),
                    )
                });

                ui_col(6.0)
                    .w_full()
                    .flex_shrink_0()
                    .pt(px(8.0))
                    .border_t_1()
                    .border_color(P::line())
                    .child(header_row)
                    .child(nb_input_slot)
            });

            let body = ui_col(8.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(view().w_full().flex_shrink_0().child(seg_bar_dyn))
                .child(search_box)
                .child(
                    scroll()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .max_h(px(if is_mobile_sheet { 286.0 } else { 256.0 }))
                        .w_full()
                        .bounces(false)
                        .child(items_dyn),
                )
                .child(view().w_full().flex_shrink_0().child(nb_footer_slot));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-ref-picker-modal",
                store.tr("pilotRefPickerTitle"),
                None,
                400.0,
                420.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::ProjectPicker => {
            let list_dyn = dynamic(move || {
                let selected_id = pilot.nw_project_id.get();
                let projects = pilot
                    .overview
                    .with(|ov| ov.as_ref().map(|o| o.projects.clone()).unwrap_or_default());

                let mut list = ui_col(3.0).w_full();
                let none_sel = selected_id.is_none();
                list = list.child(
                    ui_pressable("pilot-pick-project-none", move || {
                        batch(|| {
                            pilot.nw_project_id.set(None);
                            pilot.nw_pr_number.set(None);
                            pilot.nw_ref_tab.set("branches".to_string());
                            pilot.nw_ref_mode.set("branch_off".to_string());
                            pilot.nw_new_branch_name.set(String::new());
                            pilot.nw_show_new_branch_input.set(false);
                            pilot.nw_existing_path.set(String::new());
                            pilot.nw_existing_branch.set(String::new());
                            pilot.live_project_worktrees.set(None);
                            pilot.live_project_refs.set(None);
                            pilot.close_modal();
                        });
                    })
                    .w_full()
                    .min_h(px(row_min_h))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(if none_sel {
                        P::active_pill()
                    } else {
                        P::transparent()
                    })
                    .border_1()
                    .border_color(if none_sel {
                        P::line_strong()
                    } else {
                        P::transparent()
                    })
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .w(px(20.0))
                                    .h(px(20.0))
                                    .rounded(px(5.0))
                                    .bg(P::subtle())
                                    .items_center()
                                    .justify_center()
                                    .child(ui_txt("—", 10.0, FontWeight::SEMIBOLD, P::ink3())),
                            )
                            .child(ui_txt(
                                store.tr("pilotNwNoProject"),
                                T::SUBHEAD,
                                FontWeight::MEDIUM,
                                P::ink(),
                            )),
                    )
                    .child(if none_sel {
                        tide_icon(I::Check, 14.0, P::accent())
                    } else {
                        view()
                    }),
                );

                for proj in projects {
                    let pid = proj.id.clone();
                    let def_br = proj.default_branch.clone();
                    let sel = selected_id.as_deref() == Some(proj.id.as_str());
                    let (bg, fg) = project_badge_colors(&proj.accent_kind);
                    let mark = if proj.icon_badge.is_empty() {
                        "P".to_string()
                    } else {
                        proj.icon_badge.clone()
                    };
                    list = list.child(
                        ui_pressable(&format!("pilot-pick-project-{}", proj.id), move || {
                            batch(|| {
                                pilot.nw_project_id.set(Some(pid.clone()));
                                if !def_br.is_empty() {
                                    pilot.nw_base_ref.set(def_br.clone());
                                }
                                pilot.nw_pr_number.set(None);
                                pilot.nw_ref_tab.set("branches".to_string());
                                pilot.nw_ref_mode.set("branch_off".to_string());
                                pilot.nw_new_branch_name.set(String::new());
                                pilot.nw_show_new_branch_input.set(false);
                                pilot.nw_existing_path.set(String::new());
                                pilot.nw_existing_branch.set(String::new());
                                pilot.live_project_worktrees.set(None);
                                pilot.live_project_refs.set(None);
                                pilot.close_modal();
                            });
                            pilot_api::fetch_pilot_project_worktrees_action(store);
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 50.0 } else { 42.0 }))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(R::SM))
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .border_1()
                        .border_color(if sel {
                            P::line_strong()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(20.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .bg(bg)
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(mark, 10.0, FontWeight::SEMIBOLD, fg)),
                                )
                                .child(
                                    ui_col(1.0)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(
                                            ui_txt(
                                                proj.name,
                                                T::SUBHEAD,
                                                FontWeight::MEDIUM,
                                                P::ink(),
                                            )
                                            .truncate(),
                                        )
                                        .child(
                                            ui_txt(
                                                proj.repo_path,
                                                11.0,
                                                FontWeight::NORMAL,
                                                P::ink3(),
                                            )
                                            .font_family(TideFontFamilies::MONO)
                                            .truncate(),
                                        ),
                                ),
                        )
                        .child(if sel {
                            tide_icon(I::Check, 14.0, P::accent())
                        } else {
                            view()
                        }),
                    );
                }
                list
            });

            let body = ui_col(6.0)
                .w_full()
                .child(
                    scroll()
                        .max_h(px(if is_mobile_sheet { 300.0 } else { 248.0 }))
                        .w_full()
                        .bounces(false)
                        .child(list_dyn),
                )
                .child(view().w_full().h(px(1.0)).bg(P::line()))
                .child(
                    ui_pressable("pilot-pick-project-add", move || {
                        pilot_api::open_add_project_modal_action(store);
                    })
                    .w_full()
                    .min_h(px(if is_mobile_sheet { 42.0 } else { 32.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(tide_icon(I::Plus, 13.0, P::accent()))
                    .child(ui_txt(
                        store.tr("pilotAddProject"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                );

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-project-picker-modal",
                store.tr("pilotPickProjectTitle"),
                None,
                296.0,
                210.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::HostPicker => {
            let is_admin = store.is_workspace_admin_or_owner();
            let list_dyn = dynamic(move || {
                let selected_id = pilot.nw_host_id.get();
                let hosts = pilot
                    .overview
                    .with(|ov| ov.as_ref().map(|o| o.hosts.clone()).unwrap_or_default());
                let local_paired_id = pilot.local_paired_host_id.get();

                let mut list = ui_col(3.0).w_full();
                if hosts.is_empty() {
                    list = list.child(
                        ui_txt(
                            store.tr("pilotSidebarNoOnlineHosts"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .px(px(8.0))
                        .py(px(10.0)),
                    );
                } else {
                    for host in hosts {
                        let hid = host.id.clone();
                        let sel = selected_id.as_deref() == Some(host.id.as_str());
                        let is_this_device = host.is_local_auto
                            || local_paired_id.as_deref() == Some(host.id.as_str());
                        let online = host.status == "online";
                        let status_key = if online {
                            "pilotHostStatusOnline"
                        } else if host.status == "pending" {
                            "pilotHostStatusPending"
                        } else {
                            "pilotHostStatusOffline"
                        };
                        let meta_text = match host.latency_ms {
                            Some(ms) if ms < 1.0 => {
                                format!("{} · {:.1}ms", store.tr(status_key), ms)
                            }
                            Some(ms) => format!("{} · {:.0}ms", store.tr(status_key), ms),
                            None => store.tr(status_key),
                        };
                        list = list.child(
                            ui_pressable(&format!("pilot-pick-host-{}", host.id), move || {
                                batch(|| {
                                    pilot.nw_host_id.set(Some(hid.clone()));
                                    pilot.live_project_refs.set(None);
                                    pilot.close_modal();
                                });
                                pilot_api::sync_new_workspace_host_capabilities(store, &hid);
                                pilot_api::fetch_pilot_project_worktrees_action(store);
                            })
                            .w_full()
                            .min_h(px(if is_mobile_sheet { 50.0 } else { 42.0 }))
                            .px(px(10.0))
                            .py(px(5.0))
                            .rounded(px(R::SM))
                            .bg(if sel {
                                P::active_pill()
                            } else {
                                P::transparent()
                            })
                            .border_1()
                            .border_color(if sel {
                                P::line_strong()
                            } else {
                                P::transparent()
                            })
                            .hover(|s| s.bg(row_hover_wash()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(8.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        view()
                                            .flex_shrink_0()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded(px(R::FULL))
                                            .bg(if online { P::green_dot() } else { P::ink4() }),
                                    )
                                    .child(
                                        ui_col(1.0)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .child(
                                                ui_row(6.0)
                                                    .w_full()
                                                    .child(
                                                        ui_txt(
                                                            host.name,
                                                            T::SUBHEAD,
                                                            FontWeight::MEDIUM,
                                                            P::ink(),
                                                        )
                                                        .truncate(),
                                                    )
                                                    .child(if is_this_device {
                                                        view()
                                                            .px(px(5.0))
                                                            .py(px(1.0))
                                                            .rounded(px(R::XS))
                                                            .bg(P::accent_soft())
                                                            .child(ui_txt(
                                                                store.tr("pilotThisDevice"),
                                                                10.0,
                                                                FontWeight::SEMIBOLD,
                                                                P::accent(),
                                                            ))
                                                    } else {
                                                        view()
                                                    }),
                                            )
                                            .child(
                                                ui_txt(
                                                    meta_text,
                                                    11.0,
                                                    FontWeight::NORMAL,
                                                    P::ink3(),
                                                )
                                                .font_family(TideFontFamilies::MONO)
                                                .truncate(),
                                            ),
                                    ),
                            )
                            .child(if sel {
                                tide_icon(I::Check, 14.0, P::accent())
                            } else {
                                view()
                            }),
                        );
                    }
                }
                list
            });

            let mut body = ui_col(6.0).w_full().child(
                scroll()
                    .max_h(px(if is_mobile_sheet { 300.0 } else { 248.0 }))
                    .w_full()
                    .bounces(false)
                    .child(list_dyn),
            );
            // Local runner start/stop lives cleanly inside HostPicker so sidebar footer stays uncluttered
            let local_ctrl_dyn = dynamic(move || {
                if vp.is_touch || !store.live_mode.get() {
                    return view();
                }
                let st = pilot.local_daemon_status.get();
                let busy = pilot.local_daemon_busy.get();
                let running = st.as_ref().is_some_and(|s| s.running);
                if busy {
                    return view();
                }
                if running {
                    ui_pressable("pilot-local-daemon-stop", move || {
                        pilot_api::stop_local_daemon_action(store);
                        pilot.close_modal();
                    })
                    .w_full()
                    .min_h(px(30.0))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(tide_icon(I::AlertCircle, 13.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("pilotLocalDaemonStop"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    ))
                } else {
                    view()
                }
            });
            body = body.child(local_ctrl_dyn);
            if is_admin {
                body = body.child(view().w_full().h(px(1.0)).bg(P::line())).child(
                    ui_pressable("pilot-pick-host-add", move || {
                        pilot.modal.set(PilotModal::AddHost);
                    })
                    .w_full()
                    .min_h(px(if is_mobile_sheet { 42.0 } else { 32.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(tide_icon(I::Server, 13.0, P::accent()))
                    .child(ui_txt(
                        store.tr("pilotAddRemoteHost"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                );
            }

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-host-picker-modal",
                store.tr("pilotPickHostTitle"),
                None,
                308.0,
                210.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::ModelPicker => {
            // Scoped reactive list + collapsible uninstalled drawer so typing in
            // `pilot-model-search-input` or background overview updates never remount the popover!
            let list_dyn = dynamic(move || {
                let selected_host_id = pilot.nw_host_id.get();
                let host_caps: Vec<oarchat_protocol::PilotHarnessCapabilityDto> =
                    pilot.overview.with(|ov| {
                        resolve_host_harnesses_slice(ov.as_ref(), selected_host_id.as_deref())
                            .to_vec()
                    });
                let (installed_groups, _uninstalled) =
                    collect_installed_groups_and_uninstalled(&host_caps);
                let active_provider = pilot.nw_provider.get();
                let active_model = pilot.nw_model.get();
                let query = pilot.model_picker_search.get().trim().to_ascii_lowercase();

                let mut list = ui_col(2.0).w_full();
                if installed_groups.is_empty() {
                    list = list.child(
                        ui_col(4.0)
                            .w_full()
                            .px(px(12.0))
                            .py(px(16.0))
                            .items_center()
                            .child(ui_txt(
                                store.tr("pilotModelNoInstalledTitle"),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("pilotModelNoInstalledDesc"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    );
                    return list;
                }

                let mut rendered_groups = 0usize;
                for grp in &installed_groups {
                    let matched: Vec<&oarchat_protocol::PilotModelSpecDto> = grp
                        .models
                        .iter()
                        .filter(|m| {
                            query.is_empty()
                                || m.label.to_ascii_lowercase().contains(&query)
                                || m.id.to_ascii_lowercase().contains(&query)
                                || grp.display_name.to_ascii_lowercase().contains(&query)
                                || grp.provider_id.to_ascii_lowercase().contains(&query)
                        })
                        .collect();
                    if matched.is_empty() {
                        continue;
                    }
                    if rendered_groups > 0 {
                        list = list.child(view().w_full().h(px(1.0)).my(px(4.0)).bg(P::line()));
                    }
                    rendered_groups += 1;

                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(8.0))
                            .pt(px(5.0))
                            .pb(px(3.0))
                            .justify_between()
                            .child(
                                ui_row(6.0)
                                    .child(tide_icon(
                                        provider_icon_for(&grp.provider_id),
                                        13.0,
                                        P::ink3(),
                                    ))
                                    .child(ui_txt(
                                        grp.display_name.clone(),
                                        T::MICRO,
                                        FontWeight::SEMIBOLD,
                                        P::ink3(),
                                    )),
                            )
                            .child(
                                ui_txt(
                                    matched.len().to_string(),
                                    10.5,
                                    FontWeight::MEDIUM,
                                    P::ink4(),
                                )
                                .font_family(TideFontFamilies::MONO),
                            ),
                    );

                    for m in matched {
                        let sel = active_provider == grp.provider_id && active_model == m.id;
                        let p_val = grp.provider_id.clone();
                        let m_val = m.id.clone();
                        let next_think = if m.thinking_options.is_empty() {
                            None
                        } else {
                            m.default_thinking_option_id
                                .clone()
                                .or_else(|| m.thinking_options.first().map(|o| o.id.clone()))
                        };
                        let modes_next = grp.modes.clone();
                        let mut right_meta = ui_row(6.0).flex_shrink_0();
                        if let Some(ref ctx_lbl) = m.context_label {
                            right_meta = right_meta.child(
                                view()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(
                                        ui_txt(
                                            ctx_lbl.clone(),
                                            10.0,
                                            FontWeight::MEDIUM,
                                            P::ink3(),
                                        )
                                        .font_family(TideFontFamilies::MONO),
                                    ),
                            );
                        }
                        if m.is_default {
                            right_meta = right_meta.child(
                                view()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(P::accent_soft())
                                    .child(ui_txt(
                                        store.tr("pilotModelDefaultBadge"),
                                        10.0,
                                        FontWeight::SEMIBOLD,
                                        P::accent(),
                                    )),
                            );
                        }
                        if sel {
                            right_meta = right_meta.child(tide_icon(I::Check, 14.0, P::accent()));
                        }

                        list = list.child(
                            ui_pressable(
                                &format!("pilot-pick-model-{}-{}", grp.provider_id, m.id),
                                move || {
                                    batch(|| {
                                        pilot.nw_provider.set(p_val.clone());
                                        pilot.nw_model.set(m_val.clone());
                                        pilot.nw_thinking_option_id.set(next_think.clone());
                                        if modes_next.is_empty() {
                                            pilot.nw_agent_mode.set(String::new());
                                        } else {
                                            let cur_m = pilot.nw_agent_mode.get_untracked();
                                            if !modes_next.iter().any(|x| x.id == cur_m) {
                                                let fallback = modes_next
                                                    .iter()
                                                    .find(|x| x.id == "full-access")
                                                    .or_else(|| modes_next.first())
                                                    .map(|x| x.id.clone())
                                                    .unwrap_or_default();
                                                pilot.nw_agent_mode.set(fallback);
                                            }
                                        }
                                        pilot.close_modal();
                                    });
                                },
                            )
                            .w_full()
                            .min_h(px(row_min_h))
                            .px(px(9.0))
                            .rounded(px(R::SM))
                            .bg(if sel {
                                P::active_pill()
                            } else {
                                P::transparent()
                            })
                            .hover(|s| s.bg(row_hover_wash()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                ui_txt(
                                    m.label.clone(),
                                    T::SUBHEAD,
                                    if sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    P::ink(),
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                            )
                            .child(right_meta),
                        );
                    }
                }

                if rendered_groups == 0 {
                    list = list.child(
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(18.0))
                            .items_center()
                            .child(ui_txt(
                                store.tr("pilotModelNoMatches"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    );
                }
                list
            });

            let uninstalled_footer = dynamic(move || {
                let selected_host_id = pilot.nw_host_id.get();
                let host_caps: Vec<oarchat_protocol::PilotHarnessCapabilityDto> =
                    pilot.overview.with(|ov| {
                        resolve_host_harnesses_slice(ov.as_ref(), selected_host_id.as_deref())
                            .to_vec()
                    });
                let (installed_groups, uninstalled) =
                    collect_installed_groups_and_uninstalled(&host_caps);
                if uninstalled.is_empty() {
                    return view();
                }
                let expanded =
                    pilot.model_picker_show_uninstalled.get() || installed_groups.is_empty();
                let label = store
                    .tr("pilotModelOtherHarnesses")
                    .replace("{count}", &uninstalled.len().to_string());

                let mut box_col = ui_col(4.0)
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(P::line())
                    .child(
                        ui_pressable("pilot-model-toggle-uninstalled", move || {
                            pilot.model_picker_show_uninstalled.update(|v| *v = !*v);
                        })
                        .w_full()
                        .min_h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(ui_txt(label, T::CAPTION, FontWeight::MEDIUM, P::ink3()))
                        .child(tide_icon(
                            if expanded {
                                I::ChevronDown
                            } else {
                                I::ChevronRight
                            },
                            12.0,
                            P::ink4(),
                        )),
                    );

                if expanded {
                    let mut rows = ui_col(2.0).w_full();
                    for u in uninstalled {
                        let cmd = u.install_cmd.to_string();
                        rows = rows.child(
                            ui_row(8.0)
                                .w_full()
                                .min_h(px(32.0))
                                .px(px(8.0))
                                .rounded(px(R::SM))
                                .justify_between()
                                .child(
                                    ui_txt(
                                        u.display_name,
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink2(),
                                    )
                                    .truncate(),
                                )
                                .child(
                                    ui_pressable(
                                        &format!("pilot-copy-install-{}", u.provider_id),
                                        move || {
                                            let c = cmd.clone();
                                            let write = set_clipboard_text(c);
                                            crate::live_api::spawn_app(async move {
                                                if !matches!(write.await, ClipboardWrite::Failed) {
                                                    store.show_toast(
                                                        store.tr("pilotCopiedCommand"),
                                                        OpsToastTone::Success,
                                                    );
                                                }
                                            });
                                        },
                                    )
                                    .px(px(7.0))
                                    .py(px(3.0))
                                    .rounded(px(5.0))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .hover(|s| {
                                        s.bg(row_hover_wash()).border_color(P::accent_border())
                                    })
                                    .child(
                                        ui_txt(
                                            store.tr("pilotModelCopyInstallCmd"),
                                            10.5,
                                            FontWeight::MEDIUM,
                                            P::ink3(),
                                        )
                                        .font_family(TideFontFamilies::MONO),
                                    ),
                                ),
                        );
                    }
                    box_col = box_col.child(
                        scroll()
                            .max_h(px(140.0))
                            .w_full()
                            .bounces(false)
                            .child(rows),
                    );
                }
                box_col
            });

            let body = ui_col(8.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(
                    oarchat_input(
                        "pilot-model-search-input",
                        pilot.model_picker_search,
                        &store.tr("pilotModelSearchInstalledPlaceholder"),
                        vp,
                        false,
                    )
                    .w_full()
                    .flex_shrink_0()
                    .on_change(move |v: &str| pilot.model_picker_search.set(v.to_string())),
                )
                .child(
                    scroll()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .max_h(px(if is_mobile_sheet { 300.0 } else { 248.0 }))
                        .w_full()
                        .bounces(false)
                        .child(list_dyn),
                )
                .child(view().w_full().flex_shrink_0().child(uninstalled_footer));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-model-picker-modal",
                store.tr("pilotPickModelTitle"),
                None,
                356.0,
                340.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::ThinkingPicker => {
            let list_dyn = view().w_full().child(dynamic(move || {
                let selected_host_id = pilot.nw_host_id.get();
                let provider = pilot.nw_provider.get();
                let model = pilot.nw_model.get();
                let active_think = pilot.nw_thinking_option_id.get();
                let mode = pilot.nw_agent_mode.get();

                let resolved = pilot.overview.with(|ov| {
                    resolve_active_harness_ui(
                        ov.as_ref(),
                        selected_host_id.as_deref(),
                        &provider,
                        &model,
                        active_think.as_deref(),
                        &mode,
                    )
                });

                let mut list = ui_col(3.0).w_full();
                for opt in resolved.thinking_options {
                    let sel = active_think.as_deref() == Some(opt.id.as_str())
                        || (active_think.is_none() && opt.is_default);
                    let oid = opt.id.clone();
                    let desc = store.tr(thinking_desc_key(&opt.id));
                    list = list.child(
                        ui_pressable(&format!("pilot-pick-thinking-{}", opt.id), move || {
                            batch(|| {
                                pilot.nw_thinking_option_id.set(Some(oid.clone()));
                                pilot.close_modal();
                            });
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 52.0 } else { 44.0 }))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_col(1.5)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    opt.label,
                                    T::SUBHEAD,
                                    if sel {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    P::ink(),
                                ))
                                .child(ui_txt(desc, T::MICRO, FontWeight::NORMAL, P::ink3())),
                        )
                        .child(if sel {
                            tide_icon(I::Check, 14.0, P::accent())
                        } else {
                            view()
                        }),
                    );
                }
                list
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-thinking-picker-modal",
                store.tr("pilotPickThinkingTitle"),
                None,
                276.0,
                210.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                list_dyn,
            )
        }
        PilotModal::AddAgentPicker => {
            let list_dyn = dynamic(move || {
                let active_ws_host_id = pilot
                    .detail
                    .with(|d| d.as_ref().and_then(|x| x.workspace.host_id.clone()));

                let host_caps: Vec<oarchat_protocol::PilotHarnessCapabilityDto> =
                    pilot.overview.with(|ov| {
                        resolve_host_harnesses_slice(ov.as_ref(), active_ws_host_id.as_deref())
                            .to_vec()
                    });
                let (installed_groups, _uninstalled) =
                    collect_installed_groups_and_uninstalled(&host_caps);
                let query = pilot.model_picker_search.get().trim().to_ascii_lowercase();

                let mut list = ui_col(2.0).w_full();
                if installed_groups.is_empty() {
                    list = list.child(
                        ui_col(4.0)
                            .w_full()
                            .px(px(12.0))
                            .py(px(16.0))
                            .items_center()
                            .child(ui_txt(
                                store.tr("pilotModelNoInstalledTitle"),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("pilotModelNoInstalledDesc"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    );
                    return list;
                }
                let mut rendered_groups = 0usize;
                for grp in &installed_groups {
                    let matched: Vec<&oarchat_protocol::PilotModelSpecDto> = grp
                        .models
                        .iter()
                        .filter(|m| {
                            query.is_empty()
                                || m.label.to_ascii_lowercase().contains(&query)
                                || m.id.to_ascii_lowercase().contains(&query)
                                || grp.display_name.to_ascii_lowercase().contains(&query)
                                || grp.provider_id.to_ascii_lowercase().contains(&query)
                        })
                        .collect();
                    if matched.is_empty() {
                        continue;
                    }
                    if rendered_groups > 0 {
                        list = list.child(view().w_full().h(px(1.0)).my(px(4.0)).bg(P::line()));
                    }
                    rendered_groups += 1;

                    list = list.child(
                        ui_row(6.0)
                            .w_full()
                            .px(px(8.0))
                            .pt(px(5.0))
                            .pb(px(3.0))
                            .justify_between()
                            .child(
                                ui_row(6.0)
                                    .child(tide_icon(
                                        provider_icon_for(&grp.provider_id),
                                        13.0,
                                        P::ink3(),
                                    ))
                                    .child(ui_txt(
                                        grp.display_name.clone(),
                                        T::MICRO,
                                        FontWeight::SEMIBOLD,
                                        P::ink3(),
                                    )),
                            )
                            .child(
                                ui_txt(
                                    matched.len().to_string(),
                                    10.5,
                                    FontWeight::MEDIUM,
                                    P::ink4(),
                                )
                                .font_family(TideFontFamilies::MONO),
                            ),
                    );

                    for m in matched {
                        let p_val = grp.provider_id.clone();
                        let m_val = m.id.clone();
                        let def_think = m.default_thinking_option_id.clone();
                        let def_mode = grp.modes.first().map(|x| x.id.clone()).unwrap_or_default();
                        let mut right_meta = ui_row(6.0).flex_shrink_0();
                        if let Some(ref ctx_lbl) = m.context_label {
                            right_meta = right_meta.child(
                                view()
                                    .px(px(5.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(
                                        ui_txt(
                                            ctx_lbl.clone(),
                                            10.0,
                                            FontWeight::MEDIUM,
                                            P::ink3(),
                                        )
                                        .font_family(TideFontFamilies::MONO),
                                    ),
                            );
                        }
                        list = list.child(
                            ui_pressable(
                                &format!("pilot-add-agent-opt-{}-{}", grp.provider_id, m.id),
                                move || {
                                    pilot_api::add_pilot_agent_with_spec_action(
                                        store,
                                        p_val.clone(),
                                        m_val.clone(),
                                        def_think.clone(),
                                        def_mode.clone(),
                                    );
                                },
                            )
                            .w_full()
                            .min_h(px(row_min_h))
                            .px(px(9.0))
                            .rounded(px(R::SM))
                            .hover(|s| s.bg(row_hover_wash()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                ui_txt(m.label.clone(), T::SUBHEAD, FontWeight::MEDIUM, P::ink())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            )
                            .child(right_meta),
                        );
                    }
                }
                if rendered_groups == 0 {
                    list = list.child(
                        view()
                            .w_full()
                            .px(px(12.0))
                            .py(px(18.0))
                            .items_center()
                            .child(ui_txt(
                                store.tr("pilotModelNoMatches"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    );
                }
                list
            });

            let body = ui_col(8.0)
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .child(
                    oarchat_input(
                        "pilot-add-agent-search-input",
                        pilot.model_picker_search,
                        &store.tr("pilotModelSearchInstalledPlaceholder"),
                        vp,
                        false,
                    )
                    .w_full()
                    .flex_shrink_0()
                    .on_change(move |v: &str| pilot.model_picker_search.set(v.to_string())),
                )
                .child(
                    scroll()
                        .flex_shrink(1.0)
                        .min_h(px(0.0))
                        .max_h(px(if is_mobile_sheet { 300.0 } else { 248.0 }))
                        .w_full()
                        .bounces(false)
                        .child(list_dyn),
                );

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-add-agent-picker-modal",
                store.tr("pilotAddAgentPickerTitle"),
                Some(store.tr("pilotAddAgentPickerSub")),
                332.0,
                310.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::ModePicker => {
            let list_dyn = view().w_full().child(dynamic(move || {
                let active_provider = pilot.nw_provider.get();
                let active_model = pilot.nw_model.get();
                let active_think = pilot.nw_thinking_option_id.get();
                let active_mode = pilot.nw_agent_mode.get();
                let selected_host_id = pilot.nw_host_id.get();

                let resolved = pilot.overview.with(|ov| {
                    resolve_active_harness_ui(
                        ov.as_ref(),
                        selected_host_id.as_deref(),
                        &active_provider,
                        &active_model,
                        active_think.as_deref(),
                        &active_mode,
                    )
                });

                let mut list = ui_col(3.0).w_full();
                for mode_spec in resolved.mode_specs {
                    let sel = active_mode == mode_spec.id
                        || (active_mode.is_empty()
                            && resolved
                                .active_mode
                                .as_ref()
                                .is_some_and(|a| a.id == mode_spec.id));
                    let mv = mode_spec.id.clone();
                    let desc = store.tr(mode_description_key(&mode_spec.id));
                    let (sh_icon, sh_color) = mode_shield_icon(
                        &mode_spec.icon,
                        &mode_spec.id,
                        &mode_spec.permission_tier,
                    );
                    let mut right_box = ui_row(6.0).flex_shrink_0();
                    if mode_spec.is_unattended {
                        right_box = right_box.child(
                            view()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(P::amber_soft())
                                .child(ui_txt(
                                    store.tr("pilotModeUnattendedBadge"),
                                    10.0,
                                    FontWeight::SEMIBOLD,
                                    P::amber_text(),
                                )),
                        );
                    }
                    if sel {
                        right_box = right_box.child(tide_icon(I::Check, 14.0, P::accent()));
                    }

                    list = list.child(
                        ui_pressable(&format!("pilot-pick-mode-{}", mode_spec.id), move || {
                            batch(|| {
                                pilot.nw_agent_mode.set(mv.clone());
                                pilot.close_modal();
                            });
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 52.0 } else { 44.0 }))
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_row(9.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_start()
                                .child(view().pt(px(2.0)).child(tide_icon(sh_icon, 14.0, sh_color)))
                                .child(
                                    ui_col(1.5)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(ui_txt(
                                            mode_spec.label,
                                            T::SUBHEAD,
                                            if sel {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            },
                                            P::ink(),
                                        ))
                                        .child(ui_txt(
                                            desc,
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        )),
                                ),
                        )
                        .child(right_box),
                    );
                }
                list
            }));

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-mode-picker-modal",
                store.tr("pilotPickModeTitle"),
                None,
                320.0,
                236.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                list_dyn,
            )
        }
        PilotModal::ImportSession => {
            let body = ui_col(10.0)
                .w_full()
                .child(
                    ui_col(4.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("pilotImportSessionLabel"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::ink3(),
                        ))
                        .child(
                            oarchat_input(
                                "pilot-import-session-input",
                                pilot.nw_import_session_id,
                                &store.tr("pilotImportSessionPlaceholder"),
                                vp,
                                false,
                            )
                            .w_full()
                            .on_change(move |v: &str| {
                                pilot.nw_import_session_id.set(v.to_string());
                            })
                            .on_submit(move |_: &str| pilot.close_modal()),
                        ),
                )
                .child(
                    ui_row(8.0)
                        .pt(px(2.0))
                        .justify_end()
                        .child(oarchat_button(
                            "pilot-import-cancel",
                            store.tr("pilotCancel"),
                            V::Ghost,
                            vp,
                            move || {
                                pilot.nw_import_session_id.set(String::new());
                                pilot.close_modal();
                            },
                        ))
                        .child(oarchat_button(
                            "pilot-import-apply",
                            store.tr("pilotImportSessionApply"),
                            V::Primary,
                            vp,
                            move || pilot.close_modal(),
                        )),
                );

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-import-session-modal",
                store.tr("pilotImportSessionTitle"),
                None,
                320.0,
                160.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
        PilotModal::AddHost => {
            let body = view().w_full().child(dynamic(move || {
                let created = pilot.created_host_token_once.get();
                if let Some((hname, tok, ws_url)) = created {
                    let server_base = ws_url
                        .trim_end_matches("/v1/pilot/ws/runner")
                        .replacen("wss://", "https://", 1)
                        .replacen("ws://", "http://", 1);
                    let cmd_str = format!(
                        "OARCHAT_RUNNER_TOKEN='{tok}' OARCHAT_RUNNER_HOST_NAME='{hname}' curl -fsSL '{server_base}/v1/pilot/install.sh' | sh"
                    );
                    let cmd_copy = cmd_str.clone();
                    let can_start_locally = !vp.is_touch
                        && pilot
                            .local_daemon_status
                            .get()
                            .is_some_and(|st| st.binary_found || st.embedded_supported);
                    let mut action_row = ui_row(8.0).justify_end().child(oarchat_button(
                        "pilot-host-copy-cmd",
                        store.tr("pilotCopyCommand"),
                        V::Secondary,
                        vp,
                        move || {
                            let write = set_clipboard_text(cmd_copy.clone());
                            crate::live_api::spawn_app(async move {
                                if !matches!(write.await, ClipboardWrite::Failed) {
                                    store.show_toast(
                                        store.tr("pilotCopiedCommand"),
                                        OpsToastTone::Success,
                                    );
                                }
                            });
                        },
                    ));
                    if can_start_locally {
                        let srv_local = server_base.clone();
                        let tok_local = tok.clone();
                        let hn_local = hname.clone();
                        action_row = action_row
                            .child(oarchat_button(
                                "pilot-host-done",
                                store.tr("pilotClose"),
                                V::Ghost,
                                vp,
                                move || pilot.close_modal(),
                            ))
                            .child(oarchat_button(
                                "pilot-host-start-local",
                                store.tr("pilotLocalDaemonStartLocal"),
                                V::Primary,
                                vp,
                                move || {
                                    pilot_api::start_local_daemon_action(
                                        store,
                                        Some(srv_local.clone()),
                                        Some(tok_local.clone()),
                                        Some(hn_local.clone()),
                                    );
                                },
                            ));
                    } else {
                        action_row = action_row.child(oarchat_button(
                            "pilot-host-done",
                            store.tr("pilotClose"),
                            V::Primary,
                            vp,
                            move || pilot.close_modal(),
                        ));
                    }
                    ui_col(12.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("pilotHostTokenOnceHint"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink2(),
                        ))
                        .child(
                            view()
                                .w_full()
                                .p(px(10.0))
                                .rounded(px(R::SM))
                                .bg(P::code_surface())
                                .border_1()
                                .border_color(P::line())
                                .child(
                                    ui_txt(cmd_str, 11.5, FontWeight::MEDIUM, P::ink())
                                        .font_family(TideFontFamilies::MONO),
                                ),
                        )
                        .child(action_row)
                } else {
                    ui_col(12.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("pilotAddHostNameLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input(
                                "pilot-add-host-name",
                                pilot.add_host_name,
                                &store.tr("pilotAddHostNamePlaceholder"),
                                vp,
                                false,
                            )
                            .w_full()
                            .on_change(move |v: &str| pilot.add_host_name.set(v.to_string())),
                        )
                        .child(
                            ui_row(8.0)
                                .justify_end()
                                .child(oarchat_button(
                                    "pilot-host-cancel",
                                    store.tr("pilotCancel"),
                                    V::Ghost,
                                    vp,
                                    move || pilot.close_modal(),
                                ))
                                .child(oarchat_button(
                                    "pilot-host-submit",
                                    store.tr("pilotAddHostSubmit"),
                                    V::Primary,
                                    vp,
                                    move || pilot_api::create_pilot_host_action(store),
                                )),
                        )
                }
            }));

            if is_mobile_sheet {
                mobile_bottom_sheet_shell(
                    store,
                    "pilot-add-host-modal",
                    store.tr("pilotAddHostTitle"),
                    None,
                    vp,
                    move || pilot.close_modal(),
                    body,
                )
            } else {
                centered_modal_shell(
                    "pilot-add-host-modal",
                    store.tr("pilotAddHostTitle"),
                    vp,
                    move || pilot.close_modal(),
                    body,
                )
            }
        }
        PilotModal::ShareChannel { pilot_workspace_id } => {
            let ch_list_dyn = dynamic(move || {
                let channels = store.channels.get();
                let selected_ch = pilot.share_channel_id.get();
                let mut ch_list = ui_col(3.0).w_full();
                for ch in channels.iter().filter(|c| c.kind != "direct").take(8) {
                    let cid = ch.id;
                    let sel = selected_ch == Some(cid);
                    ch_list = ch_list.child(
                        ui_pressable(&format!("pilot-share-ch-{cid}"), move || {
                            pilot.share_channel_id.set(Some(cid));
                        })
                        .w_full()
                        .min_h(px(if is_mobile_sheet { 42.0 } else { 34.0 }))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .border_1()
                        .border_color(if sel {
                            P::line_strong()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(6.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(tide_icon(
                                    if ch.kind == "private" {
                                        I::Lock
                                    } else {
                                        I::Hash
                                    },
                                    13.0,
                                    P::ink3(),
                                ))
                                .child(
                                    ui_txt(
                                        ch.name.clone(),
                                        T::SUBHEAD,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    )
                                    .truncate(),
                                ),
                        )
                        .child(if sel {
                            tide_icon(I::Check, 13.5, P::accent())
                        } else {
                            view()
                        }),
                    );
                }
                ch_list
            });

            let pws_id = pilot_workspace_id.clone();
            let body = ui_col(10.0)
                .w_full()
                .child(
                    scroll()
                        .max_h(px(if is_mobile_sheet { 220.0 } else { 172.0 }))
                        .w_full()
                        .bounces(false)
                        .child(ch_list_dyn),
                )
                .child(
                    oarchat_input(
                        "pilot-share-note",
                        pilot.share_note,
                        &store.tr("pilotShareNotePlaceholder"),
                        vp,
                        false,
                    )
                    .w_full()
                    .on_change(move |v: &str| pilot.share_note.set(v.to_string())),
                )
                .child(
                    ui_row(8.0)
                        .pt(px(2.0))
                        .justify_end()
                        .child(oarchat_button(
                            "pilot-share-cancel",
                            store.tr("pilotCancel"),
                            V::Ghost,
                            vp,
                            move || pilot.close_modal(),
                        ))
                        .child(oarchat_button(
                            "pilot-share-submit",
                            store.tr("pilotShareSubmit"),
                            V::Primary,
                            vp,
                            move || pilot_api::share_pilot_card_action(store, pws_id.clone()),
                        )),
                );

            adaptive_picker_shell(
                store,
                is_mobile_sheet,
                "pilot-share-channel-modal",
                store.tr("pilotShareModalTitle"),
                None,
                316.0,
                280.0,
                anchor,
                placement,
                container_rect,
                vp,
                move || pilot.close_modal(),
                body,
            )
        }
    }
}

fn render_pilot_main_stage(store: ClientStore) -> View {
    let pilot = store.pilot;
    view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .child(dynamic(move || {
            if pilot.surface.get() == PilotSurface::NewWorkspace {
                render_new_workspace_canvas(store, false)
            } else {
                ui_row(0.0)
                    .size_full()
                    .child(render_pilot_session(store, false))
                    .child(dynamic(move || {
                        if pilot.right_panel_open.get() {
                            render_changes_panel(store, false)
                        } else {
                            view()
                        }
                    }))
            }
        }))
}

/// Ceramic Floating Island view mounted inside `apps_desktop_island` when `WorkspaceAppId::Pilot`
/// is active — Pilot's Project-first sidebar already rests on `P::canvas()` via `apps_desktop_sidebar`,
/// and `pilot_overlay_layer` is mounted at `desktop_island_shell` root so popovers from both the
/// sidebar and island float seamlessly across the full window without clipping.
pub fn pilot_island_view(store: ClientStore) -> View {
    pilot_api::hydrate_pilot(store, false);

    let root = dynamic(move || {
        if store.viewport_flags_memo.get().is_compact_shell {
            render_pilot_mobile_list(store)
        } else {
            ui_row(0.0)
                .size_full()
                .bg(P::surface())
                .child(render_pilot_main_stage(store))
        }
    });

    view().relative().size_full().child(root)
}

/// Standalone unified Pilot pane (Book fallback, mobile fallback, and headless tests) containing
/// both the Project-first Workspaces sidebar and the Main Island stage.
pub fn pilot_pane_view(store: ClientStore) -> View {
    pilot_api::hydrate_pilot(store, false);

    let root = dynamic(move || {
        let is_compact = store.viewport_flags_memo.get().is_compact_shell;
        if is_compact {
            return render_pilot_mobile_list(store);
        }

        ui_row(0.0)
            .size_full()
            .bg(P::surface())
            .child(render_pilot_sidebar(store))
            .child(render_pilot_main_stage(store))
    });

    view()
        .relative()
        .size_full()
        .child(root)
        .child(render_pilot_modal_overlay(store))
}

/// Renders an embedded `messages.body["pilot_card"]` inside channel streams & thread panels,
/// with strict Guest redaction placeholder (Zero-Peek).
pub(crate) fn render_pilot_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> AnyElement {
    let has_card = computed(move || {
        store.has_any_pilot_cards_memo.get()
            && store.pilot_cards.with(|m| m.contains_key(&stable_key))
    });
    dynamic(move || {
        if !has_card.get() {
            return view();
        }
        let card = store.pilot_cards.with(|m| m.get(&stable_key).cloned());
        match card {
            Some(c) => render_pilot_card_view(store, &c, touch),
            None => view(),
        }
    })
}

pub(crate) fn render_pilot_card_view(store: ClientStore, card: &PilotCardDto, touch: bool) -> View {
    if card.redacted {
        return ui_row(10.0)
            .w_full()
            .max_w(px(440.0))
            .mt(px(6.0))
            .p(px(12.0))
            .rounded(px(R::LG))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(tide_icon(I::Lock, 16.0, P::ink4()))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(ui_txt(
                        store.tr("pilotCardRedactedTitle"),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    ))
                    .child(ui_txt(
                        store.tr("pilotCardRedactedDesc"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
    }

    let target_ws_id = card.pilot_workspace_id.clone();
    ui_col(8.0)
        .w_full()
        .max_w(px(460.0))
        .mt(px(6.0))
        .p(px(13.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tide_icon(I::Terminal, 15.0, P::accent()))
                        .child(
                            ui_txt(
                                card.title.clone(),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .truncate(),
                        ),
                )
                .child(
                    view()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .child(ui_txt(
                            card.badge
                                .clone()
                                .unwrap_or_else(|| card.status.to_uppercase()),
                            10.5,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )),
                ),
        )
        .child(
            ui_txt(
                card.summary.clone(),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink2(),
            )
            .font_family(TideFontFamilies::MONO),
        )
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .child(ui_txt(
                            card.project_name.clone().unwrap_or_default(),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        ))
                        .child(
                            ui_txt(
                                format!(
                                    "+{} -{}",
                                    card.additions.unwrap_or(0),
                                    card.deletions.unwrap_or(0)
                                ),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::diff_add_text(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        ),
                )
                .child(
                    ui_pressable("pilot-card-open-btn", move || {
                        store.open_workspace_app(WorkspaceAppId::Pilot);
                        if let Some(ref pws_id) = target_ws_id {
                            pilot_api::select_pilot_workspace(store, pws_id.clone(), touch);
                        }
                    })
                    .min_h(px(if touch { 34.0 } else { 26.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(ui_txt(
                        store.tr("pilotCardOpenBtn"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                ),
        )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::pilot_state::{PilotGroupBy, PilotModal, PilotSurface};
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[component]
    fn PilotDesktopEnFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        store.open_workspace_app(WorkspaceAppId::Pilot);
        assert_eq!(store.pilot.group_by.get_untracked(), PilotGroupBy::Project);
        assert_eq!(store.pilot.surface.get_untracked(), PilotSurface::Session);
        assert_eq!(store.pilot.modal.get_untracked(), PilotModal::None);
        pilot_pane_view(store)
    }

    #[component]
    fn PilotMobileSessionFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 393.0,
            is_touch: true,
            text_scale: 1.0,
            reduce_motion: false,
            chrome: Default::default(),
        });
        let ws_id = store.active_workspace_id.get_untracked();
        store.pilot.seed_demo_data(ws_id);
        store.pilot.mobile_session_open.set(true);
        pilot_mobile_session_screen(store)
    }

    #[component]
    fn PilotGuestRedactionFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        let ws_id = store.active_workspace_id.get_untracked();
        let card_msg_id = Uuid::new_v4();
        store.pilot_cards.update(|m| {
            m.insert(
                card_msg_id,
                PilotCardDto {
                    redacted: false,
                    pilot_workspace_id: Some("pws-ws-reconnect".to_string()),
                    project_name: Some("OarChat".to_string()),
                    branch: Some("fix/ws-reconnect-race".to_string()),
                    host_name: Some("MacBook Pro".to_string()),
                    card_kind: "summary".to_string(),
                    status: "review".to_string(),
                    title: "Fix ws reconnect".to_string(),
                    badge: Some("REVIEW".to_string()),
                    summary: "codex · +142 -38".to_string(),
                    provider: Some("codex".to_string()),
                    pr_number: Some(491),
                    additions: Some(142),
                    deletions: Some(38),
                    generated_at: None,
                },
            );
        });

        store.scrub_restricted_cards_for_guest_downgrade(ws_id);
        let scrubbed = store
            .pilot_cards
            .with_untracked(|m| m.get(&card_msg_id).cloned())
            .expect("card key remains as redacted placeholder");
        assert!(scrubbed.redacted);
        assert!(scrubbed.branch.is_none());
        assert!(scrubbed.host_name.is_none());
        assert!(scrubbed.title.is_empty());

        render_pilot_card_view(store, &scrubbed, false)
    }

    #[component]
    fn PilotDesktopIslandFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        store.open_workspace_app(WorkspaceAppId::Pilot);
        view()
            .relative()
            .size_full()
            .flex_row()
            .child(pilot_desktop_sidebar(store, true, 0.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .child(pilot_island_view(store)),
            )
            .child(pilot_overlay_layer(store))
    }

    #[component]
    fn PilotMobileNewWorkspaceFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 393.0,
            is_touch: true,
            text_scale: 1.0,
            reduce_motion: false,
            chrome: Default::default(),
        });
        let ws_id = store.active_workspace_id.get_untracked();
        store.pilot.seed_demo_data(ws_id);
        store.pilot.open_new_workspace(true);
        pilot_mobile_session_screen(store)
    }

    fn bounds_of(app: &Headless, tid: &str) -> Bounds<Points> {
        app.screen()
            .layout(tid)
            .unwrap()
            .unwrap_or_else(|| panic!("expected element {tid} to have layout bounds"))
            .bounds
    }

    fn assert_inside_viewport(label: &str, b: Bounds<Points>, vw: f32, vh: f32) {
        assert!(
            b.size.width.0 > 40.0 && b.size.height.0 > 40.0,
            "{label} must have non-trivial size, got {b:?}"
        );
        assert!(
            b.origin.x.0 >= 4.0
                && b.origin.y.0 >= 4.0
                && b.origin.x.0 + b.size.width.0 <= vw - 4.0
                && b.origin.y.0 + b.size.height.0 <= vh - 4.0,
            "{label} must remain strictly within viewport ({vw}x{vh}), got {b:?}"
        );
    }

    #[test]
    fn desktop_mobile_and_guest_redaction_pilot_views_render_cleanly_without_cjk_leak() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut dcfg = EngineConfig::new(windowed_root::<PilotDesktopEnFixture>());
        dcfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app = Headless::start(dcfg).expect("start PilotDesktopEnFixture");

        app.wait_for("OarChat").expect("OarChat project rendered");
        app.wait_for("Approval required")
            .expect("inline Ed25519 permission confirmation rendered");
        let texts: Vec<String> = app
            .screen()
            .texts()
            .into_iter()
            .map(str::to_string)
            .collect();
        assert!(
            texts
                .iter()
                .all(|t| !t.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c))),
            "English mode must have zero CJK leaks: {texts:?}"
        );

        // Approve pending Ed25519 permission (signs & verifies using PilotDeviceIdentity)
        app.press("id:pilot-perm-allow-perm-push-pws-ws-reconnect")
            .unwrap();
        app.wait_for("Approved")
            .expect("signed Ed25519 approval transitions permission state");

        // Switch Files tab -> collapsible dir tree -> select file -> filter Changes
        app.press("id:pilot-rtab-files").unwrap();
        app.wait_for("backend/src")
            .expect("directory tree rendered");
        app.press("id:pilot-file-backend/src/realtime.rs").unwrap();
        app.wait_for("Show all files")
            .expect("Changes filtered to selected file");

        // 1. DisplayPrefs opens as compact anchored popover below-right of sidebar button (NOT centered!)
        let prefs_trig = bounds_of(&app, "id:pilot-sidebar-display-prefs");
        app.press("id:pilot-sidebar-display-prefs").unwrap();
        app.wait_for("Display preferences")
            .expect("DisplayPrefs popover rendered");
        let prefs_card = bounds_of(&app, "id:pilot-display-prefs-modal");
        assert_inside_viewport("DisplayPrefs popover", prefs_card, vw, vh);
        assert!(
            prefs_card.size.width.0 <= 320.0 && prefs_card.origin.x.0 < 360.0,
            "DisplayPrefs must be anchored near left sidebar, got {prefs_card:?}"
        );
        assert!(
            prefs_card.origin.y.0 >= prefs_trig.origin.y.0 + prefs_trig.size.height.0 - 1.0
                && prefs_card.origin.y.0 <= prefs_trig.origin.y.0 + prefs_trig.size.height.0 + 16.0,
            "DisplayPrefs must open directly below trigger ({prefs_trig:?}), got {prefs_card:?}"
        );
        app.press("id:pilot-pref-status").unwrap();
        app.press("id:pilot-display-prefs-modal-close").unwrap();

        // 10. Sidebar `+ Add project` opens the Paseo-aligned centered Add Project modal
        app.press("id:pilot-sidebar-add-project").unwrap();
        app.wait_for("Add Pilot Project")
            .expect("Add Project modal rendered");
        app.wait_for("Existing")
            .expect("Existing tab visible in Add Project modal");
        app.wait_for("Clone")
            .expect("Clone tab visible in Add Project modal");
        app.wait_for("New folder")
            .expect("New folder tab visible in Add Project modal");
        app.wait_for("Browse")
            .expect("OS native Browse button visible on Desktop local host");
        app.wait_for("Open project")
            .expect("Open project primary pill CTA visible");
        let cp_card = bounds_of(&app, "id:pilot-create-project-modal");
        assert_inside_viewport("Add Project centered modal", cp_card, vw, vh);
        let cp_cx = cp_card.origin.x.0 + cp_card.size.width.0 * 0.5;
        assert!(
            (cp_cx - vw * 0.5).abs() < 40.0 && cp_card.size.width.0 >= 460.0,
            "Add Project must render as spacious centered modal on Desktop, got {cp_card:?}"
        );
        app.press("id:pilot-create-project-modal-close").unwrap();

        // 8. Session Header `+` opens AddAgentPicker anchored below `+` (replaces blind auto-pick!)
        let add_ag_trig = bounds_of(&app, "id:pilot-add-agent-tab");
        app.press("id:pilot-add-agent-tab").unwrap();
        app.wait_for("Add Parallel Agent")
            .expect("AddAgentPicker popover rendered");
        let add_ag_card = bounds_of(&app, "id:pilot-add-agent-picker-modal");
        assert_inside_viewport("AddAgentPicker popover", add_ag_card, vw, vh);
        assert!(
            add_ag_card.origin.y.0 >= add_ag_trig.origin.y.0 + add_ag_trig.size.height.0 - 1.0
                && add_ag_card.origin.y.0
                    <= add_ag_trig.origin.y.0 + add_ag_trig.size.height.0 + 16.0,
            "AddAgentPicker must open below + trigger ({add_ag_trig:?}), got {add_ag_card:?}"
        );
        app.press("id:pilot-add-agent-opt-antigravity-gemini-4-neon")
            .unwrap();
        app.wait_for("Gemini Neon")
            .expect("Chosen parallel Gemini Neon agent tab added to Session header");

        // 9. Session Header Share opens ShareChannel anchored below-right of Share icon
        let share_trig = bounds_of(&app, "id:pilot-share-card-btn");
        app.press("id:pilot-share-card-btn").unwrap();
        app.wait_for("Share Pilot Summary to Channel")
            .expect("ShareChannel popover rendered");
        let share_card = bounds_of(&app, "id:pilot-share-channel-modal");
        assert_inside_viewport("ShareChannel popover", share_card, vw, vh);
        assert!(
            share_card.origin.y.0 >= share_trig.origin.y.0 + share_trig.size.height.0 - 1.0
                && share_card.origin.x.0 + share_card.size.width.0
                    <= share_trig.origin.x.0 + share_trig.size.width.0 + 16.0,
            "ShareChannel must open below-right of share trigger ({share_trig:?}), got {share_card:?}"
        );
        app.press("id:pilot-share-channel-modal-close").unwrap();

        // 11. Connect remote host stays centered dialog on Desktop
        app.press("id:pilot-sidebar-add-host").unwrap();
        app.wait_for("Connect Pilot Runner Host")
            .expect("AddHost centered dialog rendered");
        let add_host_card = bounds_of(&app, "id:pilot-add-host-modal");
        assert_inside_viewport("AddHost centered dialog", add_host_card, vw, vh);
        let add_host_cx = add_host_card.origin.x.0 + add_host_card.size.width.0 * 0.5;
        assert!(
            (add_host_cx - vw * 0.5).abs() < 40.0,
            "AddHost must remain centered on Desktop, got center x={add_host_cx} ({add_host_card:?})"
        );
        app.press("id:pilot-add-host-modal-close").unwrap();

        // Open Paseo-aligned centered New Workspace canvas (not a modal popup)
        app.press("id:pilot-sidebar-new-workspace").unwrap();
        app.wait_for("New workspace")
            .expect("centered New Workspace canvas rendered");

        // Verify left sidebar host footer displays primary online host + real latency
        app.wait_for("MacBook Pro +1")
            .expect("Sidebar footer displays online host name");
        app.wait_for("0.4ms")
            .expect("Sidebar footer displays live host latency");

        // Verify top context strip places Project, Host, Isolation, Ref, Launch horizontally on ONE row!
        let proj_trig = bounds_of(&app, "id:pilot-nw-project-pill");
        let host_trig_row = bounds_of(&app, "id:pilot-nw-host-pill");
        let iso_trig_row = bounds_of(&app, "id:pilot-nw-isolation-pill");
        let ref_trig_row = bounds_of(&app, "id:pilot-nw-ref-pill");
        let launch_trig_row = bounds_of(&app, "id:pilot-nw-launch-pill");
        assert!(
            (proj_trig.origin.y.0 - host_trig_row.origin.y.0).abs() < 4.0
                && (proj_trig.origin.y.0 - iso_trig_row.origin.y.0).abs() < 4.0
                && (proj_trig.origin.y.0 - ref_trig_row.origin.y.0).abs() < 4.0
                && (proj_trig.origin.y.0 - launch_trig_row.origin.y.0).abs() < 4.0
                && proj_trig.origin.x.0 < host_trig_row.origin.x.0
                && host_trig_row.origin.x.0 < iso_trig_row.origin.x.0
                && iso_trig_row.origin.x.0 < ref_trig_row.origin.x.0
                && ref_trig_row.origin.x.0 < launch_trig_row.origin.x.0,
            "Top context strip triggers must align horizontally in one Paseo-style row"
        );

        // 2. ProjectPicker stays a pure lightweight list popover; clicking + Add project opens the centered Add Project modal!
        app.press("id:pilot-nw-project-pill").unwrap();
        app.wait_for("Select Project")
            .expect("ProjectPicker popover rendered");
        let proj_card = bounds_of(&app, "id:pilot-project-picker-modal");
        assert_inside_viewport("ProjectPicker popover", proj_card, vw, vh);
        assert!(
            (proj_card.origin.x.0 - proj_trig.origin.x.0).abs() < 24.0
                && proj_card.origin.y.0 >= proj_trig.origin.y.0 + proj_trig.size.height.0 - 1.0
                && proj_card.origin.y.0 <= proj_trig.origin.y.0 + proj_trig.size.height.0 + 16.0,
            "ProjectPicker must anchor directly below trigger ({proj_trig:?}), got {proj_card:?}"
        );
        app.press("id:pilot-pick-project-add").unwrap();
        app.wait_for("Open project")
            .expect("Clicking + Add project opens centered Paseo-aligned Add Project modal");
        assert!(
            app.screen()
                .layout("id:pilot-project-picker-modal")
                .unwrap()
                .is_none(),
            "ProjectPicker popover must close when opening Add Project modal"
        );
        app.press("id:pilot-create-project-modal-close").unwrap();

        // Reopen ProjectPicker, pick No project, then verify Escape dismissal
        app.press("id:pilot-nw-project-pill").unwrap();
        app.wait_for("Select Project")
            .expect("ProjectPicker reopened");
        app.press("id:pilot-pick-project-none").unwrap();
        assert!(
            app.screen()
                .layout("id:pilot-project-picker-modal")
                .unwrap()
                .is_none(),
            "ProjectPicker popover must unmount cleanly after selecting an item"
        );
        app.press("id:pilot-nw-project-pill").unwrap();
        app.wait_for("Select Project")
            .expect("ProjectPicker reopened for Escape check");
        app.press_key("Escape")
            .expect("dismiss ProjectPicker popover via Escape");
        assert!(
            app.screen()
                .layout("id:pilot-project-picker-modal")
                .unwrap()
                .is_none(),
            "Pressing Escape must dismiss anchored popover cleanly"
        );

        // 3. HostPicker anchored directly below Host pill
        let host_trig = bounds_of(&app, "id:pilot-nw-host-pill");
        app.press("id:pilot-nw-host-pill").unwrap();
        app.wait_for("Select Runner Host")
            .expect("HostPicker popover rendered");
        let host_card = bounds_of(&app, "id:pilot-host-picker-modal");
        assert_inside_viewport("HostPicker popover", host_card, vw, vh);
        assert!(
            (host_card.origin.x.0 - host_trig.origin.x.0).abs() < 24.0
                && host_card.origin.y.0 >= host_trig.origin.y.0 + host_trig.size.height.0 - 1.0
                && host_card.origin.y.0 <= host_trig.origin.y.0 + host_trig.size.height.0 + 16.0,
            "HostPicker must anchor directly below trigger ({host_trig:?}), got {host_card:?}"
        );
        app.press("id:pilot-pick-host-phost-mbp-local").unwrap();

        // 4. ModelPicker opens ABOVE bottom toolbar trigger showing ONLY installed provider groups + collapsed footer!
        let model_trig = bounds_of(&app, "id:pilot-nw-provider-cycle");
        app.press("id:pilot-nw-provider-cycle").unwrap();
        app.wait_for("Select Harness & Model")
            .expect("ModelPicker popover rendered");
        app.wait_for("Antigravity")
            .expect("Installed Antigravity group header visible");
        app.wait_for("Gemini Neon")
            .expect("Real Antigravity Gemini Neon model visible");
        app.wait_for("DeepSeek V4.1 Flash · OpenCode Go")
            .expect("Real Pi model visible in installed list");
        app.wait_for("Other installable harnesses (6)")
            .expect("Uninstalled harnesses collapsed behind single footer toggle");
        let model_card = bounds_of(&app, "id:pilot-model-picker-modal");
        assert_inside_viewport("ModelPicker popover", model_card, vw, vh);
        assert!(
            model_card.origin.y.0 + model_card.size.height.0 <= model_trig.origin.y.0 + 2.0,
            "ModelPicker must open ABOVE bottom trigger ({model_trig:?}), got {model_card:?}"
        );
        app.press("id:pilot-pick-model-claude-claude-opus-4-6")
            .unwrap();

        // 4b. ThinkingPicker opens ABOVE bottom toolbar trigger with per-model effort options!
        let think_trig = bounds_of(&app, "id:pilot-nw-thinking-cycle");
        app.press("id:pilot-nw-thinking-cycle").unwrap();
        app.wait_for("Thinking effort")
            .expect("ThinkingPicker popover rendered");
        app.wait_for("Balanced reasoning")
            .expect("ThinkingPicker shows localized effort description");
        let think_card = bounds_of(&app, "id:pilot-thinking-picker-modal");
        assert_inside_viewport("ThinkingPicker popover", think_card, vw, vh);
        assert!(
            think_card.origin.y.0 + think_card.size.height.0 <= think_trig.origin.y.0 + 2.0,
            "ThinkingPicker must open ABOVE bottom trigger ({think_trig:?}), got {think_card:?}"
        );
        app.press("id:pilot-pick-thinking-medium").unwrap();

        // 5. ModePicker opens ABOVE bottom toolbar trigger with human-readable labels & 1-line localized descriptions!
        let mode_trig = bounds_of(&app, "id:pilot-nw-mode-cycle");
        app.press("id:pilot-nw-mode-cycle").unwrap();
        app.wait_for("Select Agent Mode")
            .expect("ModePicker popover rendered");
        app.wait_for("Full access")
            .expect("Human-readable Full access mode label visible");
        app.wait_for("Unattended")
            .expect("Unattended badge shown for full-access mode");
        app.wait_for("Read-only plan first, confirm before edits")
            .expect("ModePicker displays 1-line mode description");
        let mode_card = bounds_of(&app, "id:pilot-mode-picker-modal");
        assert_inside_viewport("ModePicker popover", mode_card, vw, vh);
        assert!(
            mode_card.origin.y.0 + mode_card.size.height.0 <= mode_trig.origin.y.0 + 2.0,
            "ModePicker must open ABOVE bottom trigger ({mode_trig:?}), got {mode_card:?}"
        );
        app.press("id:pilot-pick-mode-plan").unwrap();

        // 6. RefPicker opens BELOW top context strip trigger & picks PR 491
        let ref_trig = bounds_of(&app, "id:pilot-nw-ref-pill");
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.wait_for("Select base branch or pull request")
            .expect("RefPicker popover rendered");
        let ref_card = bounds_of(&app, "id:pilot-ref-picker-modal");
        assert_inside_viewport("RefPicker popover", ref_card, vw, vh);
        assert!(
            ref_card.origin.y.0 >= ref_trig.origin.y.0 + ref_trig.size.height.0 - 1.0,
            "RefPicker must open BELOW top context strip trigger ({ref_trig:?}), got {ref_card:?}"
        );
        app.press("id:pilot-reftab-pr").unwrap();
        app.press("id:pilot-ref-pr-491").unwrap();

        // 7. ImportSession opens as compact anchored popover near capsule button
        let imp_trig = bounds_of(&app, "id:pilot-nw-import-session");
        app.press("id:pilot-nw-import-session").unwrap();
        app.wait_for("Import Existing Session")
            .expect("ImportSession popover rendered");
        let imp_card = bounds_of(&app, "id:pilot-import-session-modal");
        assert_inside_viewport("ImportSession popover", imp_card, vw, vh);
        assert!(
            (imp_card.origin.x.0 - imp_trig.origin.x.0).abs() < 24.0
                && imp_card.size.width.0 <= 360.0,
            "ImportSession must anchor near trigger ({imp_trig:?}), got {imp_card:?}"
        );
        app.press("id:pilot-import-apply").unwrap();

        // Verify circular Slate Blue send CTA geometry (34x34 square circle)
        let send_cta = bounds_of(&app, "id:pilot-nw-launch-btn");
        assert!(
            (send_cta.size.width.0 - 34.0).abs() <= 1.0
                && (send_cta.size.height.0 - 34.0).abs() <= 1.0,
            "Desktop launch CTA must be 34x34 circular button matching mockup, got {send_cta:?}"
        );

        // Launch transitions cleanly back to Session
        app.press("id:pilot-nw-launch-btn").unwrap();
        app.wait_for("Send")
            .expect("Session composer visible after launch");

        // 12. ConfirmArchive stays centered destructive dialog on Desktop
        app.press("id:pilot-archive-btn").unwrap();
        app.wait_for("Archive workspace")
            .expect("Destructive archive confirm dialog rendered on Desktop");
        app.press("id:pilot-confirm-archive-dialog-cancel").unwrap();

        // Guest downgrade redaction renders safe placeholder with zero leaked branch/host
        let mut gcfg = EngineConfig::new(windowed_root::<PilotGuestRedactionFixture>());
        gcfg.viewport = Size::new(Points(640.0), Points(400.0));
        let mut gapp = Headless::start(gcfg).expect("start PilotGuestRedactionFixture");
        gapp.wait_for("Pilot coding summary hidden")
            .expect("Guest redacted pilot card rendered");
    }

    #[test]
    fn desktop_island_two_pane_popover_floats_without_sidebar_clipping() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<PilotDesktopIslandFixture>());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app = Headless::start(cfg).expect("start PilotDesktopIslandFixture");

        app.wait_for("OarChat")
            .expect("Desktop Island Pilot sidebar rendered");
        let trig = bounds_of(&app, "id:pilot-sidebar-display-prefs");
        app.press("id:pilot-sidebar-display-prefs").unwrap();
        app.wait_for("Display preferences")
            .expect("DisplayPrefs popover floats above two-pane Desktop Island shell");
        let card = bounds_of(&app, "id:pilot-display-prefs-modal");
        assert_inside_viewport("Desktop Island DisplayPrefs popover", card, vw, vh);
        assert!(
            card.size.width.0 >= 250.0,
            "Popover must render full unclipped width over 264px sidebar seam, got {card:?}"
        );
        assert!(
            card.origin.y.0 >= trig.origin.y.0 + trig.size.height.0 - 1.0,
            "Popover must open below sidebar trigger ({trig:?}), got {card:?}"
        );
        app.press("id:pilot-pref-status").unwrap();
        app.press("id:pilot-display-prefs-modal-close").unwrap();
    }

    #[test]
    fn mobile_pickers_render_as_bottom_sheets_while_archive_stays_centered() {
        let mw = 393.0;
        let mh = 852.0;

        // A. Mobile Level-4 Session: AddAgentPicker & ShareChannel -> Bottom Sheet; Archive -> Centered Confirm
        let mut mcfg = EngineConfig::new(windowed_root::<PilotMobileSessionFixture>());
        mcfg.viewport = Size::new(Points(mw), Points(mh));
        let mut mapp = Headless::start(mcfg).expect("start PilotMobileSessionFixture");
        mapp.wait_for("Changes")
            .expect("Mobile Changes switcher rendered");

        mapp.press("id:pilot-add-agent-tab").unwrap();
        mapp.wait_for("Add Parallel Agent")
            .expect("Mobile AddAgentPicker bottom sheet rendered");
        let ag_sheet = bounds_of(&mapp, "id:pilot-add-agent-picker-modal");
        assert!(
            ag_sheet.size.width.0 >= mw - 2.0
                && ag_sheet.origin.y.0 + ag_sheet.size.height.0 >= mh - 4.0,
            "Mobile AddAgentPicker must dock full-width to bottom edge, got {ag_sheet:?}"
        );
        mapp.press("id:pilot-add-agent-opt-antigravity-gemini-4-neon")
            .unwrap();
        mapp.wait_for("Gemini Neon")
            .expect("Parallel agent added on mobile");

        mapp.press("id:pilot-share-card-btn").unwrap();
        mapp.wait_for("Share Pilot Summary to Channel")
            .expect("Mobile ShareChannel bottom sheet rendered");
        let sh_sheet = bounds_of(&mapp, "id:pilot-share-channel-modal");
        assert!(
            sh_sheet.size.width.0 >= mw - 2.0
                && sh_sheet.origin.y.0 + sh_sheet.size.height.0 >= mh - 4.0,
            "Mobile ShareChannel must dock full-width to bottom edge, got {sh_sheet:?}"
        );
        mapp.press("id:pilot-share-channel-modal-close").unwrap();

        mapp.press("id:pilot-archive-btn").unwrap();
        mapp.wait_for("Archive workspace")
            .expect("Archive confirm modal must render visibly on Mobile Level-4 PilotSession");
        mapp.press("id:pilot-confirm-archive-dialog-cancel")
            .unwrap();

        mapp.press("id:pilot-m-tab-terminal").unwrap();
        mapp.wait_for("Ctrl+C")
            .expect("Mobile 12-key terminal accessory bar rendered");
        mapp.wait_for("Enter")
            .expect("Mobile 12-key Enter key rendered");

        // B. Mobile Level-4 New Workspace: Project, Isolation, Ref, Model, Thinking, Mode, Launch -> Docked Bottom Sheets!
        let mut nwcfg = EngineConfig::new(windowed_root::<PilotMobileNewWorkspaceFixture>());
        nwcfg.viewport = Size::new(Points(mw), Points(mh));
        let mut nwapp = Headless::start(nwcfg).expect("start PilotMobileNewWorkspaceFixture");
        nwapp
            .wait_for("OarChat")
            .expect("Mobile New Workspace rendered");

        for (trigger_id, sheet_id, expected_text, close_id) in [
            (
                "id:pilot-nw-project-pill",
                "id:pilot-project-picker-modal",
                "Select Project",
                "id:pilot-project-picker-modal-close",
            ),
            (
                "id:pilot-nw-isolation-pill",
                "id:pilot-isolation-picker-modal",
                "Workspace isolation",
                "id:pilot-isolation-picker-modal-close",
            ),
            (
                "id:pilot-nw-ref-pill",
                "id:pilot-ref-picker-modal",
                "Select base branch or pull request",
                "id:pilot-ref-picker-modal-close",
            ),
            (
                "id:pilot-nw-provider-cycle",
                "id:pilot-model-picker-modal",
                "Gemini Neon",
                "id:pilot-model-picker-modal-close",
            ),
            (
                "id:pilot-nw-thinking-cycle",
                "id:pilot-thinking-picker-modal",
                "Thinking effort",
                "id:pilot-thinking-picker-modal-close",
            ),
            (
                "id:pilot-nw-mode-cycle",
                "id:pilot-mode-picker-modal",
                "Read-only plan first, confirm before edits",
                "id:pilot-mode-picker-modal-close",
            ),
            (
                "id:pilot-nw-launch-pill",
                "id:pilot-launch-kind-picker-modal",
                "Launch mode",
                "id:pilot-launch-kind-picker-modal-close",
            ),
        ] {
            nwapp.press(trigger_id).unwrap();
            nwapp
                .wait_for(expected_text)
                .unwrap_or_else(|e| panic!("expected {expected_text} in {sheet_id}: {e:?}"));
            let b = bounds_of(&nwapp, sheet_id);
            assert!(
                b.size.width.0 >= mw - 2.0 && b.origin.y.0 + b.size.height.0 >= mh - 4.0,
                "Mobile {sheet_id} must render as full-width bottom sheet at {mw}x{mh}, got {b:?}"
            );
            nwapp.press(close_id).unwrap();
        }

        // Mobile Add Project modal also docks as a full-width Bottom Sheet with 3 tabs
        nwapp.press("id:pilot-nw-project-pill").unwrap();
        nwapp.wait_for("Select Project").unwrap();
        nwapp.press("id:pilot-pick-project-add").unwrap();
        nwapp
            .wait_for("Open project")
            .expect("Mobile Add Project Bottom Sheet rendered");
        let add_sheet = bounds_of(&nwapp, "id:pilot-create-project-modal");
        assert!(
            add_sheet.size.width.0 >= mw - 2.0
                && add_sheet.origin.y.0 + add_sheet.size.height.0 >= mh - 4.0,
            "Mobile Add Project must dock full-width to bottom edge, got {add_sheet:?}"
        );
        nwapp.press("id:pilot-create-project-modal-close").unwrap();
    }

    #[component]
    fn PilotDesktopZhNewWorkspaceFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_zh"));
        store.open_workspace_app(WorkspaceAppId::Pilot);
        store.pilot.open_new_workspace(false);
        pilot_pane_view(store)
    }

    #[test]
    fn desktop_popover_inline_add_project_search_click_outside_and_zh_locale() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<PilotDesktopEnFixture>());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app = Headless::start(cfg).expect("start PilotDesktopEnFixture");

        app.wait_for("OarChat").expect("Pilot sidebar rendered");

        // 1. Click outside on transparent backdrop dismisses left-anchored DisplayPrefs cleanly
        app.press("id:pilot-sidebar-display-prefs").unwrap();
        app.wait_for("Display preferences")
            .expect("DisplayPrefs popover opened");
        app.press("id:pilot-display-prefs-modal-backdrop").unwrap();
        assert!(
            app.screen()
                .layout("id:pilot-display-prefs-modal")
                .unwrap()
                .is_none(),
            "Clicking outside on transparent backdrop must dismiss DisplayPrefs popover"
        );

        // 2. Paseo-aligned Add Project modal: test Existing path submit, Clone tab, and New folder tab!
        app.press("id:pilot-sidebar-new-workspace").unwrap();
        app.wait_for("New workspace")
            .expect("New Workspace rendered");
        app.press("id:pilot-nw-project-pill").unwrap();
        app.wait_for("Select Project")
            .expect("ProjectPicker opened");
        app.press("id:pilot-pick-project-add").unwrap();
        app.wait_for("Open project")
            .expect("Add Project modal opened");
        app.type_text("id:pilot-add-proj-search", "/repos/acme-api")
            .unwrap();
        app.press("id:pilot-proj-submit").unwrap();
        assert!(
            app.screen()
                .layout("id:pilot-create-project-modal")
                .unwrap()
                .is_none(),
            "Submitting Existing path must close Add Project modal"
        );
        app.wait_for("acme-api")
            .expect("Newly opened project is immediately selected on Project pill");

        // Test Clone tab inside Add Project modal
        app.press("id:pilot-nw-project-pill").unwrap();
        app.press("id:pilot-pick-project-add").unwrap();
        app.press("id:pilot-add-proj-tab-clone").unwrap();
        app.wait_for("Clone & open")
            .expect("Clone tab CTA rendered");
        app.type_text(
            "id:pilot-add-proj-clone-url",
            "https://github.com/getpaseo/demo-repo.git",
        )
        .unwrap();
        app.wait_for("~/dev/demo-repo")
            .expect("Clone destination preview computed");
        app.press("id:pilot-proj-submit").unwrap();
        app.wait_for("demo-repo")
            .expect("Cloned repo auto-selected on Project pill");

        // Test New folder tab inside Add Project modal
        app.press("id:pilot-nw-project-pill").unwrap();
        app.press("id:pilot-pick-project-add").unwrap();
        app.press("id:pilot-add-proj-tab-new").unwrap();
        app.wait_for("Create & open")
            .expect("New folder tab CTA rendered");
        app.type_text("id:pilot-add-proj-folder-name", "sandbox-app")
            .unwrap();
        app.wait_for("~/dev/sandbox-app")
            .expect("New folder path preview computed");
        app.press("id:pilot-proj-submit").unwrap();
        app.wait_for("sandbox-app")
            .expect("New folder project auto-selected on Project pill");

        // Verify IsolationPicker switches cleanly to Existing worktree, auto-opens ExistingWorktreePicker
        // with smart 0-worktree fallback + native external folder escape hatch, and hides `from main`!
        app.press("id:pilot-nw-isolation-pill").unwrap();
        app.wait_for("Workspace isolation")
            .expect("IsolationPicker opened");
        app.press("id:pilot-iso-existing").unwrap();
        app.wait_for("No extra Git worktrees in this project")
            .expect("0-worktree project shows smart guidance inside ExistingWorktreePicker");
        app.wait_for("Choose another local folder...")
            .expect("Desktop ExistingWorktreePicker keeps OS native external folder fallback");
        assert!(
            app.screen()
                .layout("id:pilot-nw-ref-pill")
                .unwrap()
                .is_none(),
            "Base ref trigger (`from main`) must hide when isolation is Existing worktree"
        );
        app.press("id:pilot-wt-fallback-worktree").unwrap();
        app.wait_for("from")
            .expect("1-click fallback switches back to New worktree and restores `from` trigger");

        // Verify `+` ComposerPlusMenu toggles Custom Title row cleanly!
        app.press("id:pilot-nw-plus-btn").unwrap();
        app.wait_for("Custom title")
            .expect("ComposerPlusMenu opened");
        app.press("id:pilot-nw-toggle-title").unwrap();
        app.wait_for("Hide")
            .expect("Custom title row expanded inside composer");
        app.press("id:pilot-nw-hide-title").unwrap();

        // 3. ModelPicker live search shrinks list while bottom edge stays anchored ABOVE trigger,
        // AND dynamic capability synchronization auto-hides Thinking for Orchestrator & Mode for Pi!
        let model_trig = bounds_of(&app, "id:pilot-nw-provider-cycle");
        app.press("id:pilot-nw-provider-cycle").unwrap();
        app.wait_for("Select Harness & Model")
            .expect("ModelPicker opened");
        app.press("id:pilot-model-toggle-uninstalled").unwrap();
        app.wait_for("Copy install")
            .expect("Expanding uninstalled footer reveals copyable install actions");
        app.press("id:pilot-model-toggle-uninstalled").unwrap();

        app.type_text("id:pilot-model-search-input", "orchestrator")
            .unwrap();
        app.wait_for("Orchestrator (Neon)")
            .expect("Orchestrator (Neon) remains visible after live search");
        let shrunk_card = bounds_of(&app, "id:pilot-model-picker-modal");
        assert_inside_viewport("Filtered ModelPicker popover", shrunk_card, vw, vh);
        assert!(
            shrunk_card.origin.y.0 + shrunk_card.size.height.0 <= model_trig.origin.y.0 + 2.0
                && shrunk_card.origin.y.0 + shrunk_card.size.height.0
                    >= model_trig.origin.y.0 - 18.0,
            "Filtered ModelPicker bottom edge must stay glued above trigger ({model_trig:?}), got {shrunk_card:?}"
        );
        app.press("id:pilot-pick-model-antigravity-gemini-pro-orchestrator-neon")
            .unwrap();
        assert!(
            app.screen()
                .layout("id:pilot-nw-thinking-cycle")
                .unwrap()
                .is_none(),
            "Thinking trigger must auto-hide when selecting Orchestrator (Neon) with 0 thinking options"
        );
        assert!(
            app.screen()
                .layout("id:pilot-nw-mode-cycle")
                .unwrap()
                .is_some(),
            "Antigravity permission mode trigger must remain visible for Orchestrator (Neon)"
        );

        // Selecting Pi model restores Thinking (`High`) AND auto-hides Mode (Pi has 0 modes in Paseo!)
        app.press("id:pilot-nw-provider-cycle").unwrap();
        app.press("id:pilot-pick-model-pi-magpie/opencode-go/deepseek/deepseek-v4.1-flash")
            .unwrap();
        app.wait_for("High")
            .expect("Pi model restores Thinking effort trigger");
        assert!(
            app.screen()
                .layout("id:pilot-nw-mode-cycle")
                .unwrap()
                .is_none(),
            "Permission mode trigger must auto-hide for Pi (0 permission modes, matching Paseo)"
        );

        // 4. Chinese (zh-CN) localization check across Paseo-aligned Sidebar, Top Strip, Add Project & ModePicker
        let mut zh_cfg = EngineConfig::new(windowed_root::<PilotDesktopZhNewWorkspaceFixture>());
        zh_cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut zh_app = Headless::start(zh_cfg).expect("start PilotDesktopZhNewWorkspaceFixture");
        zh_app
            .wait_for("新建工作区")
            .expect("Chinese Paseo-aligned New Workspace heading rendered");
        zh_app
            .wait_for("按项目")
            .expect("Chinese sidebar grouping indicator rendered");
        zh_app
            .wait_for("新建 worktree")
            .expect("Chinese top context bar Isolation label rendered");
        zh_app
            .wait_for("聊天")
            .expect("Chinese top context bar Launch kind label rendered");
        zh_app
            .wait_for("导入会话")
            .expect("Chinese Import session capsule rendered");
        zh_app.press("id:pilot-nw-project-pill").unwrap();
        zh_app
            .wait_for("不关联项目")
            .expect("Chinese ProjectPicker rendered");
        zh_app.press("id:pilot-pick-project-add").unwrap();
        zh_app
            .wait_for("已有目录")
            .expect("Chinese Existing tab rendered in Add Project modal");
        zh_app
            .wait_for("克隆仓库")
            .expect("Chinese Clone tab rendered");
        zh_app
            .wait_for("新建目录")
            .expect("Chinese New folder tab rendered");
        zh_app
            .wait_for("浏览")
            .expect("Chinese OS native Browse button rendered");
        zh_app
            .wait_for("打开项目")
            .expect("Chinese Open project CTA rendered");
        zh_app.press_key("Escape").unwrap();

        zh_app.press("id:pilot-nw-mode-cycle").unwrap();
        zh_app
            .wait_for("免审批")
            .expect("Chinese Unattended badge rendered in ModePicker");
        zh_app
            .wait_for("先只读分析方案，确认后再改动代码")
            .expect("Chinese 1-line mode description rendered inside ModePicker popover");
        let zh_mode_card = bounds_of(&zh_app, "id:pilot-mode-picker-modal");
        assert_inside_viewport("Chinese ModePicker popover", zh_mode_card, vw, vh);
        zh_app.press_key("Escape").unwrap();
    }

    #[test]
    fn add_project_modal_has_pixel_locked_size_across_tabs_search_and_clicks() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<PilotDesktopEnFixture>());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app = Headless::start(cfg).expect("start PilotDesktopEnFixture");

        app.wait_for("OarChat").expect("Pilot sidebar rendered");
        app.press("id:pilot-sidebar-add-project").unwrap();
        app.wait_for("Open project")
            .expect("Add Project modal rendered");
        let b_existing = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_existing.size.width.0 - 528.0).abs() <= 1.0,
            "Add Project modal width must be locked at 528pt, got {b_existing:?}"
        );

        // Filtering Existing list down to 0 folders must NOT shrink or resize the modal!
        app.type_text("id:pilot-add-proj-search", "zzz-nonexistent")
            .unwrap();
        app.wait_for("No matching folders — enter a path or click Browse")
            .expect("Empty state rendered inside fixed-height folder list");
        let b_filtered = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_filtered.size.width.0 - b_existing.size.width.0).abs() <= 0.5
                && (b_filtered.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "Filtering folders must keep exact modal geometry ({b_existing:?} vs {b_filtered:?})"
        );

        // Switching to Clone tab (empty AND with URL preview) must keep IDENTICAL modal size!
        app.press("id:pilot-add-proj-tab-clone").unwrap();
        app.wait_for("Clone & open").expect("Clone tab rendered");
        let b_clone = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_clone.size.width.0 - b_existing.size.width.0).abs() <= 0.5
                && (b_clone.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "Clone tab must have identical modal geometry ({b_existing:?} vs {b_clone:?})"
        );
        app.type_text(
            "id:pilot-add-proj-clone-url",
            "https://github.com/getpaseo/sample.git",
        )
        .unwrap();
        app.wait_for("~/dev/sample")
            .expect("Clone target preview rendered");
        let b_clone_preview = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_clone_preview.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "Showing Clone preview must not change modal height ({b_existing:?} vs {b_clone_preview:?})"
        );

        // Switching to New folder tab (empty AND with folder preview) must keep IDENTICAL modal size!
        app.press("id:pilot-add-proj-tab-new").unwrap();
        app.wait_for("Create & open")
            .expect("New folder tab rendered");
        let b_new = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_new.size.width.0 - b_existing.size.width.0).abs() <= 0.5
                && (b_new.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "New folder tab must have identical modal geometry ({b_existing:?} vs {b_new:?})"
        );
        app.type_text("id:pilot-add-proj-folder-name", "fresh-app")
            .unwrap();
        app.wait_for("~/dev/fresh-app")
            .expect("New folder target preview rendered");
        let b_new_preview = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_new_preview.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "Showing New folder preview must not change modal height ({b_existing:?} vs {b_new_preview:?})"
        );

        // Switching host pill must keep modal mounted & identical size
        app.press("id:pilot-add-proj-host-cycle").unwrap();
        let b_after_host = bounds_of(&app, "id:pilot-create-project-modal");
        assert!(
            (b_after_host.size.width.0 - b_existing.size.width.0).abs() <= 0.5
                && (b_after_host.size.height.0 - b_existing.size.height.0).abs() <= 0.5,
            "Cycling host pill must preserve exact modal geometry ({b_existing:?} vs {b_after_host:?})"
        );
        app.press_key("Escape").unwrap();
    }

    #[component]
    fn PilotSidebarEmptyWorkspacesWithProjectsFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        store.open_workspace_app(WorkspaceAppId::Pilot);
        store.pilot.overview.update(|opt| {
            if let Some(ov) = opt.as_mut() {
                ov.workspaces.clear();
            }
        });
        store.pilot.active_workspace_id.set(None);
        store.pilot.open_new_workspace(false);
        pilot_pane_view(store)
    }

    #[test]
    fn left_sidebar_shows_projects_when_workspaces_empty_and_matches_mockup_geometry() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<
            PilotSidebarEmptyWorkspacesWithProjectsFixture,
        >());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app =
            Headless::start(cfg).expect("start PilotSidebarEmptyWorkspacesWithProjectsFixture");

        // All projects remain visible in Project-first left sidebar even with 0 active workspaces
        app.wait_for("OarChat")
            .expect("OarChat project header stays visible with 0 workspaces");
        app.wait_for("OpenNavo")
            .expect("OpenNavo project header stays visible with 0 workspaces");
        app.wait_for("Linuxspeed")
            .expect("Linuxspeed project header stays visible with 0 workspaces");
        app.wait_for("By project")
            .expect("Compact By project grouping indicator visible in sidebar header");
        app.wait_for("MacBook Pro +1")
            .expect("Clean primary host name rendered in sidebar footer");
        app.wait_for("0.4ms")
            .expect("Real host latency rendered in sidebar footer");

        // Clicking footer host chip opens HostPicker anchored ABOVE the sidebar footer!
        let footer_chip = bounds_of(&app, "id:pilot-footer-host-chip");
        app.press("id:pilot-footer-host-chip").unwrap();
        app.wait_for("Select Runner Host")
            .expect("Sidebar footer host chip opens HostPicker popover");
        let host_pop = bounds_of(&app, "id:pilot-host-picker-modal");
        assert_inside_viewport("Footer HostPicker popover", host_pop, vw, vh);
        assert!(
            host_pop.origin.y.0 + host_pop.size.height.0 <= footer_chip.origin.y.0 + 2.0,
            "Footer HostPicker must open ABOVE footer host chip ({footer_chip:?}), got {host_pop:?}"
        );
        app.press_key("Escape").unwrap();

        // Main island canvas is vertically centered cleanly inside the 860pt viewport
        let nw_heading = bounds_of(&app, "id:pilot-nw-project-pill");
        assert!(
            nw_heading.origin.y.0 > 180.0 && nw_heading.origin.y.0 < 420.0,
            "New Workspace canvas should be vertically centered in 860pt viewport, got {nw_heading:?}"
        );

        // Prompt input stays stably mounted and never loses typed text across popover open/close!
        app.type_text("id:pilot-nw-prompt-input", "Refactor pilot relay")
            .unwrap();
        app.press("id:pilot-nw-provider-cycle").unwrap();
        app.press_key("Escape").unwrap();
        app.press("id:pilot-nw-thinking-cycle").unwrap();
        app.press("id:pilot-pick-thinking-medium").unwrap();
        app.wait_for("Refactor pilot relay")
            .expect("Prompt input must remain intact across picker switches without remounting");
    }

    #[test]
    fn existing_worktree_picker_works_across_desktop_mobile_zero_wt_and_non_git_scenarios() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<
            PilotSidebarEmptyWorkspacesWithProjectsFixture,
        >());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app =
            Headless::start(cfg).expect("start PilotSidebarEmptyWorkspacesWithProjectsFixture");
        app.wait_for("OarChat")
            .expect("New Workspace desktop fixture rendered");

        // 1. Desktop OarChat (multi-worktree): IsolationPicker -> Existing worktree auto-opens picker
        app.press("id:pilot-nw-isolation-pill").unwrap();
        app.wait_for("3 available")
            .expect("IsolationPicker shows discovered worktree availability count");
        app.press("id:pilot-iso-existing").unwrap();
        app.wait_for("Select Existing Worktree")
            .expect("ExistingWorktreePicker auto-opens after selecting Existing worktree");
        app.wait_for("Discovered Git worktrees")
            .expect("Linked Git worktrees section rendered");
        app.wait_for("feat/paseo-html-proposal")
            .expect("Paseo-managed worktree branch rendered");
        let wt_pop = bounds_of(&app, "id:pilot-existing-wt-picker-modal");
        assert_inside_viewport("Desktop ExistingWorktreePicker popover", wt_pop, vw, vh);
        let ext_btn = bounds_of(&app, "id:pilot-wt-browse-external");
        assert!(
            ext_btn.origin.y.0 + ext_btn.size.height.0
                <= wt_pop.origin.y.0 + wt_pop.size.height.0 + 1.0,
            "Desktop ExistingWorktreePicker footer (`Choose another local folder...`) must NOT be clipped by card max_h ({wt_pop:?} vs {ext_btn:?})"
        );

        // Live search filters down cleanly without losing input focus
        app.type_text("id:pilot-existing-wt-search", "hotfix")
            .unwrap();
        app.wait_for("hotfix/ios-keyboard-scroll")
            .expect("Filtered external worktree remains visible");
        app.press("id:pilot-pick-wt-0").unwrap();

        // Top 4th slot shows real branch name, Composer ribbon shows path + safe archive chip (NO form input!)
        app.wait_for("hotfix/ios-keyboard-scroll")
            .expect("Top worktree trigger reflects selected worktree branch");
        app.wait_for("~/dev/OarChat-hotfix")
            .expect("Read-only Composer ribbon displays selected worktree path");
        app.wait_for("Safe archive · keeps folder")
            .expect("Read-only Composer ribbon displays non-owning safe archive badge");

        // Launching workspace creates a real session using the worktree branch (NOT path in branch!)
        app.type_text("id:pilot-nw-prompt-input", "Fix iOS scroll jump")
            .unwrap();
        app.press("id:pilot-nw-launch-btn").unwrap();
        app.wait_for("Fix iOS scroll jump")
            .expect("Session view opened with initial prompt");
        app.wait_for("hotfix/ios-keyboard-scroll")
            .expect("Created workspace displays real Git branch rather than filesystem path");

        // Archiving a workspace attached to an existing worktree MUST show the non-destructive
        // reassurance message (`will NOT be deleted`) instead of scary worktree teardown copy!
        app.press("id:pilot-archive-btn").unwrap();
        app.wait_for(
            "Fix iOS scroll jump — This archives the workspace and stops its agents and terminal. Your existing directory and files on disk will NOT be deleted.",
        )
        .expect("ConfirmArchive for existing worktree must explicitly guarantee folder preservation");
        app.press_key("Escape").unwrap();

        // 2. Open New Workspace again and test OpenNavo (0 extra worktrees = `bj` scenario)
        app.press("id:pilot-sidebar-new-workspace").unwrap();
        app.press("id:pilot-nw-project-pill").unwrap();
        app.press("id:pilot-pick-project-pproj-opennavo").unwrap();
        app.press("id:pilot-nw-isolation-pill").unwrap();
        app.wait_for("0 available")
            .expect("0-worktree project reports 0 available in IsolationPicker");
        app.press("id:pilot-iso-existing").unwrap();
        app.wait_for("No extra Git worktrees in this project")
            .expect("0-worktree smart empty state rendered");
        app.press("id:pilot-wt-fallback-local").unwrap();
        app.wait_for("Project directory")
            .expect("1-click fallback switches to Project directory");
        assert!(
            app.screen()
                .layout("id:pilot-nw-local-chip")
                .unwrap()
                .is_some(),
            "Local project directory read-only chip visible on Desktop"
        );

        // 3. Switch to Linuxspeed (non-Git): auto-switches to Project directory & disables worktree opts
        app.press("id:pilot-nw-project-pill").unwrap();
        app.press("id:pilot-pick-project-pproj-linuxspeed").unwrap();
        app.wait_for("Non-Git folder · /repos/linuxspeed")
            .expect("Non-Git project renders Non-Git folder inline chip");
        app.press("id:pilot-nw-isolation-pill").unwrap();
        app.wait_for("Requires a Git repository for worktree isolation")
            .expect("Worktree isolation options show disabled explanation on non-Git folder");
        app.press_key("Escape").unwrap();

        // 4. Mobile (393x852) Existing Worktree Bottom Sheet!
        let mw = 393.0;
        let mh = 852.0;
        let mut mcfg = EngineConfig::new(windowed_root::<PilotMobileNewWorkspaceFixture>());
        mcfg.viewport = Size::new(Points(mw), Points(mh));
        let mut mapp = Headless::start(mcfg).expect("start PilotMobileNewWorkspaceFixture");
        mapp.wait_for("OarChat")
            .expect("Mobile New Workspace fixture rendered");
        mapp.press("id:pilot-nw-isolation-pill").unwrap();
        mapp.press("id:pilot-iso-existing").unwrap();
        mapp.wait_for("Select Existing Worktree")
            .expect("Mobile ExistingWorktreePicker docked Bottom Sheet opened");
        mapp.wait_for("fix/ws-reconnect-backoff")
            .expect("Mobile Bottom Sheet lists discovered Git worktrees");
        let msheet = bounds_of(&mapp, "id:pilot-existing-wt-picker-modal");
        assert!(
            msheet.origin.y.0 > 80.0 && msheet.origin.y.0 + msheet.size.height.0 <= mh + 1.0,
            "Mobile ExistingWorktreePicker must dock cleanly at bottom of 393x852 viewport, got {msheet:?}"
        );
        mapp.press("id:pilot-pick-wt-1").unwrap();
        mapp.wait_for("fix/ws-reconnect-backoff")
            .expect("Mobile context pill displays chosen worktree branch");
        mapp.wait_for("~/.oarchat/worktrees/pws-ws-reconnect")
            .expect("Mobile Composer ribbon displays chosen worktree path");

        // 5. Chinese (zh-CN) localization check for Existing Worktree flow
        let mut zh_cfg = EngineConfig::new(windowed_root::<PilotDesktopZhNewWorkspaceFixture>());
        zh_cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut zh_app = Headless::start(zh_cfg).expect("start PilotDesktopZhNewWorkspaceFixture");
        zh_app
            .wait_for("新建工作区")
            .expect("Chinese New Workspace fixture rendered");
        zh_app.press("id:pilot-nw-isolation-pill").unwrap();
        zh_app
            .wait_for("已有 worktree")
            .expect("Chinese IsolationPicker displays 已有 worktree");
        zh_app.press("id:pilot-iso-existing").unwrap();
        zh_app
            .wait_for("选择已有 Worktree")
            .expect("Chinese ExistingWorktreePicker title rendered");
        zh_app
            .wait_for("已发现的 Git Worktree")
            .expect("Chinese discovered worktrees section rendered");
        zh_app.press("id:pilot-pick-wt-0").unwrap();
        zh_app
            .wait_for("归档不删目录")
            .expect("Chinese safe archive badge rendered on Composer ribbon");
    }

    #[test]
    fn ref_picker_redesign_works_across_desktop_mobile_pr_empty_and_occupied_branch() {
        let vw = 1360.0;
        let vh = 860.0;
        let mut cfg = EngineConfig::new(windowed_root::<
            PilotSidebarEmptyWorkspacesWithProjectsFixture,
        >());
        cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut app =
            Headless::start(cfg).expect("start PilotSidebarEmptyWorkspacesWithProjectsFixture");
        app.wait_for("OarChat")
            .expect("Desktop New Workspace fixture rendered");

        // 1. Open RefPicker -> 3-segment Paseo control (`New branch` | `Checkout branch` | `Checkout PR`)
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.wait_for("New branch")
            .expect("3-segment New branch tab rendered");
        app.wait_for("Checkout branch")
            .expect("3-segment Checkout branch tab rendered");
        app.wait_for("Checkout PR")
            .expect("3-segment Checkout PR tab rendered");
        app.wait_for("Recommended base (remote-first)")
            .expect("Grouped Recommended base section rendered");
        app.wait_for("origin/main")
            .expect("Remote default branch listed first");
        let ref_pop = bounds_of(&app, "id:pilot-ref-picker-modal");
        assert_inside_viewport("RefPicker popover", ref_pop, vw, vh);

        // Footer custom new branch name toggle is visible (not clipped!) and renders Composer ribbon
        let nb_toggle = bounds_of(&app, "id:pilot-ref-toggle-new-branch");
        assert!(
            nb_toggle.origin.y.0 + nb_toggle.size.height.0
                <= ref_pop.origin.y.0 + ref_pop.size.height.0 + 1.0,
            "RefPicker custom new branch footer must NOT be clipped ({ref_pop:?} vs {nb_toggle:?})"
        );
        app.press("id:pilot-ref-toggle-new-branch").unwrap();
        app.type_text("id:pilot-ref-new-branch-input", "feat/custom-ref-name")
            .unwrap();

        // Typing a custom commit SHA reveals sleek dynamic `Use custom ref` row
        app.type_text("id:pilot-custom-ref-input", "1af96a0")
            .unwrap();
        app.wait_for("Use custom ref \"1af96a0\"")
            .expect("Dynamic custom ref row appears for typed SHA");
        app.press("id:pilot-ref-custom-apply").unwrap();
        app.wait_for("1af96a0")
            .expect("Top ref trigger reflects custom SHA");
        app.wait_for("feat/custom-ref-name")
            .expect("Composer ribbon reflects custom new branch name");
        app.press("id:pilot-nw-clear-new-branch").unwrap();

        // Peeking `Checkout PR` and pressing Escape MUST NOT mutate committed `from 1af96a0`!
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.press("id:pilot-reftab-pr").unwrap();
        app.press_key("Escape").unwrap();
        app.wait_for("from")
            .expect("Cancelling after peeking Checkout PR preserves branch_off prefix");
        app.wait_for("1af96a0")
            .expect("Cancelling after peeking Checkout PR preserves committed base ref");

        // 2. Checkout PR tab shows real open PRs (#493 Open, #488 Draft), supports Enter on search, and #number direct fetch
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.press("id:pilot-reftab-pr").unwrap();
        app.wait_for("Open Pull Requests")
            .expect("Open Pull Requests section rendered");
        app.wait_for("#493").expect("PR #493 listed");
        app.wait_for("Draft")
            .expect("Draft badge rendered for PR #488");
        app.type_text("id:pilot-custom-ref-input", "island")
            .unwrap();
        app.press_key("Enter").unwrap();
        app.wait_for("#488")
            .expect("Pressing Enter with unambiguous PR search selects PR #488 instead of setting bogus branch");
        // Reopening RefPicker automatically restores `Checkout PR` tab because PR #488 is active!
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.wait_for("Open Pull Requests")
            .expect("Reopening RefPicker while PR is selected auto-focuses Checkout PR tab");
        app.type_text("id:pilot-custom-ref-input", "#77").unwrap();
        app.wait_for("Fetch PR #77")
            .expect("Direct #PR fetch row rendered for typed PR number");
        app.press("id:pilot-ref-custom-apply").unwrap();
        app.wait_for("#77")
            .expect("Top ref trigger updates to PR #77");

        // 3. Checkout branch mode flags branches already checked out in a worktree + 1-click redirect!
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.press("id:pilot-refmode-co").unwrap();
        app.wait_for("Checked out in worktree")
            .expect("Occupied branch displays Checked out in worktree warning badge");
        app.press("id:pilot-ref-use-existing-feat/paseo-html-proposal")
            .unwrap();
        app.wait_for("Existing worktree")
            .expect("Clicking Use existing switches isolation smoothly to Existing worktree");
        app.wait_for("feat/paseo-html-proposal")
            .expect("Existing worktree trigger displays occupied branch");

        // 4. Switch to OpenNavo (0 open PRs) -> RefPicker PR tab renders crisp empty state (NO blank void!)
        app.press("id:pilot-nw-project-pill").unwrap();
        app.press("id:pilot-pick-project-pproj-opennavo").unwrap();
        app.press("id:pilot-nw-isolation-pill").unwrap();
        app.press("id:pilot-iso-worktree").unwrap();
        app.press("id:pilot-nw-ref-pill").unwrap();
        app.press("id:pilot-reftab-pr").unwrap();
        app.wait_for("No open Pull Requests found")
            .expect("0-PR project renders clean actionable empty card instead of blank void");
        app.press("id:pilot-ref-switch-branchoff").unwrap();
        app.wait_for("Recommended base (remote-first)")
            .expect("1-click empty state button returns cleanly to New branch");
        app.press_key("Escape").unwrap();

        // 5. Mobile (393x852) RefPicker docked Bottom Sheet
        let mw = 393.0;
        let mh = 852.0;
        let mut mcfg = EngineConfig::new(windowed_root::<PilotMobileNewWorkspaceFixture>());
        mcfg.viewport = Size::new(Points(mw), Points(mh));
        let mut mapp = Headless::start(mcfg).expect("start PilotMobileNewWorkspaceFixture");
        mapp.wait_for("OarChat").expect("Mobile fixture rendered");
        mapp.press("id:pilot-nw-ref-pill").unwrap();
        mapp.wait_for("New branch")
            .expect("Mobile RefPicker Bottom Sheet renders 3-segment control");
        mapp.press("id:pilot-reftab-pr").unwrap();
        mapp.wait_for("#493")
            .expect("Mobile RefPicker Bottom Sheet renders open PR #493");
        let msheet = bounds_of(&mapp, "id:pilot-ref-picker-modal");
        assert!(
            msheet.origin.y.0 > 80.0 && msheet.origin.y.0 + msheet.size.height.0 <= mh + 1.0,
            "Mobile RefPicker must dock cleanly at bottom of 393x852 viewport, got {msheet:?}"
        );
        mapp.press("id:pilot-ref-pr-493").unwrap();
        mapp.wait_for("PR #493")
            .expect("Mobile context pill reflects picked PR #493");

        // 6. Chinese (zh-CN) RefPicker localization check
        let mut zh_cfg = EngineConfig::new(windowed_root::<PilotDesktopZhNewWorkspaceFixture>());
        zh_cfg.viewport = Size::new(Points(vw), Points(vh));
        let mut zh_app = Headless::start(zh_cfg).expect("start PilotDesktopZhNewWorkspaceFixture");
        zh_app
            .wait_for("新建工作区")
            .expect("Chinese New Workspace rendered");
        zh_app.press("id:pilot-nw-ref-pill").unwrap();
        zh_app
            .wait_for("拉新分支")
            .expect("Chinese 拉新分支 rendered");
        zh_app
            .wait_for("检出分支")
            .expect("Chinese 检出分支 rendered");
        zh_app
            .wait_for("检出 PR")
            .expect("Chinese 检出 PR rendered");
        zh_app
            .wait_for("推荐基准（远端优先）")
            .expect("Chinese Recommended base section rendered");
        zh_app.press("id:pilot-refmode-co").unwrap();
        zh_app
            .wait_for("已在 worktree 检出")
            .expect("Chinese occupied branch badge rendered");
        zh_app.press_key("Escape").unwrap();
    }
}
