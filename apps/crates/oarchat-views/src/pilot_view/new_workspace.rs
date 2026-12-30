//! Paseo-aligned Centered New Workspace Canvas (Quiet Precision v5.0).
//!
//! Zero-flicker scoped reactivity + 1:1 layout rhythm with the approved design proposal:
//! - Outer shell and `pilot-nw-prompt-input` are NEVER subscribed to `pilot.overview`, `pilot.modal`,
//!   or model/thinking/mode signals, so 20s background polling and opening/closing popovers never
//!   remount inputs or drop keyboard focus / IME composition.
//! - Desktop: vertically centered inside Main Floating Island (`max_w(720px)`):
//!   - Clean heading (`New workspace` / `新建工作区`, zero noisy subtitle)
//!   - Single-line borderless top context strip:
//!     `[Project] ▾  [Host + live dot] ▾  [New worktree] ▾  [from main] ▾` left,
//!     `[Chat / Terminal] ▾` right (`from main` hides when not creating a worktree)
//!   - Single-layer ceramic Composer card (`rounded(18px)`):
//!     scoped Title / Existing-folder rows, stable borderless multiline prompt (`Enter` inserts
//!     newline, `⌘↵` / `Ctrl+Enter` launches), removable `@file` chips, and a quiet borderless
//!     bottom toolbar (`+`, `[Provider Mark] Gemini Neon ▾`, `[Brain] Extra ▾`,
//!     `[Semantic Shield] Full access ▾`, `⌘↵`, and circular `34×34` Slate Blue `↵` CTA).
//!   - Below Composer: single subtle capsule button `Import session` + quiet E2EE status.
//! - Mobile (`393×852`): horizontal scrollable context pills, full-width Ceramic Composer with
//!   horizontal scrollable Model / Thinking / Mode controls + circular `36×36` `↵` CTA, and
//!   bottom `Import session` capsule + `Chat ▾` selector.

use crate::pilot_api;
use crate::pilot_state::{PilotModal, PilotPopoverPlacement, PilotSurface};
use crate::pilot_view::sidebar::project_badge_colors;
use crate::pilot_view::{
    mode_shield_icon, pilot_anchor_pressable, provider_icon_for, resolve_active_harness_ui,
};
use crate::row_hover_wash;
use crate::state::ClientStore;
use nsh_core::element::{SubmitBehavior, input};
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, oarchat_tooltip, tide_icon, ui_col,
    ui_heading, ui_pressable, ui_row, ui_txt,
};

fn quiet_trigger_style(v: View, is_open: bool, compact_mobile: bool) -> View {
    v.h(px(if compact_mobile { 32.0 } else { 30.0 }))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(if is_open {
            P::subtle()
        } else {
            P::transparent()
        })
        .border_1()
        .border_color(if is_open {
            P::accent_border()
        } else {
            P::transparent()
        })
        .hover(move |s| {
            s.bg(if is_open {
                P::subtle()
            } else {
                row_hover_wash()
            })
        })
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.5))
}

fn trigger_new_workspace_launch(store: ClientStore) {
    let pilot = store.pilot;
    let is_terminal = pilot.nw_launch_mode.get_untracked() == "terminal";
    if !is_terminal {
        let has_installed = pilot.overview.with_untracked(|ov| {
            let hid = pilot.nw_host_id.get_untracked();
            let prov = pilot.nw_provider.get_untracked();
            let mdl = pilot.nw_model.get_untracked();
            let thk = pilot.nw_thinking_option_id.get_untracked();
            let mode = pilot.nw_agent_mode.get_untracked();
            // When overview has loaded hosts with capability reports, guide user to ModelPicker if 0 CLIs are installed.
            let has_any_hosts = ov.as_ref().is_some_and(|o| !o.hosts.is_empty());
            if !has_any_hosts {
                return true;
            }
            resolve_active_harness_ui(
                ov.as_ref(),
                hid.as_deref(),
                &prov,
                &mdl,
                thk.as_deref(),
                &mode,
            )
            .has_installed
        });
        if !has_installed {
            pilot.open_popover(
                PilotModal::ModelPicker,
                None,
                PilotPopoverPlacement::AboveStart,
            );
            return;
        }
    }
    pilot_api::create_pilot_workspace_action(store);
}

