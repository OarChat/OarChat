//! Mobile Hub Level-2 & Level-3 Screens for OarChat Issues (iOS / Android / Compact Web).
//!
//! Quiet Precision Mobile Guarantees:
//! - Touch targets `>= 44pt`, safe-area aware top/bottom insets.
//! - Top-right `+ New` is the SOLE solid `V::Primary` CTA; Triage card actions use calm
//!   `accent_soft` / secondary ceramic surfaces.
//! - Property edits open native Bottom Sheets (`oarchat_bottom_sheet_overlay`).
//! - Destructive Delete uses centered `oarchat_confirm_dialog` (`destr: true`).
//! - Every `scroll()` chains `.bounces(false)`.

use crate::issues_api;
use crate::issues_state::{
    IssuesModal, MobileIssuesTab, TriageSort, TriageSourceFilter, is_issue_snoozed_triage,
};
use crate::issues_view::activity::{
    ActivitySurfaceMode, issues_activity_section, issues_comment_composer,
};
use crate::issues_view::git_branch::issue_git_branch_card;
use crate::issues_view::projects::render_mobile_projects_tab;
use crate::issues_view::{
    cycle_countdown_label, filter_triage_issues_for_mobile, find_similar_issue_for_triage,
    format_relative_short, jump_to_channel, jump_to_issue_source, label_tone_color,
    priority_label_key, priority_signal_icon, quiet_label_chip_for, render_cycle_burnup_svg,
    resolved_active_cycle, resolved_label_tone, source_badge, source_micro_tag,
    status_icon_and_color, status_pill, triage_source_counts,
};
use crate::state::ClientStore;
use chrono::Utc;
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_PRIORITY_HIGH, ISSUE_PRIORITY_URGENT, ISSUE_STATUS_DONE, ISSUE_STATUS_IN_PROGRESS,
    ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE, IssueDto, UpdateIssueRequest,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    motion_reduced, oarchat_action_button, oarchat_button, oarchat_input, oarchat_search_input,
    spring_control, tide_icon, ui_card, ui_col, ui_eyebrow, ui_heading, ui_icon_btn, ui_pressable,
    ui_row, ui_txt,
};
use uuid::Uuid;

