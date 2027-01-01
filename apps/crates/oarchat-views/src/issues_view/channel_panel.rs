//! Docked Right Channel Issues Panel (`RightPanel::ChannelIssues`, `364pt` ceramic island).
//!
//! 1:1 visual parity with `RightPanel::ChannelNotebook`:
//! - Scoped strictly to `active_channel_id`.
//! - Enforces 4-Role RBAC: Guests see only non-triage, non-Beacon issues linked to their
//!   invited channel and cannot access global workspace triage/projects.

use crate::issues_api;
use crate::issues_state::{IssuesModal, IssuesNavSection};
use crate::issues_view::{
    open_issue_detail_from_anywhere, priority_pill, status_icon_and_color, status_pill,
};
use crate::state::{ClientStore, RightPanel, WorkspaceAppId};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_PRIORITY_HIGH, ISSUE_STATUS_DONE, ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_TODO,
    ISSUE_STATUS_TRIAGE, UpdateIssueRequest,
};
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    oarchat_action_button, tide_icon, ui_card, ui_col, ui_heading, ui_icon_btn, ui_pressable,
    ui_row, ui_txt,
};

pub fn channel_issues_panel(store: ClientStore) -> View {
    issues_api::hydrate_issues(store, false);
    let st = store.issues;

    let header = dynamic(move || {
        let cid = store.active_channel_id.get();
        let is_guest = store.is_workspace_guest();
        let ch_name = store.channels.with(|chs| {
            chs.iter()
                .find(|c| c.id == cid)
                .map(|c| c.name.clone())
                .unwrap_or_default()
        });

        let mut right = ui_row(4.0).items_center();
        if !is_guest {
            right = right.child(ui_icon_btn(
                "ch-issues-expand-full",
                I::Maximize2,
                14.0,
                28.0,
                R::SM,
                P::ink3(),
                false,
                move || {
                    store.open_workspace_app(WorkspaceAppId::Issues);
                    if !cid.is_nil() {
                        st.active_nav.set(IssuesNavSection::Channel(cid));
                    }
                },
            ));
        }
        right = right.child(ui_icon_btn(
            "ch-issues-close",
            I::Close,
            14.0,
            28.0,
            R::SM,
            P::ink3(),
            false,
            move || store.set_right_panel_adaptive(RightPanel::None),
        ));

        ui_row(8.0)
            .w_full()
            .h(px(52.0))
            .px(px(14.0))
            .items_center()
            .justify_between()
            .border_b_1()
            .border_color(P::line())
            .child(
                super::flex_min0(ui_row(8.0).items_center())
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::Issues, 16.0, P::accent())),
                    )
                    .child(
                        super::flex_min0(ui_col(1.0))
                            .child(
                                ui_heading(
                                    store.tr("issuesChannelPanelTitle"),
                                    T::SUBHEAD,
                                    P::ink(),
                                )
                                .w_full()
                                .min_w(px(0.0))
                                .truncate(),
                            )
                            .child(
                                ui_txt(
                                    if ch_name.is_empty() {
                                        store.tr("issuesChannelPanelSub")
                                    } else {
                                        format!("#{ch_name}")
                                    },
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                )
                                .w_full()
                                .min_w(px(0.0))
                                .truncate(),
                            ),
                    ),
            )
            .child(right)
    });

    let top_cta = dynamic(move || {
        let vp = store.viewport.get();
        let cid = store.active_channel_id.get();
        view()
            .w_full()
            .p(px(12.0))
            .border_b_1()
            .border_color(P::line())
            .child(oarchat_action_button(
                "ch-issues-new-btn",
                Some(I::Plus),
                store.tr("issuesNewBtn"),
                V::Primary,
                vp,
                !cid.is_nil(),
                true,
                false,
                move || {
                    st.prepare_create_draft(
                        String::new(),
                        String::new(),
                        ISSUE_STATUS_TODO,
                        ISSUE_PRIORITY_HIGH,
                        (!cid.is_nil()).then_some(cid),
                        Some("chat".into()),
                        None,
                        None,
                        None,
                        true,
                    );
                    st.modal.set(IssuesModal::CreateIssue);
                },
            ))
    });

    let list_body = dynamic(move || {
        let cid = store.active_channel_id.get();
        let is_guest = store.is_workspace_guest();
        let items = st.issues.with(|list| {
            list.iter()
                .filter(|i| {
                    i.channel_id == Some(cid)
                        && (!is_guest
                            || (i.status != ISSUE_STATUS_TRIAGE
                                && i.source_type.as_deref() != Some("beacon")))
                })
                .cloned()
                .collect::<Vec<_>>()
        });

        let mut col = ui_col(8.0).w_full().p(px(12.0));
        if is_guest {
            col = col.child(
                ui_card(10.0, R::MD)
                    .w_full()
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_row(8.0)
                            .items_start()
                            .child(tide_icon(I::Shield, 14.0, P::ink3()))
                            .child(
                                ui_col(2.0)
                                    .flex_1()
                                    .child(ui_txt(
                                        store.tr("issuesGuest403Title"),
                                        T::MICRO,
                                        FontWeight::SEMIBOLD,
                                        P::ink2(),
                                    ))
                                    .child(ui_txt(
                                        store.tr("issuesGuest403Body"),
                                        T::MICRO,
                                        FontWeight::NORMAL,
                                        P::ink3(),
                                    )),
                            ),
                    ),
            );
        }

        if items.is_empty() {
            col = col.child(
                view()
                    .w_full()
                    .py(px(36.0))
                    .items_center()
                    .justify_center()
                    .child(
                        ui_col(6.0)
                            .items_center()
                            .child(tide_icon(I::Issues, 24.0, P::ink4()))
                            .child(ui_txt(
                                store.tr("issuesChannelPanelEmpty"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            )),
                    ),
            );
            return col;
        }

        for iss in items {
            let id = iss.id;
            let cur_status = iss.status.clone();
            let (st_icon, st_col) = status_icon_and_color(&iss.status);
            let sub_done = iss.subtasks.iter().filter(|s| s.done).count();
            let sub_total = iss.subtasks.len();

            let next_status = match cur_status.as_str() {
                ISSUE_STATUS_TODO => ISSUE_STATUS_IN_PROGRESS,
                ISSUE_STATUS_IN_PROGRESS => ISSUE_STATUS_DONE,
                ISSUE_STATUS_DONE => ISSUE_STATUS_TODO,
                _ => ISSUE_STATUS_IN_PROGRESS,
            };

            let card = ui_card(12.0, R::MD)
                .w_full()
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_col(8.0)
                        .w_full()
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(
                                    ui_row(6.0)
                                        .items_center()
                                        .child(
                                            ui_pressable(
                                                &format!("ch-issue-cycle-{}", iss.key),
                                                move || {
                                                    issues_api::update_issue_fields(
                                                        store,
                                                        id,
                                                        UpdateIssueRequest {
                                                            status: Some(next_status.into()),
                                                            ..Default::default()
                                                        },
                                                        false,
                                                    );
                                                },
                                            )
                                            .w(px(22.0))
                                            .h(px(22.0))
                                            .rounded(px(R::XS))
                                            .items_center()
                                            .justify_center()
                                            .hover(|s| s.bg(P::subtle()))
                                            .child(tide_icon(st_icon, 14.0, st_col)),
                                        )
                                        .child(ui_txt(
                                            iss.key.clone(),
                                            T::MICRO,
                                            FontWeight::SEMIBOLD,
                                            P::ink3(),
                                        ))
                                        .child(status_pill(store, &iss.status)),
                                )
                                .child(priority_pill(store, &iss.priority)),
                        )
                        .child(
                            ui_pressable(&format!("ch-issue-open-{}", iss.key), move || {
                                open_issue_detail_from_anywhere(store, id);
                            })
                            .w_full()
                            .child(ui_txt(
                                iss.title.clone(),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )),
                        )
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(ui_txt(
                                    iss.assignee_name
                                        .clone()
                                        .unwrap_or_else(|| store.tr("issuesUnassigned")),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                ))
                                .child(if sub_total > 0 {
                                    ui_txt(
                                        format!("{sub_done}/{sub_total}"),
                                        T::MICRO,
                                        FontWeight::MEDIUM,
                                        P::ink3(),
                                    )
                                } else {
                                    ui_txt(String::new(), T::MICRO, FontWeight::NORMAL, P::ink3())
                                }),
                        ),
                );
            col = col.child(card);
        }
        col
    });

    view()
        .test_id("right-panel-channel-issues")
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(header)
        .child(top_cta)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(list_body),
        )
}