pub(crate) fn render_new_workspace_canvas(store: ClientStore, compact_mobile: bool) -> View {
    let pilot = store.pilot;
    let prompt_focused = signal(false);

    // Scoped `Cmd+Enter` / `Ctrl+Enter` launcher while prompt input is focused (matches `⌘↵` hint 1:1)
    let launch_hotkey = when(
        move || {
            !compact_mobile
                && prompt_focused.get()
                && pilot.modal.get() == PilotModal::None
                && pilot.surface.get() == PilotSurface::NewWorkspace
        },
        move || {
            let key_opts = KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            };
            on_key_with("mod+enter", key_opts, move |_| {
                trigger_new_workspace_launch(store);
            });
            view()
        },
    );

    // ---- Scoped Slot 1: Optional Title Row (never remounted by overview/modal updates!) ----
    let show_title_memo = computed(move || pilot.nw_show_title.get());
    let title_row_slot = dynamic(move || {
        if !show_title_memo.get() {
            return view();
        }
        let _loc = store.locale.get();
        ui_row(8.0)
            .w_full()
            .px(px(16.0))
            .py(px(8.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .child(ui_txt(
                store.tr("pilotNwTitleLabel"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            ))
            .child(
                input()
                    .test_id("pilot-nw-title-input")
                    .value(move || pilot.nw_title.get())
                    .placeholder(store.tr("pilotNwTitlePlaceholder"))
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(26.0))
                    .bg(P::transparent())
                    .text_size(px(13.0))
                    .text_color(P::ink())
                    .on_change(move |v: &str| pilot.nw_title.set(v.to_string())),
            )
            .child(
                ui_pressable("pilot-nw-hide-title", move || {
                    pilot.nw_show_title.set(false);
                })
                .h(px(24.0))
                .px(px(9.0))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.bg(row_hover_wash()))
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.tr("pilotHide"),
                    11.0,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )),
            )
    });

    // ---- Scoped Slot 2: Read-Only Existing Worktree Info Ribbon (zero form inputs inside Composer!) ----
    let existing_ribbon_slot = dynamic(move || {
        if pilot.nw_isolation_mode.get() != "existing" {
            return view();
        }
        let selected_path = pilot.nw_existing_path.get();
        if selected_path.trim().is_empty() {
            return view();
        }
        let _loc = store.locale.get();
        let wt_entry = pilot.live_project_worktrees.with(|opt| {
            opt.as_ref().and_then(|r| {
                r.worktrees
                    .iter()
                    .find(|w| w.path == selected_path)
                    .cloned()
            })
        });
        let display_path = wt_entry
            .as_ref()
            .filter(|w| !w.display_path.is_empty())
            .map(|w| w.display_path.clone())
            .unwrap_or_else(|| selected_path.clone());
        let dirty_count = wt_entry.as_ref().map(|w| w.dirty_count).unwrap_or(0);
        let active_ws = wt_entry.as_ref().map(|w| w.active_workspaces).unwrap_or(0);

        let mut badges = ui_row(5.0).flex_shrink_0();
        if dirty_count > 0 {
            badges = badges.child(
                view()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::amber_soft())
                    .child(ui_txt(
                        format!("{} {dirty_count}", store.tr("pilotExistingWtTagDirty")),
                        10.5,
                        FontWeight::MEDIUM,
                        P::amber_text(),
                    )),
            );
        }
        if !compact_mobile && active_ws > 0 {
            badges = badges.child(
                view()
                    .px(px(6.5))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::accent_soft())
                    .child(ui_txt(
                        format!(
                            "{} · {active_ws} {}",
                            store.tr("pilotExistingWtTagShared"),
                            store.tr("pilotExistingWtActiveUnit")
                        ),
                        10.5,
                        FontWeight::MEDIUM,
                        P::accent(),
                    )),
            );
        }
        badges = badges.child(
            view()
                .px(px(6.5))
                .py(px(1.5))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(ui_txt(
                    store.tr("pilotExistingWtRibbonSafe"),
                    10.5,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        );

        pilot_anchor_pressable("pilot-nw-existing-ribbon", pilot, move |anchor| {
            pilot_api::fetch_pilot_project_worktrees_action(store);
            pilot.open_popover(
                PilotModal::ExistingWorktreePicker,
                if compact_mobile { None } else { anchor },
                PilotPopoverPlacement::BelowStart,
            );
        })
        .w_full()
        .px(px(if compact_mobile { 12.0 } else { 16.0 }))
        .py(px(7.0))
        .bg(P::subtle())
        .border_b_1()
        .border_color(P::line())
        .hover(|s| s.bg(row_hover_wash()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .child(tide_icon(I::Folder, 12.5, P::ink3()))
                .child(
                    ui_txt(display_path, 11.5, FontWeight::NORMAL, P::ink3())
                        .font_family(TideFontFamilies::MONO)
                        .truncate(),
                ),
        )
        .child(badges)
    });

    // ---- Scoped Slot 2b: Optional Custom New Branch Ribbon (branch_off mode only) ----
    let new_branch_ribbon_slot = dynamic(move || {
        if pilot.nw_isolation_mode.get() != "worktree"
            || pilot.nw_ref_mode.get() != "branch_off"
            || pilot.nw_pr_number.get().is_some()
        {
            return view();
        }
        let custom_br = pilot.nw_new_branch_name.get();
        let trimmed = custom_br.trim().to_string();
        if trimmed.is_empty() {
            return view();
        }
        let base_ref = pilot.nw_base_ref.get();
        ui_row(8.0)
            .test_id("pilot-nw-new-branch-ribbon")
            .w_full()
            .px(px(if compact_mobile { 12.0 } else { 16.0 }))
            .py(px(7.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .child(
                ui_row(6.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tide_icon(I::GitBranch, 12.5, P::accent()))
                    .child(ui_txt(
                        format!(
                            "{} ({base_ref}):",
                            store.tr("pilotRefNewBranchRibbonPrefix")
                        ),
                        11.5,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(
                        ui_txt(trimmed, 11.5, FontWeight::SEMIBOLD, P::accent())
                            .font_family(TideFontFamilies::MONO)
                            .truncate(),
                    ),
            )
            .child(
                ui_pressable("pilot-nw-clear-new-branch", move || {
                    batch(|| {
                        pilot.nw_new_branch_name.set(String::new());
                        pilot.nw_show_new_branch_input.set(false);
                    });
                })
                .px(px(7.0))
                .py(px(2.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(row_hover_wash()))
                .child(ui_txt(
                    store.tr("pilotRefNewBranchClear"),
                    11.0,
                    FontWeight::MEDIUM,
                    P::accent(),
                )),
            )
    });

    // ---- Scoped Slot 3: Stable Multiline Prompt Body (ONLY toggles on launch_mode == "terminal") ----
    let is_terminal_memo = computed(move || pilot.nw_launch_mode.get() == "terminal");
    let prompt_body_slot = dynamic(move || {
        let _loc = store.locale.get();
        if is_terminal_memo.get() {
            return ui_row(10.0)
                .w_full()
                .min_h(px(if compact_mobile { 126.0 } else { 96.0 }))
                .px(px(18.0))
                .py(px(18.0))
                .child(
                    view()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .bg(P::accent_soft())
                        .child(
                            ui_txt("$", 12.5, FontWeight::BOLD, P::accent())
                                .font_family(TideFontFamilies::MONO),
                        ),
                )
                .child(ui_txt(
                    store.tr("pilotNwTerminalReadyDesc"),
                    T::SUBHEAD,
                    FontWeight::NORMAL,
                    P::ink2(),
                ));
        }

        // Completely decoupled from overview/modal/picker signals: NEVER drops focus on poll or popover toggle!
        let prompt_in = input()
            .test_id("pilot-nw-prompt-input")
            .value(move || pilot.nw_prompt.get())
            .placeholder(store.tr("pilotNwPromptPlaceholder"))
            .multiline(true)
            .submit_behavior(SubmitBehavior::Newline)
            .w_full()
            .min_h(px(if compact_mobile { 142.0 } else { 96.0 }))
            .px(px(18.0))
            .pt(px(15.0))
            .pb(px(8.0))
            .bg(P::transparent())
            .text_size(px(if compact_mobile { T::BODY_MOBILE } else { 14.5 }))
            .text_color(P::ink())
            .on_focus(move |_: &()| prompt_focused.set(true))
            .on_blur(move |_: &()| prompt_focused.set(false))
            .on_change(move |v: &str| pilot.nw_prompt.set(v.to_string()));

        let chips_slot = dynamic(move || {
            let attached_files = pilot.nw_attached_files.get();
            if attached_files.is_empty() {
                return view();
            }
            let mut chips = ui_row(6.0).w_full().px(px(16.0)).pb(px(6.0)).flex_wrap();
            for (idx, fname) in attached_files.iter().enumerate() {
                let f_disp = format!("@{fname}");
                chips = chips.child(
                    ui_row(5.0)
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(7.0))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_txt(f_disp, 11.5, FontWeight::MEDIUM, P::ink2())
                                .font_family(TideFontFamilies::MONO),
                        )
                        .child(
                            ui_pressable(&format!("pilot-nw-detach-{idx}"), move || {
                                pilot.nw_attached_files.update(|v| {
                                    if idx < v.len() {
                                        v.remove(idx);
                                    }
                                });
                            })
                            .w(px(16.0))
                            .h(px(16.0))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Close,
                                10.5,
                                P::ink4(),
                            )),
                        ),
                );
            }
            chips
        });

        ui_col(0.0).w_full().child(prompt_in).child(chips_slot)
    });

    // ---- Scoped Slot 4: Bottom Composer Toolbar (Model / Thinking / Mode / Circular Send CTA) ----
    let bottom_toolbar_slot = dynamic(move || {
        let ov = pilot.overview.get();
        let active_modal = pilot.modal.get();
        let modal_has_primary = matches!(
            active_modal,
            PilotModal::CreateProject | PilotModal::AddHost | PilotModal::ImportSession
        );
        let host_id = pilot.nw_host_id.get();
        let launch_mode = pilot.nw_launch_mode.get();
        let provider = pilot.nw_provider.get();
        let model = pilot.nw_model.get();
        let thinking_opt = pilot.nw_thinking_option_id.get();
        let agent_mode = pilot.nw_agent_mode.get();
        let is_terminal_mode = launch_mode == "terminal";

        let resolved = resolve_active_harness_ui(
            ov.as_ref(),
            host_id.as_deref(),
            &provider,
            &model,
            thinking_opt.as_deref(),
            &agent_mode,
        );

        let model_trigger_label = if resolved.has_installed {
            if compact_mobile {
                resolved
                    .model_label
                    .split(" · ")
                    .next()
                    .unwrap_or(&resolved.model_label)
                    .to_string()
            } else {
                resolved.model_label.clone()
            }
        } else {
            store.tr("pilotModelInstallTrigger")
        };
        let model_trigger_icon = if resolved.has_installed {
            provider_icon_for(&resolved.provider_id)
        } else {
            I::AlertCircle
        };

        let plus_open = active_modal == PilotModal::ComposerPlusMenu;
        let plus_btn = pilot_anchor_pressable("pilot-nw-plus-btn", pilot, move |anchor| {
            pilot.open_popover(
                PilotModal::ComposerPlusMenu,
                anchor,
                PilotPopoverPlacement::AboveStart,
            );
        })
        .flex_shrink_0()
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(8.0))
        .bg(if plus_open {
            P::subtle()
        } else {
            P::transparent()
        })
        .border_1()
        .border_color(if plus_open {
            P::accent_border()
        } else {
            P::transparent()
        })
        .hover(|s| s.bg(row_hover_wash()))
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(store.t("pilotPlusAttachFile")))
        .child(tide_icon(
            I::Plus,
            15.0,
            if plus_open { P::ink() } else { P::ink2() },
        ));

        let model_open = active_modal == PilotModal::ModelPicker;
        let model_btn = quiet_trigger_style(
            pilot_anchor_pressable("pilot-nw-provider-cycle", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::ModelPicker,
                    anchor,
                    PilotPopoverPlacement::AboveStart,
                );
            }),
            model_open,
            compact_mobile,
        )
        .flex_shrink_0()
        .child(tide_icon(
            model_trigger_icon,
            14.0,
            if resolved.has_installed {
                P::ink2()
            } else {
                P::amber_text()
            },
        ))
        .child(
            ui_txt(
                model_trigger_label,
                T::SUBHEAD,
                FontWeight::MEDIUM,
                P::ink(),
            )
            .max_w(px(if compact_mobile { 142.0 } else { 220.0 }))
            .truncate(),
        )
        .child(tide_icon(
            I::ChevronDown,
            11.5,
            if model_open { P::accent() } else { P::ink4() },
        ));

        let thinking_open = active_modal == PilotModal::ThinkingPicker;
        let thinking_btn = resolved.active_thinking_label.clone().map(|think_lbl| {
            quiet_trigger_style(
                pilot_anchor_pressable("pilot-nw-thinking-cycle", pilot, move |anchor| {
                    pilot.open_popover(
                        PilotModal::ThinkingPicker,
                        anchor,
                        PilotPopoverPlacement::AboveStart,
                    );
                }),
                thinking_open,
                compact_mobile,
            )
            .flex_shrink_0()
            .child(tide_icon(I::Brain, 13.5, P::ink3()))
            .child(ui_txt(think_lbl, T::SUBHEAD, FontWeight::MEDIUM, P::ink2()))
            .child(tide_icon(
                I::ChevronDown,
                11.5,
                if thinking_open {
                    P::accent()
                } else {
                    P::ink4()
                },
            ))
        });

        let mode_open = active_modal == PilotModal::ModePicker;
        let mode_btn = resolved.active_mode.clone().map(|mode_spec| {
            let (sh_icon, sh_color) =
                mode_shield_icon(&mode_spec.icon, &mode_spec.id, &mode_spec.permission_tier);
            quiet_trigger_style(
                pilot_anchor_pressable("pilot-nw-mode-cycle", pilot, move |anchor| {
                    pilot.open_popover(
                        PilotModal::ModePicker,
                        anchor,
                        PilotPopoverPlacement::AboveStart,
                    );
                }),
                mode_open,
                compact_mobile,
            )
            .flex_shrink_0()
            .child(tide_icon(sh_icon, 13.5, sh_color))
            .child(ui_txt(
                mode_spec.label,
                T::SUBHEAD,
                FontWeight::MEDIUM,
                P::ink2(),
            ))
            .child(tide_icon(
                I::ChevronDown,
                11.5,
                if mode_open { P::accent() } else { P::ink4() },
            ))
        });

        let send_size = if compact_mobile { 36.0 } else { 34.0 };
        let send_cta = ui_pressable("pilot-nw-launch-btn", move || {
            trigger_new_workspace_launch(store);
        })
        .flex_shrink_0()
        .w(px(send_size))
        .h(px(send_size))
        .rounded(px(R::FULL))
        .bg(if modal_has_primary {
            P::subtle()
        } else {
            P::brand_surface()
        })
        .border_1()
        .border_color(if modal_has_primary {
            P::line_strong()
        } else {
            P::brand_surface()
        })
        .hover(move |s| {
            s.bg(if modal_has_primary {
                row_hover_wash()
            } else {
                P::brand_surface_deep()
            })
        })
        .items_center()
        .justify_center()
        .tooltip(oarchat_tooltip(if is_terminal_mode {
            store.t("pilotNwOpenTerminalCta")
        } else {
            store.t("pilotNwLaunchCta")
        }))
        .child(tide_icon(
            I::CornerDownLeft,
            15.0,
            if modal_has_primary {
                P::ink2()
            } else {
                P::on_brand()
            },
        ));

        if compact_mobile {
            let mut m_tools = ui_row(2.0).items_center();
            if !is_terminal_mode {
                m_tools = m_tools.child(model_btn);
                if let Some(tb) = thinking_btn {
                    m_tools = m_tools.child(tb);
                }
                if let Some(mb) = mode_btn {
                    m_tools = m_tools.child(mb);
                }
            }
            ui_row(6.0)
                .w_full()
                .px(px(10.0))
                .py(px(9.0))
                .border_t_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    scroll()
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .flex_1()
                        .min_w(px(0.0))
                        .child(m_tools),
                )
                .child(send_cta)
        } else {
            let mut bottom_left = ui_row(4.0).flex_1().min_w(px(0.0)).flex_wrap();
            if !is_terminal_mode {
                bottom_left = bottom_left.child(plus_btn).child(model_btn);
                if let Some(tb) = thinking_btn {
                    bottom_left = bottom_left.child(tb);
                }
                if let Some(mb) = mode_btn {
                    bottom_left = bottom_left.child(mb);
                }
            }
            ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .pt(px(6.0))
                .pb(px(11.0))
                .justify_between()
                .child(bottom_left)
                .child(
                    ui_row(8.0)
                        .flex_shrink_0()
                        .child(
                            ui_txt("⌘↵", 11.0, FontWeight::NORMAL, P::ink4())
                                .font_family(TideFontFamilies::MONO),
                        )
                        .child(send_cta),
                )
        }
    });

    // ---- Scoped Slot 5: Top Context Strip (Project / Host / Isolation / Base Ref / Launch Kind) ----
    let context_bar_slot = dynamic(move || {
        let ov = pilot.overview.get();
        let active_modal = pilot.modal.get();
        let proj_id = pilot.nw_project_id.get();
        let host_id = pilot.nw_host_id.get();
        let iso = pilot.nw_isolation_mode.get();
        let base_ref = pilot.nw_base_ref.get();
        let ref_mode = pilot.nw_ref_mode.get();
        let pr_num = pilot.nw_pr_number.get();
        let existing_path = pilot.nw_existing_path.get();
        let existing_branch = pilot.nw_existing_branch.get();
        let live_wts = pilot.live_project_worktrees.get();
        let launch_mode = pilot.nw_launch_mode.get();
        let local_pairing = pilot.local_daemon_busy.get();
        let is_terminal_mode = launch_mode == "terminal";

        let selected_wt_entry = live_wts
            .as_ref()
            .and_then(|r| r.worktrees.iter().find(|w| w.path == existing_path));
        let wt_is_dirty = selected_wt_entry.is_some_and(|w| w.is_dirty);
        let linked_wt_count = live_wts
            .as_ref()
            .map(|r| r.worktrees.iter().filter(|w| !w.is_main).count())
            .unwrap_or(0);
        let has_selected_wt = !existing_path.trim().is_empty();
        let wt_trigger_label = if has_selected_wt {
            if !existing_branch.trim().is_empty() {
                existing_branch.clone()
            } else {
                selected_wt_entry
                    .map(|w| w.branch.clone())
                    .filter(|b| !b.is_empty())
                    .unwrap_or_else(|| pilot_api::derive_folder_name_from_path(&existing_path))
            }
        } else if live_wts.as_ref().is_some_and(|r| r.is_git_repo) && linked_wt_count == 0 {
            store.tr("pilotExistingWtNoneShort")
        } else {
            store.tr("pilotExistingWtPickPrompt")
        };

        let selected_project = proj_id.as_ref().and_then(|pid| {
            ov.as_ref()
                .and_then(|o| o.projects.iter().find(|p| &p.id == pid).cloned())
        });
        let (proj_badge, proj_badge_bg, proj_badge_fg, proj_name) =
            if let Some(ref proj) = selected_project {
                let (bg, fg) = project_badge_colors(&proj.accent_kind);
                let mark = if proj.icon_badge.is_empty() {
                    "P".to_string()
                } else {
                    proj.icon_badge.clone()
                };
                (mark, bg, fg, proj.name.clone())
            } else {
                (
                    "—".to_string(),
                    P::active_pill(),
                    P::ink3(),
                    store.tr("pilotNwNoProject"),
                )
            };

        let selected_host = host_id
            .as_ref()
            .and_then(|hid| {
                ov.as_ref()
                    .and_then(|o| o.hosts.iter().find(|h| &h.id == hid).cloned())
            })
            .or_else(|| ov.as_ref().and_then(|o| o.hosts.first().cloned()));
        let (host_name, host_online) = if let Some(ref h) = selected_host {
            (h.name.clone(), h.status == "online")
        } else if local_pairing && !compact_mobile {
            (store.tr("pilotLocalPairing"), false)
        } else {
            (store.tr("pilotSidebarNoOnlineHosts"), false)
        };

        let iso_label = match iso.as_str() {
            "local" => store.tr("pilotNwIsoLocalFull"),
            "existing" => store.tr("pilotNwIsoExistingFull"),
            _ => store.tr("pilotNwIsoWorktreeFull"),
        };

        if compact_mobile {
            let m_pill_style = |v: View| {
                v.flex_shrink_0()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(9.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
            };
            let mut m_ctx_row = ui_row(6.0)
                .items_center()
                .child(
                    m_pill_style(ui_pressable("pilot-nw-project-pill", move || {
                        pilot.open_popover(
                            PilotModal::ProjectPicker,
                            None,
                            PilotPopoverPlacement::BelowStart,
                        );
                    }))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(4.5))
                            .bg(proj_badge_bg)
                            .items_center()
                            .justify_center()
                            .child(ui_txt(proj_badge, 9.0, FontWeight::SEMIBOLD, proj_badge_fg)),
                    )
                    .child(ui_txt(proj_name, T::CAPTION, FontWeight::MEDIUM, P::ink()))
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink4())),
                )
                .child(
                    m_pill_style(ui_pressable("pilot-nw-host-pill", move || {
                        pilot.open_popover(
                            PilotModal::HostPicker,
                            None,
                            PilotPopoverPlacement::BelowStart,
                        );
                    }))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(R::FULL))
                            .bg(if host_online {
                                P::green_dot()
                            } else {
                                P::ink4()
                            }),
                    )
                    .child(ui_txt(host_name, T::CAPTION, FontWeight::MEDIUM, P::ink()))
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink4())),
                )
                .child(
                    m_pill_style(ui_pressable("pilot-nw-isolation-pill", move || {
                        pilot_api::fetch_pilot_project_worktrees_action(store);
                        pilot.open_popover(
                            PilotModal::IsolationPicker,
                            None,
                            PilotPopoverPlacement::BelowStart,
                        );
                    }))
                    .child(ui_txt(iso_label, T::CAPTION, FontWeight::MEDIUM, P::ink()))
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink4())),
                );

            if iso == "worktree" {
                let ref_prefix = if ref_mode == "checkout" {
                    store.tr("pilotNwCheckoutPrefix")
                } else {
                    store.tr("pilotNwFromPrefix")
                };
                let ref_short = if let Some(pr) = pr_num {
                    format!("PR #{pr}")
                } else {
                    format!("{ref_prefix} {base_ref}")
                };
                let mut m_ref_pill = m_pill_style(ui_pressable("pilot-nw-ref-pill", move || {
                    pilot_api::fetch_pilot_project_refs_action(store);
                    pilot.open_popover(
                        PilotModal::RefPicker,
                        None,
                        PilotPopoverPlacement::BelowStart,
                    );
                }));
                if let Some(pr) = pr_num {
                    m_ref_pill = m_ref_pill
                        .child(tide_icon(I::GitPullRequest, 12.5, P::green_text()))
                        .child(
                            ui_txt(
                                format!("PR #{pr}"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::green_text(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        );
                } else {
                    m_ref_pill = m_ref_pill
                        .child(tide_icon(I::GitBranch, 12.5, P::ink3()))
                        .child(
                            ui_txt(ref_short, T::CAPTION, FontWeight::MEDIUM, P::ink())
                                .max_w(px(164.0))
                                .truncate(),
                        );
                }
                m_ctx_row =
                    m_ctx_row.child(m_ref_pill.child(tide_icon(I::ChevronDown, 11.0, P::ink4())));
            } else if iso == "existing" {
                m_ctx_row = m_ctx_row.child(
                    ui_pressable("pilot-nw-existing-wt-pill", move || {
                        pilot_api::fetch_pilot_project_worktrees_action(store);
                        pilot.open_popover(
                            PilotModal::ExistingWorktreePicker,
                            None,
                            PilotPopoverPlacement::BelowStart,
                        );
                    })
                    .flex_shrink_0()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(9.0))
                    .bg(if has_selected_wt {
                        P::accent_soft()
                    } else {
                        P::amber_soft()
                    })
                    .border_1()
                    .border_color(if has_selected_wt {
                        P::accent_border()
                    } else {
                        P::line()
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(if wt_is_dirty {
                        view()
                            .flex_shrink_0()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::amber())
                    } else {
                        tide_icon(
                            I::Folder,
                            12.5,
                            if has_selected_wt {
                                P::accent()
                            } else {
                                P::amber_text()
                            },
                        )
                    })
                    .child(
                        ui_txt(
                            wt_trigger_label.clone(),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            if has_selected_wt {
                                P::accent()
                            } else {
                                P::amber_text()
                            },
                        )
                        .max_w(px(164.0))
                        .truncate(),
                    )
                    .child(tide_icon(
                        I::ChevronDown,
                        11.0,
                        if has_selected_wt {
                            P::accent()
                        } else {
                            P::amber_text()
                        },
                    )),
                );
            } else if let Some(ref proj) = selected_project {
                let is_git = live_wts.as_ref().is_none_or(|r| r.is_git_repo);
                let local_short = if is_git {
                    if proj.default_branch.is_empty() {
                        "main".to_string()
                    } else {
                        proj.default_branch.clone()
                    }
                } else {
                    store.tr("pilotNwLocalNonGit")
                };
                m_ctx_row = m_ctx_row.child(
                    view()
                        .test_id("pilot-nw-local-chip")
                        .flex_shrink_0()
                        .h(px(32.0))
                        .px(px(9.0))
                        .rounded(px(9.0))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(local_short, T::CAPTION, FontWeight::NORMAL, P::ink3())
                                .font_family(TideFontFamilies::MONO),
                        ),
                );
            }

            return view().w_full().child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .w_full()
                    .child(m_ctx_row),
            );
        }

        // Desktop: Borderless Single-Line Top Context Strip (1:1 Paseo)
        let proj_open = active_modal == PilotModal::ProjectPicker;
        let proj_trigger = quiet_trigger_style(
            pilot_anchor_pressable("pilot-nw-project-pill", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::ProjectPicker,
                    anchor,
                    PilotPopoverPlacement::BelowStart,
                );
            }),
            proj_open,
            false,
        )
        .child(
            view()
                .flex_shrink_0()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(proj_badge_bg)
                .items_center()
                .justify_center()
                .child(ui_txt(proj_badge, 9.5, FontWeight::SEMIBOLD, proj_badge_fg)),
        )
        .child(ui_txt(proj_name, T::SUBHEAD, FontWeight::MEDIUM, P::ink()).truncate())
        .child(tide_icon(
            I::ChevronDown,
            11.5,
            if proj_open { P::accent() } else { P::ink4() },
        ));

        let host_open = active_modal == PilotModal::HostPicker;
        let host_monitor = view()
            .relative()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Monitor, 14.0, P::ink3()))
            .child(
                view()
                    .absolute()
                    .right(px(-1.0))
                    .bottom(px(0.0))
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(if host_online {
                        P::green_dot()
                    } else {
                        P::ink4()
                    })
                    .border_1()
                    .border_color(P::surface()),
            );
        let host_trigger = quiet_trigger_style(
            pilot_anchor_pressable("pilot-nw-host-pill", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::HostPicker,
                    anchor,
                    PilotPopoverPlacement::BelowStart,
                );
            }),
            host_open,
            false,
        )
        .child(host_monitor)
        .child(ui_txt(host_name, T::SUBHEAD, FontWeight::MEDIUM, P::ink2()).truncate())
        .child(tide_icon(
            I::ChevronDown,
            11.5,
            if host_open { P::accent() } else { P::ink4() },
        ));

        let iso_open = active_modal == PilotModal::IsolationPicker;
        let iso_trigger = quiet_trigger_style(
            pilot_anchor_pressable("pilot-nw-isolation-pill", pilot, move |anchor| {
                pilot_api::fetch_pilot_project_worktrees_action(store);
                pilot.open_popover(
                    PilotModal::IsolationPicker,
                    anchor,
                    PilotPopoverPlacement::BelowStart,
                );
            }),
            iso_open,
            false,
        )
        .child(tide_icon(I::GitBranch, 13.5, P::ink3()))
        .child(ui_txt(iso_label, T::SUBHEAD, FontWeight::MEDIUM, P::ink2()))
        .child(tide_icon(
            I::ChevronDown,
            11.5,
            if iso_open { P::accent() } else { P::ink4() },
        ));

        let mut left_ctx = ui_row(2.0)
            .flex_1()
            .min_w(px(0.0))
            .flex_wrap()
            .child(proj_trigger)
            .child(host_trigger)
            .child(iso_trigger);

        if iso == "worktree" {
            let ref_open = active_modal == PilotModal::RefPicker;
            let ref_trigger = quiet_trigger_style(
                pilot_anchor_pressable("pilot-nw-ref-pill", pilot, move |anchor| {
                    pilot_api::fetch_pilot_project_refs_action(store);
                    pilot.open_popover(
                        PilotModal::RefPicker,
                        anchor,
                        PilotPopoverPlacement::BelowStart,
                    );
                }),
                ref_open,
                false,
            )
            .child(if pr_num.is_some() {
                tide_icon(I::GitPullRequest, 13.5, P::green_text())
            } else {
                tide_icon(I::GitBranch, 13.5, P::ink3())
            })
            .child(if let Some(pr) = pr_num {
                ui_row(4.0)
                    .child(ui_txt("PR", T::SUBHEAD, FontWeight::NORMAL, P::ink3()))
                    .child(
                        ui_txt(
                            format!("#{pr}"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::green_text(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    )
            } else {
                let ref_prefix = if ref_mode == "checkout" {
                    store.tr("pilotNwCheckoutPrefix")
                } else {
                    store.tr("pilotNwFromPrefix")
                };
                ui_row(4.0)
                    .child(ui_txt(
                        ref_prefix,
                        T::SUBHEAD,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(ui_txt(base_ref, T::SUBHEAD, FontWeight::MEDIUM, P::ink2()).truncate())
            })
            .child(tide_icon(
                I::ChevronDown,
                11.5,
                if ref_open { P::accent() } else { P::ink4() },
            ));
            left_ctx = left_ctx.child(ref_trigger);
        } else if iso == "existing" {
            let wt_open = active_modal == PilotModal::ExistingWorktreePicker;
            let wt_trigger = quiet_trigger_style(
                pilot_anchor_pressable("pilot-nw-existing-wt-pill", pilot, move |anchor| {
                    pilot_api::fetch_pilot_project_worktrees_action(store);
                    pilot.open_popover(
                        PilotModal::ExistingWorktreePicker,
                        anchor,
                        PilotPopoverPlacement::BelowStart,
                    );
                }),
                wt_open,
                false,
            )
            .child(tide_icon(
                I::Folder,
                13.5,
                if has_selected_wt {
                    P::ink3()
                } else {
                    P::amber_text()
                },
            ))
            .child(if wt_is_dirty {
                view()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::amber())
            } else {
                view()
            })
            .child(
                ui_txt(
                    wt_trigger_label,
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    if has_selected_wt {
                        P::ink()
                    } else {
                        P::amber_text()
                    },
                )
                .max_w(px(210.0))
                .truncate(),
            )
            .child(tide_icon(
                I::ChevronDown,
                11.5,
                if wt_open { P::accent() } else { P::ink4() },
            ));
            left_ctx = left_ctx.child(wt_trigger);
        } else if let Some(ref proj) = selected_project {
            let is_git = live_wts.as_ref().is_none_or(|r| r.is_git_repo);
            let local_chip_text = if is_git {
                format!(
                    "{} · {}",
                    if proj.default_branch.is_empty() {
                        "main"
                    } else {
                        &proj.default_branch
                    },
                    proj.repo_path
                )
            } else {
                format!("{} · {}", store.tr("pilotNwLocalNonGit"), proj.repo_path)
            };
            left_ctx = left_ctx.child(
                view()
                    .test_id("pilot-nw-local-chip")
                    .h(px(26.0))
                    .px(px(8.0))
                    .rounded(px(7.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(
                        ui_txt(local_chip_text, 11.5, FontWeight::NORMAL, P::ink3())
                            .font_family(TideFontFamilies::MONO)
                            .max_w(px(220.0))
                            .truncate(),
                    ),
            );
        }

        let launch_open = active_modal == PilotModal::LaunchKindPicker;
        let launch_trigger = quiet_trigger_style(
            pilot_anchor_pressable("pilot-nw-launch-pill", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::LaunchKindPicker,
                    anchor,
                    PilotPopoverPlacement::BelowEnd,
                );
            }),
            launch_open,
            false,
        )
        .flex_shrink_0()
        .child(tide_icon(
            if is_terminal_mode {
                I::Terminal
            } else {
                I::Chat
            },
            13.5,
            P::ink3(),
        ))
        .child(ui_txt(
            store.tr(if is_terminal_mode {
                "pilotNwLaunchTerminal"
            } else {
                "pilotNwLaunchChat"
            }),
            T::SUBHEAD,
            FontWeight::MEDIUM,
            P::ink2(),
        ))
        .child(tide_icon(
            I::ChevronDown,
            11.5,
            if launch_open { P::accent() } else { P::ink4() },
        ));

        ui_row(8.0)
            .w_full()
            .px(px(2.0))
            .justify_between()
            .child(left_ctx)
            .child(launch_trigger)
    });

    // ---- Scoped Slot 6: Below-Composer Strip (Import Session Capsule + E2EE / Mobile Launch) ----
    let below_row_slot = dynamic(move || {
        let active_modal = pilot.modal.get();
        let attached_sid = pilot.nw_import_session_id.get();
        let local_daemon = pilot.local_daemon_status.get();
        let is_terminal_mode = pilot.nw_launch_mode.get() == "terminal";

        let has_sid = !attached_sid.trim().is_empty();
        let import_open = active_modal == PilotModal::ImportSession;
        let import_lbl = if has_sid {
            format!(
                "{}: {}",
                store.tr("pilotNwImportSession"),
                attached_sid.trim()
            )
        } else {
            store.tr("pilotNwImportSession")
        };

        let import_capsule =
            pilot_anchor_pressable("pilot-nw-import-session", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::ImportSession,
                    anchor,
                    PilotPopoverPlacement::BelowStart,
                );
            })
            .h(px(if compact_mobile { 36.0 } else { 34.0 }))
            .px(px(14.0))
            .rounded(px(R::FULL))
            .bg(if has_sid || import_open {
                P::accent_soft()
            } else {
                P::surface()
            })
            .border_1()
            .border_color(if import_open || has_sid {
                P::accent_border()
            } else {
                P::line()
            })
            .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .child(tide_icon(
                I::Download,
                13.5,
                if has_sid || import_open {
                    P::accent()
                } else {
                    P::ink3()
                },
            ))
            .child(ui_txt(
                import_lbl,
                T::CAPTION,
                FontWeight::MEDIUM,
                if has_sid || import_open {
                    P::accent()
                } else {
                    P::ink2()
                },
            ));

        if compact_mobile {
            let m_launch_pill = ui_pressable("pilot-nw-launch-pill", move || {
                pilot.open_popover(
                    PilotModal::LaunchKindPicker,
                    None,
                    PilotPopoverPlacement::BelowEnd,
                );
            })
            .flex_shrink_0()
            .h(px(32.0))
            .px(px(10.0))
            .rounded(px(9.0))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(tide_icon(
                if is_terminal_mode {
                    I::Terminal
                } else {
                    I::Chat
                },
                13.0,
                P::ink3(),
            ))
            .child(ui_txt(
                store.tr(if is_terminal_mode {
                    "pilotNwLaunchTerminal"
                } else {
                    "pilotNwLaunchChat"
                }),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::ink(),
            ))
            .child(tide_icon(I::ChevronDown, 11.0, P::ink4()));

            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(import_capsule)
                .child(m_launch_pill)
        } else {
            let e2ee_label = if local_daemon.as_ref().is_some_and(|st| st.running) {
                store.tr("pilotNwE2eeLocal")
            } else {
                store.tr("pilotNwE2eeRelay")
            };
            ui_row(10.0)
                .w_full()
                .pt(px(2.0))
                .justify_between()
                .child(import_capsule)
                .child(
                    ui_row(5.0)
                        .child(tide_icon(I::Lock, 11.5, P::ink4()))
                        .child(ui_txt(e2ee_label, 11.5, FontWeight::NORMAL, P::ink4())),
                )
        }
    });

    // ---- Stable Ceramic Composer Card (NEVER remounted when polling or opening popovers!) ----
    let composer_card = ui_col(0.0)
        .w_full()
        .rounded(px(if compact_mobile { 16.0 } else { 18.0 }))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .overflow_hidden()
        .child(title_row_slot)
        .child(existing_ribbon_slot)
        .child(new_branch_ribbon_slot)
        .child(prompt_body_slot)
        .child(bottom_toolbar_slot);

    let canvas_body = if compact_mobile {
        ui_col(12.0)
            .w_full()
            .p(px(14.0))
            .child(context_bar_slot)
            .child(composer_card)
            .child(below_row_slot)
    } else {
        let topbar_slot = dynamic(move || {
            if pilot.active_workspace_id.with(Option::is_some) {
                ui_row(8.0)
                    .w_full()
                    .h(px(44.0))
                    .px(px(16.0))
                    .justify_between()
                    .child(
                        ui_pressable("pilot-nw-cancel", move || {
                            pilot.surface.set(PilotSurface::Session);
                        })
                        .h(px(28.0))
                        .px(px(8.0))
                        .rounded(px(7.0))
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .child(tide_icon(I::ArrowLeft, 13.0, P::ink3()))
                        .child(ui_txt(
                            store.tr("pilotNwBackToSession"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                    )
                    .child(
                        ui_txt("Esc", T::MICRO, FontWeight::NORMAL, P::ink4())
                            .font_family(TideFontFamilies::MONO),
                    )
            } else {
                view().h(px(24.0)).w_full()
            }
        });

        let min_canvas_h = (window().height.0 - 60.0).clamp(540.0, 820.0);
        ui_col(0.0)
            .w_full()
            .min_h(px(min_canvas_h))
            .child(topbar_slot)
            .child(
                view()
                    .flex_1()
                    .w_full()
                    .items_center()
                    .justify_center()
                    .px(px(32.0))
                    .pb(px(56.0))
                    .child(
                        ui_col(12.0)
                            .w_full()
                            .max_w(px(720.0))
                            .child(view().pl(px(4.0)).pb(px(10.0)).child(ui_heading(
                                move || store.tr("pilotNwHeading"),
                                T::TITLE_LG,
                                P::ink(),
                            )))
                            .child(context_bar_slot)
                            .child(composer_card)
                            .child(below_row_slot),
                    ),
            )
    };

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::surface())
        .child(launch_hotkey)
        .child(scroll().size_full().bounces(false).child(canvas_body))
}
