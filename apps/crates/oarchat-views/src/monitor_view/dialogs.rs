//! Centered Dialogs, Destructive Confirmations & Mobile Action Sheet for OarChat Beacon.
//!
//! Strictly adheres to `DESIGN_SYSTEM.md §7`:
//! - Forms (Add Server, Share Snapshot, Add Probe) & Destructive Confirmations (Remove Server)
//!   use centered `oarchat_dialog_dismissible` / `oarchat_confirm_dialog`.
//! - Mobile action menu uses full-screen `oarchat_bottom_sheet_overlay` with destructive item isolated in its own group.
//! - Zero hardcoded hex/rgba colors, zero raw CJK, `.bounces(false)` on all scrolls.

use crate::monitor_api;
use crate::monitor_state::{MonitorInstallPlatform, MonitorModal};
use crate::state::ClientStore;
use nsh_core::element::ClipboardWrite;
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, OarChatButtonVariant as V, OarChatScrollExt, SheetBadgeTone, SheetHeader,
    SheetRow, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, oarchat_action_button,
    oarchat_bottom_sheet_overlay, oarchat_button, oarchat_dialog_dismissible, oarchat_filter_chip,
    oarchat_input, oarchat_textarea, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};

fn rule_metric_meta(kind: &str) -> (&'static str, &'static str, &'static str) {
    match kind {
        "ram" => ("beaconRuleMetricRam", "%", "90"),
        "disk" => ("beaconRuleMetricDisk", "%", "85"),
        "offline" => ("beaconRuleMetricOffline", "s", "60"),
        "container_restart" => ("beaconRuleMetricContainer", "×", "2"),
        "probe_down" => ("beaconRuleMetricProbeDown", "×", "1"),
        "ssl_expiry" => ("beaconRuleMetricSsl", "d", "14"),
        _ => ("beaconRuleMetricCpu", "%", "85"),
    }
}

fn copy_install_cmd(store: ClientStore, text_val: String) {
    let write = set_clipboard_text(text_val);
    crate::live_api::spawn_app(async move {
        if !matches!(write.await, ClipboardWrite::Failed) {
            store.show_toast(store.tr("beaconCopiedToast"), OpsToastTone::Info);
        }
    });
}

fn strip_shell_control_chars(s: &str) -> String {
    s.chars()
        .filter(|&c| !c.is_control() && !matches!(c, '\u{0085}' | '\u{2028}' | '\u{2029}'))
        .collect()
}

pub(crate) fn posix_shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn build_install_command(
    platform: MonitorInstallPlatform,
    base_url: &str,
    token: &str,
    _name: &str,
) -> String {
    let clean_base = strip_shell_control_chars(base_url.trim())
        .trim_end_matches('/')
        .to_string();
    let clean_token = strip_shell_control_chars(token.trim());
    let base_q = posix_shell_single_quote(&clean_base);
    let token_q = posix_shell_single_quote(&clean_token);
    let script_url_q = posix_shell_single_quote(&format!("{clean_base}/v1/monitor/install.sh"));
    match platform {
        MonitorInstallPlatform::Linux | MonitorInstallPlatform::Macos => {
            format!(
                "curl -fsSL {script_url_q} | OARCHAT_SERVER={base_q} OARCHAT_AGENT_TOKEN={token_q} sudo -E sh"
            )
        }
        MonitorInstallPlatform::Docker => format!(
            "docker run -d --name oarchat-agent --restart unless-stopped --net=host --pid=host -v /:/host:ro -v /var/run/docker.sock:/var/run/docker.sock:ro -e OARCHAT_HOST_ROOT=/host -e OARCHAT_SERVER={base_q} -e OARCHAT_AGENT_TOKEN={token_q} ghcr.io/oarchat/agent:latest"
        ),
    }
}

fn render_group_chips_picker(
    store: ClientStore,
    id_prefix: &'static str,
    group_sig: Signal<String>,
    vp: ViewportProfile,
) -> AnyElement {
    dynamic(move || {
        let group_now = group_sig.get();
        ui_row(6.0)
            .flex_wrap()
            .child(oarchat_filter_chip(
                &format!("{id_prefix}-prod"),
                store.tr("beaconFilterProd"),
                signal(group_now == "prod"),
                vp,
                move || group_sig.set("prod".to_string()),
            ))
            .child(oarchat_filter_chip(
                &format!("{id_prefix}-db"),
                store.tr("beaconFilterDb"),
                signal(group_now == "db"),
                vp,
                move || group_sig.set("db".to_string()),
            ))
            .child(oarchat_filter_chip(
                &format!("{id_prefix}-edge"),
                store.tr("beaconFilterEdge"),
                signal(group_now == "edge"),
                vp,
                move || group_sig.set("edge".to_string()),
            ))
            .child(oarchat_filter_chip(
                &format!("{id_prefix}-other"),
                store.tr("beaconFilterGeneral"),
                signal(group_now == "other"),
                vp,
                move || group_sig.set("other".to_string()),
            ))
    })
}

