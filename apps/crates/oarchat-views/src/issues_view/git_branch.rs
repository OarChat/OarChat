//! Unified Git Branch Card, Workspace Branch Convention Dialog & Mobile Action Sheet
//! for OarChat Issues (Quiet Precision v5.0).
//!
//! Shared across:
//! - Desktop Triage Docked Properties Column
//! - Desktop Right Inspector (344–364px)
//! - Mobile Issue Detail (390px & 320px·130%)
//! - Centered 2-Tab `Git Branch Rules & Webhooks` Rich Dialog (`IssuesModal::GitWebhooks`)
//! - Mobile `Git Branch Actions` Bottom Sheet (`IssuesModal::MobileSheetGitBranch`)

use crate::issues_api;
use crate::issues_state::{IssuesGitConfigTab, IssuesModal};
use crate::issues_view::copy_to_clipboard_with_toast;
use crate::row_hover_wash;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_BRANCH_FORMAT_KEY_SLUG, ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY,
    ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG, ISSUE_BRANCH_FORMAT_USER_KEY_SLUG, IssueGitBranchConfigDto,
    generate_issue_git_branch,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, OarChatButtonVariant as V, OarChatDialogIconTone, SheetBadgeTone, SheetHeader,
    SheetRow, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, oarchat_action_button,
    oarchat_bottom_sheet_overlay, oarchat_button, oarchat_dialog_esc_hint, oarchat_input,
    oarchat_rich_dialog_reactive, oarchat_switch, oarchat_switch_visual, tide_icon, ui_col,
    ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

const BRANCH_PRESETS: [(&str, &str, &str, &str); 4] = [
    (
        ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG,
        "issuesGitPresetTypeKeySlug",
        "{type}/{key}-{slug}",
        "fix/oar-1-beacon-heartbeat",
    ),
    (
        ISSUE_BRANCH_FORMAT_USER_KEY_SLUG,
        "issuesGitPresetUserKeySlug",
        "{username}/{key}-{slug}",
        "dev/oar-1-beacon-heartbeat",
    ),
    (
        ISSUE_BRANCH_FORMAT_KEY_SLUG,
        "issuesGitPresetKeySlug",
        "{key}-{slug}",
        "oar-1-beacon-heartbeat",
    ),
    (
        ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY,
        "issuesGitPresetTypeKeyOnly",
        "{type}/{key}",
        "fix/oar-1",
    ),
];

