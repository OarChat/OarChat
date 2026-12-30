//! Clean Paseo-aligned Agent Session Stream, Inline Ed25519 Permission Gate,
//! Multi-Agent Tab Switcher + Add Agent + Stop Turn, Pre-Composer Working/Diff Pills,
//! Context Progress Ring Composer, and Collapsible 12-Key Terminal.

use crate::pilot_api;
use crate::pilot_state::{PilotModal, PilotPopoverPlacement};
use crate::pilot_view::{pilot_anchor_pressable, provider_icon_for};
use crate::row_hover_wash;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_protocol::{PilotPermissionRequestDto, PilotTimelineItemDto};
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    oarchat_button, oarchat_input, oarchat_progress_ring, oarchat_tooltip, tide_icon, ui_col,
    ui_pressable, ui_row, ui_txt,
};

fn format_worked_duration(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m {}s", secs / 60, secs % 60)
    }
}

fn render_permission_card(
    store: ClientStore,
    perm: &PilotPermissionRequestDto,
    is_primary_cta: bool,
) -> View {
    let vp = store.viewport.get_untracked();
    let pid_allow = perm.id.clone();
    let pid_sess = perm.id.clone();
    let pid_deny = perm.id.clone();
    let is_pending = perm.status == "pending";

    let mut card = ui_col(10.0)
        .w_full()
        .p(px(14.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_color(if is_pending {
            P::amber_border()
        } else {
            P::line()
        })
        .child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .child(tide_icon(
                            I::Shield,
                            15.0,
                            if is_pending {
                                P::amber_text()
                            } else {
                                P::green_text()
                            },
                        ))
                        .child(ui_txt(
                            store.tr("pilotPermissionHeading"),
                            T::SUBHEAD,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )),
                )
                .child(
                    ui_row(5.0)
                        .child(tide_icon(I::KeyRound, 12.0, P::ink3()))
                        .child(ui_txt(
                            store.tr("pilotPermissionSignedHint"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                ),
        )
        .child(
            view()
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(R::SM))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_txt(
                        perm.command_preview.clone(),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    )
                    .font_family(TideFontFamilies::MONO),
                ),
        );

    if is_pending {
        card = card.child(
            ui_row(8.0)
                .flex_wrap()
                .child(oarchat_button(
                    &format!("pilot-perm-allow-{}", perm.id),
                    store.tr("pilotPermissionApprove"),
                    if is_primary_cta {
                        V::Primary
                    } else {
                        V::Secondary
                    },
                    vp,
                    move || {
                        pilot_api::resolve_pilot_permission_action(
                            store,
                            pid_allow.clone(),
                            "allow",
                        );
                    },
                ))
                .child(oarchat_button(
                    &format!("pilot-perm-session-{}", perm.id),
                    store.tr("pilotPermissionApproveSession"),
                    V::Secondary,
                    vp,
                    move || {
                        pilot_api::resolve_pilot_permission_action(
                            store,
                            pid_sess.clone(),
                            "allow_session",
                        );
                    },
                ))
                .child(oarchat_button(
                    &format!("pilot-perm-deny-{}", perm.id),
                    store.tr("pilotPermissionDeny"),
                    V::DangerSoft,
                    vp,
                    move || {
                        pilot_api::resolve_pilot_permission_action(store, pid_deny.clone(), "deny");
                    },
                )),
        );
    } else {
        let resolved_lbl = if perm.status == "denied" {
            store.tr("pilotPermissionDenied")
        } else {
            store.tr("pilotPermissionApproved")
        };
        card = card.child(ui_txt(
            resolved_lbl,
            T::CAPTION,
            FontWeight::SEMIBOLD,
            if perm.status == "denied" {
                P::red_text()
            } else {
                P::green_text()
            },
        ));
    }

    card
}

fn render_timeline_item(store: ClientStore, item: &PilotTimelineItemDto, expanded: bool) -> View {
    match item.kind.as_str() {
        "user" | "steer" => {
            let mut box_col = ui_col(4.0)
                .max_w(px(560.0))
                .px(px(13.0))
                .py(px(9.0))
                .rounded(px(R::LG))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line());
            if let Some(ref fp) = item.file_path {
                let loc = match item.line_number {
                    Some(ln) => format!("{fp}:{ln}"),
                    None => fp.clone(),
                };
                box_col = box_col.child(
                    ui_row(4.0)
                        .child(tide_icon(I::FileCode, 11.5, P::accent()))
                        .child(
                            ui_txt(loc, T::MICRO, FontWeight::SEMIBOLD, P::accent())
                                .font_family(TideFontFamilies::MONO),
                        ),
                );
            }
            box_col = box_col.child(ui_txt(
                item.content.clone(),
                T::BODY_DESKTOP,
                FontWeight::NORMAL,
                P::ink(),
            ));
            ui_row(0.0).w_full().justify_end().child(box_col)
        }
        "tool_trace" => {
            let item_id = item.id.clone();
            let tool = item.tool_name.as_deref().unwrap_or("Tool").to_string();
            let cmd = item.tool_command.as_deref().unwrap_or("").to_string();
            let dur = item
                .tool_duration_ms
                .map(|ms| format!("{ms}ms"))
                .unwrap_or_default();
            let status_el = match item.tool_status.as_deref() {
                Some("ok") => tide_icon(I::CheckCircle, 12.0, P::green_text()),
                Some("error") => tide_icon(I::AlertCircle, 12.0, P::red_text()),
                _ => oarchat_progress_ring(60, 12.0, P::accent(), P::line()),
            };

            let mut trace = ui_col(4.0).w_full().child(
                ui_pressable(&format!("pilot-tool-{}", item.id), move || {
                    store.pilot.toggle_tool_expanded(&item_id);
                })
                .w_full()
                .min_h(px(28.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(row_hover_wash()))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(tide_icon(
                    if expanded {
                        I::ChevronDown
                    } else {
                        I::ChevronRight
                    },
                    12.0,
                    P::ink4(),
                ))
                .child(status_el)
                .child(ui_txt(tool, T::CAPTION, FontWeight::SEMIBOLD, P::ink3()).flex_shrink_0())
                .child(
                    ui_txt(cmd, T::CAPTION, FontWeight::NORMAL, P::ink3())
                        .font_family(TideFontFamilies::MONO)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
                .child(
                    ui_txt(dur, T::MICRO, FontWeight::NORMAL, P::ink4())
                        .font_family(TideFontFamilies::MONO)
                        .flex_shrink_0(),
                ),
            );
            if expanded && !item.content.is_empty() {
                trace = trace.child(
                    view()
                        .ml(px(22.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .bg(P::code_surface())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_txt(
                                item.content.clone(),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink2(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        ),
                );
            }
            trace
        }
        "permission" => view(),
        _ => {
            let body_closed = oarchat_markdown::close_unclosed_code_block_if_needed(&item.content);
            let parsed = oarchat_markdown::parse_message(&body_closed);
            let body_size = if store.viewport.get_untracked().is_touch {
                T::BODY_MOBILE
            } else {
                T::BODY_DESKTOP
            };
            use sha2::Digest as _;
            let digest = sha2::Sha256::digest(item.id.as_bytes());
            let mut id_bytes = [0u8; 16];
            id_bytes.copy_from_slice(&digest[..16]);
            let synthetic_id = uuid::Uuid::from_bytes(id_bytes);
            ui_col(4.0)
                .w_full()
                .py(px(4.0))
                .child(crate::message_stream::render_markdown_blocks(
                    store,
                    synthetic_id,
                    &parsed.blocks,
                    body_size,
                    body_size * 1.48,
                    false,
                ))
        }
    }
}

/// Collapsible bottom Terminal pane (Desktop) / full-screen Terminal tab (Mobile)
/// with the complete 12-key accessory bar from the approved Paseo alignment spec.
pub(crate) fn render_terminal_drawer(store: ClientStore, full_height: bool) -> View {
    let pilot = store.pilot;
    let vp = store.viewport.get_untracked();

    const QUICK_KEYS: &[(&str, &str, &str)] = &[
        ("tab", "Tab", "\t"),
        ("esc", "Esc", "\x1b"),
        ("ctrlc", "Ctrl+C", "\x03"),
        ("ctrld", "Ctrl+D", "\x04"),
        ("up", "Up", "\x1b[A"),
        ("down", "Down", "\x1b[B"),
        ("left", "Left", "\x1b[D"),
        ("right", "Right", "\x1b[C"),
        ("pipe", "|", "|"),
        ("tilde", "~", "~"),
        ("slash", "/", "/"),
        ("enter", "Enter", "\n"),
    ];

    let mut keybar = ui_row(5.0).px(px(10.0)).py(px(6.0)).flex_wrap();
    for (id_slug, label, seq) in QUICK_KEYS {
        let payload = (*seq).to_string();
        keybar = keybar.child(
            ui_pressable(&format!("pilot-term-key-{id_slug}"), move || {
                pilot_api::send_pilot_terminal_raw_action(store, payload.clone());
            })
            .min_h(px(if vp.is_touch { 34.0 } else { 24.0 }))
            .px(px(8.0))
            .rounded(px(R::XS))
            .bg(P::keycap_bg())
            .border_1()
            .border_color(P::line())
            .hover(|s| s.bg(row_hover_wash()))
            .child(
                ui_txt(*label, 11.0, FontWeight::MEDIUM, P::ink2())
                    .font_family(TideFontFamilies::MONO),
            ),
        );
    }

    let output_lines = dynamic(move || {
        let lines = pilot.detail.with(|d| {
            d.as_ref()
                .map(|x| x.terminal_tail.clone())
                .unwrap_or_default()
        });
        let mut col = ui_col(4.0).w_full().p(px(10.0));
        for entry in lines {
            let fg = match entry.stream.as_str() {
                "stderr" => P::red_text(),
                "system" => P::accent(),
                _ => P::ink2(),
            };
            col = col.child(
                ui_txt(entry.data, 12.0, FontWeight::NORMAL, fg)
                    .font_family(TideFontFamilies::MONO),
            );
        }
        col
    });

    let mut panel = ui_col(0.0)
        .w_full()
        .bg(P::code_surface())
        .border_t_1()
        .border_color(P::line())
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .child(output_lines),
        )
        .child(keybar)
        .child(
            ui_row(8.0).w_full().px(px(10.0)).pb(px(10.0)).child(
                oarchat_input(
                    "pilot-terminal-input",
                    pilot.terminal_input,
                    &store.tr("pilotTerminalPlaceholder"),
                    vp,
                    false,
                )
                .flex_1()
                .on_change(move |v: &str| pilot.terminal_input.set(v.to_string()))
                .on_submit(move |_: &str| {
                    let cmd = pilot.terminal_input.get_untracked();
                    pilot.terminal_input.set(String::new());
                    pilot_api::send_pilot_terminal_line_action(store, cmd);
                }),
            ),
        );

    if full_height {
        panel = panel.flex_1().min_h(px(0.0));
    } else {
        panel = panel.h(px(210.0)).flex_shrink_0();
    }
    panel
}

pub(crate) fn render_pilot_session(store: ClientStore, compact_mobile: bool) -> View {
    let pilot = store.pilot;
    let vp = store.viewport.get_untracked();

    // Unified Paseo-style top header with sidebar reopen (when collapsed), agent tabs, `+` add agent, and utility icons
    let header = dynamic(move || {
        let detail = pilot.detail.get();
        let active_agent = pilot.active_agent_id.get();
        let active_modal = pilot.modal.get();
        let right_open = pilot.right_panel_open.get();
        let term_open = pilot.terminal_open.get();
        let sidebar_collapsed = store.apps_sidebar_collapsed.get();

        let Some(d) = detail else {
            return view()
                .h(px(44.0))
                .w_full()
                .border_b_1()
                .border_color(P::line());
        };
        let ws = &d.workspace;
        let ws_id_share = ws.id.clone();
        let ws_id_arch = ws.id.clone();
        let ws_title_arch = ws.title.clone();

        let mut tabs_row = ui_row(4.0).flex_1().min_w(px(0.0));
        if !compact_mobile && sidebar_collapsed {
            tabs_row = tabs_row.child(
                ui_pressable("pilot-reopen-sidebar", move || {
                    store.apps_sidebar_collapsed.set(false);
                })
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(R::SM))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(row_hover_wash()))
                .child(tide_icon(I::PanelLeft, 14.0, P::ink3())),
            );
        }

        let ov_snapshot = pilot.overview.get();
        let mut tab_strip = ui_row(4.0).items_center();
        for ag in &d.agents {
            let aid = ag.id.clone();
            let is_sel = active_agent.as_deref() == Some(ag.id.as_str());
            let resolved_label = ov_snapshot
                .as_ref()
                .and_then(|o| {
                    o.hosts.iter().find_map(|h| {
                        h.harnesses
                            .iter()
                            .find(|c| c.provider_id == ag.provider)
                            .and_then(|c| {
                                c.effective_model_specs()
                                    .into_iter()
                                    .find(|m| m.id == ag.model)
                                    .map(|m| m.label)
                            })
                    })
                })
                .unwrap_or_else(|| {
                    if ag.model.is_empty() || ag.model == "default" {
                        oarchat_protocol::format_pilot_provider_name(&ag.provider)
                    } else {
                        ag.model.clone()
                    }
                });
            let tab_label = if compact_mobile {
                resolved_label
                    .split(" · ")
                    .next()
                    .unwrap_or(&resolved_label)
                    .to_string()
            } else {
                resolved_label
            };
            tab_strip = tab_strip.child(
                ui_pressable(&format!("pilot-agent-tab-{}", ag.id), move || {
                    pilot.active_agent_id.set(Some(aid.clone()));
                })
                .flex_shrink_0()
                .min_h(px(28.0))
                .px(px(if compact_mobile { 8.0 } else { 10.0 }))
                .rounded(px(R::SM))
                .bg(if is_sel {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if is_sel { P::line() } else { P::transparent() })
                .hover(move |s| {
                    s.bg(if is_sel {
                        P::active_pill()
                    } else {
                        row_hover_wash()
                    })
                })
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tide_icon(
                    provider_icon_for(&ag.provider),
                    12.5,
                    if is_sel { P::accent() } else { P::ink3() },
                ))
                .child(ui_txt(
                    tab_label,
                    T::CAPTION,
                    if is_sel {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if is_sel { P::ink() } else { P::ink3() },
                )),
            );
        }

        let tabs_scroll = scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .child(tab_strip);

        let add_agent_open = active_modal == PilotModal::AddAgentPicker;
        tabs_row = tabs_row.child(tabs_scroll).child(
            pilot_anchor_pressable("pilot-add-agent-tab", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::AddAgentPicker,
                    anchor,
                    PilotPopoverPlacement::BelowStart,
                );
            })
            .flex_shrink_0()
            .w(px(if compact_mobile { 32.0 } else { 26.0 }))
            .h(px(if compact_mobile { 32.0 } else { 26.0 }))
            .rounded(px(R::SM))
            .bg(if add_agent_open {
                P::active_pill()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if add_agent_open {
                P::accent_border()
            } else {
                P::transparent()
            })
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(store.t("pilotAddAgentTab")))
            .child(tide_icon(
                I::Plus,
                13.0,
                if add_agent_open {
                    P::accent()
                } else {
                    P::ink3()
                },
            )),
        );

        let mut actions = ui_row(4.0).flex_shrink_0();
        let transport = pilot.stream_transport.get();
        if !compact_mobile && (transport == "uds_local" || transport == "ws_relay") {
            let badge_label = if transport == "uds_local" {
                "E2EE · UDS"
            } else {
                "E2EE · WS"
            };
            actions = actions.child(
                ui_row(4.0)
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(P::green_soft())
                    .child(tide_icon(I::Lock, 10.5, P::green_text()))
                    .child(
                        ui_txt(badge_label, T::MICRO, FontWeight::MEDIUM, P::green_text())
                            .font_family(TideFontFamilies::MONO),
                    ),
            );
        }
        if !compact_mobile {
            actions = actions
                .child(
                    ui_pressable("pilot-toggle-terminal", move || {
                        pilot.terminal_open.update(|v| *v = !*v);
                    })
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(R::SM))
                    .bg(if term_open {
                        P::active_pill()
                    } else {
                        P::transparent()
                    })
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("pilotToggleTerminal")))
                    .child(tide_icon(
                        I::Terminal,
                        14.0,
                        if term_open { P::accent() } else { P::ink3() },
                    )),
                )
                .child(
                    ui_pressable("pilot-toggle-changes", move || {
                        pilot.right_panel_open.update(|v| *v = !*v);
                    })
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(R::SM))
                    .bg(if right_open {
                        P::active_pill()
                    } else {
                        P::transparent()
                    })
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("pilotToggleChanges")))
                    .child(tide_icon(
                        I::Columns,
                        14.0,
                        if right_open { P::accent() } else { P::ink3() },
                    )),
                );
        }
        let share_open = matches!(active_modal, PilotModal::ShareChannel { .. });
        actions = actions
            .child(
                pilot_anchor_pressable("pilot-share-card-btn", pilot, move |anchor| {
                    if pilot.share_channel_id.with_untracked(Option::is_none) {
                        let first_ch = store.channels.with_untracked(|chs| {
                            chs.iter().find(|c| c.kind != "direct").map(|c| c.id)
                        });
                        pilot.share_channel_id.set(first_ch);
                    }
                    pilot.open_popover(
                        PilotModal::ShareChannel {
                            pilot_workspace_id: ws_id_share.clone(),
                        },
                        anchor,
                        PilotPopoverPlacement::BelowEnd,
                    );
                })
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(R::SM))
                .bg(if share_open {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if share_open {
                    P::accent_border()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .hover(|s| s.bg(row_hover_wash()))
                .tooltip(oarchat_tooltip(store.t("pilotShareToChannel")))
                .child(tide_icon(
                    I::Share,
                    14.0,
                    if share_open { P::accent() } else { P::ink3() },
                )),
            )
            .child(
                ui_pressable("pilot-archive-btn", move || {
                    pilot.modal.set(PilotModal::ConfirmArchive {
                        pilot_workspace_id: ws_id_arch.clone(),
                        title: ws_title_arch.clone(),
                    });
                })
                .w(px(28.0))
                .h(px(28.0))
                .rounded(px(R::SM))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(P::red_soft()))
                .tooltip(oarchat_tooltip(store.t("pilotArchiveWorkspace")))
                .child(tide_icon(I::Trash, 14.0, P::ink3())),
            );

        ui_row(8.0)
            .w_full()
            .min_h(px(44.0))
            .px(px(14.0))
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .child(tabs_row)
            .child(actions)
    });

    // Clean conversation & tool trace stream filtered by active agent tab
    let stream_body = dynamic(move || {
        let detail = pilot.detail.get();
        let expanded = pilot.expanded_tools.get();
        let active_agent = pilot.active_agent_id.get();
        let Some(d) = detail else {
            return view().w_full().items_center().child(
                ui_col(10.0)
                    .w_full()
                    .max_w(px(740.0))
                    .p(px(24.0))
                    .child(ui_txt(
                        store.tr("pilotEmptyWorkspaces"),
                        T::BODY_DESKTOP,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
        };

        let mut col = ui_col(12.0)
            .w_full()
            .max_w(px(760.0))
            .px(px(if compact_mobile { 14.0 } else { 24.0 }))
            .py(px(18.0));

        for item in &d.timeline {
            if item.kind == "permission" {
                continue;
            }
            if let (Some(sel_aid), Some(item_aid)) =
                (active_agent.as_deref(), item.agent_id.as_deref())
                && sel_aid != item_aid
            {
                continue;
            }
            col = col.child(render_timeline_item(
                store,
                item,
                expanded.contains(&item.id),
            ));
        }

        let mut primary_used = false;
        for perm in &d.permissions {
            let use_primary = perm.status == "pending" && !primary_used;
            if use_primary {
                primary_used = true;
            }
            col = col.child(render_permission_card(store, perm, use_primary));
        }

        // Worked duration footer for active agent
        if let Some(ag) = d
            .agents
            .iter()
            .find(|a| active_agent.as_deref().is_none_or(|id| a.id == id))
            && ag.worked_secs > 0
        {
            col = col.child(
                ui_row(5.0)
                    .pt(px(2.0))
                    .child(tide_icon(I::Clock, 11.5, P::ink4()))
                    .child(
                        ui_txt(
                            format!(
                                "{} {}",
                                store.tr("pilotWorkedPrefix"),
                                format_worked_duration(ag.worked_secs)
                            ),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink4(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    ),
            );
        }

        view().w_full().items_center().child(col)
    });

    // Pre-composer working/diff status pills + Stop button + Steer banner (scoped so streaming never remounts composer input!)
    let pre_composer_slot = dynamic(move || {
        let detail = pilot.detail.get();
        let steer = pilot.steer_anchor.get();
        let (is_working, working_cnt, adds, dels) = detail
            .as_ref()
            .map(|d| {
                (
                    d.workspace.status == "working",
                    d.workspace.active_agent_count,
                    d.workspace.additions,
                    d.workspace.deletions,
                )
            })
            .unwrap_or((false, 0, 0, 0));

        let mut col = ui_col(8.0).w_full();
        if working_cnt > 0 || adds > 0 || dels > 0 || is_working {
            let mut pills = ui_row(8.0);
            if working_cnt > 0 || is_working {
                pills = pills.child(
                    ui_row(5.0)
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(R::FULL))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            view()
                                .w(px(6.5))
                                .h(px(6.5))
                                .rounded(px(R::FULL))
                                .bg(P::accent()),
                        )
                        .child(ui_txt(
                            format!(
                                "{} {}",
                                working_cnt.max(1),
                                store.tr("pilotWorkingPillSuffix")
                            ),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )),
                );
            }
            if adds > 0 || dels > 0 {
                pills = pills.child(
                    ui_pressable("pilot-diff-pill", move || {
                        pilot.right_panel_open.set(true);
                    })
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(
                        ui_txt(
                            format!("+{adds}"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::diff_add_text(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    )
                    .child(
                        ui_txt(
                            format!("-{dels}"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::diff_del_text(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    ),
                );
            }
            if is_working {
                pills = pills.child(oarchat_button(
                    "pilot-stop-turn-btn",
                    store.tr("pilotStopTurn"),
                    V::DangerSoft,
                    vp,
                    move || pilot_api::cancel_pilot_turn_action(store),
                ));
            }
            col = col.child(pills);
        }

        if let Some((path, ln)) = steer {
            col = col.child(
                ui_row(8.0)
                    .w_full()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(R::SM))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .justify_between()
                    .child(
                        ui_row(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(tide_icon(I::FileCode, 13.0, P::accent()))
                            .child(
                                ui_txt(
                                    format!("{}: {path}:{ln}", store.tr("pilotSteerBannerPrefix")),
                                    T::CAPTION,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )
                                .font_family(TideFontFamilies::MONO)
                                .truncate(),
                            ),
                    )
                    .child(
                        ui_pressable("pilot-clear-steer", move || pilot.steer_anchor.set(None))
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(R::XS))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(I::Close, 12.0, P::accent())),
                    ),
            );
        }
        col
    });

    let ctx_ring_slot = dynamic(move || {
        let ctx_pct = pilot.detail.with(|opt| {
            opt.as_ref()
                .map(|d| d.workspace.context_used_pct.clamp(0.0, 100.0) as u8)
                .unwrap_or(0)
        });
        oarchat_progress_ring(ctx_pct, 18.0, P::accent(), P::line())
    });

    let send_btn_slot = dynamic(move || {
        let has_pending_perm = pilot.detail.with(|opt| {
            opt.as_ref()
                .is_some_and(|d| d.permissions.iter().any(|p| p.status == "pending"))
        });
        let modal_has_primary = matches!(
            pilot.modal.get(),
            PilotModal::CreateProject | PilotModal::AddHost | PilotModal::ShareChannel { .. }
        );
        let send_variant = if has_pending_perm || modal_has_primary {
            V::Secondary
        } else {
            V::Primary
        };
        oarchat_button(
            "pilot-session-send",
            store.tr("pilotComposerSend"),
            send_variant,
            vp,
            move || pilot_api::send_pilot_prompt_action(store),
        )
    });

    let active_agent_meta_slot = dynamic(move || {
        let active_aid = pilot.active_agent_id.get();
        let detail = pilot.detail.get();
        let ov = pilot.overview.get();
        let Some(d) = detail else {
            return view();
        };
        let ag = d
            .agents
            .iter()
            .find(|a| active_aid.as_deref() == Some(a.id.as_str()))
            .or_else(|| d.agents.first());
        let Some(ag) = ag else {
            return view();
        };
        let model_label = ov
            .as_ref()
            .and_then(|o| {
                o.hosts.iter().find_map(|h| {
                    h.harnesses
                        .iter()
                        .find(|c| c.provider_id == ag.provider)
                        .and_then(|c| {
                            c.effective_model_specs()
                                .into_iter()
                                .find(|m| m.id == ag.model)
                                .map(|m| m.label)
                        })
                })
            })
            .unwrap_or_else(|| {
                if ag.model.is_empty() || ag.model == "default" {
                    oarchat_protocol::format_pilot_provider_name(&ag.provider)
                } else {
                    ag.model.clone()
                }
            });
        let mode_label = if ag.provider == "pi" || ag.agent_mode.is_empty() {
            None
        } else {
            Some(oarchat_protocol::format_pilot_mode_label(&ag.agent_mode))
        };
        let mut bar = ui_row(10.0).w_full().px(px(4.0)).pt(px(2.0)).child(
            ui_row(5.0)
                .child(tide_icon(provider_icon_for(&ag.provider), 12.5, P::ink3()))
                .child(ui_txt(model_label, T::MICRO, FontWeight::MEDIUM, P::ink3()).truncate()),
        );
        if let Some(ml) = mode_label {
            bar = bar.child(
                ui_row(4.0)
                    .child(tide_icon(I::Shield, 11.5, P::ink4()))
                    .child(ui_txt(ml, T::MICRO, FontWeight::NORMAL, P::ink4())),
            );
        }
        bar
    });

    // Stable Session Composer (input NEVER remounts while streaming deltas arrive!)
    let composer_area = view().w_full().items_center().child(
        ui_col(8.0)
            .w_full()
            .max_w(px(760.0))
            .px(px(if compact_mobile { 12.0 } else { 24.0 }))
            .py(px(12.0))
            .child(pre_composer_slot)
            .child(
                ui_col(6.0)
                    .w_full()
                    .p(px(9.0))
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .child(ctx_ring_slot)
                            .child(
                                oarchat_input(
                                    "pilot-session-composer",
                                    pilot.composer_input,
                                    &store.tr("pilotComposerPlaceholder"),
                                    vp,
                                    false,
                                )
                                .flex_1()
                                .on_change(move |v: &str| pilot.composer_input.set(v.to_string()))
                                .on_submit(move |_: &str| {
                                    pilot_api::send_pilot_prompt_action(store)
                                }),
                            )
                            .child(send_btn_slot),
                    )
                    .child(active_agent_meta_slot),
            ),
    );

    ui_col(0.0)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(P::surface())
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .child(stream_body),
        )
        .child(composer_area)
        .child(dynamic(move || {
            if !compact_mobile && pilot.terminal_open.get() {
                render_terminal_drawer(store, false)
            } else {
                view()
            }
        }))
}