pub fn issues_mobile_list_screen(store: ClientStore) -> View {
    issues_api::hydrate_issues(store, false);
    let st = store.issues;
    let vp_now = store.viewport.get_untracked();

    let top_bar = dynamic(move || {
        let vp = store.viewport.get();
        let top_pad = store.viewport_chrome_memo.get().safe_top;
        let active_proj_id = st.mobile_project_id.get();
        let active_ch_id = st.mobile_channel_filter.get();
        let cur_tab = st.mobile_tab.get();
        let title_text = if let Some(pid) = active_proj_id {
            st.projects
                .with(|ps| ps.iter().find(|p| p.id == pid).map(|p| p.name.clone()))
                .unwrap_or_else(|| store.tr("issuesProjects"))
        } else if let Some(cid) = active_ch_id {
            store
                .channels
                .with(|chs| {
                    chs.iter()
                        .find(|c| c.id == cid)
                        .map(|c| format!("#{}", c.name))
                })
                .unwrap_or_else(|| store.tr("issuesTitle"))
        } else {
            match cur_tab {
                MobileIssuesTab::Triage => store.tr("issuesTriage"),
                MobileIssuesTab::MyIssues => store.tr("issuesMyIssues"),
                MobileIssuesTab::AllIssues => store.tr("issuesAllIssues"),
                MobileIssuesTab::ActiveCycle => store.tr("issuesActiveCycle"),
                MobileIssuesTab::Projects => store.tr("issuesProjects"),
            }
        };

        let on_projects_root = cur_tab == MobileIssuesTab::Projects
            && active_proj_id.is_none()
            && active_ch_id.is_none()
            && !store.is_workspace_guest();

        let mut right_actions = ui_row(6.0).flex_shrink_0().items_center();
        if let Some(pid) = active_proj_id
            && !store.is_workspace_guest()
        {
            right_actions = right_actions.child(ui_icon_btn(
                "issues-mobile-proj-detail-more",
                I::MoreHoriz,
                18.0,
                40.0,
                R::FULL,
                P::ink2(),
                false,
                move || {
                    st.modal
                        .set(IssuesModal::MobileSheetProjectActions { project_id: pid });
                },
            ));
        }
        right_actions = right_actions.child(if on_projects_root {
            oarchat_action_button(
                "issues-mobile-new-project-btn",
                Some(I::Plus),
                store.tr("issuesNewProject"),
                V::Primary,
                vp,
                true,
                false,
                true,
                move || {
                    st.prepare_create_project_draft();
                    st.modal
                        .set(IssuesModal::MobileProjectForm { project_id: None });
                },
            )
        } else {
            oarchat_action_button(
                "issues-mobile-new-btn",
                Some(I::Plus),
                store.tr("issuesNewBtn"),
                V::Primary,
                vp,
                true,
                false,
                true,
                move || {
                    let default_ch = st.mobile_channel_filter.get_untracked().or_else(|| {
                        if store.is_workspace_guest_untracked() {
                            store.channels.with_untracked(|chs| {
                                chs.iter().find(|c| !c.is_direct()).map(|c| c.id)
                            })
                        } else {
                            None
                        }
                    });
                    let default_status = if st.mobile_tab.get_untracked() == MobileIssuesTab::Triage
                        && st.mobile_project_id.get_untracked().is_none()
                        && st.mobile_channel_filter.get_untracked().is_none()
                        && !store.is_workspace_guest_untracked()
                    {
                        ISSUE_STATUS_TRIAGE
                    } else {
                        ISSUE_STATUS_TODO
                    };
                    st.prepare_create_draft(
                        String::new(),
                        String::new(),
                        default_status,
                        ISSUE_PRIORITY_HIGH,
                        default_ch,
                        None,
                        None,
                        None,
                        None,
                        false,
                    );
                    if st.mobile_tab.get_untracked() == MobileIssuesTab::ActiveCycle
                        && default_status != ISSUE_STATUS_TRIAGE
                    {
                        st.draft_cycle_id
                            .set(resolved_active_cycle(store).map(|c| c.id));
                    }
                    if let Some(pid) = st.mobile_project_id.get_untracked() {
                        st.draft_project_id.set(Some(pid));
                    }
                    st.modal.set(IssuesModal::MobileQuickCreate);
                },
            )
        });

        ui_row(8.0)
            .w_full()
            .pt(px(top_pad + 8.0))
            .pb(px(10.0))
            .px(px(10.0))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                super::flex_min0(ui_row(4.0).items_center())
                    .child(
                        ui_icon_btn(
                            "issues-mobile-back",
                            I::ArrowLeft,
                            18.0,
                            40.0,
                            R::FULL,
                            P::ink(),
                            false,
                            move || {
                                if st.mobile_project_id.get_untracked().is_some() {
                                    st.mobile_project_id.set(None);
                                } else if st.mobile_channel_filter.get_untracked().is_some() {
                                    st.mobile_channel_filter.set(None);
                                } else {
                                    store.step_back_workspace_app();
                                }
                            },
                        )
                        .flex_shrink_0(),
                    )
                    .child(
                        ui_pressable("issues-mobile-view-switcher", move || {
                            st.modal.set(IssuesModal::MobileSheetNavSwitcher);
                        })
                        .flex_shrink_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .h(px(34.0))
                        .px(px(9.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(super::trunc_shrink(ui_heading(
                            title_text,
                            T::SUBHEAD,
                            P::ink(),
                        )))
                        .child(view().flex_shrink_0().child(tide_icon(
                            I::ChevronDown,
                            12.0,
                            P::ink3(),
                        ))),
                    ),
            )
            .child(right_actions)
    });

    let search_strip = ui_row(8.0)
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .bg(P::canvas())
        .items_center()
        .child(view().flex_1().min_w(px(0.0)).child(oarchat_search_input(
            "issues-mobile-search",
            Some("issues-mobile-search-clear"),
            st.mobile_search_query,
            &store.tr("issuesSearchPlaceholder"),
            vp_now,
        )))
        .child(when(
            move || {
                st.mobile_tab.get() == MobileIssuesTab::Triage
                    && st.mobile_project_id.get().is_none()
                    && st.mobile_channel_filter.get().is_none()
                    && !store.is_workspace_guest()
            },
            move || {
                let has_sec = computed(move || {
                    st.filter_priority.get().as_deref() == Some(ISSUE_PRIORITY_URGENT)
                        || st.triage_unassigned_only.get()
                        || st.triage_show_snoozed.get()
                });
                ui_pressable("issues-m-triage-filter-btn", move || {
                    st.modal.set(IssuesModal::MobileTriageFilters);
                })
                .relative()
                .flex_shrink_0()
                .w(px(40.0))
                .h(px(40.0))
                .rounded(px(R::MD))
                .bg(move || {
                    if has_sec.get() {
                        P::accent_soft()
                    } else {
                        P::surface()
                    }
                })
                .border_1()
                .border_color(move || {
                    if has_sec.get() {
                        P::accent_border()
                    } else {
                        P::line()
                    }
                })
                .items_center()
                .justify_center()
                .child(tide_icon(I::Sliders, 16.0, move || {
                    if has_sec.get() {
                        P::accent()
                    } else {
                        P::ink2()
                    }
                }))
                .child(when(
                    move || has_sec.get(),
                    move || {
                        view()
                            .absolute()
                            .top(px(6.0))
                            .right(px(6.0))
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::accent())
                    },
                ))
            },
        ));

    let tabs_strip = dynamic(move || {
        if st.mobile_project_id.get().is_some() || st.mobile_channel_filter.get().is_some() {
            return view().into_element();
        }
        let cur = st.mobile_tab.get();
        let tr_cnt = st.triage_count();
        let tab_pill = |id: &str, label: String, tab: MobileIssuesTab, badge: Option<u32>| {
            let active = cur == tab;
            let mut p = ui_pressable(id, move || {
                st.mobile_tab.set(tab);
                st.mobile_project_id.set(None);
                st.mobile_channel_filter.set(None);
            })
            .flex_shrink_0()
            .min_h(px(34.0))
            .px(px(11.0))
            .rounded(px(R::FULL))
            .bg(if active { P::ink() } else { P::surface() })
            .border_1()
            .border_color(if active { P::ink() } else { P::line() })
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(ui_txt(
                label,
                T::CAPTION,
                FontWeight::SEMIBOLD,
                if active { P::on_ink() } else { P::ink2() },
            ));
            if let Some(n) = badge.filter(|&n| n > 0) {
                p = p.child(
                    view()
                        .px(px(5.0))
                        .py(px(1.0))
                        .rounded(px(R::FULL))
                        .bg(if active { P::amber() } else { P::amber_soft() })
                        .child(ui_txt(
                            n.to_string(),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            if active {
                                P::on_brand()
                            } else {
                                P::amber_text()
                            },
                        )),
                );
            }
            p
        };

        scroll()
            .test_id("issues-m-tabs-scroll")
            .w_full()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .scrollbar(nsh_core::ScrollbarSetting::Hidden)
            .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
            .child(
                ui_row(6.0)
                    .px(px(14.0))
                    .pb(px(10.0))
                    .child(tab_pill(
                        "issues-m-tab-triage",
                        store.tr("issuesTriage"),
                        MobileIssuesTab::Triage,
                        Some(tr_cnt),
                    ))
                    .child(tab_pill(
                        "issues-m-tab-mine",
                        store.tr("issuesMobileTabMineShort"),
                        MobileIssuesTab::MyIssues,
                        None,
                    ))
                    .child(tab_pill(
                        "issues-m-tab-all",
                        store.tr("issuesMobileTabAllShort"),
                        MobileIssuesTab::AllIssues,
                        None,
                    ))
                    .child(tab_pill(
                        "issues-m-tab-cycle",
                        store.tr("issuesMobileTabCycleShort"),
                        MobileIssuesTab::ActiveCycle,
                        None,
                    ))
                    .child(tab_pill(
                        "issues-m-tab-projects",
                        store.tr("issuesMobileTabRoadmapShort"),
                        MobileIssuesTab::Projects,
                        None,
                    )),
            )
            .into_element()
    });

    let body = dynamic(move || {
        let tab = st.mobile_tab.get();
        let q = st.mobile_search_query.get().trim().to_ascii_lowercase();
        let me_id = store.current_user_id.get();
        let proj_filter = st.mobile_project_id.get();
        let ch_filter = st.mobile_channel_filter.get();
        let active_cyc_meta = resolved_active_cycle(store);
        let active_cyc = active_cyc_meta.as_ref().map(|c| c.id);
        let bottom_pad = store.viewport_chrome_memo.get().safe_bottom + 24.0;
        if store.is_workspace_guest()
            && ch_filter.is_none()
            && matches!(tab, MobileIssuesTab::Triage | MobileIssuesTab::Projects)
        {
            return ui_col(10.0).w_full().px(px(14.0)).pb(px(bottom_pad)).child(
                ui_card(16.0, R::MD)
                    .w_full()
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_col(8.0)
                            .items_center()
                            .child(tide_icon(I::Lock, 22.0, P::amber_text()))
                            .child(ui_heading(
                                store.tr("issuesGuest403Title"),
                                T::SUBHEAD,
                                P::ink(),
                            ))
                            .child(ui_txt(
                                store.tr("issuesGuest403Body"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink2(),
                            )),
                    ),
            );
        }

        if tab == MobileIssuesTab::Projects && proj_filter.is_none() && ch_filter.is_none() {
            return render_mobile_projects_tab(store, bottom_pad);
        }

        let mobile_label_filter = st
            .filter_label
            .get()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty());
        let mobile_prio_filter = st.filter_priority.get();
        let mobile_mine_only = st.filter_mine_only.get();

        let mut items: Vec<IssueDto> =
            if tab == MobileIssuesTab::Triage && proj_filter.is_none() && ch_filter.is_none() {
                filter_triage_issues_for_mobile(store)
            } else {
                st.issues.with(|list| {
                    list.iter()
                        .filter(|iss| {
                            let tab_ok = if let Some(pid) = proj_filter {
                                iss.project_id == Some(pid) && iss.status != ISSUE_STATUS_TRIAGE
                            } else if let Some(cid) = ch_filter {
                                iss.channel_id == Some(cid) && iss.status != ISSUE_STATUS_TRIAGE
                            } else {
                                match tab {
                                    MobileIssuesTab::Triage => iss.status == ISSUE_STATUS_TRIAGE,
                                    MobileIssuesTab::MyIssues => {
                                        iss.status != ISSUE_STATUS_TRIAGE
                                            && me_id.is_some()
                                            && iss.assignee_id == me_id
                                    }
                                    MobileIssuesTab::AllIssues => iss.status != ISSUE_STATUS_TRIAGE,
                                    MobileIssuesTab::ActiveCycle => {
                                        iss.status != ISSUE_STATUS_TRIAGE
                                            && active_cyc.is_some()
                                            && iss.cycle_id == active_cyc
                                    }
                                    MobileIssuesTab::Projects => iss.status != ISSUE_STATUS_TRIAGE,
                                }
                            };
                            if !tab_ok {
                                return false;
                            }
                            if let Some(ref p) = mobile_prio_filter
                                && &iss.priority != p
                            {
                                return false;
                            }
                            if mobile_mine_only && me_id.is_some() && iss.assignee_id != me_id {
                                return false;
                            }
                            if let Some(ref lb_q) = mobile_label_filter
                                && !iss
                                    .labels
                                    .iter()
                                    .any(|lb| lb.trim().to_ascii_lowercase() == *lb_q)
                            {
                                return false;
                            }
                            if !q.is_empty() {
                                let hay =
                                    format!("{} {} {}", iss.key, iss.title, iss.labels.join(" "))
                                        .to_ascii_lowercase();
                                if !hay.contains(&q) {
                                    return false;
                                }
                            }
                            true
                        })
                        .cloned()
                        .collect()
                })
            };

        let mut col = ui_col(10.0).w_full().px(px(14.0)).pb(px(bottom_pad));
        if tab == MobileIssuesTab::Triage && proj_filter.is_none() && ch_filter.is_none() {
            let cur_src = st.triage_source_filter.get();
            let (cnt_all, cnt_beacon, cnt_support, cnt_chat) = triage_source_counts(store);
            let first_triage_id = items.first().map(|i| i.id);
            let urgent_on = st.filter_priority.get().as_deref() == Some(ISSUE_PRIORITY_URGENT);
            let unass_on = st.triage_unassigned_only.get();
            let snoozed_on = st.triage_show_snoozed.get();

            // Full-fit equal-width 4-cell segmented source rail — ZERO right-edge overflow even at 320px!
            let mut seg = ui_row(2.0)
                .test_id("issues-m-triage-filter-strip")
                .w_full()
                .p(px(2.5))
                .rounded(px(R::MD))
                .bg(P::well())
                .border_1()
                .border_color(P::line())
                .items_center();
            for (cid, lbl_key, cnt, variant) in [
                (
                    "issues-m-triage-src-all",
                    "issuesTriageFilterAll",
                    cnt_all,
                    TriageSourceFilter::All,
                ),
                (
                    "issues-m-triage-src-beacon",
                    "issuesTriageFilterBeaconShort",
                    cnt_beacon,
                    TriageSourceFilter::Beacon,
                ),
                (
                    "issues-m-triage-src-support",
                    "issuesTriageFilterSupportShort",
                    cnt_support,
                    TriageSourceFilter::Support,
                ),
                (
                    "issues-m-triage-src-chat",
                    "issuesTriageFilterChatShort",
                    cnt_chat,
                    TriageSourceFilter::Chat,
                ),
            ] {
                let active = cur_src == variant;
                let mut tab_btn = ui_pressable(cid, move || st.triage_source_filter.set(variant))
                    .flex_auto()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .min_h(px(32.0))
                    .px(px(4.0))
                    .rounded(px(R::SM))
                    .bg(if active {
                        P::surface()
                    } else {
                        P::transparent()
                    })
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(2.5))
                    .child(super::trunc_shrink(ui_txt(
                        store.tr(lbl_key),
                        T::MICRO,
                        if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if active {
                            P::ink()
                        } else if cnt == 0 {
                            P::ink4()
                        } else {
                            P::ink3()
                        },
                    )));
                if cnt > 0 {
                    tab_btn = tab_btn.child(
                        ui_txt(
                            cnt.to_string(),
                            10.0,
                            FontWeight::SEMIBOLD,
                            if active { P::accent() } else { P::ink4() },
                        )
                        .flex_shrink_0(),
                    );
                }
                if active {
                    tab_btn = tab_btn.shadow_xs();
                }
                seg = seg.child(tab_btn);
            }
            col = col.child(seg);

            if urgent_on || unass_on || snoozed_on {
                let mut active_row = ui_row(6.0).w_full().flex_wrap().items_center();
                let make_active_chip = |id: &str, label: String, on_clear: Box<dyn Fn()>| {
                    ui_pressable(id, on_clear)
                        .flex_shrink_0()
                        .min_h(px(28.0))
                        .px(px(9.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(ui_txt(label, T::MICRO, FontWeight::MEDIUM, P::accent()))
                        .child(tide_icon(I::Close, 11.0, P::accent()))
                };
                if urgent_on {
                    active_row = active_row.child(make_active_chip(
                        "issues-m-active-urgent",
                        store.tr("issuesTriageFilterUrgent"),
                        Box::new(move || st.filter_priority.set(None)),
                    ));
                }
                if unass_on {
                    active_row = active_row.child(make_active_chip(
                        "issues-m-active-unassigned",
                        store.tr("issuesTriageFilterUnassigned"),
                        Box::new(move || st.triage_unassigned_only.set(false)),
                    ));
                }
                if snoozed_on {
                    active_row = active_row.child(make_active_chip(
                        "issues-m-active-snoozed",
                        store.tr_args(
                            "issuesTriageSnoozedBadge",
                            &[("n", &st.snoozed_triage_count().to_string())],
                        ),
                        Box::new(move || st.triage_show_snoozed.set(false)),
                    ));
                }
                col = col.child(active_row);
            }

            if let Some(fid) = first_triage_id {
                let sort_lbl = store.tr(match st.triage_sort.get() {
                    TriageSort::Priority => "issuesTriageSortPriority",
                    TriageSort::Newest => "issuesTriageSortNewest",
                    TriageSort::Oldest => "issuesTriageSortOldest",
                });
                col = col.child(
                    ui_row(8.0)
                        .test_id("issues-m-triage-focus-bar")
                        .w_full()
                        .px(px(12.0))
                        .py(px(7.0))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(
                            ui_txt(
                                store.tr_args(
                                    "issuesTriagePendingSummary",
                                    &[("n", &items.len().to_string()), ("sort", &sort_lbl)],
                                ),
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        )
                        .child(
                            ui_pressable("issues-m-triage-focus-btn", move || {
                                st.select_issue(fid, false);
                                st.mobile_detail_open.set(true);
                            })
                            .flex_shrink_0()
                            .min_h(px(30.0))
                            .px(px(6.0))
                            .rounded(px(R::SM))
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .child(ui_txt(
                                store.tr("issuesTriageFocusReview"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            ))
                            .child(tide_icon(
                                I::ChevronRight,
                                12.0,
                                P::accent(),
                            )),
                        ),
                );
            }

            if let Some(last_key) = st
                .triage_undo_stack
                .with(|s| s.last().map(|e| e.issue.key.clone()))
            {
                col = col.child(
                    ui_row(8.0)
                        .test_id("issues-m-triage-undo-bar")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(tide_icon(I::RotateCcw, 13.0, P::accent()))
                                .child(ui_txt(
                                    last_key,
                                    T::CAPTION,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                )),
                        )
                        .child(
                            ui_pressable("issues-m-triage-undo", move || {
                                issues_api::undo_last_triage(store);
                            })
                            .min_h(px(32.0))
                            .px(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::accent_soft())
                            .items_center()
                            .justify_center()
                            .child(ui_txt(
                                store.tr("issuesTriageUndo"),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )),
                        ),
                );
            }
        }
        if let Some(pid) = proj_filter
            && let Some(proj) = st
                .projects
                .with(|ps| ps.iter().find(|p| p.id == pid).cloned())
        {
            col = col.child(
                ui_card(12.0, R::MD)
                    .w_full()
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_col(6.0)
                            .w_full()
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .items_center()
                                    .child(ui_icon_btn(
                                        "issues-m-proj-back",
                                        I::ChevronLeft,
                                        16.0,
                                        34.0,
                                        R::SM,
                                        P::ink(),
                                        true,
                                        move || st.mobile_project_id.set(None),
                                    ))
                                    .child(
                                        ui_heading(proj.name.clone(), T::SUBHEAD, P::ink())
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate(),
                                    ),
                            )
                            .child(ui_txt(
                                proj.description.clone(),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )),
                    ),
            );
        }
        if tab != MobileIssuesTab::Triage && !items.is_empty() {
            col = col.child(ui_txt(
                store.tr("issuesSwipeHint"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        }
        if tab == MobileIssuesTab::ActiveCycle && proj_filter.is_none() && ch_filter.is_none() {
            let total = items.len();
            let done = items
                .iter()
                .filter(|i| i.status == ISSUE_STATUS_DONE)
                .count();
            let in_prog = items
                .iter()
                .filter(|i| i.status == ISSUE_STATUS_IN_PROGRESS)
                .count();
            let in_rev = items
                .iter()
                .filter(|i| i.status == ISSUE_STATUS_IN_REVIEW)
                .count();
            let todo_cnt = items
                .iter()
                .filter(|i| i.status == ISSUE_STATUS_TODO)
                .count();
            let active = in_prog + in_rev;
            let pct = (done * 100).checked_div(total).unwrap_or(0);
            let done_frac = if total > 0 {
                (done as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let active_frac = if total > 0 {
                (active as f32 / total as f32).clamp(0.0, 1.0 - done_frac)
            } else {
                0.0
            };
            let cyc_title = active_cyc_meta
                .as_ref()
                .map(|c| c.name.clone())
                .unwrap_or_else(|| store.tr("issuesActiveCycle"));
            let dot_col = match active_cyc_meta.as_ref().map(|c| c.status.as_str()) {
                Some("active") => P::green_dot(),
                Some("upcoming") => P::amber(),
                _ => P::ink4(),
            };
            let chart_open = st.mobile_cycle_chart_open.get();
            let points = active_cyc_meta
                .as_ref()
                .map(|c| c.burnup_points.clone())
                .unwrap_or_default();

            let mut cyc_top = ui_row(8.0).w_full().items_center().justify_between().child(
                ui_pressable("issues-m-cycle-switcher-btn", move || {
                    st.modal.set(IssuesModal::MobileSheetCycleSwitcher);
                })
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(32.0))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(dot_col),
                )
                .child(super::trunc_shrink(ui_txt(
                    cyc_title,
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )))
                .child(tide_icon(I::ChevronDown, 13.0, P::ink3())),
            );
            if let Some(ref cyc) = active_cyc_meta {
                cyc_top = cyc_top.child(
                    view()
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(2.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .child(ui_txt(
                            cycle_countdown_label(store, cyc),
                            10.5,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )),
                );
            }

            let mut card_col = ui_col(9.0)
                .w_full()
                .child(cyc_top)
                .child(
                    view()
                        .w_full()
                        .h(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(P::well())
                        .overflow_hidden()
                        .flex_row()
                        .child(view().h_full().w(relative(done_frac)).bg(P::green()))
                        .child(view().h_full().w(relative(active_frac)).bg(P::accent())),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(10.0)
                                .items_center()
                                .child(
                                    ui_row(3.5)
                                        .items_center()
                                        .child(ui_txt(
                                            store.tr("issuesCycleLegendScope"),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        ))
                                        .child(
                                            text(total.to_string())
                                                .font_family(F::MONO)
                                                .text_size(px(T::MICRO))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(P::ink()),
                                        ),
                                )
                                .child(
                                    ui_row(3.5)
                                        .items_center()
                                        .child(ui_txt(
                                            store.tr("issuesCycleLegendDone"),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        ))
                                        .child(
                                            text(format!("{done} ({pct}%)"))
                                                .font_family(F::MONO)
                                                .text_size(px(T::MICRO))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(P::green_text()),
                                        ),
                                )
                                .child(
                                    ui_row(3.5)
                                        .items_center()
                                        .child(ui_txt(
                                            store.tr("issuesCycleLegendActive"),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink3(),
                                        ))
                                        .child(
                                            text(active.to_string())
                                                .font_family(F::MONO)
                                                .text_size(px(T::MICRO))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(P::accent()),
                                        ),
                                ),
                        )
                        .child(
                            ui_pressable("issues-m-cycle-chart-toggle", move || {
                                st.mobile_cycle_chart_open.update(|v| *v = !*v);
                            })
                            .flex_shrink_0()
                            .min_h(px(26.0))
                            .px(px(6.0))
                            .rounded(px(R::SM))
                            .flex_row()
                            .items_center()
                            .gap(px(3.0))
                            .child(ui_txt(
                                store.tr(if chart_open {
                                    "issuesCycleBurnupHideBtn"
                                } else {
                                    "issuesCycleBurnupBtn"
                                }),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            ))
                            .child(tide_icon(
                                if chart_open {
                                    I::ChevronUp
                                } else {
                                    I::ChevronDown
                                },
                                11.5,
                                P::accent(),
                            )),
                        ),
                );
            if chart_open {
                card_col = card_col.child(
                    view()
                        .test_id("issues-m-cycle-burnup-box")
                        .w_full()
                        .pt(px(8.0))
                        .border_t_1()
                        .border_color(P::line())
                        .child(render_cycle_burnup_svg(&points, 82.0)),
                );
            }

            col = col.child(
                ui_card(12.0, R::MD)
                    .test_id("issues-m-cycle-card")
                    .w_full()
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(card_col),
            );

            // Horizontal Status Filter Pills (replaces awkward multi-column mobile Kanban!)
            let cur_st = st.mobile_cycle_status_filter.get();
            let mut st_pills = ui_row(6.0).items_center();
            for (pid, lbl_key, cnt, filter_val) in [
                ("all", "issuesTriageFilterAll", total, None),
                (
                    "todo",
                    "issuesStatusTodo",
                    todo_cnt,
                    Some(ISSUE_STATUS_TODO),
                ),
                (
                    "in_progress",
                    "issuesStatusInProgress",
                    in_prog,
                    Some(ISSUE_STATUS_IN_PROGRESS),
                ),
                (
                    "in_review",
                    "issuesStatusInReview",
                    in_rev,
                    Some(ISSUE_STATUS_IN_REVIEW),
                ),
                ("done", "issuesStatusDone", done, Some(ISSUE_STATUS_DONE)),
            ] {
                let is_sel = cur_st.as_deref() == filter_val;
                let fv_owned = filter_val.map(str::to_string);
                st_pills = st_pills.child(
                    ui_pressable(&format!("issues-m-cyc-st-{pid}"), move || {
                        st.mobile_cycle_status_filter.set(fv_owned.clone());
                    })
                    .flex_shrink_0()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded(px(R::FULL))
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
                    .gap(px(4.5))
                    .child(ui_txt(
                        store.tr(lbl_key),
                        T::MICRO,
                        if is_sel {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if is_sel { P::accent() } else { P::ink2() },
                    ))
                    .child(
                        text(cnt.to_string())
                            .font_family(F::MONO)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if is_sel { P::accent() } else { P::ink4() }),
                    ),
                );
            }
            col = col.child(
                scroll()
                    .test_id("issues-m-cycle-status-strip")
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                    .child(st_pills),
            );
            if let Some(ref f_st) = cur_st {
                items.retain(|i| &i.status == f_st);
            }
        } else if !(tab == MobileIssuesTab::Triage && proj_filter.is_none() && ch_filter.is_none())
        {
            let fl_now = st.filter_label.get();
            let fl_active = fl_now.is_some();
            let urgent_on = mobile_prio_filter.as_deref() == Some(ISSUE_PRIORITY_URGENT);
            let mut m_filter_row = ui_row(6.0).items_center();

            let mut lbl_btn = ui_pressable("issues-m-filter-label", move || {
                st.modal.set(IssuesModal::MobileSheetLabelFilter);
            })
            .flex_shrink_0()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(R::FULL))
            .border_1()
            .bg(if fl_active {
                P::accent_soft()
            } else {
                P::surface()
            })
            .border_color(if fl_active {
                P::accent_border()
            } else {
                P::line()
            })
            .flex_row()
            .items_center()
            .gap(px(5.0));
            if let Some(ref active_name) = fl_now {
                lbl_btn = lbl_btn
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(label_tone_color(&resolved_label_tone(store, active_name))),
                    )
                    .child(ui_txt(
                        store.tr_args("issuesLabelFilterActive", &[("name", active_name)]),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    ));
            } else {
                lbl_btn = lbl_btn
                    .child(tide_icon(I::Bookmark, 12.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("issuesLabelFilterAll"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ));
            }
            m_filter_row = m_filter_row.child(lbl_btn).child(
                ui_pressable("issues-m-filter-urgent", move || {
                    if st.filter_priority.get_untracked().as_deref() == Some(ISSUE_PRIORITY_URGENT)
                    {
                        st.filter_priority.set(None);
                    } else {
                        st.filter_priority.set(Some(ISSUE_PRIORITY_URGENT.into()));
                    }
                })
                .flex_shrink_0()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(R::FULL))
                .border_1()
                .bg(if urgent_on {
                    P::accent_soft()
                } else {
                    P::surface()
                })
                .border_color(if urgent_on {
                    P::accent_border()
                } else {
                    P::line()
                })
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.tr("issuesFilterUrgent"),
                    T::MICRO,
                    if urgent_on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if urgent_on { P::accent() } else { P::ink2() },
                )),
            );
            if fl_active || urgent_on || mobile_mine_only {
                m_filter_row = m_filter_row.child(
                    ui_pressable("issues-m-filter-reset", move || {
                        batch(|| {
                            st.filter_label.set(None);
                            st.filter_priority.set(None);
                            st.filter_mine_only.set(false);
                        });
                    })
                    .flex_shrink_0()
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(R::FULL))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesResetFilters"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
                );
            }
            col = col.child(
                scroll()
                    .test_id("issues-m-filter-strip")
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                    .child(m_filter_row),
            );
        }

        if items.is_empty() {
            if tab == MobileIssuesTab::Triage {
                let vp_e = store.viewport.get();
                let has_other_triage = st.triage_count() > 0;
                if has_other_triage {
                    return col.child(
                        ui_card(20.0, R::MD)
                            .w_full()
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                ui_col(10.0)
                                    .items_center()
                                    .child(ui_txt(
                                        store.tr("issuesEmptyFilter"),
                                        T::SUBHEAD,
                                        FontWeight::MEDIUM,
                                        P::ink2(),
                                    ))
                                    .child(oarchat_button(
                                        "issues-m-triage-reset-filters",
                                        store.tr("issuesTriageResetFilters"),
                                        V::Secondary,
                                        vp_e,
                                        move || {
                                            batch(|| {
                                                st.triage_source_filter
                                                    .set(TriageSourceFilter::All);
                                                st.mobile_search_query.set(String::new());
                                                st.filter_priority.set(None);
                                                st.triage_unassigned_only.set(false);
                                                st.triage_show_snoozed.set(false);
                                            });
                                        },
                                    )),
                            ),
                    );
                }
                let stats = st.triage_stats.get();
                let has_stats = stats.accepted + stats.backlog + stats.merged + stats.declined > 0;
                let mut zero = ui_col(10.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded(px(R::FULL))
                            .bg(P::green_soft())
                            .items_center()
                            .justify_center()
                            .child(tide_icon(I::CheckCircle, 22.0, P::green())),
                    )
                    .child(ui_heading(
                        store.tr("issuesTriageEmptyTitle"),
                        T::SUBHEAD,
                        P::ink(),
                    ))
                    .child(ui_txt(
                        store.tr("issuesTriageEmptyBody"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                if has_stats {
                    zero = zero.child(ui_txt(
                        store.tr_args(
                            "issuesTriageZeroStats",
                            &[
                                ("accepted", &stats.accepted.to_string()),
                                ("backlog", &stats.backlog.to_string()),
                                ("merged", &stats.merged.to_string()),
                                ("declined", &stats.declined.to_string()),
                            ],
                        ),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ));
                }
                let snoozed_cnt = st.snoozed_triage_count();
                zero = zero.child(oarchat_button(
                    "issues-m-triage-goto-cycle",
                    store.tr("issuesTriageViewActiveCycle"),
                    V::Secondary,
                    vp_e,
                    move || st.mobile_tab.set(MobileIssuesTab::ActiveCycle),
                ));
                if snoozed_cnt > 0 {
                    zero = zero.child(oarchat_button(
                        "issues-m-triage-zero-snoozed",
                        store.tr_args(
                            "issuesTriageSnoozedBadge",
                            &[("n", &snoozed_cnt.to_string())],
                        ),
                        V::Ghost,
                        vp_e,
                        move || st.triage_show_snoozed.set(true),
                    ));
                }
                return col.child(
                    ui_card(20.0, R::MD)
                        .test_id("issues-m-triage-zero")
                        .w_full()
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .child(zero),
                );
            }
            return col.child(
                view()
                    .w_full()
                    .py(px(48.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesEmptyFilter"),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
            );
        }

        for iss in items {
            col = col.child(render_mobile_issue_card(
                store,
                iss,
                tab == MobileIssuesTab::Triage,
            ));
        }
        col
    });

    view()
        .test_id("issues-mobile-list-screen")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(top_bar)
        .child(search_strip)
        .child(tabs_strip)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(body),
        )
}

fn render_mobile_issue_card(store: ClientStore, iss: IssueDto, is_triage: bool) -> View {
    let st = store.issues;
    let id = iss.id;
    let (st_icon, st_col) = status_icon_and_color(&iss.status);

    let mut card_inner = ui_col(10.0)
        .w_full()
        .child(if is_triage {
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .items_center()
                        .child(priority_signal_icon(&iss.priority))
                        .child(ui_txt(
                            iss.key.clone(),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink3(),
                        )),
                )
                .child(ui_txt(
                    format_relative_short(store, iss.created_at),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink4(),
                ))
        } else {
            let prio_cue = if iss.priority == ISSUE_PRIORITY_URGENT {
                ui_row(3.0)
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(R::XS))
                    .bg(P::red_soft())
                    .items_center()
                    .child(tide_icon(I::AlertTriangle, 10.5, P::red_text()))
                    .child(ui_txt(
                        store.tr("issuesPriorityUrgent"),
                        10.5,
                        FontWeight::SEMIBOLD,
                        P::red_text(),
                    ))
            } else {
                priority_signal_icon(&iss.priority)
            };
            let assignee_av = if let Some(ref aname) = iss.assignee_name {
                let initial = aname
                    .trim()
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "?".to_string());
                view()
                    .flex_shrink_0()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(R::FULL))
                    .bg(P::well())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(ui_txt(initial, T::MICRO, FontWeight::SEMIBOLD, P::ink2()))
            } else {
                view()
                    .flex_shrink_0()
                    .w(px(22.0))
                    .h(px(22.0))
                    .rounded(px(R::FULL))
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(ui_txt("–", T::MICRO, FontWeight::NORMAL, P::ink4()))
            };

            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .items_center()
                        .child(
                            ui_pressable(&format!("issues-m-st-{}", iss.key), move || {
                                st.modal
                                    .set(IssuesModal::MobileSheetStatus { issue_id: id });
                            })
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(R::SM))
                            .items_center()
                            .justify_center()
                            .bg(P::subtle())
                            .child(tide_icon(st_icon, 14.5, st_col)),
                        )
                        .child(
                            text(iss.key.clone())
                                .font_family(F::MONO)
                                .text_size(px(T::MICRO))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::ink3()),
                        )
                        .child(prio_cue),
                )
                .child(assignee_av)
        })
        .child(
            ui_pressable(&format!("issues-m-open-{}", iss.key), move || {
                st.select_issue(id, false);
                st.mobile_detail_open.set(true);
            })
            .w_full()
            .child(ui_txt(
                iss.title.clone(),
                T::BODY_MOBILE,
                FontWeight::SEMIBOLD,
                P::ink(),
            )),
        );

    if is_triage {
        if let Some(ref q) = iss.source_quote
            && !q.trim().is_empty()
        {
            let bar_col = match iss.source_type.as_deref() {
                Some("beacon") => P::red(),
                Some("support") => P::amber(),
                _ => P::accent(),
            };
            card_inner = card_inner.child(
                view()
                    .relative()
                    .w_full()
                    .pl(px(10.0))
                    .py(px(2.0))
                    .child(
                        view()
                            .absolute()
                            .left_0()
                            .top(px(2.0))
                            .bottom(px(2.0))
                            .w(px(2.5))
                            .rounded(px(R::FULL))
                            .bg(bar_col),
                    )
                    .child(ui_txt(q.clone(), T::CAPTION, FontWeight::NORMAL, P::ink3())),
            );
        }

        let mut meta_row = ui_row(8.0).w_full().items_center().justify_between().child(
            if let Some(ref src) = iss.source_type {
                source_micro_tag(store, src, iss.source_label.as_deref())
            } else {
                view()
            },
        );
        if let Some(ref aname) = iss.assignee_name {
            meta_row = meta_row.child(
                ui_txt(aname.clone(), T::MICRO, FontWeight::MEDIUM, P::ink3()).flex_shrink_0(),
            );
        }
        card_inner = card_inner.child(meta_row);

        let is_snoozed_card = is_issue_snoozed_triage(&iss, Utc::now());
        // Strict Quiet Precision single-Primary-CTA rule:
        // Mobile top-right "+ New" is the sole solid Primary button; Triage actions use soft semantic surfaces.
        card_inner = card_inner.child(
            ui_row(8.0)
                .w_full()
                .pt(px(2.0))
                .child(if is_snoozed_card {
                    ui_pressable(&format!("issues-m-wake-{}", iss.key), move || {
                        issues_api::wake_snoozed_triage(store, id);
                    })
                    .flex_1()
                    .min_h(px(40.0))
                    .rounded(px(R::MD))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .child(tide_icon(I::RotateCcw, 13.5, P::accent()))
                    .child(ui_txt(
                        store.tr("issuesTriageWakeNow"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    ))
                } else {
                    ui_pressable(&format!("issues-m-accept-{}", iss.key), move || {
                        issues_api::triage_decide(store, id, "accept_cycle");
                    })
                    .flex_1()
                    .min_h(px(40.0))
                    .rounded(px(R::MD))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .child(tide_icon(I::Check, 14.0, P::accent()))
                    .child(ui_txt(
                        store.tr("issuesTriageAcceptShort"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    ))
                })
                .child(
                    ui_pressable(&format!("issues-m-backlog-{}", iss.key), move || {
                        issues_api::triage_decide(store, id, "move_backlog");
                    })
                    .min_h(px(40.0))
                    .px(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesTriageBacklogShort"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
                )
                .child(ui_icon_btn(
                    &format!("issues-m-more-{}", iss.key),
                    I::MoreHoriz,
                    16.0,
                    40.0,
                    R::MD,
                    P::ink2(),
                    false,
                    move || {
                        st.modal
                            .set(IssuesModal::MobileTriageActions { issue_id: id });
                    },
                )),
        );
        return ui_card(14.0, R::MD)
            .w_full()
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .child(card_inner);
    }

    if let Some(ref src) = iss.source_type {
        card_inner = card_inner.child(source_badge(store, src, iss.source_label.as_deref()));
    }

    let me_id = store.current_user_id.get_untracked();
    let mut lbl_row = ui_row(4.0)
        .flex_1()
        .min_w(px(0.0))
        .flex_wrap()
        .items_center();
    for lb in iss.labels.iter().take(2) {
        lbl_row = lbl_row.child(quiet_label_chip_for(store, lb));
    }
    if iss.labels.len() > 2 {
        lbl_row = lbl_row.child(
            text(format!("+{}", iss.labels.len() - 2))
                .font_family(F::MONO)
                .text_size(px(10.0))
                .text_color(P::ink4()),
        );
    }
    let mut meta_bottom = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(lbl_row);
    if let Some(ref ch) = iss.channel_name {
        meta_bottom = meta_bottom.child(
            ui_txt(format!("#{ch}"), T::MICRO, FontWeight::NORMAL, P::ink4()).flex_shrink_0(),
        );
    }
    if !iss.labels.is_empty() || iss.channel_name.is_some() {
        card_inner = card_inner.child(meta_bottom);
    }

    // Native horizontal left-swipe gesture revealing "Assign me" & "Done" action tiles
    let is_initially_swiped = st.mobile_swiped_id.get_untracked() == Some(id);
    let swipe_x = animated_value(if is_initially_swiped { -136.0 } else { 0.0 });
    let swipe_pos: Stored<f32> = stored(if is_initially_swiped { -136.0 } else { 0.0 });
    let set_open = move |open: bool| {
        let target = if open { -136.0 } else { 0.0 };
        swipe_pos.replace(target);
        st.mobile_swiped_id.set(if open { Some(id) } else { None });
        if motion_reduced(store.viewport.get_untracked().reduce_motion) {
            swipe_x.set(target);
        } else {
            let _ = swipe_x.spring(target, spring_control());
        }
    };

    let actions_back = ui_row(0.0)
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .child(
            ui_pressable(&format!("issues-m-qme-{}", iss.key), move || {
                set_open(false);
                issues_api::update_issue_fields(
                    store,
                    id,
                    UpdateIssueRequest {
                        assignee_id: Some(me_id),
                        ..Default::default()
                    },
                    true,
                );
            })
            .w(px(68.0))
            .h_full()
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(
                ui_col(3.0)
                    .items_center()
                    .child(tide_icon(I::User, 14.0, P::on_brand()))
                    .child(ui_txt(
                        store.tr("issuesMobileSwipeAssign"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::on_brand(),
                    )),
            ),
        )
        .child(
            ui_pressable(&format!("issues-m-qdone-{}", iss.key), move || {
                set_open(false);
                issues_api::update_issue_fields(
                    store,
                    id,
                    UpdateIssueRequest {
                        status: Some(ISSUE_STATUS_DONE.into()),
                        ..Default::default()
                    },
                    true,
                );
            })
            .w(px(68.0))
            .h_full()
            .bg(P::green())
            .items_center()
            .justify_center()
            .child(
                ui_col(3.0)
                    .items_center()
                    .child(tide_icon(I::Check, 15.0, P::on_brand()))
                    .child(ui_txt(
                        store.tr("issuesMobileSwipeDone"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::on_brand(),
                    )),
            ),
        );

    let fg_card = ui_card(14.0, R::MD)
        .w_full()
        .bg(P::surface())
        .child(card_inner)
        .bind_translate_x(&swipe_x);

    view()
        .relative()
        .w_full()
        .rounded(px(R::MD))
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .bg(P::subtle())
        .claim_touches(nsh_core::element::TouchClaim::on_pan(
            nsh_core::PanActivation::horizontal(px(12.0), px(10.0)),
        ))
        .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
            let base = if st.mobile_swiped_id.get_untracked() == Some(id) {
                -136.0
            } else {
                0.0
            };
            let next = (base + ev.gesture.delta.x.0).clamp(-144.0, 0.0);
            if (swipe_pos.get() - next).abs() > 0.5 {
                swipe_pos.replace(next);
                swipe_x.set(next);
            }
        })
        .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
            let cur = swipe_pos.get();
            let should_open = cur <= -56.0 || ev.gesture.vx < -240.0;
            set_open(should_open);
        })
        .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
            set_open(swipe_pos.get() <= -68.0);
        })
        .child(actions_back)
        .child(fg_card)
}

