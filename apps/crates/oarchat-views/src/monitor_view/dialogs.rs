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
    oarchat_input, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};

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
        MonitorInstallPlatform::Linux => {
            format!("curl -fsSL {script_url_q} | sudo sh -s -- --server {base_q} --token {token_q}")
        }
        MonitorInstallPlatform::Docker => format!(
            "docker run -d --name oarchat-agent --restart unless-stopped --net=host --pid=host -v /:/host:ro -e OARCHAT_SERVER={base_q} -e OARCHAT_AGENT_TOKEN={token_q} ghcr.io/oarchat/agent:latest"
        ),
        MonitorInstallPlatform::Macos => format!(
            "OARCHAT_SERVER={base_q} OARCHAT_AGENT_TOKEN={token_q} oarchat-agent --interval 10"
        ),
    }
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
        let (_lk, _loc) = (layout_key.get(), store.locale.get());
        if is_guest {
            store.monitor.clear_for_guest_downgrade();
            return view().key("beacon-modal-none");
        }
        if modal == MonitorModal::None {
            return view().key("beacon-modal-none");
        }
        let vp = store.viewport.get_untracked();
        let key = format!("beacon-modal-{:?}", std::mem::discriminant(&modal));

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

                        ui_col(12.0)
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
                            .child(code_box)
                            .into_element()
                    })
                    .into_element();
                }

                // Keep text inputs statically mounted outside reactive channel/chip subscriptions
                // so incoming workspace messages or chip toggles never blur inputs or break IME.
                let group_row = dynamic(move || {
                    let group_now = mon.add_group_key.get();
                    ui_row(6.0)
                        .flex_wrap()
                        .child(oarchat_filter_chip(
                            "beacon-grp-prod",
                            store.tr("beaconFilterProd"),
                            signal(group_now == "prod"),
                            vp,
                            move || mon.add_group_key.set("prod".to_string()),
                        ))
                        .child(oarchat_filter_chip(
                            "beacon-grp-db",
                            store.tr("beaconFilterDb"),
                            signal(group_now == "db"),
                            vp,
                            move || mon.add_group_key.set("db".to_string()),
                        ))
                        .child(oarchat_filter_chip(
                            "beacon-grp-edge",
                            store.tr("beaconFilterEdge"),
                            signal(group_now == "edge"),
                            vp,
                            move || mon.add_group_key.set("edge".to_string()),
                        ))
                });

                let ch_row = dynamic(move || {
                    let channels = store.channels.get();
                    let selected_ch = mon.add_alert_channel_id.get();
                    let mut row = ui_row(6.0).flex_wrap().child(oarchat_filter_chip(
                        "beacon-add-ch-none",
                        store.tr("beaconRuleChannelUnbound"),
                        signal(selected_ch.is_none()),
                        vp,
                        move || mon.add_alert_channel_id.set(None),
                    ));
                    for ch in channels.iter().filter(|c| !c.is_direct()).take(5) {
                        let cid = ch.id;
                        row = row.child(oarchat_filter_chip(
                            &format!("beacon-add-ch-{cid}"),
                            format!("#{}", ch.name),
                            signal(selected_ch == Some(cid)),
                            vp,
                            move || mon.add_alert_channel_id.set(Some(cid)),
                        ));
                    }
                    row
                });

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
                        move || monitor_api::create_node(store),
                    ));
                }
                row
            });

            oarchat_dialog_dismissible(
                "beacon-add-node-dialog",
                &store.tr("beaconDialogAddTitle"),
                Some(&store.tr("beaconDialogAddSubtitle")),
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::ConfirmDeleteNode { node_id, node_name } => {
            let msg = store.tr_args("beaconDeleteBody", &[("name", &node_name)]);
            let body = text(msg)
                .text_size(px(vp.ui_body_size()))
                .text_color(P::ink2());
            let cancel_ref = element_ref();
            let cbtn = oarchat_button(
                "beacon-delete-node-confirm-cancel",
                store.tr("cancel"),
                V::Secondary,
                vp,
                dismiss,
            )
            .element_ref(&cancel_ref)
            .border_2()
            .border_color(P::selection_border())
            .focus(|s| s.border_color(P::accent()));
            effect(move || cancel_ref.focus());

            let nid = node_id;
            let nname = node_name;
            let stack_actions =
                vp.is_compact_overlay() && (vp.width <= 360.0 || vp.text_scale > 1.1);
            let ok_btn = dynamic(move || {
                let busy = mon.busy.get();
                let nid_c = nid.clone();
                let nname_c = nname.clone();
                let mut b = oarchat_action_button(
                    "beacon-delete-node-confirm-confirm",
                    None,
                    store.tr("beaconDeleteConfirm"),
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
                        monitor_api::delete_node(store, nid_c.clone(), nname_c.clone());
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
            oarchat_dialog_dismissible(
                "beacon-delete-node-confirm",
                &store.tr("beaconDeleteTitle"),
                None,
                vp,
                || true,
                dismiss,
                body,
                footer,
            )
        }
        MonitorModal::ShareChannel { node_id } => {
            let ch_picker = dynamic(move || {
                let channels = store.channels.get();
                let selected_ch = mon.share_channel_id.get();
                let mut ch_list = ui_col(4.0).w_full();
                for ch in channels.iter().filter(|c| !c.is_direct()).take(12) {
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
                    .oarchat_vertical_scroll(true)
                    .child(ch_list)
            });

            // Keep `beacon-share-note` statically mounted outside the channel-list `dynamic`
            // so workspace message updates never unmount the input or interrupt IME composition.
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
                            oarchat_input(
                                "beacon-share-note",
                                mon.share_note,
                                &store.tr("beaconShareNotePlaceholder"),
                                vp,
                                false,
                            )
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
                        move || monitor_api::share_card_to_channel(store, nid.clone()),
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
            let body = dynamic(move || {
                let k = mon.probe_kind.get();
                let kind_row = ui_row(6.0)
                    .child(oarchat_filter_chip(
                        "beacon-probe-https",
                        "HTTPS",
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
                    ));
                ui_col(12.0)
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
                                    "HTTPS API Health",
                                    vp,
                                    false,
                                )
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
                                oarchat_input(
                                    "beacon-probe-target",
                                    mon.probe_target,
                                    "https://api.example.com/healthz",
                                    vp,
                                    false,
                                )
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
                    )
            });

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
                        move || monitor_api::add_probe(store, nid.clone()),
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
            let (node_name, node_region) = mon
                .overview
                .with_untracked(|ov| {
                    ov.as_ref()
                        .and_then(|o| o.nodes.iter().find(|n| n.id == node_id))
                        .map(|n| (n.name.clone(), n.region.clone()))
                })
                .unwrap_or_else(|| (node_id.clone(), String::new()));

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
                let nid_mute = node_id.clone();
                let nname_mute = node_name.clone();
                primary_rows.push(SheetRow::action(
                    "beacon-mobile-node-sheet-mute",
                    I::BellOff,
                    store.tr("beaconMute1h"),
                    move || {
                        mon.close_modal();
                        monitor_api::mute_node_one_hour(
                            store,
                            nid_mute.clone(),
                            nname_mute.clone(),
                        );
                    },
                ));

                let nid_rot = node_id.clone();
                let nname_rot = node_name.clone();
                primary_rows.push(SheetRow::action(
                    "beacon-mobile-node-sheet-rotate",
                    I::KeyRound,
                    store.tr("beaconRotateToken"),
                    move || {
                        mon.close_modal();
                        monitor_api::rotate_node_token(store, nid_rot.clone(), nname_rot.clone());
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