/// Unified Quiet Precision Git Branch Card mounted in Triage Properties, Desktop Right Inspector,
/// and Mobile Issue Detail.
pub fn issue_git_branch_card(store: ClientStore, issue_id: Uuid, is_mobile: bool) -> AnyElement {
    let st = store.issues;
    dynamic(move || {
        let Some(iss) = st
            .issues
            .with(|list| list.iter().find(|i| i.id == issue_id).cloned())
        else {
            return view();
        };
        let vp = store.viewport.get();
        let is_admin = store.is_workspace_admin_or_owner();
        let is_guest = store.is_workspace_guest();
        let is_editing = st.branch_editing_issue_id.get() == Some(issue_id);
        let is_custom = iss.git_branch_custom;
        let branch = iss.git_branch.clone();
        let branch_for_copy = branch.clone();
        let branch_for_cmd = branch.clone();
        let branch_for_edit = branch.clone();

        let status_tag = view()
            .flex_shrink_0()
            .px(px(6.5))
            .py(px(1.5))
            .rounded(px(R::FULL))
            .bg(if is_custom {
                P::purple_soft()
            } else {
                P::subtle()
            })
            .border_1()
            .border_color(if is_custom {
                P::purple_border()
            } else {
                P::line()
            })
            .child(ui_txt(
                store.tr(if is_custom {
                    "issuesGitBranchCustomTag"
                } else {
                    "issuesGitBranchAutoTag"
                }),
                10.0,
                FontWeight::SEMIBOLD,
                if is_custom { P::purple() } else { P::ink3() },
            ));

        let mut sec_head = ui_row(6.0).w_full().items_center().justify_between().child(
            ui_row(5.0)
                .items_center()
                .child(tide_icon(I::Code, 12.5, P::ink3()))
                .child(ui_txt(
                    store.tr("issuesGitBranchTitle"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                )),
        );

        if is_mobile {
            sec_head = sec_head.child(status_tag.clone());
        } else if is_admin {
            sec_head = sec_head.child(
                ui_pressable("issues-git-branch-open-rules", move || {
                    issues_api::open_git_integration_modal(store, IssuesGitConfigTab::BranchRules);
                })
                .flex_shrink_0()
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(R::XS))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .hover(|s| s.bg(P::accent_soft_hover()))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(tide_icon(I::Settings, 11.0, P::accent()))
                .child(ui_txt(
                    store.tr("issuesGitBranchConfigBtn"),
                    10.5,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )),
            );
        }

        let card_body = if is_editing {
            let save_branch = move || {
                let raw = st.branch_edit_draft.get_untracked();
                issues_api::update_issue_git_branch(store, issue_id, Some(raw));
            };
            ui_col(8.0)
                .w_full()
                .child(
                    oarchat_input(
                        "issues-git-branch-edit-input",
                        st.branch_edit_draft,
                        &store.tr("issuesGitBranchEditPlaceholder"),
                        vp,
                        false,
                    )
                    .font_family(F::MONO)
                    .on_submit(move |_: &str| save_branch())
                    .w_full(),
                )
                .child(
                    ui_row(6.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_pressable("issues-git-branch-reset-inline", move || {
                                issues_api::update_issue_git_branch(store, issue_id, None);
                            })
                            .px(px(4.0))
                            .py(px(2.0))
                            .rounded(px(R::XS))
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(ui_txt(
                                store.tr("issuesGitBranchResetAuto"),
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::accent(),
                            )),
                        )
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(oarchat_button(
                                    "issues-git-branch-edit-cancel",
                                    store.tr("cancel"),
                                    V::Ghost,
                                    vp,
                                    move || st.branch_editing_issue_id.set(None),
                                ))
                                .child(oarchat_button(
                                    "issues-git-branch-edit-save",
                                    store.tr("issuesSave"),
                                    V::Secondary,
                                    vp,
                                    save_branch,
                                )),
                        ),
                )
        } else if is_mobile {
            let mut foot = ui_row(8.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .child(
                    ui_pressable("issues-m-branch-copy-cmd", move || {
                        copy_to_clipboard_with_toast(
                            store,
                            format!("git checkout -b {branch_for_cmd}"),
                            "issuesGitBranchCopiedCmd",
                        );
                    })
                    .min_h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(tide_icon(I::Terminal, 12.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("issuesGitBranchCopyCmd"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
                );
            if is_admin {
                foot = foot.child(
                    ui_pressable("issues-m-branch-open-rules", move || {
                        issues_api::open_git_integration_modal(
                            store,
                            IssuesGitConfigTab::BranchRules,
                        );
                    })
                    .min_h(px(30.0))
                    .px(px(6.0))
                    .rounded(px(R::XS))
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .child(ui_txt(
                        store.tr("issuesGitBranchConfigBtn"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    ))
                    .child(tide_icon(I::ArrowUpRight, 11.5, P::accent())),
                );
            }

            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(7.0)
                        .w_full()
                        .items_center()
                        .child(
                            view()
                                .flex_1()
                                .min_w(px(0.0))
                                .px(px(9.0))
                                .py(px(7.0))
                                .rounded(px(R::SM))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(
                                    ui_txt(branch, T::MICRO, FontWeight::MEDIUM, P::ink())
                                        .font_family(F::MONO),
                                ),
                        )
                        .child(
                            ui_pressable("issues-m-copy-branch", move || {
                                copy_to_clipboard_with_toast(
                                    store,
                                    branch_for_copy.clone(),
                                    "issuesCopiedBranch",
                                );
                            })
                            .flex_shrink_0()
                            .w(px(38.0))
                            .h(px(38.0))
                            .rounded(px(R::SM))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border())
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Copy,
                                14.5,
                                P::accent(),
                            )),
                        )
                        .child(
                            ui_pressable("issues-m-branch-more", move || {
                                st.modal.set(IssuesModal::MobileSheetGitBranch { issue_id });
                            })
                            .flex_shrink_0()
                            .w(px(38.0))
                            .h(px(38.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::MoreHoriz,
                                15.0,
                                P::ink2(),
                            )),
                        ),
                )
                .child(foot)
        } else {
            let mut action_btns = ui_row(2.0).items_center().child(
                ui_pressable("issues-branch-copy-btn", move || {
                    copy_to_clipboard_with_toast(
                        store,
                        branch_for_copy.clone(),
                        "issuesCopiedBranch",
                    );
                })
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(R::XS))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(P::subtle()))
                .child(tide_icon(I::Copy, 12.0, P::ink3())),
            );
            if !is_guest {
                action_btns = action_btns.child(
                    ui_pressable("issues-branch-edit-btn", move || {
                        batch(|| {
                            st.branch_edit_draft.set(branch_for_edit.clone());
                            st.branch_editing_issue_id.set(Some(issue_id));
                        });
                    })
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(R::XS))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(P::subtle()))
                    .child(tide_icon(I::Edit, 12.0, P::ink3())),
                );
            }

            let mut foot = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .child(
                    ui_pressable("issues-branch-copy-cmd-btn", move || {
                        copy_to_clipboard_with_toast(
                            store,
                            format!("git checkout -b {branch_for_cmd}"),
                            "issuesGitBranchCopiedCmd",
                        );
                    })
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|s| s.bg(P::well()))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(tide_icon(I::Terminal, 11.5, P::ink3()))
                    .child(ui_txt(
                        store.tr("issuesGitBranchCopyCmd"),
                        10.5,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
                );
            if is_custom && !is_guest {
                foot = foot.child(
                    ui_pressable("issues-branch-reset-btn", move || {
                        issues_api::update_issue_git_branch(store, issue_id, None);
                    })
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(R::XS))
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(ui_txt(
                        store.tr("issuesGitBranchResetShort"),
                        10.5,
                        FontWeight::MEDIUM,
                        P::accent(),
                    )),
                );
            }

            ui_col(7.0)
                .w_full()
                .child(
                    ui_row(6.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(status_tag)
                        .child(action_btns),
                )
                .child(
                    view()
                        .w_full()
                        .px(px(8.0))
                        .py(px(6.0))
                        .rounded(px(R::XS))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_txt(branch, T::MICRO, FontWeight::MEDIUM, P::ink())
                                .font_family(F::MONO),
                        ),
                )
                .child(foot)
        };

        let mut card_wrap = ui_col(7.0)
            .test_id("issues-git-branch-card")
            .w_full()
            .child(sec_head)
            .child(
                view()
                    .w_full()
                    .px(px(if is_mobile { 11.0 } else { 9.0 }))
                    .py(px(if is_mobile { 11.0 } else { 9.0 }))
                    .rounded(px(R::MD))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(card_body),
            );
        if let Some(ref pr) = iss.pr_ref
            && !pr.trim().is_empty()
        {
            card_wrap = card_wrap.child(
                ui_row(6.0)
                    .w_full()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(R::SM))
                    .overflow_hidden()
                    .bg(P::green_soft())
                    .border_1()
                    .border_color(P::green_border())
                    .items_center()
                    .justify_between()
                    .child(
                        super::flex_min0(ui_row(5.0).items_center())
                            .child(view().flex_shrink_0().child(tide_icon(
                                I::CheckCircle,
                                12.0,
                                P::green_text(),
                            )))
                            .child(super::trunc_flex(
                                ui_txt(
                                    store.tr_args("issuesGitPrLinked", &[("pr", pr.trim())]),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::green_text(),
                                )
                                .font_family(F::MONO),
                            )),
                    ),
            );
        }
        card_wrap
    })
}