/// Level-3 Mobile Issue Detail Screen (`MobileRoute::IssuesDetail`).
pub fn issues_mobile_detail_screen(store: ClientStore) -> View {
    let st = store.issues;

    let top_bar = dynamic(move || {
        let top_pad = store.viewport_chrome_memo.get().safe_top;
        let sel_id = st.selected_issue_id.get();
        let active_iss =
            sel_id.and_then(|id| st.issues.with(|l| l.iter().find(|i| i.id == id).cloned()));
        let key_str = active_iss
            .as_ref()
            .map(|i| i.key.clone())
            .unwrap_or_default();
        let is_triage = active_iss
            .as_ref()
            .is_some_and(|i| i.status == ISSUE_STATUS_TRIAGE)
            && !store.is_workspace_guest();
        let del_key = key_str.clone();

        let mut right_slot = ui_row(4.0).items_center();
        if is_triage && let Some(id) = sel_id {
            let triage_list = filter_triage_issues_for_mobile(store);
            if !triage_list.is_empty() {
                let cur_idx = triage_list.iter().position(|i| i.id == id).unwrap_or(0);
                let prev_id = triage_list[(cur_idx + triage_list.len() - 1) % triage_list.len()].id;
                let next_id = triage_list[(cur_idx + 1) % triage_list.len()].id;
                right_slot = right_slot.child(
                    ui_row(2.0)
                        .test_id("issues-m-triage-stepper")
                        .items_center()
                        .px(px(6.0))
                        .h(px(34.0))
                        .rounded(px(R::FULL))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(ui_txt(
                            store.tr_args(
                                "issuesTriageStepOf",
                                &[
                                    ("cur", &(cur_idx + 1).to_string()),
                                    ("total", &triage_list.len().to_string()),
                                ],
                            ),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(ui_icon_btn(
                            "issues-m-triage-prev",
                            I::ChevronUp,
                            14.0,
                            28.0,
                            R::FULL,
                            P::ink2(),
                            false,
                            move || st.select_issue(prev_id, false),
                        ))
                        .child(ui_icon_btn(
                            "issues-m-triage-next",
                            I::ChevronDown,
                            14.0,
                            28.0,
                            R::FULL,
                            P::ink2(),
                            false,
                            move || st.select_issue(next_id, false),
                        )),
                );
            }
        } else if let Some(id) = sel_id {
            right_slot = right_slot.child(ui_icon_btn(
                "issues-m-detail-delete",
                I::Trash,
                16.0,
                44.0,
                R::FULL,
                P::red_text(),
                false,
                move || {
                    st.modal.set(IssuesModal::ConfirmDelete {
                        issue_ids: vec![id],
                        key_hint: del_key.clone(),
                    });
                },
            ));
        }

        let mut left_slot = ui_row(8.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(ui_icon_btn(
                "issues-m-detail-back",
                I::ArrowLeft,
                18.0,
                44.0,
                R::FULL,
                P::ink(),
                false,
                move || st.mobile_detail_open.set(false),
            ))
            .child(ui_heading(key_str, T::SUBHEAD, P::ink()));
        if is_triage && let Some(ref iss) = active_iss {
            left_slot = left_slot.child(status_pill(store, &iss.status));
        }

        ui_row(8.0)
            .w_full()
            .pt(px(top_pad + 8.0))
            .pb(px(10.0))
            .px(px(12.0))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(left_slot)
            .child(right_slot)
    });

    let body = dynamic(move || {
        let Some(id) = st.selected_issue_id.get() else {
            return view();
        };
        let Some(iss) = st.issues.with(|l| l.iter().find(|i| i.id == id).cloned()) else {
            return view();
        };
        let is_triage = iss.status == ISSUE_STATUS_TRIAGE && !store.is_workspace_guest();
        let is_guest = store.is_workspace_guest();
        let cyc_muted = iss.cycle_name.is_none();
        let cyc_label = iss
            .cycle_name
            .clone()
            .unwrap_or_else(|| store.tr("issuesNoCycle"));
        let proj_opt = iss.project_id.and_then(|pid| {
            st.projects
                .with(|ps| ps.iter().find(|p| p.id == pid).map(|p| p.name.clone()))
        });
        let proj_muted = proj_opt.is_none();
        let proj_label = proj_opt.unwrap_or_else(|| store.tr("issuesNoProject"));
        let ch_muted = iss.channel_name.is_none();
        let ch_label = iss
            .channel_name
            .clone()
            .unwrap_or_else(|| store.tr("issuesTriageNoChannel"));

        let props_card = if is_triage {
            let make_m_chip = |cid: &str, inner: View, on_press: Box<dyn Fn()>| {
                ui_pressable(cid, on_press)
                    .flex_shrink_0()
                    .max_w(relative(1.0))
                    .min_h(px(34.0))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(inner)
            };

            let assign_chip_inner = if let Some(ref aname) = iss.assignee_name {
                let initial = aname
                    .chars()
                    .next()
                    .map(|c| c.to_uppercase().to_string())
                    .unwrap_or_else(|| "?".into());
                ui_row(5.0)
                    .items_center()
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(18.0))
                            .h(px(18.0))
                            .rounded(px(R::FULL))
                            .bg(P::well())
                            .border_1()
                            .border_color(P::line())
                            .items_center()
                            .justify_center()
                            .child(ui_txt(initial, T::MICRO, FontWeight::SEMIBOLD, P::ink2())),
                    )
                    .child(
                        ui_txt(aname.clone(), T::CAPTION, FontWeight::MEDIUM, P::ink())
                            .max_w(px(136.0))
                            .truncate(),
                    )
            } else {
                ui_row(4.5)
                    .items_center()
                    .child(tide_icon(I::User, 12.5, P::ink4()))
                    .child(ui_txt(
                        store.tr("issuesUnassigned"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
            };

            let mut chip_row = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .child(make_m_chip(
                    "issues-m-pill-priority",
                    ui_row(5.0)
                        .items_center()
                        .child(priority_signal_icon(&iss.priority))
                        .child(ui_txt(
                            store.tr(priority_label_key(&iss.priority)),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink(),
                        )),
                    Box::new(move || {
                        st.modal
                            .set(IssuesModal::MobileSheetPriority { issue_id: id });
                    }),
                ))
                .child(make_m_chip(
                    "issues-m-pill-assignee",
                    assign_chip_inner,
                    Box::new(move || {
                        st.modal
                            .set(IssuesModal::MobileSheetAssignee { issue_id: id });
                    }),
                ))
                .child(make_m_chip(
                    "issues-m-pill-cycle",
                    ui_row(4.5)
                        .items_center()
                        .child(tide_icon(
                            I::RefreshCw,
                            12.0,
                            if cyc_muted { P::ink4() } else { P::ink3() },
                        ))
                        .child(
                            ui_txt(
                                cyc_label,
                                T::CAPTION,
                                if cyc_muted {
                                    FontWeight::NORMAL
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if cyc_muted { P::ink3() } else { P::ink() },
                            )
                            .max_w(px(160.0))
                            .truncate(),
                        ),
                    Box::new(move || {
                        st.modal.set(IssuesModal::MobileSheetCycle { issue_id: id });
                    }),
                ));
            if !is_guest {
                chip_row = chip_row.child(make_m_chip(
                    "issues-m-pill-project",
                    ui_row(4.5)
                        .items_center()
                        .child(tide_icon(
                            I::Layers,
                            12.0,
                            if proj_muted { P::ink4() } else { P::ink3() },
                        ))
                        .child(
                            ui_txt(
                                proj_label,
                                T::CAPTION,
                                if proj_muted {
                                    FontWeight::NORMAL
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if proj_muted { P::ink3() } else { P::ink() },
                            )
                            .max_w(px(185.0))
                            .truncate(),
                        ),
                    Box::new(move || {
                        st.modal
                            .set(IssuesModal::MobileSheetProject { issue_id: id });
                    }),
                ));
            }
            chip_row = chip_row.child(make_m_chip(
                "issues-m-pill-channel",
                ui_row(4.0)
                    .items_center()
                    .child(tide_icon(
                        I::Hash,
                        12.0,
                        if ch_muted { P::ink4() } else { P::ink3() },
                    ))
                    .child(
                        ui_txt(
                            ch_label,
                            T::CAPTION,
                            if ch_muted {
                                FontWeight::NORMAL
                            } else {
                                FontWeight::MEDIUM
                            },
                            if ch_muted { P::ink3() } else { P::ink() },
                        )
                        .max_w(px(150.0))
                        .truncate(),
                    ),
                Box::new(move || {
                    st.modal
                        .set(IssuesModal::MobileSheetChannel { issue_id: id });
                }),
            ));

            let mut tags_row = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .pt(px(8.0))
                .border_t_1()
                .border_color(P::line())
                .child(ui_txt(
                    store.tr("issuesPropLabels"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ));
            if iss.labels.is_empty() {
                tags_row = tags_row.child(ui_txt(
                    store.tr("issuesTriageNoLabels"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink4(),
                ));
            } else {
                for lb in &iss.labels {
                    tags_row = tags_row.child(quiet_label_chip_for(store, lb));
                }
            }
            tags_row = tags_row.child(
                ui_pressable("issues-m-pill-labels", move || {
                    st.label_picker_query.set(String::new());
                    st.modal.set(IssuesModal::MobileSheetLabels {
                        issue_id: Some(id),
                        for_create: false,
                    });
                })
                .flex_shrink_0()
                .min_h(px(28.0))
                .px(px(7.0))
                .rounded(px(R::FULL))
                .items_center()
                .justify_center()
                .child(ui_txt(
                    format!("+ {}", store.tr("issuesTriageEditLabels")),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )),
            );

            ui_col(8.0)
                .test_id("issues-m-props-card")
                .w_full()
                .p(px(10.0))
                .rounded(px(12.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(chip_row)
                .child(tags_row)
        } else {
            // Zero-Clipping 2-Column Adaptive Property Card (Linear/Notion Mobile Pattern)
            let prop_cell = |cid: &str,
                             eyebrow: String,
                             val_el: View,
                             right_border: bool,
                             on_press: Box<dyn Fn()>| {
                let mut cell = ui_pressable(cid, on_press)
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(46.0))
                    .px(px(11.0))
                    .py(px(8.0))
                    .flex_col()
                    .justify_center()
                    .gap(px(3.0))
                    .child(ui_txt(eyebrow, 10.5, FontWeight::MEDIUM, P::ink3()))
                    .child(val_el);
                if right_border {
                    cell = cell.border_r_1().border_color(P::line());
                }
                cell
            };

            let prio_val = ui_row(5.0)
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .child(priority_signal_icon(&iss.priority))
                .child(
                    ui_txt(
                        store.tr(priority_label_key(&iss.priority)),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                );
            let assign_muted = iss.assignee_name.is_none();
            let assign_val = ui_row(5.0)
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .child(tide_icon(
                    I::User,
                    12.5,
                    if assign_muted { P::ink4() } else { P::ink3() },
                ))
                .child(
                    ui_txt(
                        iss.assignee_name
                            .clone()
                            .unwrap_or_else(|| store.tr("issuesUnassigned")),
                        T::CAPTION,
                        if assign_muted {
                            FontWeight::NORMAL
                        } else {
                            FontWeight::SEMIBOLD
                        },
                        if assign_muted { P::ink3() } else { P::ink() },
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                );
            let cyc_val = ui_row(5.0)
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .child(tide_icon(
                    I::RefreshCw,
                    12.5,
                    if cyc_muted { P::ink4() } else { P::ink3() },
                ))
                .child(
                    ui_txt(
                        cyc_label,
                        T::CAPTION,
                        if cyc_muted {
                            FontWeight::NORMAL
                        } else {
                            FontWeight::SEMIBOLD
                        },
                        if cyc_muted { P::ink3() } else { P::ink() },
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                );

            let mut card = ui_col(0.0)
                .test_id("issues-m-props-card")
                .w_full()
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(
                    ui_row(0.0)
                        .w_full()
                        .border_b_1()
                        .border_color(P::line())
                        .child(prop_cell(
                            "issues-m-pill-status",
                            store.tr("issuesPropStatus"),
                            ui_row(4.0)
                                .w_full()
                                .min_w(px(0.0))
                                .items_center()
                                .child(status_pill(store, &iss.status)),
                            true,
                            Box::new(move || {
                                st.modal
                                    .set(IssuesModal::MobileSheetStatus { issue_id: id });
                            }),
                        ))
                        .child(prop_cell(
                            "issues-m-pill-priority",
                            store.tr("issuesPropPriority"),
                            prio_val,
                            false,
                            Box::new(move || {
                                st.modal
                                    .set(IssuesModal::MobileSheetPriority { issue_id: id });
                            }),
                        )),
                )
                .child(
                    ui_row(0.0)
                        .w_full()
                        .border_b_1()
                        .border_color(P::line())
                        .child(prop_cell(
                            "issues-m-pill-assignee",
                            store.tr("issuesPropAssignee"),
                            assign_val,
                            true,
                            Box::new(move || {
                                st.modal
                                    .set(IssuesModal::MobileSheetAssignee { issue_id: id });
                            }),
                        ))
                        .child(prop_cell(
                            "issues-m-pill-cycle",
                            store.tr("issuesPropCycle"),
                            cyc_val,
                            false,
                            Box::new(move || {
                                st.modal.set(IssuesModal::MobileSheetCycle { issue_id: id });
                            }),
                        )),
                );
            if let (Some(cid), Some(cname)) = (iss.channel_id, iss.channel_name.clone()) {
                card = card.child(
                    ui_pressable("issues-m-pill-channel", move || jump_to_channel(store, cid))
                        .w_full()
                        .min_h(px(44.0))
                        .px(px(11.0))
                        .py(px(8.0))
                        .border_b_1()
                        .border_color(P::line())
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.tr("issuesPropChannel"),
                                    10.5,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                ))
                                .child(
                                    ui_row(4.0)
                                        .items_center()
                                        .child(tide_icon(I::Hash, 12.5, P::accent()))
                                        .child(
                                            ui_txt(
                                                cname,
                                                T::CAPTION,
                                                FontWeight::SEMIBOLD,
                                                P::accent(),
                                            )
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate(),
                                        ),
                                ),
                        )
                        .child(tide_icon(I::ChevronRight, 14.0, P::ink4())),
                );
            }
            if !is_guest {
                card = card.child(
                    ui_pressable("issues-m-pill-project", move || {
                        st.modal
                            .set(IssuesModal::MobileSheetProject { issue_id: id });
                    })
                    .w_full()
                    .min_h(px(46.0))
                    .px(px(11.0))
                    .py(px(8.0))
                    .border_b_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(ui_txt(
                                store.tr("issuesPropProject"),
                                10.5,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            ))
                            .child(
                                ui_row(5.0)
                                    .items_center()
                                    .child(tide_icon(
                                        I::Layers,
                                        12.5,
                                        if proj_muted { P::ink4() } else { P::ink3() },
                                    ))
                                    .child(
                                        ui_txt(
                                            proj_label,
                                            T::CAPTION,
                                            if proj_muted {
                                                FontWeight::NORMAL
                                            } else {
                                                FontWeight::SEMIBOLD
                                            },
                                            if proj_muted { P::ink3() } else { P::ink() },
                                        )
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate(),
                                    ),
                            ),
                    )
                    .child(tide_icon(I::ChevronRight, 14.0, P::ink4())),
                );
            }

            let mut tags_wrap = ui_row(5.0).w_full().flex_wrap().items_center();
            if iss.labels.is_empty() {
                tags_wrap = tags_wrap.child(ui_txt(
                    store.tr("issuesTriageNoLabels"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink4(),
                ));
            } else {
                for lb in &iss.labels {
                    tags_wrap = tags_wrap.child(quiet_label_chip_for(store, lb));
                }
            }
            card.child(
                ui_col(6.0)
                    .w_full()
                    .px(px(11.0))
                    .py(px(9.0))
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(ui_txt(
                                store.tr("issuesPropLabels"),
                                10.5,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            ))
                            .child(
                                ui_pressable("issues-m-pill-labels", move || {
                                    st.label_picker_query.set(String::new());
                                    st.modal.set(IssuesModal::MobileSheetLabels {
                                        issue_id: Some(id),
                                        for_create: false,
                                    });
                                })
                                .min_h(px(28.0))
                                .px(px(6.0))
                                .rounded(px(R::SM))
                                .items_center()
                                .justify_center()
                                .child(ui_txt(
                                    format!("+ {}", store.tr("issuesTriageEditLabels")),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                            ),
                    )
                    .child(tags_wrap),
            )
        };

        let mut subs = ui_col(6.0).w_full().child(ui_eyebrow(
            format!(
                "{} ({}/{})",
                store.tr("issuesSubtasks"),
                iss.subtasks.iter().filter(|s| s.done).count(),
                iss.subtasks.len()
            ),
            P::ink3(),
        ));
        for sub in &iss.subtasks {
            let sid = sub.id;
            let done = sub.done;
            subs = subs.child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .child(
                        ui_pressable(&format!("issues-m-sub-{sid}"), move || {
                            issues_api::toggle_subtask(store, id, sid);
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .min_h(px(44.0))
                        .px(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(tide_icon(
                            if done { I::CheckCircle } else { I::ListChecks },
                            16.0,
                            if done { P::green() } else { P::ink3() },
                        ))
                        .child(ui_txt(
                            sub.title.clone(),
                            T::BODY_MOBILE,
                            FontWeight::NORMAL,
                            if done { P::ink3() } else { P::ink() },
                        )),
                    )
                    .child({
                        let sub_title_del = sub.title.clone();
                        ui_icon_btn(
                            &format!("issues-m-sub-del-{sid}"),
                            I::Close,
                            15.0,
                            40.0,
                            R::MD,
                            P::ink3(),
                            true,
                            move || {
                                st.modal.set(IssuesModal::ConfirmDeleteSubtask {
                                    issue_id: id,
                                    subtask_id: sid,
                                    title: sub_title_del.clone(),
                                });
                            },
                        )
                    }),
            );
        }
        let vp_sub = store.viewport.get_untracked();
        subs = subs.child(
            ui_row(6.0)
                .w_full()
                .items_center()
                .child(
                    oarchat_input(
                        "issues-m-subtask-input",
                        st.inspector_subtask_draft,
                        &store.tr("issuesSubtaskPlaceholder"),
                        vp_sub,
                        false,
                    )
                    .on_submit(move |_: &str| {
                        let t = st.inspector_subtask_draft.get_untracked();
                        issues_api::add_subtask(store, id, t);
                    })
                    .flex_1(),
                )
                .child(oarchat_button(
                    "issues-m-subtask-add",
                    store.tr("issuesAddSubtask"),
                    V::Secondary,
                    vp_sub,
                    move || {
                        let t = st.inspector_subtask_draft.get_untracked();
                        issues_api::add_subtask(store, id, t);
                    },
                )),
        );

        let acts = issues_activity_section(store, id, ActivitySurfaceMode::MobileDetail);

        let source_card = if let Some(ref src) = iss.source_type {
            let (bar_col, jump_key) = match src.as_str() {
                "beacon" => (P::red(), "issuesTriageOpenSourceBeacon"),
                "support" => (P::amber(), "issuesTriageOpenSourceSupport"),
                _ => (P::accent(), "issuesTriageOpenSourceChat"),
            };
            let can_jump = match src.as_str() {
                "beacon" | "support" => true,
                _ => iss.channel_id.is_some(),
            };
            let iss_jump = iss.clone();
            let mut top = ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(source_badge(store, src, iss.source_label.as_deref()));
            if can_jump {
                top = top.child(
                    ui_pressable("issues-m-jump-source", move || {
                        jump_to_issue_source(store, &iss_jump);
                    })
                    .flex_shrink_0()
                    .min_h(px(30.0))
                    .px(px(6.0))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(ui_txt(
                        store.tr(jump_key),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::accent(),
                    ))
                    .child(tide_icon(I::ArrowUpRight, 11.5, P::accent())),
                );
            }
            let mut inner = ui_col(8.0)
                .w_full()
                .pl(px(14.0))
                .pr(px(12.0))
                .py(px(12.0))
                .child(top);
            if let Some(ref q) = iss.source_quote
                && !q.trim().is_empty()
            {
                inner = inner.child(ui_txt(q.clone(), T::CAPTION, FontWeight::NORMAL, P::ink2()));
            }
            view()
                .test_id("issues-m-source-card")
                .relative()
                .w_full()
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(
                    view()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .bg(bar_col),
                )
                .child(inner)
        } else {
            view()
        };

        let dup_card = if is_triage
            && let Some((dup_id, dup_key, dup_title)) = find_similar_issue_for_triage(store, &iss)
        {
            let dk = dup_key.clone();
            ui_row(8.0)
                .test_id("issues-m-triage-dup-banner")
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .rounded(px(R::MD))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line_strong())
                .items_center()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(tide_icon(I::Sparkles, 14.0, P::accent()))
                        .child(
                            ui_txt(
                                format!(
                                    "{}{} · {}",
                                    store.tr("issuesTriageDupHintPrefix"),
                                    dup_key,
                                    dup_title
                                ),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        ),
                )
                .child(
                    ui_pressable("issues-m-dup-merge", move || {
                        issues_api::triage_decide_ext(
                            store,
                            id,
                            "merge_duplicate",
                            None,
                            Some((dup_id, dk.clone())),
                            None,
                            None,
                        );
                    })
                    .flex_shrink_0()
                    .min_h(px(32.0))
                    .px(px(8.0))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesTriageDupMergeOneClick"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                )
        } else {
            view()
        };

        let inline_triage_note = if is_triage {
            issues_comment_composer(
                store,
                Some(id),
                st.triage_comment_draft,
                "issues-m-triage-note-input",
                "issues-m-triage-note-add",
                "issuesTriageNotePlaceholder",
                ActivitySurfaceMode::MobileDetail,
            )
        } else {
            view()
        };

        let arrived = format_relative_short(store, iss.created_at);
        let meta_time = if is_triage && !iss.creator_name.trim().is_empty() {
            store.tr_args(
                "issuesTriageSubmittedAt",
                &[
                    ("name", iss.creator_name.as_str()),
                    ("time", arrived.as_str()),
                ],
            )
        } else {
            arrived
        };

        let meta_strip = if is_triage {
            ui_row(6.0)
                .w_full()
                .items_center()
                .flex_wrap()
                .child(ui_txt(meta_time, T::MICRO, FontWeight::NORMAL, P::ink3()))
        } else {
            ui_row(8.0)
                .w_full()
                .items_center()
                .flex_wrap()
                .child(status_pill(store, &iss.status))
                .child(ui_txt(meta_time, T::MICRO, FontWeight::NORMAL, P::ink3()))
        };

        let mut col = ui_col(12.0)
            .w_full()
            .px(px(14.0))
            .pt(px(14.0))
            .child(meta_strip)
            .child(ui_heading(iss.title.clone(), T::TITLE, P::ink()));

        if is_triage {
            col = col.child(props_card).child(source_card).child(dup_card);
            if !iss.description.trim().is_empty() {
                col = col.child(
                    ui_col(6.0)
                        .test_id("issues-m-triage-desc-card")
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(12.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .child(ui_eyebrow(store.tr("issuesTriageDescHeading"), P::ink4()))
                        .child(ui_txt(
                            iss.description.clone(),
                            T::BODY_MOBILE,
                            FontWeight::NORMAL,
                            P::ink2(),
                        )),
                );
            }
            if !iss.subtasks.is_empty() {
                col = col.child(subs);
            }
            col = col.child(acts).child(inline_triage_note);
        } else {
            col = col
                .child(source_card)
                .child(props_card)
                .child(if !iss.description.trim().is_empty() {
                    ui_txt(
                        iss.description.clone(),
                        T::BODY_MOBILE,
                        FontWeight::NORMAL,
                        P::ink2(),
                    )
                } else {
                    ui_txt(String::new(), T::CAPTION, FontWeight::NORMAL, P::ink3())
                })
                .child(issue_git_branch_card(store, id, true))
                .child(subs)
                .child(acts);
        }
        col = col.pb(px(24.0));
        col
    });

    let bottom_dock = dynamic(move || {
        let sel_id = st.selected_issue_id.get();
        let is_triage = sel_id.is_some_and(|id| {
            !store.is_workspace_guest()
                && st.issues.with(|l| {
                    l.iter()
                        .find(|i| i.id == id)
                        .is_some_and(|i| i.status == ISSUE_STATUS_TRIAGE)
                })
        });
        let vp = store.viewport.get();
        if is_triage && let Some(tid) = sel_id {
            return ui_row(8.0)
                .test_id("issues-m-triage-dock")
                .w_full()
                .px(px(12.0))
                .pt(px(10.0))
                .pb(move || {
                    let kb = keyboard_height().0.max(0.0);
                    if kb > 0.5 {
                        px(8.0)
                    } else {
                        px(store.viewport_chrome_memo.get().safe_bottom + 10.0)
                    }
                })
                .bg(P::surface())
                .border_t_1()
                .border_color(P::line())
                .items_center()
                .child(
                    oarchat_action_button(
                        "issues-m-dock-accept",
                        Some(I::Check),
                        if vp.width < 375.0 {
                            store.tr("issuesTriageAcceptShort")
                        } else {
                            store.tr("issuesTriageAcceptCycle")
                        },
                        V::Primary,
                        vp,
                        true,
                        false,
                        false,
                        move || issues_api::triage_decide(store, tid, "accept_cycle"),
                    )
                    .flex_1(),
                )
                .child(oarchat_button(
                    "issues-m-dock-backlog",
                    store.tr("issuesTriageBacklogShort"),
                    V::Secondary,
                    vp,
                    move || issues_api::triage_decide(store, tid, "move_backlog"),
                ))
                .child(ui_icon_btn(
                    "issues-m-dock-more",
                    I::MoreHoriz,
                    18.0,
                    44.0,
                    R::MD,
                    P::ink(),
                    true,
                    move || {
                        st.modal
                            .set(IssuesModal::MobileTriageActions { issue_id: tid });
                    },
                ));
        }

        view()
            .w_full()
            .px(px(12.0))
            .pt(px(8.0))
            .pb(move || {
                let kb = keyboard_height().0.max(0.0);
                if kb > 0.5 {
                    px(8.0)
                } else {
                    px(store.viewport_chrome_memo.get().safe_bottom + 10.0)
                }
            })
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .child(issues_comment_composer(
                store,
                None,
                st.inspector_comment_draft,
                "issues-m-comment-input",
                "issues-m-comment-send",
                "issuesCommentPlaceholder",
                ActivitySurfaceMode::MobileDetail,
            ))
    });

    view()
        .test_id("issues-mobile-detail-screen")
        .size_full()
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .bg(P::canvas())
        .child(top_bar)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(body),
        )
        .child(bottom_dock)
}

/// Level-2 Mobile Channel Issues Screen (`MobileRoute::ChannelIssues`).
pub fn issues_mobile_channel_screen(store: ClientStore, channel_id: Uuid) -> View {
    issues_api::hydrate_issues(store, false);
    let st = store.issues;

    let top_bar = dynamic(move || {
        let vp = store.viewport.get();
        let top_pad = store.viewport_chrome_memo.get().safe_top;
        let ch_name = store.channels.with(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| format!("#{}", c.name))
                .unwrap_or_else(|| store.tr("issuesChannelPanelTitle"))
        });

        ui_row(8.0)
            .w_full()
            .pt(px(top_pad + 8.0))
            .pb(px(10.0))
            .px(px(12.0))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(ui_icon_btn(
                        "issues-m-ch-back",
                        I::ArrowLeft,
                        18.0,
                        44.0,
                        R::FULL,
                        P::ink(),
                        false,
                        move || st.mobile_channel_issues_id.set(None),
                    ))
                    .child(ui_heading(ch_name, T::SUBHEAD, P::ink())),
            )
            .child(oarchat_action_button(
                "issues-m-ch-new",
                Some(I::Plus),
                store.tr("issuesNewBtn"),
                V::Primary,
                vp,
                true,
                false,
                true,
                move || {
                    st.prepare_create_draft(
                        String::new(),
                        String::new(),
                        ISSUE_STATUS_TODO,
                        ISSUE_PRIORITY_HIGH,
                        Some(channel_id),
                        Some("chat".into()),
                        None,
                        None,
                        None,
                        true,
                    );
                    st.modal.set(IssuesModal::MobileQuickCreate);
                },
            ))
    });

    let body = dynamic(move || {
        let is_guest = store.is_workspace_guest();
        let bottom_pad = store.viewport_chrome_memo.get().safe_bottom + 24.0;
        let items: Vec<IssueDto> = st.issues.with(|list| {
            list.iter()
                .filter(|i| {
                    i.channel_id == Some(channel_id)
                        && (!is_guest
                            || (i.status != ISSUE_STATUS_TRIAGE
                                && i.source_type.as_deref() != Some("beacon")))
                })
                .cloned()
                .collect()
        });

        let mut col = ui_col(10.0).w_full().p(px(14.0)).pb(px(bottom_pad));
        if items.is_empty() {
            col = col.child(
                view()
                    .w_full()
                    .py(px(48.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesChannelPanelEmpty"),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
            );
        } else {
            for iss in items {
                col = col.child(render_mobile_issue_card(store, iss, false));
            }
        }
        col
    });

    view()
        .test_id("issues-mobile-channel-screen")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(top_bar)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(body),
        )
}