fn render_scrollable_alert_channel_chips(
    store: ClientStore,
    id_prefix: &'static str,
    ch_sig: Signal<Option<uuid::Uuid>>,
    redacted_state: Option<(Signal<bool>, Signal<bool>)>,
    vp: ViewportProfile,
) -> AnyElement {
    dynamic(move || {
        let channels = store.channels.get();
        let selected_ch = ch_sig.get();
        let has_redacted = redacted_state.is_some_and(|(redacted_sig, _)| redacted_sig.get());
        let is_untouched_redacted =
            has_redacted && redacted_state.is_some_and(|(_, touched_sig)| !touched_sig.get());
        let mut row = ui_row(6.0).flex_wrap();
        if let Some((_, touched_sig)) = redacted_state
            && has_redacted
        {
            row = row.child(oarchat_filter_chip(
                &format!("{id_prefix}-redacted"),
                store.tr("beaconPrivateChannelRedacted"),
                signal(is_untouched_redacted),
                vp,
                move || {
                    batch(|| {
                        touched_sig.set(false);
                        ch_sig.set(None);
                    });
                },
            ));
        }
        row = row.child(oarchat_filter_chip(
            &format!("{id_prefix}-none"),
            store.tr("beaconRuleChannelUnbound"),
            signal(!is_untouched_redacted && selected_ch.is_none()),
            vp,
            move || {
                batch(|| {
                    if let Some((_, touched_sig)) = redacted_state {
                        touched_sig.set(true);
                    }
                    ch_sig.set(None);
                });
            },
        ));
        for ch in channels.iter().filter(|c| !c.is_direct()) {
            let cid = ch.id;
            row = row.child(oarchat_filter_chip(
                &format!("{id_prefix}-{cid}"),
                format!("#{}", ch.name),
                signal(!is_untouched_redacted && selected_ch == Some(cid)),
                vp,
                move || {
                    batch(|| {
                        if let Some((_, touched_sig)) = redacted_state {
                            touched_sig.set(true);
                        }
                        ch_sig.set(Some(cid));
                    });
                },
            ));
        }
        scroll()
            .w_full()
            .max_h(px(140.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .child(row)
    })
}

fn render_destructive_confirm_dialog<F>(
    store: ClientStore,
    dialog_id: &'static str,
    title: &str,
    body_msg: String,
    confirm_label: String,
    vp: ViewportProfile,
    on_confirm: F,
) -> View
where
    F: Fn() + Clone + 'static,
{
    let mon = store.monitor;
    let dismiss = move || mon.close_modal();
    let body = text(body_msg)
        .text_size(px(vp.ui_body_size()))
        .line_height(px(T::scaled_line_height(
            [
                T::BODY_DESKTOP_LINE_HEIGHT_PX,
                T::BODY_MOBILE_LINE_HEIGHT_PX,
            ][vp.is_touch as usize],
            vp.text_scale,
        )))
        .text_color(P::ink2());
    let cancel_ref = element_ref();
    let cancel_id = format!("{dialog_id}-cancel");
    let confirm_id = format!("{dialog_id}-confirm");
    let cbtn = oarchat_button(&cancel_id, store.tr("cancel"), V::Secondary, vp, dismiss)
        .element_ref(&cancel_ref)
        .border_2()
        .border_color(P::selection_border())
        .focus(|s| s.border_color(P::accent()));
    effect(move || cancel_ref.focus());

    let stack_actions = vp.is_compact_overlay() && (vp.width <= 360.0 || vp.text_scale > 1.1);
    let ok_btn = dynamic(move || {
        let busy = mon.busy.get();
        let cb = on_confirm.clone();
        let mut b = oarchat_action_button(
            &confirm_id,
            None,
            confirm_label.clone(),
            V::Danger,
            vp,
            !busy,
            stack_actions,
            false,
            move || {
                if vp.is_touch || cfg!(any(target_os = "ios", target_os = "android")) {
                    nsh_core::prelude::haptic(nsh_core::Haptic::Notification(
                        nsh_core::HapticNotification::Warning,
                    ));
                }
                cb();
            },
        );
        if stack_actions {
            b = b.w_full();
        }
        b
    });
    let footer = if stack_actions {
        ui_col(8.0).w_full().child(ok_btn).child(cbtn.w_full())
    } else {
        ui_row(8.0)
            .w_full()
            .flex_wrap()
            .justify_end()
            .child(cbtn)
            .child(ok_btn)
    };
    oarchat_dialog_dismissible(dialog_id, title, None, vp, || true, dismiss, body, footer)
}

pub fn render_monitor_modal(store: ClientStore) -> AnyElement {
    let layout_key = computed(move || {
        let vf = store.viewport_flags_memo.get();
        let chrome = store.viewport_chrome_memo.get();
        (
            vf.is_touch,
            vf.is_compact_overlay,
            vf.text_scale_pct,
            chrome.controls_side,
        )
    });
    dynamic(move || {
        let is_guest = store.is_workspace_guest();
        let modal = store.monitor.modal.get();
        let is_rot = store.monitor.token_modal_is_rotation.get();
        let (_lk, _loc) = (layout_key.get(), store.locale.get());
        if is_guest {
            store.monitor.clear_for_guest_downgrade();
            return view().key("beacon-modal-none");
        }
        if modal == MonitorModal::None {
            return view().key("beacon-modal-none");
        }
        let vp = store.viewport.get_untracked();
        let key = format!("beacon-modal-{:?}-{is_rot}", std::mem::discriminant(&modal));

        on_key_with(
            "Escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            },
            move |_| {
                if !store.is_escape_consumed_untracked()
                    && store.monitor.modal.get_untracked() != MonitorModal::None
                {
                    store.monitor.close_modal();
                    store.mark_escape_consumed();
                }
            },
        );

        untracked(|| render_modal_content(store, vp, modal)).key(key)
    })
}

fn render_modal_content(store: ClientStore, vp: ViewportProfile, modal: MonitorModal) -> View {
    let mon = store.monitor;
    let dismiss = move || mon.close_modal();

    match modal {
        MonitorModal::None => view().key("beacon-modal-none"),
        MonitorModal::AddNode => {
            let has_token = computed(move || mon.created_token_once.with(Option::is_some));
            let name_ref = element_ref();
            let region_ref = element_ref();
            let body = dynamic(move || {
                if has_token.get() {
                    return dynamic(move || {
                        let Some((node_name, token, base_url)) = mon.created_token_once.get()
                        else {
                            return view().into_element();
                        };
                        let plat = mon.add_platform.get();
                        let cmd = build_install_command(plat, &base_url, &token, &node_name);
                        let cmd_for_copy = cmd.clone();
                        let plat_row = ui_row(6.0)
                            .flex_wrap()
                            .child(oarchat_filter_chip(
                                "beacon-plat-linux",
                                store.tr("beaconInstallLinux"),
                                signal(plat == MonitorInstallPlatform::Linux),
                                vp,
                                move || mon.add_platform.set(MonitorInstallPlatform::Linux),
                            ))
                            .child(oarchat_filter_chip(
                                "beacon-plat-docker",
                                store.tr("beaconInstallDocker"),
                                signal(plat == MonitorInstallPlatform::Docker),
                                vp,
                                move || mon.add_platform.set(MonitorInstallPlatform::Docker),
                            ))
                            .child(oarchat_filter_chip(
                                "beacon-plat-macos",
                                store.tr("beaconInstallMacos"),
                                signal(plat == MonitorInstallPlatform::Macos),
                                vp,
                                move || mon.add_platform.set(MonitorInstallPlatform::Macos),
                            ));

                        let code_box = ui_col(10.0)
                            .w_full()
                            .p(px(12.0))
                            .rounded(px(R::MD))
                            .bg(P::code_surface())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                text(cmd)
                                    .text_size(px(T::CAPTION))
                                    .text_color(P::ink())
                                    .selectable(true),
                            )
                            .child(ui_row(8.0).justify_end().child(oarchat_button(
                                "beacon-copy-install-cmd",
                                store.tr("beaconCopyCommand"),
                                V::Primary,
                                vp,
                                move || copy_install_cmd(store, cmd_for_copy.clone()),
                            )));

                        let mut body_col = ui_col(12.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("beaconInstallTitle"),
                                T::SUBHEAD,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("beaconInstallOnceHint"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink2(),
                            ))
                            .child(plat_row)
                            .child(code_box);
                        if plat == MonitorInstallPlatform::Macos {
                            body_col = body_col.child(ui_txt(
                                store.tr("beaconInstallMacosHint"),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            ));
                        }
                        body_col.into_element()
                    })
                    .into_element();
                }

                // Keep text inputs statically mounted outside reactive channel/chip subscriptions
                // so incoming workspace messages or chip toggles never blur inputs or break IME.
                let group_row =
                    render_group_chips_picker(store, "beacon-grp", mon.add_group_key, vp);
                let ch_row = render_scrollable_alert_channel_chips(
                    store,
                    "beacon-add-ch",
                    mon.add_alert_channel_id,
                    None,
                    vp,
                );

                ui_col(12.0)
                    .w_full()
                    .child(
                        ui_col(5.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("beaconFieldName"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            ))
                            .child(
                                oarchat_input(
                                    "beacon-add-name",
                                    mon.add_name,
                                    &store.tr("beaconFieldNamePlaceholder"),
                                    vp,
                                    false,
                                )
                                .element_ref(&name_ref)
                                .w_full(),
                            ),
                    )
                    .child(
                        ui_col(5.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("beaconFieldRegion"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            ))
                            .child(
                                oarchat_input(
                                    "beacon-add-region",
                                    mon.add_region,
                                    &store.tr("beaconFieldRegionPlaceholder"),
                                    vp,
                                    false,
                                )
                                .element_ref(&region_ref)
                                .w_full(),
                            ),
                    )
                    .child(
                        ui_col(5.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("beaconFieldGroup"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            ))
                            .child(group_row),
                    )
                    .child(
                        ui_col(5.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("beaconFieldAlertChannel"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            ))
                            .child(ch_row),
                    )
                    .into_element()
            });

            let footer = dynamic(move || {
                let has_token = mon.created_token_once.get().is_some();
                let busy = mon.busy.get();
                let mut row = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                    "beacon-add-close",
                    store.tr("close"),
                    V::Secondary,
                    vp,
                    dismiss,
                ));
                if !has_token {
                    row = row.child(oarchat_action_button(
                        "beacon-add-submit",
                        None,
                        store.tr("beaconCreateNodeSubmit"),
                        V::Primary,
                        vp,
                        !busy,
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            region_ref.commit_composition();
                            monitor_api::create_node(store);
                        },
                    ));
                }
                row
            });

            let is_rotation = mon.token_modal_is_rotation.get_untracked();
            let dialog_title = store.tr(if is_rotation {
                "beaconDialogRotateTitle"
            } else {
                "beaconDialogAddTitle"
            });
            let dialog_sub = store.tr(if is_rotation {
                "beaconDialogRotateSubtitle"
            } else {
                "beaconDialogAddSubtitle"
            });
            oarchat_dialog_dismissible(
                "beacon-add-node-dialog",
                &dialog_title,
                Some(&dialog_sub),
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::EditNode { node_id } => {
            let name_ref = element_ref();
            let region_ref = element_ref();
            let group_row =
                render_group_chips_picker(store, "beacon-edit-grp", mon.edit_group_key, vp);
            let ch_row = render_scrollable_alert_channel_chips(
                store,
                "beacon-edit-ch",
                mon.edit_alert_channel_id,
                Some((
                    mon.edit_alert_channel_redacted,
                    mon.edit_alert_channel_touched,
                )),
                vp,
            );
            let body = ui_col(12.0)
                .w_full()
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconFieldName"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input(
                                "beacon-edit-name",
                                mon.edit_name,
                                &store.tr("beaconFieldNamePlaceholder"),
                                vp,
                                false,
                            )
                            .element_ref(&name_ref)
                            .w_full(),
                        ),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconFieldRegion"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input(
                                "beacon-edit-region",
                                mon.edit_region,
                                &store.tr("beaconFieldRegionPlaceholder"),
                                vp,
                                false,
                            )
                            .element_ref(&region_ref)
                            .w_full(),
                        ),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconFieldGroup"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(group_row),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconFieldAlertChannel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(ch_row),
                );

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "beacon-edit-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let nid = node_id.clone();
                    oarchat_action_button(
                        "beacon-edit-submit",
                        None,
                        store.tr("beaconSaveChanges"),
                        V::Primary,
                        vp,
                        !mon.busy.get(),
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            region_ref.commit_composition();
                            monitor_api::update_node(store, nid.clone());
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "beacon-edit-node-dialog",
                &store.tr("beaconDialogEditTitle"),
                None,
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::ConfirmDeleteNode { node_id, node_name } => {
            let msg = store.tr_args("beaconDeleteBody", &[("name", &node_name)]);
            render_destructive_confirm_dialog(
                store,
                "beacon-delete-node-confirm",
                &store.tr("beaconDeleteTitle"),
                msg,
                store.tr("beaconDeleteConfirm"),
                vp,
                move || monitor_api::delete_node(store, node_id.clone(), node_name.clone()),
            )
        }
        MonitorModal::ConfirmRotateToken { node_id, node_name } => {
            let msg = store.tr_args("beaconRotateConfirmBody", &[("name", &node_name)]);
            render_destructive_confirm_dialog(
                store,
                "beacon-rotate-token-confirm",
                &store.tr("beaconRotateConfirmTitle"),
                msg,
                store.tr("beaconRotateConfirmAction"),
                vp,
                move || monitor_api::rotate_node_token(store, node_id.clone(), node_name.clone()),
            )
        }
        MonitorModal::ConfirmDeleteProbe {
            node_id,
            probe_id,
            probe_name,
        } => {
            let msg = store.tr_args("beaconProbeDeleteBody", &[("name", &probe_name)]);
            render_destructive_confirm_dialog(
                store,
                "beacon-delete-probe-confirm",
                &store.tr("beaconProbeDeleteTitle"),
                msg,
                store.tr("beaconProbeDeleteConfirm"),
                vp,
                move || {
                    monitor_api::delete_probe(
                        store,
                        node_id.clone(),
                        probe_id.clone(),
                        probe_name.clone(),
                    )
                },
            )
        }
        MonitorModal::EditRule { rule_id } => {
            let is_create = rule_id.is_none();
            let title_key = if is_create {
                "beaconRuleDialogAddTitle"
            } else {
                "beaconRuleDialogEditTitle"
            };

            let metric_picker = dynamic(move || {
                let cur_kind = mon.rule_metric_kind.get();
                let mut row = ui_row(6.0).flex_wrap();
                for (kind, label_key, def_th, def_dur) in [
                    ("cpu", "beaconRuleMetricCpu", "85", "300"),
                    ("ram", "beaconRuleMetricRam", "90", "300"),
                    ("disk", "beaconRuleMetricDisk", "85", "60"),
                    ("offline", "beaconRuleMetricOffline", "60", "60"),
                    ("container_restart", "beaconRuleMetricContainer", "2", "600"),
                    ("probe_down", "beaconRuleMetricProbeDown", "1", "0"),
                    ("ssl_expiry", "beaconRuleMetricSsl", "14", "0"),
                ] {
                    row = row.child(oarchat_filter_chip(
                        &format!("beacon-rule-kind-{kind}"),
                        store.tr(label_key),
                        signal(cur_kind == kind),
                        vp,
                        move || {
                            if is_create {
                                batch(|| {
                                    mon.rule_metric_kind.set(kind.to_string());
                                    mon.rule_threshold.set(def_th.to_string());
                                    mon.rule_duration_secs.set(def_dur.to_string());
                                });
                            }
                        },
                    ));
                }
                row
            });

            let sev_picker = dynamic(move || {
                let cur_sev = mon.rule_severity.get();
                ui_row(6.0)
                    .flex_wrap()
                    .child(oarchat_filter_chip(
                        "beacon-rule-sev-crit",
                        store.tr("beaconSevCrit"),
                        signal(cur_sev == "crit"),
                        vp,
                        move || mon.rule_severity.set("crit".to_string()),
                    ))
                    .child(oarchat_filter_chip(
                        "beacon-rule-sev-warn",
                        store.tr("beaconSevWarn"),
                        signal(cur_sev == "warn"),
                        vp,
                        move || mon.rule_severity.set("warn".to_string()),
                    ))
                    .child(oarchat_filter_chip(
                        "beacon-rule-sev-info",
                        store.tr("beaconSevInfo"),
                        signal(cur_sev == "info"),
                        vp,
                        move || mon.rule_severity.set("info".to_string()),
                    ))
            });

            let ch_row = render_scrollable_alert_channel_chips(
                store,
                "beacon-rule-ch",
                mon.rule_channel_id,
                (!is_create).then_some((mon.rule_channel_redacted, mon.rule_channel_touched)),
                vp,
            );

            let name_ref = element_ref();
            let threshold_ref = element_ref();
            let duration_ref = element_ref();
            let cooldown_ref = element_ref();

            let mut body = ui_col(10.0).w_full().child(
                ui_col(5.0)
                    .w_full()
                    .child(ui_txt(
                        store.tr("beaconRuleNameLabel"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    ))
                    .child(
                        oarchat_input(
                            "beacon-rule-name",
                            mon.rule_name,
                            &store.tr("beaconRuleNamePlaceholder"),
                            vp,
                            false,
                        )
                        .element_ref(&name_ref)
                        .w_full(),
                    ),
            );
            if is_create {
                body = body.child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconRuleMetricLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(metric_picker),
                );
            } else {
                let bound_kind = mon.rule_metric_kind.get_untracked();
                let (bound_lbl_key, _, _) = rule_metric_meta(&bound_kind);
                body = body.child(
                    ui_row(8.0)
                        .test_id("beacon-rule-bound-metric")
                        .w_full()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("beaconRuleBoundMetric"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            view()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent_soft())
                                .child(ui_txt(
                                    store.tr(bound_lbl_key),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                        ),
                );
            }
            body = body
                .child(
                    ui_row(8.0)
                        .w_full()
                        .flex_wrap()
                        .child(
                            ui_col(5.0)
                                .flex_1()
                                .min_w(px(110.0))
                                .child(
                                    text(move || {
                                        let (_, unit, _) =
                                            rule_metric_meta(&mon.rule_metric_kind.get());
                                        store.tr_args(
                                            "beaconRuleThresholdWithUnit",
                                            &[("unit", unit)],
                                        )
                                    })
                                    .text_size(px(T::CAPTION))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(P::ink2()),
                                )
                                .child(
                                    oarchat_input(
                                        "beacon-rule-threshold",
                                        mon.rule_threshold,
                                        "",
                                        vp,
                                        false,
                                    )
                                    .placeholder(move || {
                                        let (_, _, ph) =
                                            rule_metric_meta(&mon.rule_metric_kind.get());
                                        ph.to_string()
                                    })
                                    .element_ref(&threshold_ref)
                                    .w_full(),
                                ),
                        )
                        .child(
                            ui_col(5.0)
                                .flex_1()
                                .min_w(px(110.0))
                                .child(ui_txt(
                                    format!("{} (s)", store.tr("beaconRuleDuration")),
                                    T::CAPTION,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(
                                    oarchat_input(
                                        "beacon-rule-duration",
                                        mon.rule_duration_secs,
                                        "300",
                                        vp,
                                        false,
                                    )
                                    .element_ref(&duration_ref)
                                    .w_full(),
                                ),
                        )
                        .child(
                            ui_col(5.0)
                                .flex_1()
                                .min_w(px(110.0))
                                .child(ui_txt(
                                    store.tr("beaconRuleCooldownLabel"),
                                    T::CAPTION,
                                    FontWeight::SEMIBOLD,
                                    P::ink2(),
                                ))
                                .child(
                                    oarchat_input(
                                        "beacon-rule-cooldown",
                                        mon.rule_cooldown_secs,
                                        "900",
                                        vp,
                                        false,
                                    )
                                    .element_ref(&cooldown_ref)
                                    .w_full(),
                                ),
                        ),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconRuleSeverityLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(sev_picker),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconRuleChannelLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(ch_row),
                );

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "beacon-rule-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let rid = rule_id.clone();
                    oarchat_action_button(
                        "beacon-rule-submit",
                        None,
                        store.tr("beaconSaveChanges"),
                        V::Primary,
                        vp,
                        !mon.busy.get(),
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            threshold_ref.commit_composition();
                            duration_ref.commit_composition();
                            cooldown_ref.commit_composition();
                            monitor_api::save_alert_rule(store, rid.clone());
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "beacon-edit-rule-dialog",
                &store.tr(title_key),
                None,
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::ConfirmDeleteRule { rule_id, rule_name } => {
            let msg = store.tr_args("beaconRuleDeleteBody", &[("name", &rule_name)]);
            render_destructive_confirm_dialog(
                store,
                "beacon-delete-rule-confirm",
                &store.tr("beaconRuleDeleteTitle"),
                msg,
                store.tr("beaconRuleDeleteConfirm"),
                vp,
                move || monitor_api::delete_alert_rule(store, rule_id.clone(), rule_name.clone()),
            )
        }
        MonitorModal::ShareChannel { node_id } => {
            let ch_picker = dynamic(move || {
                let channels = store.channels.get();
                let selected_ch = mon.share_channel_id.get();
                let eligible: Vec<_> = channels.iter().filter(|c| !c.is_direct()).collect();
                if eligible.is_empty() {
                    return view()
                        .w_full()
                        .py(px(16.0))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .items_center()
                        .child(ui_txt(
                            store.tr("beaconShareChannelsEmpty"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ))
                        .into_element();
                }
                let mut ch_list = ui_col(4.0).w_full();
                for ch in eligible {
                    let cid = ch.id;
                    let is_sel = selected_ch == Some(cid);
                    ch_list = ch_list.child(
                        ui_pressable(&format!("beacon-share-ch-{cid}"), move || {
                            mon.share_channel_id.set(Some(cid));
                        })
                        .w_full()
                        .min_h(px(if vp.is_touch { 44.0 } else { 34.0 }))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .border_1()
                        .bg(if is_sel {
                            P::accent_soft()
                        } else {
                            P::surface()
                        })
                        .border_color(if is_sel {
                            P::accent_border()
                        } else {
                            P::line()
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(tide_icon(
                            I::Hash,
                            14.0,
                            if is_sel { P::accent() } else { P::ink3() },
                        ))
                        .child(ui_txt(
                            ch.name.clone(),
                            T::SUBHEAD,
                            if is_sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if is_sel { P::accent() } else { P::ink() },
                        )),
                    );
                }
                scroll()
                    .w_full()
                    .max_h(px(180.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(ch_list)
                    .into_element()
            });

            // Keep `beacon-share-note` statically mounted outside the channel-list `dynamic`
            // so workspace message updates never unmount the input or interrupt IME composition.
            let note_ref = element_ref();
            let body = ui_col(12.0)
                .w_full()
                .child(ui_txt(
                    store.tr("beaconShareChannelLabel"),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(ch_picker)
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconShareNoteLabel"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_textarea(
                                "beacon-share-note",
                                mon.share_note,
                                &store.tr("beaconShareNotePlaceholder"),
                                vp,
                                64.0,
                                140.0,
                            )
                            .element_ref(&note_ref)
                            .w_full(),
                        ),
                );

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "beacon-share-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let nid = node_id.clone();
                    oarchat_action_button(
                        "beacon-share-submit",
                        None,
                        store.tr("beaconShareSubmit"),
                        V::Primary,
                        vp,
                        !mon.busy.get(),
                        false,
                        false,
                        move || {
                            note_ref.commit_composition();
                            monitor_api::share_card_to_channel(store, nid.clone());
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "beacon-share-channel-dialog",
                &store.tr("beaconShareTitle"),
                None,
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::AddProbe { node_id } => {
            let kind_row = dynamic(move || {
                let k = mon.probe_kind.get();
                ui_row(6.0)
                    .child(oarchat_filter_chip(
                        "beacon-probe-https",
                        "HTTP / HTTPS",
                        signal(k == "https"),
                        vp,
                        move || mon.probe_kind.set("https".to_string()),
                    ))
                    .child(oarchat_filter_chip(
                        "beacon-probe-tcp",
                        "TCP",
                        signal(k == "tcp"),
                        vp,
                        move || mon.probe_kind.set("tcp".to_string()),
                    ))
            });
            // Keep inputs outside reactive `probe_kind` dynamic so toggling chips never unmounts inputs,
            // while driving `beacon-probe-target`'s placeholder reactively from `mon.probe_kind`.
            let name_ref = element_ref();
            let target_ref = element_ref();
            let body = ui_col(12.0)
                .w_full()
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconProbeName"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input(
                                "beacon-probe-name",
                                mon.probe_name,
                                &store.tr("beaconProbeNamePlaceholder"),
                                vp,
                                false,
                            )
                            .element_ref(&name_ref)
                            .w_full(),
                        ),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconProbeTarget"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            oarchat_input("beacon-probe-target", mon.probe_target, "", vp, false)
                                .placeholder(move || {
                                    if mon.probe_kind.get() == "tcp" {
                                        store.tr("beaconProbeTargetTcpPlaceholder")
                                    } else {
                                        store.tr("beaconProbeTargetHttpsPlaceholder")
                                    }
                                })
                                .element_ref(&target_ref)
                                .w_full(),
                        ),
                )
                .child(
                    ui_col(5.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("beaconProbeKind"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(kind_row),
                );

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "beacon-probe-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let nid = node_id.clone();
                    oarchat_action_button(
                        "beacon-probe-submit",
                        None,
                        store.tr("beaconProbeSubmit"),
                        V::Primary,
                        vp,
                        !mon.busy.get(),
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            target_ref.commit_composition();
                            monitor_api::add_probe(store, nid.clone());
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "beacon-add-probe-dialog",
                &store.tr("beaconProbeDialogTitle"),
                None,
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::MobileNodeSheet { node_id } => {
            let is_admin = store.is_workspace_admin_or_owner();
            let node_opt = mon
                .overview
                .with_untracked(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == node_id).cloned())
                })
                .or_else(|| {
                    mon.node_detail.with_untracked(|det| {
                        det.as_ref()
                            .filter(|d| d.node.id == node_id)
                            .map(|d| d.node.clone())
                    })
                });
            let now = chrono::Utc::now();
            let (node_name, node_region, is_muted) = node_opt
                .as_ref()
                .map(|n| {
                    (
                        n.name.clone(),
                        n.region.clone(),
                        n.muted_until.is_some_and(|m| m > now),
                    )
                })
                .unwrap_or_else(|| (node_id.clone(), String::new(), false));

            let nid_share = node_id.clone();
            let mut primary_rows = vec![SheetRow::action(
                "beacon-mobile-node-sheet-share",
                I::Send,
                store.tr("beaconShareToChannel"),
                move || {
                    let default_ch = store
                        .channels
                        .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id));
                    batch(|| {
                        mon.share_channel_id.set(default_ch);
                        mon.share_note.set(String::new());
                        mon.modal.set(MonitorModal::ShareChannel {
                            node_id: Some(nid_share.clone()),
                        });
                    });
                },
            )];

            if is_admin {
                if let Some(node_for_edit) = node_opt {
                    primary_rows.push(SheetRow::action(
                        "beacon-mobile-node-sheet-edit",
                        I::Edit,
                        store.tr("beaconEditNode"),
                        move || {
                            mon.open_edit_node_modal(&node_for_edit);
                        },
                    ));
                }

                let nid_mute = node_id.clone();
                let nname_mute = node_name.clone();
                primary_rows.push(SheetRow::action(
                    "beacon-mobile-node-sheet-mute",
                    I::BellOff,
                    store.tr(if is_muted {
                        "beaconUnmute"
                    } else {
                        "beaconMute1h"
                    }),
                    move || {
                        mon.close_modal();
                        if is_muted {
                            monitor_api::unmute_node(store, nid_mute.clone(), nname_mute.clone());
                        } else {
                            monitor_api::mute_node_one_hour(
                                store,
                                nid_mute.clone(),
                                nname_mute.clone(),
                            );
                        }
                    },
                ));

                let nid_rot = node_id.clone();
                let nname_rot = node_name.clone();
                primary_rows.push(SheetRow::action(
                    "beacon-mobile-node-sheet-rotate",
                    I::KeyRound,
                    store.tr("beaconRotateToken"),
                    move || {
                        mon.modal.set(MonitorModal::ConfirmRotateToken {
                            node_id: nid_rot.clone(),
                            node_name: nname_rot.clone(),
                        });
                    },
                ));
            }

            let mut spec = BottomSheetSpec::new("beacon-mobile-node-sheet")
                .header(SheetHeader::with_icon(
                    I::Server,
                    SheetBadgeTone::Accent,
                    node_name.clone(),
                    (!node_region.is_empty()).then_some(node_region),
                    Some("beacon-mobile-node-sheet-close".to_string()),
                    store.tr("close"),
                ))
                .group(primary_rows);

            if is_admin {
                let nid_del = node_id.clone();
                let nname_del = node_name.clone();
                spec = spec.group(vec![SheetRow::danger(
                    "beacon-mobile-node-sheet-delete",
                    I::Trash,
                    store.tr("beaconDeleteNode"),
                    move || {
                        mon.modal.set(MonitorModal::ConfirmDeleteNode {
                            node_id: nid_del.clone(),
                            node_name: nname_del.clone(),
                        });
                    },
                )]);
            }

            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("beacon-mobile-node-sheet-backdrop"),
                Some("beacon-mobile-node-sheet-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
    }
}