/// 2-Tab Rich Dialog (`Branch format` + `Git Webhooks`) for Workspace Git Integration.
pub fn render_git_integration_dialog(
    store: ClientStore,
    vp: ViewportProfile,
    dismiss: impl Fn() + Copy + 'static,
) -> View {
    let st = store.issues;
    let is_admin = store.is_workspace_admin_or_owner();
    let is_narrow = vp.width < 560.0;
    let name_ref = element_ref();
    let key_ref = element_ref();
    let prefix_ref = element_ref();

    let create_wh = move || {
        name_ref.commit_composition();
        issues_api::create_git_webhook(store);
    };
    let save_rules = move || {
        key_ref.commit_composition();
        prefix_ref.commit_composition();
        issues_api::save_git_branch_config(store);
    };

    let tab_bar = dynamic(move || {
        let active_tab = st.git_cfg_tab.get();
        let wh_count = st.git_webhooks.with(Vec::len);
        ui_row(4.0)
            .w_full()
            .p(px(3.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(git_dialog_tab_btn(
                "issues-git-tab-branch",
                I::Code,
                store.tr("issuesGitTabBranchRules"),
                active_tab == IssuesGitConfigTab::BranchRules,
                move || st.git_cfg_tab.set(IssuesGitConfigTab::BranchRules),
            ))
            .child(git_dialog_tab_btn(
                "issues-git-tab-webhooks",
                I::Webhook,
                format!("{} ({wh_count})", store.tr("issuesGitTabWebhooks")),
                active_tab == IssuesGitConfigTab::Webhooks,
                move || {
                    st.git_cfg_tab.set(IssuesGitConfigTab::Webhooks);
                    if store.is_workspace_admin_or_owner() {
                        issues_api::load_git_webhooks(store);
                    }
                },
            ))
    });

    let tab_body = dynamic(move || {
        let active_tab = st.git_cfg_tab.get();
        if active_tab == IssuesGitConfigTab::Webhooks {
            return ui_col(12.0)
                .w_full()
                .child(ui_txt(
                    store.tr("issuesGitWebhooksDesc"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink2(),
                ))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .child(
                            oarchat_input(
                                "issues-git-wh-name",
                                st.git_webhook_name_draft,
                                &store.tr("issuesGitWebhookNamePlaceholder"),
                                vp,
                                false,
                            )
                            .element_ref(&name_ref)
                            .on_submit(move |_: &str| create_wh())
                            .flex_1(),
                        )
                        .child(dynamic(move || {
                            let busy = st.busy.get();
                            oarchat_action_button(
                                "issues-git-wh-create",
                                Some(I::Plus),
                                store.tr("issuesGitWebhookCreate"),
                                V::Primary,
                                vp,
                                !busy && is_admin,
                                false,
                                false,
                                create_wh,
                            )
                        })),
                )
                .child(when(
                    move || st.last_created_webhook_url.with(Option::is_some),
                    move || {
                        dynamic(move || {
                            let Some(url) = st.last_created_webhook_url.get() else {
                                return view();
                            };
                            let url_copy = url.clone();
                            ui_col(6.0)
                                .w_full()
                                .p(px(10.0))
                                .rounded(px(R::MD))
                                .bg(P::green_soft())
                                .border_1()
                                .border_color(P::green_border())
                                .child(ui_txt(
                                    store.tr("issuesGitWebhookCreatedHint"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::green_text(),
                                ))
                                .child(
                                    ui_pressable("issues-git-wh-copy-new", move || {
                                        copy_to_clipboard_with_toast(
                                            store,
                                            url_copy.clone(),
                                            "issuesGitWebhookCopied",
                                        );
                                    })
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(6.0))
                                    .rounded(px(R::SM))
                                    .bg(P::surface())
                                    .border_1()
                                    .border_color(P::line())
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        ui_txt(url, T::MICRO, FontWeight::MEDIUM, P::ink())
                                            .font_family(F::MONO)
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate(),
                                    )
                                    .child(tide_icon(
                                        I::Copy,
                                        13.0,
                                        P::accent(),
                                    )),
                                )
                        })
                    },
                ))
                .child(dynamic(move || {
                    let list = st.git_webhooks.get();
                    if list.is_empty() {
                        return view().child(ui_txt(
                            store.tr("issuesGitWebhookEmpty"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ));
                    }
                    let mut col = ui_col(6.0).w_full();
                    for wh in list {
                        let wid = wh.id;
                        let wname = wh.name.clone();
                        col = col.child(
                            ui_row(8.0)
                                .w_full()
                                .px(px(10.0))
                                .py(px(8.0))
                                .rounded(px(R::SM))
                                .overflow_hidden()
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .items_center()
                                .justify_between()
                                .child(
                                    super::flex_min0(ui_col(2.0))
                                        .child(
                                            ui_txt(
                                                wh.name,
                                                T::CAPTION,
                                                FontWeight::SEMIBOLD,
                                                P::ink(),
                                            )
                                            .w_full()
                                            .min_w(px(0.0))
                                            .truncate(),
                                        )
                                        .child(ui_txt(
                                            wh.created_at.format("%Y-%m-%d %H:%M").to_string(),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        )),
                                )
                                .child(oarchat_button(
                                    &format!("issues-git-wh-revoke-{wid}"),
                                    store.tr("issuesGitWebhookRevoke"),
                                    V::DangerSoft,
                                    vp,
                                    move || {
                                        st.modal.set(IssuesModal::ConfirmRevokeGitWebhook {
                                            webhook_id: wid,
                                            name: wname.clone(),
                                        });
                                    },
                                )),
                        );
                    }
                    col
                }));
        }

        // Branch Rules Tab
        let selected_fmt = st.git_cfg_format.get();
        let make_preset = |idx: usize| {
            let (fmt_id, label_key, tpl, ex) = BRANCH_PRESETS[idx];
            let active = selected_fmt == fmt_id;
            ui_pressable(&format!("issues-git-preset-{fmt_id}"), move || {
                if is_admin {
                    st.git_cfg_format.set(fmt_id.to_string());
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(R::MD))
            .bg(if active {
                P::accent_soft()
            } else {
                P::surface()
            })
            .border_1()
            .border_color(if active {
                P::accent()
            } else {
                P::line_strong()
            })
            .hover(|s| {
                s.bg(if active {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
            })
            .flex_col()
            .gap(px(3.0))
            .child(
                ui_row(4.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_txt(
                            store.tr(label_key),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                    )
                    .child(if active {
                        tide_icon(I::Check, 12.0, P::accent()).into_element()
                    } else {
                        view().into_element()
                    }),
            )
            .child(
                ui_txt(tpl.to_string(), 10.5, FontWeight::MEDIUM, P::accent())
                    .font_family(F::MONO)
                    .w_full()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(
                ui_txt(ex.to_string(), 10.5, FontWeight::NORMAL, P::ink3())
                    .font_family(F::MONO)
                    .w_full()
                    .min_w(px(0.0))
                    .truncate(),
            )
        };

        let presets_grid = if is_narrow {
            ui_col(7.0)
                .w_full()
                .child(make_preset(0))
                .child(make_preset(1))
                .child(make_preset(2))
                .child(make_preset(3))
        } else {
            ui_col(7.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_stretch()
                        .child(make_preset(0))
                        .child(make_preset(1)),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_stretch()
                        .child(make_preset(2))
                        .child(make_preset(3)),
                )
        };

        let prefix_col_1 = ui_col(4.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(ui_txt(
                        store.tr("issuesGitKeyPrefixLabel"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(ui_txt(
                        store.tr("issuesGitKeyPrefixHint"),
                        10.5,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            )
            .child(
                oarchat_input(
                    "issues-git-key-prefix-input",
                    st.git_cfg_key_prefix,
                    "OAR",
                    vp,
                    false,
                )
                .font_family(F::MONO)
                .element_ref(&key_ref)
                .disabled(!is_admin)
                .w_full(),
            );

        let prefix_col_2 = ui_col(4.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(ui_txt(
                        store.tr("issuesGitDefaultPrefixLabel"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(ui_txt(
                        store.tr("issuesGitDefaultPrefixHint"),
                        10.5,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            )
            .child(
                oarchat_input(
                    "issues-git-default-prefix-input",
                    st.git_cfg_default_prefix,
                    "feat",
                    vp,
                    false,
                )
                .font_family(F::MONO)
                .element_ref(&prefix_ref)
                .disabled(!is_admin)
                .w_full(),
            );

        let prefix_fields = if is_narrow {
            ui_col(8.0).w_full().child(prefix_col_1).child(prefix_col_2)
        } else {
            ui_row(10.0)
                .w_full()
                .items_start()
                .child(prefix_col_1)
                .child(prefix_col_2)
        };

        // Live 3-row preview computed via the exact same protocol generator as backend.
        let live_preview = dynamic(move || {
            let raw_kp = st.git_cfg_key_prefix.get();
            let kp: String = raw_kp
                .trim()
                .chars()
                .filter(|c| c.is_ascii_alphabetic())
                .map(|c| c.to_ascii_uppercase())
                .take(6)
                .collect();
            let eff_kp = if kp.len() >= 2 { kp } else { "OAR".to_string() };
            let preview_cfg = IssueGitBranchConfigDto {
                key_prefix: eff_kp.clone(),
                branch_format: st.git_cfg_format.get(),
                default_prefix: st.git_cfg_default_prefix.get(),
                auto_fix_for_bug: st.git_cfg_auto_fix.get(),
                cjk_key_only: st.git_cfg_cjk_key_only.get(),
            };
            let me_name = store.current_user_name.get_untracked();
            let p_bug = generate_issue_git_branch(
                &preview_cfg,
                &format!("{eff_kp}-1"),
                "Beacon heartbeat retry",
                &["Incident".to_string()],
                Some(&me_name),
            );
            let p_feat = generate_issue_git_branch(
                &preview_cfg,
                &format!("{eff_kp}-14"),
                "Channel tag sync",
                &[],
                Some(&me_name),
            );
            let p_cjk = generate_issue_git_branch(
                &preview_cfg,
                &format!("{eff_kp}-15"),
                "\u{4fee}\u{590d}\u{540c}\u{6b65}\u{7ade}\u{6001}",
                &[],
                Some(&me_name),
            );

            ui_col(6.0)
                .test_id("issues-git-live-preview")
                .w_full()
                .px(px(11.0))
                .py(px(9.0))
                .rounded(px(R::MD))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line_strong())
                .child(ui_txt(
                    store.tr("issuesGitPreviewTitle"),
                    10.5,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                ))
                .child(preview_row(store.tr("issuesGitPreviewBug"), p_bug))
                .child(preview_row(store.tr("issuesGitPreviewFeat"), p_feat))
                .child(preview_row(store.tr("issuesGitPreviewCjk"), p_cjk))
        });

        ui_col(11.0)
            .w_full()
            .child(
                ui_col(6.0)
                    .w_full()
                    .child(
                        ui_row(6.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(ui_txt(
                                store.tr("issuesGitFormatLabel"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("issuesGitFormatHint"),
                                10.5,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    )
                    .child(presets_grid),
            )
            .child(prefix_fields)
            .child(switch_setting_row(
                "issues-git-autofix-switch",
                store.tr("issuesGitAutoFixTitle"),
                store.tr("issuesGitAutoFixDesc"),
                st.git_cfg_auto_fix,
                is_admin,
            ))
            .child(switch_setting_row(
                "issues-git-cjk-switch",
                store.tr("issuesGitCjkKeyOnlyTitle"),
                store.tr("issuesGitCjkKeyOnlyDesc"),
                st.git_cfg_cjk_key_only,
                is_admin,
            ))
            .child(live_preview)
    });

    let body = ui_col(12.0).w_full().child(tab_bar).child(tab_body);

    let footer_actions = dynamic(move || {
        let active_tab = st.git_cfg_tab.get();
        if active_tab == IssuesGitConfigTab::BranchRules {
            ui_row(8.0)
                .items_center()
                .child(oarchat_button(
                    "issues-git-rules-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(oarchat_action_button(
                    "issues-git-rules-save",
                    None,
                    store.tr("issuesGitSaveRules"),
                    V::Primary,
                    vp,
                    is_admin && !st.busy.get(),
                    false,
                    false,
                    save_rules,
                ))
                .into_element()
        } else {
            oarchat_button(
                "issues-git-wh-close",
                store.tr("close"),
                V::Secondary,
                vp,
                dismiss,
            )
            .into_element()
        }
    });

    let footer_leading = if is_admin {
        Some(oarchat_dialog_esc_hint(store.tr("close")).into_element())
    } else {
        Some(
            ui_txt(
                store.tr("issuesGitAdminOnlyHint"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink3(),
            )
            .into_element(),
        )
    };

    oarchat_rich_dialog_reactive(
        "issues-git-webhooks-dialog",
        Some((I::BrandGithub, OarChatDialogIconTone::Accent)),
        store.tr("issuesGitDialogTitle"),
        Some(
            ui_txt(
                store.tr("issuesGitDialogSubtitle"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink3(),
            )
            .into_element(),
        ),
        560.0,
        vp,
        move || !st.busy.get(),
        dismiss,
        body,
        footer_leading,
        footer_actions,
    )
}

/// Mobile Bottom Sheet for single-issue Git Branch Actions (`Copy`, `Copy checkout`, `Edit`, `Reset`, `Workspace Rules`).
pub fn render_mobile_git_branch_sheet(
    store: ClientStore,
    issue_id: Uuid,
    vp: ViewportProfile,
    dismiss: impl Fn() + Copy + 'static,
) -> View {
    let st = store.issues;
    let iss_opt = st
        .issues
        .with_untracked(|list| list.iter().find(|i| i.id == issue_id).cloned());
    let Some(iss) = iss_opt else {
        return view();
    };
    let is_guest = store.is_workspace_guest_untracked();
    let is_admin = store.is_workspace_admin_or_owner();
    let branch_copy = iss.git_branch.clone();
    let branch_cmd = iss.git_branch.clone();
    let branch_edit = iss.git_branch.clone();

    let mut group1 = vec![
        SheetRow::action(
            "issues-m-sheet-branch-copy",
            I::Copy,
            store.tr("issuesGitBranchCopyName"),
            move || {
                copy_to_clipboard_with_toast(store, branch_copy.clone(), "issuesCopiedBranch");
                st.close_modal();
            },
        ),
        SheetRow::action(
            "issues-m-sheet-branch-cmd",
            I::Terminal,
            store.tr("issuesGitBranchCopyCmd"),
            move || {
                copy_to_clipboard_with_toast(
                    store,
                    format!("git checkout -b {branch_cmd}"),
                    "issuesGitBranchCopiedCmd",
                );
                st.close_modal();
            },
        ),
    ];
    if !is_guest {
        group1.push(SheetRow::action(
            "issues-m-sheet-branch-edit",
            I::Edit,
            store.tr("issuesGitBranchEditBtn"),
            move || {
                batch(|| {
                    st.branch_edit_draft.set(branch_edit.clone());
                    st.branch_editing_issue_id.set(Some(issue_id));
                    st.close_modal();
                });
            },
        ));
        if iss.git_branch_custom {
            group1.push(SheetRow::action(
                "issues-m-sheet-branch-reset",
                I::RotateCcw,
                store.tr("issuesGitBranchResetAuto"),
                move || {
                    st.close_modal();
                    issues_api::update_issue_git_branch(store, issue_id, None);
                },
            ));
        }
    }

    let mut spec = BottomSheetSpec::new("issues-mobile-git-branch-sheet")
        .header(SheetHeader::with_icon(
            I::Code,
            SheetBadgeTone::Accent,
            store.tr("issuesGitBranchSheetTitle"),
            Some(iss.git_branch),
            Some("issues-sheet-git-branch-close".into()),
            store.tr("close"),
        ))
        .group(group1);

    if is_admin {
        spec = spec.group(vec![
            SheetRow::action(
                "issues-m-sheet-branch-rules",
                I::Settings,
                store.tr("issuesGitBranchConfigWorkspace"),
                move || {
                    issues_api::open_git_integration_modal(store, IssuesGitConfigTab::BranchRules);
                },
            )
            .with_trailing(store.tr("issuesGitBranchAdminTag")),
        ]);
    }

    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    oarchat_bottom_sheet_overlay(
        Some("issues-sheet-git-branch-bd"),
        Some("issues-sheet-git-branch-scrim"),
        spec,
        vp,
        safe_insets,
        dismiss,
    )
}

fn git_dialog_tab_btn(
    id: &'static str,
    icon: I,
    label: String,
    active: bool,
    on_click: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_click)
        .flex_1()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(R::XS))
        .bg(if active {
            P::surface()
        } else {
            P::transparent()
        })
        .flex_row()
        .items_center()
        .justify_center()
        .gap(px(5.0))
        .child(tide_icon(
            icon,
            12.5,
            if active { P::accent() } else { P::ink3() },
        ))
        .child(ui_txt(
            label,
            T::MICRO,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink3() },
        ))
}

fn switch_setting_row(
    id: &'static str,
    title: String,
    desc: String,
    sig: Signal<bool>,
    enabled: bool,
) -> View {
    ui_row(10.0)
        .w_full()
        .px(px(11.0))
        .py(px(8.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(ui_txt(title, T::CAPTION, FontWeight::SEMIBOLD, P::ink()))
                .child(ui_txt(desc, 11.0, FontWeight::NORMAL, P::ink3())),
        )
        .child(if enabled {
            oarchat_switch(id, sig, |_| {}).into_element()
        } else {
            view()
                .opacity(0.5)
                .child(oarchat_switch_visual(id, sig))
                .into_element()
        })
}

fn preview_row(label: String, branch: String) -> View {
    ui_row(8.0)
        .w_full()
        .overflow_hidden()
        .items_center()
        .justify_between()
        .child(ui_txt(label, 11.0, FontWeight::NORMAL, P::ink3()).flex_shrink_0())
        .child(
            view()
                .flex_shrink_1()
                .min_w(px(0.0))
                .max_w(px(300.0))
                .overflow_hidden()
                .px(px(7.0))
                .py(px(2.5))
                .rounded(px(R::XS))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_txt(branch, 11.0, FontWeight::SEMIBOLD, P::ink())
                        .font_family(F::MONO)
                        .w_full()
                        .min_w(px(0.0))
                        .truncate(),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues_view::dialogs::render_issues_overlays;
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[test]
    fn desktop_branch_card_config_dialog_and_custom_override_flow() {
        #[component]
        fn DesktopGitBranchProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);
            let issue_id = store
                .issues
                .issues
                .with_untracked(|l| l.first().expect("fixture issue").id);

            view()
                .size_full()
                .flex_col()
                .p(px(16.0))
                .child(issue_git_branch_card(store, issue_id, false))
                .child(render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopGitBranchProbe>());
        cfg.viewport = Size::new(Points(720.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start DesktopGitBranchProbe");

        app.wait_for("id:issues-git-branch-card")
            .expect("branch card mounted");
        app.press("id:issues-git-branch-open-rules")
            .expect("open workspace Git branch rules dialog");
        app.wait_for("id:issues-git-webhooks-dialog")
            .expect("Git branch rules dialog mounted");
        app.wait_for("id:issues-git-live-preview")
            .expect("live branch preview mounted");

        app.press("id:issues-git-preset-type_key_only")
            .expect("select key-only branch preset");
        app.press("id:issues-git-rules-save")
            .expect("save updated workspace Git rules");

        // Inline custom branch edit + reset flow
        app.press("id:issues-branch-edit-btn")
            .expect("enter inline branch edit");
        app.wait_for("id:issues-git-branch-edit-input")
            .expect("branch edit input mounted");
        app.press("id:issues-git-branch-edit-save")
            .expect("save custom branch name");
        app.wait_for("id:issues-branch-reset-btn")
            .expect("custom branch shows reset-to-auto button");
        app.press("id:issues-branch-reset-btn")
            .expect("reset custom branch back to workspace rule");
    }

    #[test]
    fn mobile_branch_card_opens_quiet_precision_bottom_sheet() {
        #[component]
        fn MobileGitBranchProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_mobile_light"));
            store.viewport.set(ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);
            let issue_id = store
                .issues
                .issues
                .with_untracked(|l| l.first().expect("fixture issue").id);

            view()
                .size_full()
                .flex_col()
                .p(px(14.0))
                .child(issue_git_branch_card(store, issue_id, true))
                .child(render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileGitBranchProbe>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start MobileGitBranchProbe");

        app.wait_for("id:issues-m-branch-more")
            .expect("mobile branch more button mounted");
        app.press("id:issues-m-branch-more")
            .expect("open mobile branch bottom sheet");
        app.wait_for("id:issues-mobile-git-branch-sheet")
            .expect("mobile Git branch Bottom Sheet mounted");
    }
}
