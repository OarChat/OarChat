//! Centered Rich Dialogs, Destructive Confirmations, Anchored Context Menus & Mobile Bottom Sheets
//! for OarChat Issues (Quiet Precision v5.0).
//!
//! Strict UX & Zero-Flash Architecture:
//! - Modal layer (`st.modal`) and fallback keyboard-popover layer (`st.popover`) live in
//!   INDEPENDENT reactive `dynamic(...)` siblings, so opening/closing ANY dropdown menu NEVER
//!   remounts the enclosing dialog or replays its backdrop entrance animation.
//! - Every button-triggered dropdown uses NSH native `overlay().anchor(&btn_ref)` + OarChat's
//!   official `oarchat_context_menu_card` (compact `212–240pt` menu, semantic icon colors,
//!   active `.with_selected(true)` checkmarks, `.bounded_height()` scroll, zero dark backdrop).
//! - Create/Project/Cycle/GitWebhooks/Shortcuts dialogs use `oarchat_rich_dialog_reactive` /
//!   `oarchat_rich_dialog` + `oarchat_dialog_field` + `oarchat_dialog_esc_hint`.
//! - Destructive Delete uses centered `oarchat_confirm_dialog` (`destr: true`).
//! - Mobile Status/Priority/Assignee pickers use `oarchat_bottom_sheet_overlay` with active
//!   `.with_selected(true)` marks.
//! - Auto-saving switches (`Create more`, `Show completed`) trigger ZERO toast.

use crate::issues_api;
use crate::issues_state::{
    IssuesActivityQuote, IssuesGroupBy, IssuesModal, IssuesPopover, IssuesPopoverAnchor,
    TriageSort, TriageSourceFilter,
};
use crate::issues_view::activity::{make_quote_snippet, parse_comment_quote};
use crate::issues_view::git_branch::{
    render_git_integration_dialog, render_mobile_git_branch_sheet,
};
use crate::issues_view::projects::{
    build_project_form_popover_menu, render_desktop_project_modal,
    render_mobile_nav_switcher_sheet, render_mobile_project_actions_sheet,
    render_mobile_project_form_overlay, render_project_calendar_card,
};
use crate::issues_view::{
    ALL_PICKABLE_PRIORITIES, ALL_PICKABLE_STATUSES, copy_to_clipboard_with_toast,
    find_similar_issue_for_triage, label_tone_color, priority_icon_and_colors, priority_label_key,
    quiet_label_chip_for, quiet_label_chip_removable, source_badge, status_icon_and_color,
    status_label_key,
};
use crate::state::ClientStore;
use chrono::{Datelike, Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    BatchUpdateIssuesRequest, ISSUE_LABEL_TONES, ISSUE_PRIORITY_URGENT, ISSUE_STATUS_CANCELED,
    ISSUE_STATUS_TRIAGE, MAX_LABELS_PER_ISSUE, UpdateIssueRequest, default_issue_label_tone,
    generate_issue_git_branch,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, OarChatButtonVariant as V,
    OarChatDialogIconTone, OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, oarchat_action_button, oarchat_bottom_sheet_overlay,
    oarchat_button, oarchat_confirm_dialog, oarchat_context_menu_card, oarchat_dialog_esc_hint,
    oarchat_dialog_field, oarchat_input, oarchat_rich_dialog, oarchat_rich_dialog_reactive,
    oarchat_search_input, oarchat_switch, oarchat_textarea, tide_icon, ui_col, ui_divider,
    ui_eyebrow, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn compute_snooze_presets() -> Vec<(&'static str, &'static str, chrono::DateTime<Utc>)> {
    let now = Utc::now();
    let in_1h = now + Duration::hours(1);
    let tomorrow_naive = (now + Duration::days(1))
        .date_naive()
        .and_hms_opt(9, 0, 0)
        .map(|dt| dt.and_utc())
        .unwrap_or_else(|| now + Duration::hours(18));
    let tomorrow = if tomorrow_naive > now + Duration::minutes(30) {
        tomorrow_naive
    } else {
        now + Duration::hours(18)
    };
    let days_to_mon = (7 - now.weekday().num_days_from_monday() as i64).max(1);
    let next_mon = (now + Duration::days(days_to_mon))
        .date_naive()
        .and_hms_opt(9, 0, 0)
        .map(|dt| dt.and_utc())
        .unwrap_or_else(|| now + Duration::days(days_to_mon));
    let in_1w = now + Duration::days(7);
    vec![
        ("1h", "issuesTriageSnooze1h", in_1h),
        ("tomorrow", "issuesTriageSnoozeTomorrow", tomorrow),
        ("next_week", "issuesTriageSnoozeNextWeek", next_mon),
        ("1w", "issuesTriageSnooze1w", in_1w),
    ]
}

fn render_label_tone_swatches(id_prefix: &str, active_tone: Signal<String>) -> View {
    let mut row = ui_row(6.0).items_center();
    for &tone in ISSUE_LABEL_TONES {
        let tone_str = tone.to_string();
        let tone_chk = tone_str.clone();
        row = row.child(
            ui_pressable(&format!("{id_prefix}-{tone}"), move || {
                active_tone.set(tone_str.clone());
            })
            .w(px(20.0))
            .h(px(20.0))
            .rounded(px(R::FULL))
            .border_2()
            .border_color(move || {
                if active_tone.get().eq_ignore_ascii_case(&tone_chk) {
                    P::ink()
                } else {
                    P::transparent()
                }
            })
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(11.0))
                    .h(px(11.0))
                    .rounded(px(R::FULL))
                    .bg(label_tone_color(tone)),
            ),
        );
    }
    row
}

fn render_labels_combobox_card(
    store: ClientStore,
    target_ids: Vec<Uuid>,
    for_create: bool,
) -> View {
    let st = store.issues;
    let vp = store.viewport.get_untracked();
    let is_guest = store.is_workspace_guest_untracked();
    let is_batch = !for_create && target_ids.len() > 1;
    let single_issue_id = if !for_create && target_ids.len() == 1 {
        Some(target_ids[0])
    } else {
        None
    };
    let targets_for_list = target_ids.clone();
    let targets_for_create = target_ids.clone();
    let targets_for_cap = target_ids;

    let cap_pill = dynamic(move || {
        if is_batch {
            let n = targets_for_cap.len().to_string();
            return view()
                .test_id("issues-labels-cap")
                .flex_shrink_0()
                .px(px(6.5))
                .py(px(2.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .child(
                    text(format!("×{n}"))
                        .font_family(F::MONO)
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::accent()),
                );
        }
        let count = if for_create {
            st.draft_labels.with(Vec::len)
        } else if let Some(iid) = single_issue_id {
            st.issues.with(|list| {
                list.iter()
                    .find(|i| i.id == iid)
                    .map_or(0, |i| i.labels.len())
            })
        } else {
            0
        };
        let at_cap = count >= MAX_LABELS_PER_ISSUE;
        view()
            .test_id("issues-labels-cap")
            .flex_shrink_0()
            .px(px(6.5))
            .py(px(2.0))
            .rounded(px(R::FULL))
            .bg(if at_cap { P::amber_soft() } else { P::well() })
            .child(
                text(format!("{count}/{MAX_LABELS_PER_ISSUE}"))
                    .font_family(F::MONO)
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if at_cap { P::amber_text() } else { P::ink3() }),
            )
    });

    let inline_create_slot = dynamic(move || {
        if is_guest {
            return view();
        }
        let raw_q = st.label_picker_query.get();
        let clean_q: String = raw_q.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean_q.is_empty() || clean_q.chars().count() > 32 {
            return view();
        }
        let q_lower = clean_q.to_ascii_lowercase();
        let current_selected: Vec<String> = if for_create {
            st.draft_labels.get()
        } else if let Some(iid) = single_issue_id {
            st.issues.with(|list| {
                list.iter()
                    .find(|i| i.id == iid)
                    .map(|i| i.labels.clone())
                    .unwrap_or_default()
            })
        } else {
            Vec::new()
        };
        let exists_in_catalog = st.workspace_labels.with(|lbs| {
            lbs.iter()
                .any(|l| l.name.trim().to_ascii_lowercase() == q_lower)
        });
        let exists_in_sel = current_selected
            .iter()
            .any(|l| l.trim().to_ascii_lowercase() == q_lower);
        if exists_in_catalog
            || exists_in_sel
            || (!is_batch && current_selected.len() >= MAX_LABELS_PER_ISSUE)
        {
            return view();
        }

        let name_for_btn = clean_q.clone();
        let batch_ids = if is_batch {
            targets_for_create.clone()
        } else {
            Vec::new()
        };
        ui_col(7.0)
            .test_id("issues-labels-inline-create")
            .w_full()
            .p(px(8.0))
            .rounded(px(R::SM))
            .bg(P::sheet_bg())
            .border_1()
            .border_color(P::accent_border())
            .child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_txt(
                            store.tr_args("issuesLabelCreateInline", &[("name", &clean_q)]),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                    )
                    .child(
                        ui_pressable("issues-labels-create-submit", move || {
                            let tone = st.label_picker_new_tone.get_untracked();
                            issues_api::create_workspace_label(
                                store,
                                name_for_btn.clone(),
                                tone,
                                String::new(),
                                single_issue_id,
                                for_create,
                                batch_ids.clone(),
                            );
                            st.label_picker_query.set(String::new());
                        })
                        .flex_shrink_0()
                        .h(px(24.0))
                        .px(px(9.0))
                        .rounded(px(R::SM))
                        .bg(P::brand_surface())
                        .hover(|s| s.bg(P::brand_surface_deep()))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("issuesLabelCreateBtn"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::on_brand(),
                        )),
                    ),
            )
            .child(render_label_tone_swatches(
                "issues-labels-tone",
                st.label_picker_new_tone,
            ))
    });

    let rows_list = dynamic(move || {
        let q = st.label_picker_query.get().trim().to_ascii_lowercase();
        let selected_names: Vec<String> = if for_create {
            st.draft_labels.get()
        } else if let Some(iid) = single_issue_id {
            st.issues.with(|list| {
                list.iter()
                    .find(|i| i.id == iid)
                    .map(|i| i.labels.clone())
                    .unwrap_or_default()
            })
        } else {
            // In batch mode, mark a label as selected if ALL targeted issues carry it.
            let target_issues: Vec<Vec<String>> = st.issues.with(|list| {
                list.iter()
                    .filter(|i| targets_for_list.contains(&i.id))
                    .map(|i| i.labels.clone())
                    .collect()
            });
            if target_issues.is_empty() {
                Vec::new()
            } else {
                target_issues[0]
                    .iter()
                    .filter(|lb| {
                        let k = lb.trim().to_ascii_lowercase();
                        target_issues[1..]
                            .iter()
                            .all(|other| other.iter().any(|o| o.trim().to_ascii_lowercase() == k))
                    })
                    .cloned()
                    .collect()
            }
        };
        let at_cap = !is_batch && selected_names.len() >= MAX_LABELS_PER_ISSUE;
        let catalog = st.workspace_labels.get();

        // Merge currently selected labels (including legacy/custom ones!) + workspace catalog
        let mut merged: Vec<(String, String, u32, bool)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for name in &selected_names {
            let k = name.trim().to_ascii_lowercase();
            if seen.insert(k.clone()) {
                let (tone, cnt) = catalog
                    .iter()
                    .find(|c| c.name.trim().to_ascii_lowercase() == k)
                    .map(|c| (c.color_token.clone(), c.issue_count))
                    .unwrap_or_else(|| (default_issue_label_tone(name).to_string(), 1));
                merged.push((name.clone(), tone, cnt, true));
            }
        }
        for c in &catalog {
            let k = c.name.trim().to_ascii_lowercase();
            if seen.insert(k) {
                merged.push((c.name.clone(), c.color_token.clone(), c.issue_count, false));
            }
        }

        let matched: Vec<(String, String, u32, bool)> = merged
            .into_iter()
            .filter(|(n, _, _, _)| q.is_empty() || n.to_ascii_lowercase().contains(&q))
            .collect();

        let sel_rows: Vec<(String, String, u32, bool)> =
            matched.iter().filter(|x| x.3).cloned().collect();
        let unsel_rows: Vec<(String, String, u32, bool)> =
            matched.iter().filter(|x| !x.3).cloned().collect();

        let mut col = ui_col(2.0).w_full();
        if is_batch {
            col = col.child(view().px(px(6.0)).pb(px(3.0)).child(ui_txt(
                store.tr_args(
                    "issuesLabelBatchApplyHint",
                    &[("n", &targets_for_list.len().to_string())],
                ),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink3(),
            )));
        }

        let make_row = |name: String, tone: String, cnt: u32, is_on: bool| {
            let disabled = !is_on && at_cap;
            let click_name = name.clone();
            let batch_ids = targets_for_list.clone();
            let row_id = format!("issues-pop-lbl-{}", name);
            let mut btn = ui_pressable(&row_id, move || {
                if disabled {
                    return;
                }
                if for_create {
                    issues_api::toggle_draft_label(store, &click_name);
                } else if let Some(iid) = single_issue_id {
                    issues_api::toggle_issue_label(store, iid, &click_name);
                } else if !batch_ids.is_empty() {
                    issues_api::toggle_batch_label(store, batch_ids.clone(), &click_name);
                }
            })
            .w_full()
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .bg(P::transparent())
            .hover(move |s| {
                if disabled {
                    s.bg(P::transparent())
                } else {
                    s.bg(P::subtle())
                }
            })
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0));
            if disabled {
                btn = btn.opacity(0.42_f32);
            }
            let chk_box = view()
                .flex_shrink_0()
                .w(px(15.0))
                .h(px(15.0))
                .rounded(px(4.0))
                .border_1()
                .bg(if is_on {
                    P::brand_surface()
                } else {
                    P::surface()
                })
                .border_color(if is_on {
                    P::brand_surface()
                } else {
                    P::line_strong()
                })
                .items_center()
                .justify_center()
                .child(if is_on {
                    tide_icon(I::Check, 10.0, P::on_brand())
                } else {
                    view()
                });
            btn.child(
                ui_row(7.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(chk_box)
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(R::FULL))
                            .bg(label_tone_color(&tone)),
                    )
                    .child(
                        ui_txt(name, T::CAPTION, FontWeight::MEDIUM, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    ),
            )
            .child(
                text(cnt.to_string())
                    .font_family(F::MONO)
                    .text_size(px(10.5))
                    .text_color(P::ink4()),
            )
        };

        let no_matches = sel_rows.is_empty() && unsel_rows.is_empty();
        if !sel_rows.is_empty() {
            col = col.child(view().px(px(6.0)).pt(px(2.0)).child(ui_eyebrow(
                store.tr("issuesLabelSelectedSection"),
                P::ink3(),
            )));
            for (n, t, c, on) in sel_rows {
                col = col.child(make_row(n, t, c, on));
            }
        }
        if !unsel_rows.is_empty() {
            col = col.child(view().px(px(6.0)).pt(px(4.0)).child(ui_eyebrow(
                store.tr("issuesLabelWorkspaceSection"),
                P::ink3(),
            )));
            for (n, t, c, on) in unsel_rows {
                col = col.child(make_row(n, t, c, on));
            }
        }
        if no_matches {
            col = col.child(view().w_full().py(px(14.0)).items_center().child(ui_txt(
                store.tr("issuesLabelEmptyCatalog"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            )));
        }
        col
    });

    let menu_w = (vp.width - 32.0).clamp(220.0, 278.0);
    let mut card = ui_col(7.0)
        .test_id("issues-labels-menu")
        .w(px(menu_w))
        .p(px(9.0))
        .rounded(px(R::LG))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .child(
            ui_row(6.0)
                .w_full()
                .items_center()
                .child(view().flex_1().min_w(px(0.0)).child(oarchat_search_input(
                    "issues-labels-search",
                    Some("issues-labels-search-clear"),
                    st.label_picker_query,
                    &store.tr("issuesLabelSearchPlaceholder"),
                    vp,
                )))
                .child(cap_pill),
        )
        .child(inline_create_slot)
        .child(
            scroll()
                .w_full()
                .max_h(px(224.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(rows_list),
        );

    if !is_guest && !for_create {
        card = card.child(ui_divider()).child(
            ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_pressable("issues-labels-open-manager", move || {
                        batch(|| {
                            st.dismiss_popovers();
                            st.label_mgr_search.set(String::new());
                            st.label_mgr_edit_id.set(None);
                            st.modal.set(IssuesModal::ManageLabels);
                        });
                    })
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .hover(|s| s.bg(P::subtle()))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(tide_icon(I::Sliders, 12.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("issuesLabelManageLink"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
                )
                .child(
                    view()
                        .px(px(5.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            text("L")
                                .font_family(F::MONO)
                                .text_size(px(10.0))
                                .text_color(P::ink3()),
                        ),
                ),
        );
    }
    card
}

fn render_label_filter_menu_card(store: ClientStore) -> View {
    let st = store.issues;
    let vp = store.viewport.get_untracked();
    ui_col(7.0)
        .test_id("issues-filter-label-menu")
        .w(px(248.0))
        .p(px(9.0))
        .rounded(px(R::LG))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .child(oarchat_search_input(
            "issues-filter-label-search",
            Some("issues-filter-label-search-clear"),
            st.label_picker_query,
            &store.tr("issuesLabelSearchPlaceholder"),
            vp,
        ))
        .child(
            scroll()
                .w_full()
                .max_h(px(236.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(dynamic(move || {
                    let q = st.label_picker_query.get().trim().to_ascii_lowercase();
                    let cur_filter = st.filter_label.get().map(|s| s.trim().to_ascii_lowercase());
                    let catalog = st.workspace_labels.get();
                    let total_issues = st.issues.with(Vec::len);

                    let mut col = ui_col(2.0).w_full();
                    let all_active = cur_filter.is_none();
                    col = col.child(
                        ui_pressable("issues-filter-lbl-all", move || {
                            st.filter_label.set(None);
                            st.dismiss_popovers();
                        })
                        .w_full()
                        .h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(R::SM))
                        .bg(if all_active {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(P::subtle()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(7.0)
                                .items_center()
                                .child(tide_icon(
                                    I::Bookmark,
                                    12.0,
                                    if all_active { P::accent() } else { P::ink3() },
                                ))
                                .child(ui_txt(
                                    store.tr("issuesLabelFilterClear"),
                                    T::CAPTION,
                                    if all_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    if all_active { P::accent() } else { P::ink() },
                                )),
                        )
                        .child(
                            text(total_issues.to_string())
                                .font_family(F::MONO)
                                .text_size(px(10.5))
                                .text_color(P::ink4()),
                        ),
                    );

                    for lb in catalog {
                        if !q.is_empty() && !lb.name.to_ascii_lowercase().contains(&q) {
                            continue;
                        }
                        let is_sel = cur_filter
                            .as_deref()
                            .is_some_and(|f| f == lb.name.trim().to_ascii_lowercase());
                        let pick_name = lb.name.clone();
                        col = col.child(
                            ui_pressable(&format!("issues-filter-lbl-{}", lb.name), move || {
                                st.filter_label.set(Some(pick_name.clone()));
                                st.dismiss_popovers();
                            })
                            .w_full()
                            .h(px(30.0))
                            .px(px(8.0))
                            .rounded(px(R::SM))
                            .bg(if is_sel {
                                P::accent_soft()
                            } else {
                                P::transparent()
                            })
                            .hover(|s| s.bg(P::subtle()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                ui_row(7.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .items_center()
                                    .child(
                                        view()
                                            .flex_shrink_0()
                                            .w(px(6.5))
                                            .h(px(6.5))
                                            .rounded(px(R::FULL))
                                            .bg(label_tone_color(&lb.color_token)),
                                    )
                                    .child(
                                        ui_txt(
                                            lb.name,
                                            T::CAPTION,
                                            if is_sel {
                                                FontWeight::SEMIBOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            },
                                            if is_sel { P::accent() } else { P::ink() },
                                        )
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate(),
                                    ),
                            )
                            .child(
                                ui_row(5.0)
                                    .flex_shrink_0()
                                    .items_center()
                                    .child(
                                        text(lb.issue_count.to_string())
                                            .font_family(F::MONO)
                                            .text_size(px(10.5))
                                            .text_color(P::ink4()),
                                    )
                                    .child(if is_sel {
                                        tide_icon(I::Check, 12.0, P::accent())
                                    } else {
                                        view()
                                    }),
                            ),
                        );
                    }
                    col
                })),
        )
}

/// Mounts the independent modal layer and fallback keyboard-triggered menu layer.
///
/// Crucially, `modal_layer` ONLY subscribes to `st.modal` and NEVER reads `st.popover`,
/// eliminating any backdrop/dialog remount flash when interacting with anchored dropdown menus.
pub fn render_issues_overlays(store: ClientStore) -> AnyElement {
    let st = store.issues;
    let modal_layer = dynamic(move || {
        let modal = st.modal.get();
        if modal == IssuesModal::None {
            return view();
        }
        render_modal_layer(store, modal)
    });

    let keyboard_popover_layer = dynamic(move || {
        let pop = st.popover.get();
        if !pop.is_keyboard_anchored() {
            return view();
        }
        let close = move || st.dismiss_popovers();
        let card = build_popover_menu_card(store, pop, false);
        view()
            .test_id("issues-popover-backdrop")
            .absolute()
            .inset_0()
            .pt(px(84.0))
            .items_center()
            .justify_start()
            .on_press(move |_: &()| close())
            .child(view().on_press(|_: &()| {}).child(card))
    });

    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(modal_layer)
        .child(keyboard_popover_layer)
        .into_element()
}

/// Anchors an official Quiet Precision `oarchat_context_menu_card` directly to `anchor_ref`
/// via NSH native `overlay()`, with automatic edge flip, 8pt viewport margin, outside-click
/// dismissal, and Escape consumption.
pub(crate) fn render_anchored_issues_menu(
    store: ClientStore,
    anchor_ref: &ElementRef,
    placement: Placement,
    align: Align,
    pop: IssuesPopover,
    skip_enter: bool,
) -> Overlay {
    let st = store.issues;
    let close = move || st.dismiss_popovers();
    let card = build_popover_menu_card(store, pop, skip_enter);
    overlay()
        .anchor(anchor_ref)
        .placement(placement)
        .align(align)
        .offset(Points(6.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            close();
        })
        .child(card)
}

/// Builds an official Quiet Precision v5.0 `oarchat_context_menu_card` for any `IssuesPopover`.
pub(crate) fn build_popover_menu_card(
    store: ClientStore,
    pop: IssuesPopover,
    skip_enter: bool,
) -> View {
    let st = store.issues;
    let reduce_motion = store.viewport.get_untracked().reduce_motion;

    let spec = match pop {
        IssuesPopover::None => return view(),
        IssuesPopover::Display => {
            let cur_g = st.group_by.get_untracked();
            let show_done = st.show_completed.get_untracked();
            let group_rows = vec![
                ContextMenuRow::action(
                    "issues-grp-by-status",
                    I::ListChecks,
                    store.tr("issuesGroupByStatus"),
                    move || {
                        st.group_by.set(IssuesGroupBy::Status);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_g == IssuesGroupBy::Status),
                ContextMenuRow::action(
                    "issues-grp-by-prio",
                    I::AlertTriangle,
                    store.tr("issuesGroupByPriority"),
                    move || {
                        st.group_by.set(IssuesGroupBy::Priority);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_g == IssuesGroupBy::Priority),
                ContextMenuRow::action(
                    "issues-grp-by-assignee",
                    I::User,
                    store.tr("issuesGroupByAssignee"),
                    move || {
                        st.group_by.set(IssuesGroupBy::Assignee);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_g == IssuesGroupBy::Assignee),
                ContextMenuRow::action(
                    "issues-grp-by-channel",
                    I::Hash,
                    store.tr("issuesGroupByChannel"),
                    move || {
                        st.group_by.set(IssuesGroupBy::Channel);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_g == IssuesGroupBy::Channel),
            ];
            let toggle_rows = vec![
                ContextMenuRow::action(
                    "issues-show-done-switch",
                    I::CheckCircle,
                    store.tr("issuesShowCompleted"),
                    move || {
                        st.show_completed.update(|v| *v = !*v);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(show_done),
            ];
            ContextMenuSpec::new("issues-display-menu", 224.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesGroupBy"),
                    group_rows,
                ))
                .group(ContextMenuGroup::unnamed(toggle_rows))
        }
        IssuesPopover::Status {
            target_ids,
            for_create,
            ..
        } => {
            let is_guest = store.is_workspace_guest_untracked();
            let current = if for_create {
                Some(st.draft_status.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.status.clone())
                })
            } else {
                None
            };
            let rows: Vec<ContextMenuRow> = ALL_PICKABLE_STATUSES
                .iter()
                .filter(|&&s| !is_guest || s != ISSUE_STATUS_TRIAGE)
                .map(|&status| {
                    let (ic, col) = status_icon_and_color(status);
                    let ids = target_ids.clone();
                    let sval = status.to_string();
                    let is_sel = current.as_deref() == Some(status);
                    ContextMenuRow::action(
                        format!("issues-pop-st-{status}"),
                        ic,
                        store.tr(status_label_key(status)),
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_status.set(sval.clone());
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        status: Some(sval.clone()),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            } else if !ids.is_empty() {
                                issues_api::batch_update_issues(
                                    store,
                                    BatchUpdateIssuesRequest {
                                        issue_ids: ids.clone(),
                                        status: Some(sval.clone()),
                                        ..Default::default()
                                    },
                                );
                            }
                        },
                    )
                    .with_icon_color(col)
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-status-menu", 216.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(store.tr("issuesPropStatus"), rows))
        }
        IssuesPopover::Priority {
            target_ids,
            for_create,
            ..
        } => {
            let current = if for_create {
                Some(st.draft_priority.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.priority.clone())
                })
            } else {
                None
            };
            let rows: Vec<ContextMenuRow> = ALL_PICKABLE_PRIORITIES
                .iter()
                .map(|&prio| {
                    let (ic, fg, _) = priority_icon_and_colors(prio);
                    let ids = target_ids.clone();
                    let pval = prio.to_string();
                    let is_sel = current.as_deref() == Some(prio);
                    ContextMenuRow::action(
                        format!("issues-pop-pr-{prio}"),
                        ic,
                        store.tr(priority_label_key(prio)),
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_priority.set(pval.clone());
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        priority: Some(pval.clone()),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            } else if !ids.is_empty() {
                                issues_api::batch_update_issues(
                                    store,
                                    BatchUpdateIssuesRequest {
                                        issue_ids: ids.clone(),
                                        priority: Some(pval.clone()),
                                        ..Default::default()
                                    },
                                );
                            }
                        },
                    )
                    .with_icon_color(fg)
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-priority-menu", 212.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesPropPriority"),
                    rows,
                ))
        }
        IssuesPopover::Assignee {
            target_ids,
            for_create,
            ..
        } => {
            let current = if for_create {
                Some(st.draft_assignee_id.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.assignee_id)
                })
            } else {
                None
            };
            let mut choices: Vec<(Option<Uuid>, String)> =
                vec![(None, store.tr("issuesUnassigned"))];
            store.members.with_untracked(|ms| {
                for m in ms {
                    choices.push((Some(m.id), m.display_name.clone()));
                }
            });
            let rows: Vec<ContextMenuRow> = choices
                .into_iter()
                .map(|(uid_opt, label)| {
                    let ids = target_ids.clone();
                    let is_sel = current == Some(uid_opt);
                    ContextMenuRow::action(
                        format!(
                            "issues-pop-as-{}",
                            uid_opt
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| "none".into())
                        ),
                        I::User,
                        label,
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_assignee_id.set(uid_opt);
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        assignee_id: Some(uid_opt),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            } else if !ids.is_empty() {
                                issues_api::batch_update_issues(
                                    store,
                                    BatchUpdateIssuesRequest {
                                        issue_ids: ids.clone(),
                                        assignee_id: Some(uid_opt),
                                        ..Default::default()
                                    },
                                );
                            }
                        },
                    )
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-assignee-menu", 232.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesPropAssignee"),
                    rows,
                ))
        }
        IssuesPopover::Cycle {
            target_ids,
            for_create,
            ..
        } => {
            let current = if for_create {
                Some(st.draft_cycle_id.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.cycle_id)
                })
            } else {
                None
            };
            let mut choices: Vec<(Option<Uuid>, String)> = vec![(None, store.tr("issuesNoCycle"))];
            st.cycles.with_untracked(|cs| {
                for c in cs {
                    choices.push((Some(c.id), c.name.clone()));
                }
            });
            let rows: Vec<ContextMenuRow> = choices
                .into_iter()
                .map(|(cid_opt, label)| {
                    let ids = target_ids.clone();
                    let is_sel = current == Some(cid_opt);
                    ContextMenuRow::action(
                        format!(
                            "issues-pop-cy-{}",
                            cid_opt
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| "none".into())
                        ),
                        I::RefreshCw,
                        label,
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_cycle_id.set(cid_opt);
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        cycle_id: Some(cid_opt),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            } else if !ids.is_empty() {
                                issues_api::batch_update_issues(
                                    store,
                                    BatchUpdateIssuesRequest {
                                        issue_ids: ids.clone(),
                                        cycle_id: Some(cid_opt),
                                        ..Default::default()
                                    },
                                );
                            }
                        },
                    )
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-cycle-menu", 232.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(store.tr("issuesPropCycle"), rows))
        }
        IssuesPopover::Project {
            target_ids,
            for_create,
            ..
        } => {
            let current = if for_create {
                Some(st.draft_project_id.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.project_id)
                })
            } else {
                None
            };
            let mut choices: Vec<(Option<Uuid>, String)> =
                vec![(None, store.tr("issuesNoProject"))];
            st.projects.with_untracked(|ps| {
                for p in ps {
                    choices.push((Some(p.id), p.name.clone()));
                }
            });
            let rows: Vec<ContextMenuRow> = choices
                .into_iter()
                .map(|(pid_opt, label)| {
                    let ids = target_ids.clone();
                    let is_sel = current == Some(pid_opt);
                    ContextMenuRow::action(
                        format!(
                            "issues-pop-pj-{}",
                            pid_opt
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| "none".into())
                        ),
                        I::Layers,
                        label,
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_project_id.set(pid_opt);
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        project_id: Some(pid_opt),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            }
                        },
                    )
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-project-menu", 240.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesPropProject"),
                    rows,
                ))
        }
        IssuesPopover::Channel {
            target_ids,
            for_create,
            ..
        } => {
            let current = if for_create {
                Some(st.draft_channel_id.get_untracked())
            } else if target_ids.len() == 1 {
                st.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == target_ids[0])
                        .map(|i| i.channel_id)
                })
            } else {
                None
            };
            let mut choices: Vec<(Option<Uuid>, String)> = if store.is_workspace_guest_untracked() {
                Vec::new()
            } else {
                vec![(None, "-".to_string())]
            };
            store.channels.with_untracked(|chs| {
                for c in chs.iter().filter(|c| !c.is_direct()) {
                    choices.push((Some(c.id), c.name.clone()));
                }
            });
            let rows: Vec<ContextMenuRow> = choices
                .into_iter()
                .map(|(cid_opt, label)| {
                    let ids = target_ids.clone();
                    let is_sel = current == Some(cid_opt);
                    ContextMenuRow::action(
                        format!(
                            "issues-pop-ch-{}",
                            cid_opt
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| "none".into())
                        ),
                        I::Hash,
                        label,
                        move || {
                            st.dismiss_popovers();
                            if for_create {
                                st.draft_channel_id.set(cid_opt);
                            } else if ids.len() == 1 {
                                issues_api::update_issue_fields(
                                    store,
                                    ids[0],
                                    UpdateIssueRequest {
                                        channel_id: Some(cid_opt),
                                        ..Default::default()
                                    },
                                    false,
                                );
                            }
                        },
                    )
                    .with_selected(is_sel)
                })
                .collect();
            ContextMenuSpec::new("issues-channel-menu", 232.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesPropChannel"),
                    rows,
                ))
        }
        IssuesPopover::Labels {
            target_ids,
            for_create,
            ..
        } => {
            return render_labels_combobox_card(store, target_ids, for_create);
        }
        IssuesPopover::LabelFilter => {
            return render_label_filter_menu_card(store);
        }
        IssuesPopover::TriageAcceptMore { issue_id } => {
            let next_cycle = st.cycles.with_untracked(|cs| {
                cs.iter()
                    .find(|c| c.status == "upcoming")
                    .or_else(|| cs.iter().find(|c| c.status != "active"))
                    .map(|c| (c.id, c.name.clone()))
            });
            let mut rows = vec![
                ContextMenuRow::action(
                    "issues-triage-pop-accept-cycle",
                    I::Check,
                    store.tr("issuesTriageAcceptCycle"),
                    move || {
                        st.dismiss_popovers();
                        issues_api::triage_decide(store, issue_id, "accept_cycle");
                    },
                )
                .with_icon_color(P::accent())
                .with_shortcut("E"),
                ContextMenuRow::action(
                    "issues-triage-pop-accept-progress",
                    I::RefreshCw,
                    store.tr("issuesTriageAcceptProgress"),
                    move || {
                        st.dismiss_popovers();
                        issues_api::triage_decide(store, issue_id, "accept_progress");
                    },
                )
                .with_icon_color(P::accent()),
            ];
            if let Some((nc_id, nc_name)) = next_cycle {
                rows.push(
                    ContextMenuRow::action(
                        "issues-triage-pop-accept-next-cycle",
                        I::Clock,
                        store.tr("issuesTriageAcceptNextCycle"),
                        move || {
                            st.dismiss_popovers();
                            issues_api::triage_decide_ext(
                                store,
                                issue_id,
                                "accept_cycle",
                                Some(nc_id),
                                None,
                                None,
                                None,
                            );
                        },
                    )
                    .with_trailing(nc_name),
                );
            }
            ContextMenuSpec::new("issues-triage-accept-menu", 248.0).group(
                ContextMenuGroup::titled(store.tr("issuesTriageAcceptMenuTitle"), rows),
            )
        }
        IssuesPopover::TriageMoreActions { issue_id } => {
            let key_hint = st
                .issues
                .with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.key.clone())
                })
                .unwrap_or_default();
            let primary_group = vec![
                ContextMenuRow::action(
                    "issues-triage-more-progress",
                    I::RefreshCw,
                    store.tr("issuesTriageAcceptProgress"),
                    move || {
                        st.dismiss_popovers();
                        issues_api::triage_decide(store, issue_id, "accept_progress");
                    },
                )
                .with_icon_color(P::accent()),
                ContextMenuRow::action(
                    "issues-triage-more-merge",
                    I::Link,
                    store.tr("issuesTriageMergeBtn"),
                    move || {
                        st.triage_merge_query.set(String::new());
                        st.popover.set(IssuesPopover::TriageMerge {
                            issue_id,
                            anchor: IssuesPopoverAnchor::TriageMore,
                        });
                    },
                )
                .with_shortcut("M"),
                ContextMenuRow::action(
                    "issues-triage-more-snooze",
                    I::Clock,
                    store.tr("issuesTriageSnoozeBtn"),
                    move || {
                        st.popover.set(IssuesPopover::TriageSnooze {
                            issue_id,
                            anchor: IssuesPopoverAnchor::TriageMore,
                        });
                    },
                )
                .with_shortcut("H"),
            ];
            let decline_group = vec![
                ContextMenuRow::action(
                    "issues-triage-more-archive",
                    I::Close,
                    store.tr("issuesTriageDeclineArchive"),
                    move || {
                        st.dismiss_popovers();
                        issues_api::triage_decide(store, issue_id, "cancel");
                    },
                )
                .with_shortcut("D"),
                ContextMenuRow::danger(
                    "issues-triage-more-delete",
                    I::Trash,
                    store.tr("issuesTriageDeclineDelete"),
                    move || {
                        st.dismiss_popovers();
                        st.modal.set(IssuesModal::ConfirmDelete {
                            issue_ids: vec![issue_id],
                            key_hint: key_hint.clone(),
                        });
                    },
                ),
            ];
            ContextMenuSpec::new("issues-triage-more-menu", 252.0)
                .group(ContextMenuGroup::titled(
                    store.tr("issuesTriageMoreActions"),
                    primary_group,
                ))
                .group(ContextMenuGroup::unnamed(decline_group))
        }
        IssuesPopover::TriageSnooze { issue_id, .. } => {
            let rows: Vec<ContextMenuRow> = compute_snooze_presets()
                .into_iter()
                .map(|(slug, key, until)| {
                    ContextMenuRow::action(
                        format!("issues-triage-snooze-{slug}"),
                        I::Clock,
                        store.tr(key),
                        move || {
                            st.dismiss_popovers();
                            issues_api::triage_decide_ext(
                                store,
                                issue_id,
                                "snooze",
                                None,
                                None,
                                Some(until),
                                None,
                            );
                        },
                    )
                })
                .collect();
            ContextMenuSpec::new("issues-triage-snooze-menu", 224.0).group(
                ContextMenuGroup::titled(store.tr("issuesTriageSnoozeTitle"), rows),
            )
        }
        IssuesPopover::TriageDecline { issue_id } => {
            let key_hint = st
                .issues
                .with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.key.clone())
                })
                .unwrap_or_default();
            let rows = vec![
                ContextMenuRow::action(
                    "issues-triage-decline-archive",
                    I::Close,
                    store.tr("issuesTriageDeclineArchive"),
                    move || {
                        st.dismiss_popovers();
                        issues_api::triage_decide(store, issue_id, "cancel");
                    },
                )
                .with_shortcut("D"),
                ContextMenuRow::danger(
                    "issues-triage-decline-delete",
                    I::Trash,
                    store.tr("issuesTriageDeclineDelete"),
                    move || {
                        st.dismiss_popovers();
                        st.modal.set(IssuesModal::ConfirmDelete {
                            issue_ids: vec![issue_id],
                            key_hint: key_hint.clone(),
                        });
                    },
                ),
            ];
            ContextMenuSpec::new("issues-triage-decline-menu", 248.0).group(
                ContextMenuGroup::titled(store.tr("issuesTriageDeclineMenuTitle"), rows),
            )
        }
        IssuesPopover::TriageFilters => {
            let urgent_on =
                st.filter_priority.get_untracked().as_deref() == Some(ISSUE_PRIORITY_URGENT);
            let unassigned_on = st.triage_unassigned_only.get_untracked();
            let snoozed_cnt = st.snoozed_triage_count();
            let viewing_snoozed = st.triage_show_snoozed.get_untracked();
            let cur_sort = st.triage_sort.get_untracked();
            let has_any_filter = urgent_on
                || unassigned_on
                || viewing_snoozed
                || st.triage_source_filter.get_untracked() != TriageSourceFilter::All
                || !st.search_query.get_untracked().trim().is_empty();

            let mut filter_rows = vec![
                ContextMenuRow::action(
                    "issues-triage-filter-urgent",
                    I::AlertTriangle,
                    store.tr("issuesTriageFilterUrgent"),
                    move || {
                        if st.filter_priority.get_untracked().as_deref()
                            == Some(ISSUE_PRIORITY_URGENT)
                        {
                            st.filter_priority.set(None);
                        } else {
                            st.filter_priority.set(Some(ISSUE_PRIORITY_URGENT.into()));
                        }
                        st.dismiss_popovers();
                    },
                )
                .with_icon_color(P::red_text())
                .with_selected(urgent_on),
                ContextMenuRow::action(
                    "issues-triage-filter-unassigned",
                    I::User,
                    store.tr("issuesTriageFilterUnassigned"),
                    move || {
                        st.triage_unassigned_only.update(|v| *v = !*v);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(unassigned_on),
            ];
            if snoozed_cnt > 0 || viewing_snoozed {
                filter_rows.push(
                    ContextMenuRow::action(
                        "issues-triage-filter-snoozed",
                        I::Clock,
                        store.tr_args(
                            "issuesTriageSnoozedBadge",
                            &[("n", &snoozed_cnt.to_string())],
                        ),
                        move || {
                            st.triage_show_snoozed.update(|v| *v = !*v);
                            st.triage_narrow_detail_open.set(false);
                            st.dismiss_popovers();
                        },
                    )
                    .with_selected(viewing_snoozed),
                );
            }

            let sort_rows = vec![
                ContextMenuRow::action(
                    "issues-triage-sort-priority",
                    I::ArrowUpDown,
                    store.tr("issuesTriageSortPriority"),
                    move || {
                        st.triage_sort.set(TriageSort::Priority);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_sort == TriageSort::Priority),
                ContextMenuRow::action(
                    "issues-triage-sort-newest",
                    I::Clock,
                    store.tr("issuesTriageSortNewest"),
                    move || {
                        st.triage_sort.set(TriageSort::Newest);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_sort == TriageSort::Newest),
                ContextMenuRow::action(
                    "issues-triage-sort-oldest",
                    I::Clock,
                    store.tr("issuesTriageSortOldest"),
                    move || {
                        st.triage_sort.set(TriageSort::Oldest);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_sort == TriageSort::Oldest),
            ];

            let mut spec = ContextMenuSpec::new("issues-triage-filters-menu", 232.0)
                .bounded_height()
                .group(ContextMenuGroup::titled(
                    store.tr("issuesTriageFiltersTitle"),
                    filter_rows,
                ))
                .group(ContextMenuGroup::titled(
                    store.tr("issuesTriageSortTitle"),
                    sort_rows,
                ));
            if has_any_filter {
                spec = spec.group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::action(
                        "issues-triage-filter-reset",
                        I::RotateCcw,
                        store.tr("issuesTriageResetFilters"),
                        move || {
                            batch(|| {
                                st.search_query.set(String::new());
                                st.filter_priority.set(None);
                                st.triage_source_filter.set(TriageSourceFilter::All);
                                st.triage_unassigned_only.set(false);
                                st.triage_show_snoozed.set(false);
                            });
                            st.dismiss_popovers();
                        },
                    )
                    .with_icon_color(P::accent()),
                ]));
            }
            spec
        }
        IssuesPopover::CycleSwitcher => {
            let current_id = super::resolved_active_cycle(store).map(|c| c.id);
            let cycles = st.cycles.get_untracked();
            let is_guest = store.is_workspace_guest_untracked();
            let mut list_col = ui_col(2.0).w_full();
            if cycles.is_empty() {
                list_col =
                    list_col.child(view().w_full().py(px(14.0)).items_center().child(ui_txt(
                        store.tr("issuesCycleNoCycles"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )));
            } else {
                for cyc in cycles {
                    let cid = cyc.id;
                    let selected = current_id == Some(cid);
                    let (total, done) = st.issues.with_untracked(|iss| {
                        let mut tot = 0usize;
                        let mut dn = 0usize;
                        for i in iss {
                            if i.cycle_id == Some(cid) && i.status != ISSUE_STATUS_TRIAGE {
                                tot += 1;
                                if i.status == oarchat_protocol::ISSUE_STATUS_DONE {
                                    dn += 1;
                                }
                            }
                        }
                        (tot, dn)
                    });
                    let pct = (done * 100).checked_div(total).unwrap_or(0);
                    let (dot_col, status_key) = match cyc.status.as_str() {
                        "active" => (P::green_dot(), "issuesCycleStatusActive"),
                        "upcoming" => (P::amber(), "issuesCycleStatusUpcoming"),
                        _ => (P::ink4(), "issuesCycleStatusCompleted"),
                    };
                    let sub_line = format!(
                        "{} · {} — {}",
                        store.tr(status_key),
                        cyc.starts_at.format("%Y-%m-%d"),
                        cyc.ends_at.format("%Y-%m-%d")
                    );
                    let row = ui_pressable(&format!("issues-cycle-opt-{cid}"), move || {
                        batch(|| {
                            st.selected_cycle_id.set(Some(cid));
                            st.dismiss_popovers();
                        });
                    })
                    .w_full()
                    .px(px(9.0))
                    .py(px(7.0))
                    .rounded(px(R::SM))
                    .bg(if selected {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    })
                    .hover(move |s| {
                        s.bg(if selected {
                            P::accent_soft()
                        } else {
                            P::subtle()
                        })
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                ui_row(6.0)
                                    .w_full()
                                    .items_center()
                                    .child(
                                        view()
                                            .flex_shrink_0()
                                            .w(px(7.0))
                                            .h(px(7.0))
                                            .rounded(px(R::FULL))
                                            .bg(dot_col),
                                    )
                                    .child(
                                        ui_txt(
                                            cyc.name.clone(),
                                            T::CAPTION,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        )
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate(),
                                    ),
                            )
                            .child(
                                ui_txt(sub_line, T::MICRO, FontWeight::NORMAL, P::ink3())
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui_txt(
                            format!("{done}/{total} · {pct}%"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            if selected { P::accent() } else { P::ink3() },
                        )
                        .flex_shrink_0(),
                    );
                    list_col = list_col.child(row);
                }
            }
            let mut card = ui_col(6.0)
                .test_id("issues-cycle-switcher-menu")
                .w(px(320.0))
                .p(px(8.0))
                .rounded(px(R::LG))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::menu_border())
                .shadow_lg()
                .child(
                    view()
                        .px(px(6.0))
                        .pt(px(2.0))
                        .child(ui_eyebrow(store.tr("issuesCycleSwitchTitle"), P::ink3())),
                )
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(240.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(list_col),
                );
            if !is_guest {
                card = card.child(ui_divider()).child(
                    ui_pressable("issues-new-cycle-btn", move || {
                        batch(|| {
                            st.dismiss_popovers();
                            st.draft_cycle_name.set(String::new());
                            st.modal.set(IssuesModal::CreateCycle);
                        });
                    })
                    .w_full()
                    .h(px(32.0))
                    .px(px(9.0))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .hover(|s| s.bg(P::accent_soft()))
                    .flex_row()
                    .items_center()
                    .gap(px(7.0))
                    .child(tide_icon(I::Plus, 13.5, P::accent()))
                    .child(ui_txt(
                        store.tr("issuesCycleNewAction"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                );
            }
            return card;
        }
        IssuesPopover::ProjectFormStatus
        | IssuesPopover::ProjectFormLead
        | IssuesPopover::ProjectFormChannel
        | IssuesPopover::ProjectFormNotebook => {
            if let Some(spec) = build_project_form_popover_menu(store, &pop) {
                spec
            } else {
                return view();
            }
        }
        IssuesPopover::ProjectFormStartDate => {
            return render_project_calendar_card(store, true, false, None);
        }
        IssuesPopover::ProjectFormTargetDate => {
            return render_project_calendar_card(store, false, false, None);
        }
        IssuesPopover::TriageMerge { issue_id, .. } => {
            let vp = store.viewport.get_untracked();
            return ui_col(8.0)
                .test_id("issues-triage-merge-menu")
                .w(px(300.0))
                .p(px(10.0))
                .rounded(px(R::LG))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::menu_border())
                .shadow_lg()
                .child(ui_eyebrow(store.tr("issuesTriageMergeTitle"), P::ink3()))
                .child(oarchat_search_input(
                    "issues-triage-merge-search",
                    Some("issues-triage-merge-search-clear"),
                    st.triage_merge_query,
                    &store.tr("issuesTriageMergeSearchPlaceholder"),
                    vp,
                ))
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(230.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(dynamic(move || {
                            let q = st.triage_merge_query.get().trim().to_ascii_lowercase();
                            let candidates: Vec<(Uuid, String, String, String)> =
                                st.issues.with(|list| {
                                    list.iter()
                                        .filter(|i| {
                                            i.id != issue_id
                                                && i.status != ISSUE_STATUS_TRIAGE
                                                && i.status != ISSUE_STATUS_CANCELED
                                        })
                                        .filter(|i| {
                                            if q.is_empty() {
                                                true
                                            } else {
                                                format!("{} {}", i.key, i.title)
                                                    .to_ascii_lowercase()
                                                    .contains(&q)
                                            }
                                        })
                                        .take(12)
                                        .map(|i| {
                                            (i.id, i.key.clone(), i.title.clone(), i.status.clone())
                                        })
                                        .collect()
                                });
                            if candidates.is_empty() {
                                return view().w_full().py(px(16.0)).items_center().child(ui_txt(
                                    store.tr("issuesTriageMergeEmpty"),
                                    T::CAPTION,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                ));
                            }
                            let mut list_col = ui_col(3.0).w_full();
                            for (tid, tkey, ttitle, tstatus) in candidates {
                                let (st_ic, st_col) = status_icon_and_color(&tstatus);
                                let tk_click = tkey.clone();
                                list_col = list_col.child(
                                    ui_pressable(
                                        &format!("issues-triage-merge-pick-{}", tkey),
                                        move || {
                                            st.dismiss_popovers();
                                            issues_api::triage_decide_ext(
                                                store,
                                                issue_id,
                                                "merge_duplicate",
                                                None,
                                                Some((tid, tk_click.clone())),
                                                None,
                                                None,
                                            );
                                        },
                                    )
                                    .w_full()
                                    .px(px(8.0))
                                    .py(px(7.0))
                                    .rounded(px(R::SM))
                                    .hover(|s| s.bg(P::subtle()))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(7.0))
                                    .child(tide_icon(st_ic, 13.0, st_col))
                                    .child(
                                        ui_txt(tkey, T::MICRO, FontWeight::SEMIBOLD, P::ink3())
                                            .flex_shrink_0(),
                                    )
                                    .child(
                                        ui_txt(ttitle, T::CAPTION, FontWeight::MEDIUM, P::ink())
                                            .flex_1()
                                            .min_w(px(0.0))
                                            .truncate(),
                                    ),
                                );
                            }
                            list_col
                        })),
                );
        }
    };

    oarchat_context_menu_card(spec, reduce_motion, skip_enter)
}

fn draft_pill_shell(id: &str, anchor: &ElementRef, on_press: impl Fn() + 'static) -> View {
    ui_pressable(id, on_press)
        .element_ref(anchor)
        .max_w(px(230.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .px(px(10.0))
        .h(px(30.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::well()).border_color(P::line_strong()))
}

fn render_modal_layer(store: ClientStore, modal: IssuesModal) -> View {
    let st = store.issues;
    let vp = store.viewport.get_untracked();
    let dismiss = move || {
        st.close_modal();
        st.dismiss_popovers();
    };

    match modal {
        IssuesModal::None => view(),
        IssuesModal::CreateIssue | IssuesModal::MobileQuickCreate => {
            let is_from_chat = st.draft_source_message_id.get_untracked().is_some();
            let is_guest = store.is_workspace_guest_untracked();
            let title_ref = element_ref();
            let desc_ref = element_ref();

            // Stably mounted ElementRefs for every property selector pill inside the modal.
            // Each selector opens an anchored `oarchat_context_menu_card` directly underneath
            // without ever remounting the enclosing dialog or replaying its backdrop animation.
            let status_ref = element_ref();
            let prio_ref = element_ref();
            let assign_ref = element_ref();
            let cycle_ref = element_ref();
            let proj_ref = element_ref();
            let ch_ref = element_ref();
            let labels_ref = element_ref();

            let toggle_create_pop = move |target: IssuesPopover| {
                if st.popover.get_untracked() == target {
                    st.dismiss_popovers();
                } else {
                    st.popover.set(target);
                }
            };

            let status_chip = draft_pill_shell("issues-draft-status", &status_ref, move || {
                toggle_create_pop(IssuesPopover::Status {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let s_now = st.draft_status.get();
                let (ic, col) = status_icon_and_color(&s_now);
                ui_row(5.0)
                    .items_center()
                    .child(tide_icon(ic, 13.0, col))
                    .child(ui_txt(
                        store.tr(status_label_key(&s_now)),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink3()))
            }));

            let prio_chip = draft_pill_shell("issues-draft-priority", &prio_ref, move || {
                toggle_create_pop(IssuesPopover::Priority {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let p_now = st.draft_priority.get();
                let (ic, fg, _) = priority_icon_and_colors(&p_now);
                ui_row(5.0)
                    .items_center()
                    .child(tide_icon(ic, 13.0, fg))
                    .child(ui_txt(
                        store.tr(priority_label_key(&p_now)),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink3()))
            }));

            let assign_chip = draft_pill_shell("issues-draft-assignee", &assign_ref, move || {
                toggle_create_pop(IssuesPopover::Assignee {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let a_lbl = st
                    .draft_assignee_id
                    .get()
                    .and_then(|uid| {
                        store
                            .member_index_memo
                            .with(|ix| ix.by_id(uid).map(|m| m.display_name.clone()))
                    })
                    .unwrap_or_else(|| store.tr("issuesPropAssignee"));
                ui_row(5.0)
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::User, 13.0, P::ink3())),
                    )
                    .child(super::trunc_shrink(ui_txt(
                        a_lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )))
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::ChevronDown, 11.0, P::ink3())),
                    )
            }));

            let cycle_chip = draft_pill_shell("issues-draft-cycle", &cycle_ref, move || {
                toggle_create_pop(IssuesPopover::Cycle {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let cy_lbl = st
                    .draft_cycle_id
                    .get()
                    .and_then(|cid| {
                        st.cycles
                            .with(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
                    })
                    .unwrap_or_else(|| store.tr("issuesPropCycle"));
                ui_row(5.0)
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::RefreshCw, 13.0, P::ink3())),
                    )
                    .child(super::trunc_shrink(ui_txt(
                        cy_lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )))
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::ChevronDown, 11.0, P::ink3())),
                    )
            }));

            let ch_chip = draft_pill_shell("issues-draft-channel", &ch_ref, move || {
                toggle_create_pop(IssuesPopover::Channel {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let ch_lbl = st
                    .draft_channel_id
                    .get()
                    .and_then(|cid| {
                        store
                            .channels
                            .with(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
                    })
                    .unwrap_or_else(|| store.tr("issuesPropChannel"));
                ui_row(5.0)
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::Hash, 13.0, P::ink3())),
                    )
                    .child(super::trunc_shrink(ui_txt(
                        ch_lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )))
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::ChevronDown, 11.0, P::ink3())),
                    )
            }));

            let mut chips_row = ui_row(8.0)
                .w_full()
                .flex_wrap()
                .child(status_chip)
                .child(prio_chip)
                .child(assign_chip)
                .child(cycle_chip);
            if !is_guest {
                let proj_chip = draft_pill_shell("issues-draft-project", &proj_ref, move || {
                    toggle_create_pop(IssuesPopover::Project {
                        target_ids: Vec::new(),
                        for_create: true,
                        anchor: IssuesPopoverAnchor::CreateModal,
                    });
                })
                .child(dynamic(move || {
                    let prj_lbl = st
                        .draft_project_id
                        .get()
                        .and_then(|pid| {
                            st.projects
                                .with(|ps| ps.iter().find(|p| p.id == pid).map(|p| p.name.clone()))
                        })
                        .unwrap_or_else(|| store.tr("issuesPropProject"));
                    ui_row(5.0)
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .items_center()
                        .child(
                            view()
                                .flex_shrink_0()
                                .child(tide_icon(I::Layers, 13.0, P::ink3())),
                        )
                        .child(super::trunc_shrink(ui_txt(
                            prj_lbl,
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )))
                        .child(view().flex_shrink_0().child(tide_icon(
                            I::ChevronDown,
                            11.0,
                            P::ink3(),
                        )))
                }));
                chips_row = chips_row.child(proj_chip);
            }
            let labels_chip = draft_pill_shell("issues-draft-labels", &labels_ref, move || {
                st.label_picker_query.set(String::new());
                toggle_create_pop(IssuesPopover::Labels {
                    target_ids: Vec::new(),
                    for_create: true,
                    anchor: IssuesPopoverAnchor::CreateModal,
                });
            })
            .child(dynamic(move || {
                let cnt = st.draft_labels.with(Vec::len);
                let lbl = if cnt > 0 {
                    format!("{} ({cnt})", store.tr("issuesPropLabels"))
                } else {
                    store.tr("issuesPropLabels")
                };
                ui_row(5.0)
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(view().flex_shrink_0().child(tide_icon(
                        I::Bookmark,
                        13.0,
                        if cnt > 0 { P::accent() } else { P::ink3() },
                    )))
                    .child(super::trunc_shrink(ui_txt(
                        lbl,
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        if cnt > 0 { P::accent() } else { P::ink2() },
                    )))
                    .child(view().flex_shrink_0().child(tide_icon(
                        I::ChevronDown,
                        11.0,
                        if cnt > 0 { P::accent() } else { P::ink3() },
                    )))
            }));

            chips_row = chips_row.child(ch_chip).child(labels_chip);

            let selected_draft_labels_row = dynamic(move || {
                let lbs = st.draft_labels.get();
                if lbs.is_empty() {
                    return view();
                }
                let mut row = ui_row(6.0).w_full().flex_wrap().items_center();
                for lb in lbs {
                    let rm_lb = lb.clone();
                    row = row.child(quiet_label_chip_removable(
                        store,
                        &lb,
                        format!("issues-draft-rm-lbl-{lb}"),
                        move || issues_api::toggle_draft_label(store, &rm_lb),
                    ));
                }
                row
            });

            let branch_preview_row = dynamic(move || {
                if is_guest {
                    return view();
                }
                let title_now = st.draft_title.get();
                let lbs_now = st.draft_labels.get();
                let cfg = st.git_branch_config.get();
                let prefix = st.key_prefix.get();
                let num = st.next_local_number.get();
                let preview_key = format!("{prefix}-{num}");
                let author = store.current_user_name.get();
                let hint = (!author.trim().is_empty()).then_some(author.as_str());
                let branch = generate_issue_git_branch(
                    &cfg,
                    &preview_key,
                    if title_now.trim().is_empty() {
                        "new-issue"
                    } else {
                        title_now.as_str()
                    },
                    &lbs_now,
                    hint,
                );
                ui_row(8.0)
                    .test_id("issues-create-branch-preview")
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(R::SM))
                    .bg(P::sheet_bg())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(5.0)
                            .flex_shrink_0()
                            .items_center()
                            .child(tide_icon(I::BrandGithub, 12.0, P::ink3()))
                            .child(ui_txt(
                                store.tr("issuesLabelBranchPreview"),
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            )),
                    )
                    .child(
                        text(branch)
                            .font_family(F::MONO)
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(P::ink2())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    )
            });

            // Out-of-flow portal host mounted outside trigger pills so opening/closing ANY
            // dropdown never alters pill flex gaps or causes width/position jitter.
            let create_menus_host = view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::BoxNone)
                .child(when(
                    move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Status {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Priority {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Assignee {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Cycle {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Project {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Channel {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            } | IssuesPopover::Labels {
                                for_create: true,
                                anchor: IssuesPopoverAnchor::CreateModal,
                                ..
                            }
                        )
                    },
                    move || {
                        dynamic(move || {
                            let pop = st.popover.get();
                            let anchor = match &pop {
                                IssuesPopover::Status {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &status_ref,
                                IssuesPopover::Priority {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &prio_ref,
                                IssuesPopover::Assignee {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &assign_ref,
                                IssuesPopover::Cycle {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &cycle_ref,
                                IssuesPopover::Project {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &proj_ref,
                                IssuesPopover::Channel {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &ch_ref,
                                IssuesPopover::Labels {
                                    for_create: true,
                                    anchor: IssuesPopoverAnchor::CreateModal,
                                    ..
                                } => &labels_ref,
                                _ => return view().into_element(),
                            };
                            render_anchored_issues_menu(
                                store,
                                anchor,
                                Placement::Bottom,
                                Align::Start,
                                pop,
                                false,
                            )
                            .into_element()
                        })
                    },
                ));

            let mut body = ui_col(16.0).w_full();
            if let Some(src_type) = st.draft_source_type.get_untracked() {
                let mut quote_card = ui_col(6.0)
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(source_badge(
                        store,
                        &src_type,
                        st.draft_source_label.get_untracked().as_deref(),
                    ));
                if let Some(q) = st.draft_source_quote.get_untracked() {
                    quote_card =
                        quote_card.child(ui_txt(q, T::CAPTION, FontWeight::NORMAL, P::ink2()));
                }
                body = body.child(quote_card);
            }

            let submit_action = move || {
                title_ref.commit_composition();
                desc_ref.commit_composition();
                issues_api::submit_create_issue(store);
            };

            body = body
                .child(
                    oarchat_input(
                        "issues-create-title",
                        st.draft_title,
                        &store.tr("issuesTitlePlaceholder"),
                        vp,
                        false,
                    )
                    .element_ref(&title_ref)
                    .on_submit(move |_: &str| submit_action())
                    .w_full(),
                )
                .child(
                    oarchat_textarea(
                        "issues-create-desc",
                        st.draft_desc,
                        &store.tr("issuesDescPlaceholder"),
                        vp,
                        76.0,
                        180.0,
                    )
                    .element_ref(&desc_ref)
                    .w_full(),
                )
                .child(selected_draft_labels_row)
                .child(chips_row)
                .child(branch_preview_row);

            let footer_leading: Option<AnyElement> = if !is_from_chat {
                // Auto-saving switch placed in footer leading slot per Quiet Precision standard (zero toast).
                Some(
                    ui_row(8.0)
                        .items_center()
                        .child(oarchat_switch(
                            "issues-create-more-switch",
                            st.draft_create_more,
                            |_| {},
                        ))
                        .child(ui_txt(
                            store.tr("issuesCreateMore"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ))
                        .into_element(),
                )
            } else {
                Some(oarchat_dialog_esc_hint(store.tr("close")).into_element())
            };

            let footer_actions = ui_row(8.0)
                .items_center()
                .child(oarchat_button(
                    "issues-create-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let can_submit = !st.draft_title.get().trim().is_empty() && !st.busy.get();
                    oarchat_action_button(
                        "issues-create-submit",
                        None,
                        store.tr("issuesCreateSubmit"),
                        V::Primary,
                        vp,
                        can_submit,
                        false,
                        false,
                        submit_action,
                    )
                }));

            let title_key = if is_from_chat {
                "issuesConvertFromChatTitle"
            } else {
                "issuesQuickCreateTitle"
            };
            oarchat_rich_dialog_reactive(
                "issues-create-dialog",
                Some((I::Issues, OarChatDialogIconTone::Accent)),
                store.tr(title_key),
                None,
                520.0,
                vp,
                move || !st.busy.get(),
                dismiss,
                body,
                footer_leading,
                footer_actions,
            )
            .child(create_menus_host)
        }
        IssuesModal::CreateProject => render_desktop_project_modal(store, None, vp, dismiss),
        IssuesModal::EditProject { project_id } => {
            render_desktop_project_modal(store, Some(project_id), vp, dismiss)
        }
        IssuesModal::ConfirmDeleteProject { project_id, name } => {
            let title = store.tr("issuesProjectDeleteConfirmTitle");
            let msg = store.tr_args("issuesProjectDeleteConfirmBody", &[("name", &name)]);
            let name_del = name.clone();
            oarchat_confirm_dialog(
                "issues-confirm-delete-project",
                &title,
                &msg,
                &store.tr("cancel"),
                &store.tr("issuesProjectDeleteBtn"),
                true,
                vp,
                dismiss,
                move || {
                    issues_api::delete_project(store, project_id, name_del.clone());
                },
            )
        }
        IssuesModal::MobileSheetProjectActions { project_id } => {
            render_mobile_project_actions_sheet(store, project_id, vp, dismiss)
        }
        IssuesModal::MobileProjectForm { project_id } => {
            render_mobile_project_form_overlay(store, project_id, vp, dismiss)
        }
        IssuesModal::MobileSheetNavSwitcher => render_mobile_nav_switcher_sheet(store, vp, dismiss),
        IssuesModal::CreateCycle => {
            let name_ref = element_ref();
            let submit_cyc = move || {
                name_ref.commit_composition();
                issues_api::submit_create_cycle(store);
            };
            let body = ui_col(14.0).w_full().child(oarchat_dialog_field(
                store.tr("issuesPropCycle"),
                None,
                oarchat_input(
                    "issues-create-cycle-name",
                    st.draft_cycle_name,
                    &store.tr("issuesCycleNamePlaceholder"),
                    vp,
                    false,
                )
                .element_ref(&name_ref)
                .on_submit(move |_: &str| submit_cyc())
                .w_full(),
            ));
            let footer_actions = ui_row(8.0)
                .items_center()
                .child(oarchat_button(
                    "issues-create-cycle-cancel",
                    store.tr("cancel"),
                    V::Secondary,
                    vp,
                    dismiss,
                ))
                .child(dynamic(move || {
                    let ok = !st.draft_cycle_name.get().trim().is_empty() && !st.busy.get();
                    oarchat_action_button(
                        "issues-create-cycle-submit",
                        None,
                        store.tr("issuesNewCycle"),
                        V::Primary,
                        vp,
                        ok,
                        false,
                        false,
                        submit_cyc,
                    )
                }));
            oarchat_rich_dialog_reactive(
                "issues-create-cycle-dialog",
                Some((I::RefreshCw, OarChatDialogIconTone::Accent)),
                store.tr("issuesNewCycle"),
                None,
                448.0,
                vp,
                move || !st.busy.get(),
                dismiss,
                body,
                Some(oarchat_dialog_esc_hint(store.tr("close")).into_element()),
                footer_actions,
            )
        }
        IssuesModal::ManageLabels => {
            let can_admin = store.is_workspace_admin_or_owner() || !store.live_mode.get_untracked();
            let is_guest = store.is_workspace_guest_untracked();
            let new_name_ref = element_ref();
            let new_desc_ref = element_ref();

            let submit_new = move || {
                new_name_ref.commit_composition();
                new_desc_ref.commit_composition();
                let name = st.label_mgr_new_name.get_untracked();
                let tone = st.label_mgr_new_tone.get_untracked();
                let desc = st.label_mgr_new_desc.get_untracked();
                if name.trim().is_empty() {
                    return;
                }
                issues_api::create_workspace_label(
                    store,
                    name,
                    tone,
                    desc,
                    None,
                    false,
                    Vec::new(),
                );
                batch(|| {
                    st.label_mgr_new_name.set(String::new());
                    st.label_mgr_new_desc.set(String::new());
                });
            };

            let mut body = ui_col(12.0).w_full().child(ui_txt(
                store.tr("issuesLabelManagerSubtitle"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
            if !is_guest {
                body = body.child(
                    ui_col(8.0)
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(R::MD))
                        .bg(P::sheet_bg())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .flex_wrap()
                                .items_center()
                                .child(render_label_tone_swatches(
                                    "issues-mgr-tone",
                                    st.label_mgr_new_tone,
                                ))
                                .child(
                                    oarchat_input(
                                        "issues-mgr-new-name",
                                        st.label_mgr_new_name,
                                        &store.tr("issuesLabelNamePlaceholder"),
                                        vp,
                                        false,
                                    )
                                    .element_ref(&new_name_ref)
                                    .on_submit(move |_: &str| submit_new())
                                    .flex_1()
                                    .min_w(px(160.0)),
                                ),
                        )
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .flex_wrap()
                                .items_center()
                                .child(
                                    oarchat_input(
                                        "issues-mgr-new-desc",
                                        st.label_mgr_new_desc,
                                        &store.tr("issuesLabelDescPlaceholder"),
                                        vp,
                                        false,
                                    )
                                    .element_ref(&new_desc_ref)
                                    .on_submit(move |_: &str| submit_new())
                                    .flex_1()
                                    .min_w(px(140.0)),
                                )
                                .child(dynamic(move || {
                                    let ready = !st.label_mgr_new_name.get().trim().is_empty();
                                    oarchat_action_button(
                                        "issues-mgr-create-btn",
                                        Some(I::Plus),
                                        store.tr("issuesLabelNewBtn"),
                                        V::Primary,
                                        vp,
                                        ready,
                                        false,
                                        false,
                                        submit_new,
                                    )
                                })),
                        ),
                );
            }

            body = body
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(view().flex_1().max_w(px(260.0)).child(oarchat_search_input(
                            "issues-mgr-search",
                            Some("issues-mgr-search-clear"),
                            st.label_mgr_search,
                            &store.tr("issuesLabelSearchPlaceholder"),
                            vp,
                        )))
                        .child(dynamic(move || {
                            let hint = if !can_admin {
                                store.tr("issuesLabelAdminOnlyHint")
                            } else {
                                let cnt = st.workspace_labels.with(Vec::len);
                                store.tr_args(
                                    "issuesLabelUsageCount",
                                    &[("count", &cnt.to_string())],
                                )
                            };
                            ui_txt(hint, T::MICRO, FontWeight::NORMAL, P::ink3())
                        })),
                )
                .child(
                    scroll()
                        .test_id("issues-mgr-list")
                        .w_full()
                        .max_h(px(320.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(dynamic(move || {
                            let q = st.label_mgr_search.get().trim().to_ascii_lowercase();
                            let edit_id = st.label_mgr_edit_id.get();
                            let lbs = st.workspace_labels.get();
                            let mut col = ui_col(4.0).w_full();
                            let mut shown = 0usize;

                            for lb in lbs {
                                if !q.is_empty()
                                    && !lb.name.to_ascii_lowercase().contains(&q)
                                    && !lb.description.to_ascii_lowercase().contains(&q)
                                {
                                    continue;
                                }
                                shown += 1;
                                let lid = lb.id;
                                if edit_id == Some(lid) && can_admin {
                                    let save_id = lid;
                                    let edit_name_ref = element_ref();
                                    let edit_desc_ref = element_ref();
                                    let en_save = edit_name_ref;
                                    let ed_save = edit_desc_ref;
                                    let save_edit = move || {
                                        en_save.commit_composition();
                                        ed_save.commit_composition();
                                        let nm = st.label_mgr_edit_name.get_untracked();
                                        let tn = st.label_mgr_edit_tone.get_untracked();
                                        let ds = st.label_mgr_edit_desc.get_untracked();
                                        issues_api::update_workspace_label(
                                            store,
                                            save_id,
                                            Some(nm),
                                            Some(tn),
                                            Some(ds),
                                        );
                                        st.label_mgr_edit_id.set(None);
                                    };
                                    let save_edit_n = save_edit;
                                    let save_edit_d = save_edit;
                                    col = col.child(
                                        ui_col(8.0)
                                            .test_id(&format!("issues-mgr-edit-row-{lid}"))
                                            .w_full()
                                            .p(px(10.0))
                                            .rounded(px(R::SM))
                                            .bg(P::sheet_bg())
                                            .border_1()
                                            .border_color(P::accent_border())
                                            .child(
                                                ui_row(8.0)
                                                    .w_full()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .child(render_label_tone_swatches(
                                                        "issues-mgr-edit-tone",
                                                        st.label_mgr_edit_tone,
                                                    ))
                                                    .child(
                                                        oarchat_input(
                                                            "issues-mgr-edit-name",
                                                            st.label_mgr_edit_name,
                                                            &store.tr("issuesLabelNamePlaceholder"),
                                                            vp,
                                                            false,
                                                        )
                                                        .element_ref(&edit_name_ref)
                                                        .on_submit(move |_: &str| save_edit_n())
                                                        .flex_1()
                                                        .min_w(px(140.0)),
                                                    ),
                                            )
                                            .child(
                                                ui_row(8.0)
                                                    .w_full()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .child(
                                                        oarchat_input(
                                                            "issues-mgr-edit-desc",
                                                            st.label_mgr_edit_desc,
                                                            &store.tr("issuesLabelDescPlaceholder"),
                                                            vp,
                                                            false,
                                                        )
                                                        .element_ref(&edit_desc_ref)
                                                        .on_submit(move |_: &str| save_edit_d())
                                                        .flex_1()
                                                        .min_w(px(140.0)),
                                                    )
                                                    .child(oarchat_button(
                                                        "issues-mgr-edit-cancel",
                                                        store.tr("cancel"),
                                                        V::Secondary,
                                                        vp,
                                                        move || st.label_mgr_edit_id.set(None),
                                                    ))
                                                    .child(oarchat_button(
                                                        "issues-mgr-edit-save",
                                                        store.tr("save"),
                                                        V::Secondary,
                                                        vp,
                                                        save_edit,
                                                    )),
                                            ),
                                    );
                                    continue;
                                }

                                let name_for_edit = lb.name.clone();
                                let desc_for_edit = lb.description.clone();
                                let tone_for_edit = lb.color_token.clone();
                                let tone_for_cycle = lb.color_token.clone();
                                let name_for_del = lb.name.clone();
                                let cnt_for_del = lb.issue_count;
                                let is_compact_mgr = vp.width < 560.0;

                                let usage_txt = text(store.tr_args(
                                    "issuesLabelUsageCount",
                                    &[("count", &lb.issue_count.to_string())],
                                ))
                                .font_family(F::MONO)
                                .text_size(px(10.5))
                                .text_color(P::ink3());

                                let desc_txt = ui_txt(
                                    if lb.description.is_empty() {
                                        "—".to_string()
                                    } else {
                                        lb.description.clone()
                                    },
                                    T::MICRO,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate();

                                let mut admin_btns = ui_row(4.0).flex_shrink_0().items_center();
                                if can_admin {
                                    admin_btns = admin_btns
                                        .child(
                                            ui_pressable(
                                                &format!("issues-mgr-color-{lid}"),
                                                move || {
                                                    let cur_idx = ISSUE_LABEL_TONES
                                                        .iter()
                                                        .position(|&t| {
                                                            t.eq_ignore_ascii_case(&tone_for_cycle)
                                                        })
                                                        .unwrap_or(0);
                                                    let next_tone = ISSUE_LABEL_TONES
                                                        [(cur_idx + 1) % ISSUE_LABEL_TONES.len()];
                                                    issues_api::update_workspace_label(
                                                        store,
                                                        lid,
                                                        None,
                                                        Some(next_tone.to_string()),
                                                        None,
                                                    );
                                                },
                                            )
                                            .h(px(26.0))
                                            .px(px(7.0))
                                            .rounded(px(R::SM))
                                            .bg(P::transparent())
                                            .hover(|s| s.bg(P::subtle()))
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                ui_txt(
                                                    store.tr("issuesLabelCycleColor"),
                                                    T::MICRO,
                                                    FontWeight::MEDIUM,
                                                    P::ink2(),
                                                ),
                                            ),
                                        )
                                        .child(
                                            ui_pressable(
                                                &format!("issues-mgr-edit-{lid}"),
                                                move || {
                                                    batch(|| {
                                                        st.label_mgr_edit_name
                                                            .set(name_for_edit.clone());
                                                        st.label_mgr_edit_desc
                                                            .set(desc_for_edit.clone());
                                                        st.label_mgr_edit_tone
                                                            .set(tone_for_edit.clone());
                                                        st.label_mgr_edit_id.set(Some(lid));
                                                    });
                                                },
                                            )
                                            .h(px(26.0))
                                            .px(px(7.0))
                                            .rounded(px(R::SM))
                                            .bg(P::transparent())
                                            .hover(|s| s.bg(P::subtle()))
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                ui_txt(
                                                    store.tr("issuesProjectEditBtn"),
                                                    T::MICRO,
                                                    FontWeight::MEDIUM,
                                                    P::ink2(),
                                                ),
                                            ),
                                        )
                                        .child(
                                            ui_pressable(
                                                &format!("issues-mgr-del-{lid}"),
                                                move || {
                                                    st.modal.set(IssuesModal::ConfirmDeleteLabel {
                                                        label_id: lid,
                                                        name: name_for_del.clone(),
                                                        affected_count: cnt_for_del,
                                                    });
                                                },
                                            )
                                            .h(px(26.0))
                                            .px(px(7.0))
                                            .rounded(px(R::SM))
                                            .bg(P::transparent())
                                            .hover(|s| s.bg(P::red_soft()))
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                ui_txt(
                                                    store.tr("delete"),
                                                    T::MICRO,
                                                    FontWeight::MEDIUM,
                                                    P::red_text(),
                                                ),
                                            ),
                                        );
                                }

                                let row_el = if is_compact_mgr {
                                    ui_col(5.0)
                                        .test_id(&format!("issues-mgr-row-{}", lb.name))
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(8.0))
                                        .border_b_1()
                                        .border_color(P::line())
                                        .child(
                                            ui_row(8.0)
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .child(quiet_label_chip_for(store, &lb.name))
                                                .child(usage_txt),
                                        )
                                        .child(
                                            ui_row(8.0)
                                                .w_full()
                                                .items_center()
                                                .justify_between()
                                                .child(desc_txt)
                                                .child(admin_btns),
                                        )
                                } else {
                                    ui_row(10.0)
                                        .test_id(&format!("issues-mgr-row-{}", lb.name))
                                        .w_full()
                                        .px(px(8.0))
                                        .py(px(8.0))
                                        .rounded(px(R::SM))
                                        .border_b_1()
                                        .border_color(P::line())
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            ui_row(10.0)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .items_center()
                                                .child(quiet_label_chip_for(store, &lb.name))
                                                .child(desc_txt),
                                        )
                                        .child(
                                            ui_row(6.0)
                                                .flex_shrink_0()
                                                .items_center()
                                                .child(usage_txt)
                                                .child(admin_btns),
                                        )
                                };
                                col = col.child(row_el);
                            }

                            if shown == 0 {
                                col = col.child(view().w_full().py(px(28.0)).items_center().child(
                                    ui_txt(
                                        store.tr("issuesLabelEmptyCatalog"),
                                        T::CAPTION,
                                        FontWeight::NORMAL,
                                        P::ink3(),
                                    ),
                                ));
                            }
                            col
                        })),
                );

            oarchat_rich_dialog_reactive(
                "issues-labels-manager-dialog",
                Some((I::Bookmark, OarChatDialogIconTone::Accent)),
                store.tr("issuesLabelManagerTitle"),
                None,
                680.0,
                vp,
                move || true,
                dismiss,
                body,
                Some(oarchat_dialog_esc_hint(store.tr("close")).into_element()),
                oarchat_button(
                    "issues-labels-mgr-close",
                    store.tr("close"),
                    V::Secondary,
                    vp,
                    dismiss,
                ),
            )
        }
        IssuesModal::ConfirmDeleteLabel {
            label_id,
            name,
            affected_count,
        } => {
            let title = store.tr_args("issuesLabelDeleteConfirmTitle", &[("name", &name)]);
            let msg = store.tr_args(
                "issuesLabelDeleteConfirmBody",
                &[("count", &affected_count.to_string())],
            );
            oarchat_confirm_dialog(
                "issues-confirm-delete-label",
                &title,
                &msg,
                &store.tr("cancel"),
                &store.tr("delete"),
                true,
                vp,
                move || st.modal.set(IssuesModal::ManageLabels),
                move || issues_api::delete_workspace_label(store, label_id),
            )
        }
        IssuesModal::GitWebhooks => render_git_integration_dialog(store, vp, dismiss),
        IssuesModal::ConfirmRevokeGitWebhook { webhook_id, name } => {
            let title = store.tr("issuesGitRevokeConfirmTitle");
            let msg = store.tr_args("issuesGitRevokeConfirmBody", &[("name", &name)]);
            oarchat_confirm_dialog(
                "issues-confirm-revoke-webhook",
                &title,
                &msg,
                &store.tr("cancel"),
                &store.tr("issuesGitWebhookRevoke"),
                true,
                vp,
                move || st.modal.set(IssuesModal::GitWebhooks),
                move || {
                    issues_api::revoke_git_webhook(store, webhook_id);
                    st.modal.set(IssuesModal::GitWebhooks);
                },
            )
        }
        IssuesModal::MobileSheetGitBranch { issue_id } => {
            render_mobile_git_branch_sheet(store, issue_id, vp, dismiss)
        }
        IssuesModal::ConfirmDelete {
            issue_ids,
            key_hint,
        } => {
            let is_batch = issue_ids.len() > 1;
            let title = store.tr(if is_batch {
                "issuesBatchDeleteConfirmTitle"
            } else {
                "issuesDeleteConfirmTitle"
            });
            let msg = store.tr(if is_batch {
                "issuesBatchDeleteConfirmBody"
            } else {
                "issuesDeleteConfirmBody"
            });
            oarchat_confirm_dialog(
                "issues-confirm-delete",
                &title,
                &msg,
                &store.tr("cancel"),
                &store.tr("issuesBatchDelete"),
                true,
                vp,
                dismiss,
                move || {
                    issues_api::delete_issues(store, issue_ids.clone(), key_hint.clone());
                },
            )
        }
        IssuesModal::ConfirmDeleteComment {
            issue_id,
            activity_id,
            actor_name,
        } => {
            let title = store.tr("issuesActDeleteConfirmTitle");
            let msg = store.tr_args("issuesActDeleteConfirmBody", &[("actor", &actor_name)]);
            oarchat_confirm_dialog(
                "issues-confirm-delete-comment",
                &title,
                &msg,
                &store.tr("cancel"),
                &store.tr("issuesActDeleteComment"),
                true,
                vp,
                dismiss,
                move || {
                    issues_api::delete_comment(store, issue_id, activity_id);
                },
            )
        }
        IssuesModal::ConfirmDeleteSubtask {
            issue_id,
            subtask_id,
            title: sub_title,
        } => {
            let dialog_title = store.tr("issuesSubtaskDeleteConfirmTitle");
            let msg = store.tr_args("issuesSubtaskDeleteConfirmBody", &[("title", &sub_title)]);
            oarchat_confirm_dialog(
                "issues-confirm-delete-subtask",
                &dialog_title,
                &msg,
                &store.tr("cancel"),
                &store.tr("delete"),
                true,
                vp,
                dismiss,
                move || {
                    issues_api::delete_subtask(store, issue_id, subtask_id);
                },
            )
        }
        IssuesModal::MobileSheetCommentActions {
            issue_id,
            activity_id,
        } => {
            let act_opt = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .and_then(|i| i.activities.iter().find(|a| a.id == activity_id))
                    .cloned()
            });
            let Some(act) = act_opt else {
                return view();
            };
            let snippet = make_quote_snippet(&act.body);
            let (_, plain_body) = parse_comment_quote(&act.body);
            let can_del = issues_api::can_delete_comment(store, &act);
            let actor_for_quote = act.actor_name.clone();
            let snippet_for_quote = snippet.clone();
            let actor_for_del = act.actor_name.clone();

            let group1 = vec![
                SheetRow::action(
                    "issues-m-sheet-comment-quote",
                    I::Reply,
                    store.tr("issuesActReplyQuote"),
                    move || {
                        st.activity_quote.set(Some(IssuesActivityQuote {
                            issue_id,
                            activity_id,
                            actor_name: actor_for_quote.clone(),
                            snippet: snippet_for_quote.clone(),
                        }));
                        st.close_modal();
                    },
                ),
                SheetRow::action(
                    "issues-m-sheet-comment-copy",
                    I::Copy,
                    store.tr("issuesActCopyComment"),
                    move || {
                        copy_to_clipboard_with_toast(
                            store,
                            plain_body.clone(),
                            "issuesActCopiedComment",
                        );
                        st.close_modal();
                    },
                ),
            ];
            let mut spec = BottomSheetSpec::new("issues-mobile-comment-actions-sheet")
                .header(SheetHeader::with_icon(
                    I::Chat,
                    SheetBadgeTone::Accent,
                    store.tr("issuesActCommentSheetTitle"),
                    Some(format!("{} · {}", act.actor_name, snippet)),
                    Some("issues-sheet-comment-actions-close".into()),
                    store.tr("close"),
                ))
                .group(group1);
            if can_del {
                spec = spec.group(vec![SheetRow::danger(
                    "issues-m-sheet-comment-delete",
                    I::Trash,
                    store.tr("issuesActDeleteComment"),
                    move || {
                        st.modal.set(IssuesModal::ConfirmDeleteComment {
                            issue_id,
                            activity_id,
                            actor_name: actor_for_del.clone(),
                        });
                    },
                )]);
            }
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-comment-actions-bd"),
                Some("issues-sheet-comment-actions-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::Shortcuts => {
            let rows = [
                ("C", store.tr("issuesQuickCreateTitle")),
                ("S", store.tr("issuesPropStatus")),
                ("P", store.tr("issuesPropPriority")),
                ("A", store.tr("issuesPropAssignee")),
                ("L", store.tr("issuesPropLabels")),
                ("X", store.tr("issuesBatchSelected")),
                ("J / K", store.tr("issuesTriageKeyboardHint")),
                ("E", store.tr("issuesTriageShortcutAccept")),
                ("B", store.tr("issuesTriageShortcutBacklog")),
                ("M", store.tr("issuesTriageShortcutMerge")),
                ("H", store.tr("issuesTriageShortcutSnooze")),
                ("D", store.tr("issuesTriageShortcutArchive")),
                ("⌘/Ctrl+Z", store.tr("issuesTriageShortcutUndo")),
                ("?", store.tr("issuesShortcutsTitle")),
                ("Esc", store.tr("close")),
            ];
            let mut body = ui_col(6.0).w_full();
            for (k, desc) in rows {
                body = body.child(
                    ui_row(8.0)
                        .w_full()
                        .py(px(4.0))
                        .items_center()
                        .justify_between()
                        .child(ui_txt(desc, T::CAPTION, FontWeight::MEDIUM, P::ink2()))
                        .child(
                            view()
                                .px(px(7.0))
                                .py(px(2.5))
                                .rounded(px(R::XS))
                                .bg(P::keycap_bg())
                                .border_1()
                                .border_color(P::line_strong())
                                .child(ui_txt(k, T::MICRO, FontWeight::SEMIBOLD, P::ink())),
                        ),
                );
            }
            let footer_actions = oarchat_button(
                "issues-shortcuts-close",
                store.tr("close"),
                V::Primary,
                vp,
                dismiss,
            );
            oarchat_rich_dialog(
                "issues-shortcuts-dialog",
                Some((I::Keyboard, OarChatDialogIconTone::Neutral)),
                store.tr("issuesShortcutsTitle"),
                None,
                440.0,
                vp,
                true,
                dismiss,
                body,
                Some(oarchat_dialog_esc_hint(store.tr("close")).into_element()),
                footer_actions,
            )
        }
        IssuesModal::MobileSheetStatus { issue_id } => {
            let is_guest = store.is_workspace_guest_untracked();
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .map(|i| i.status.clone())
            });
            let rows: Vec<SheetRow> = ALL_PICKABLE_STATUSES
                .iter()
                .filter(|&&s| !is_guest || s != ISSUE_STATUS_TRIAGE)
                .map(|&status| {
                    let (ic, col) = status_icon_and_color(status);
                    let st_val = status.to_string();
                    SheetRow::action(
                        format!("issues-sheet-st-{status}"),
                        ic,
                        store.tr(status_label_key(status)),
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    status: Some(st_val.clone()),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_icon_color(col)
                    .with_selected(current.as_deref() == Some(status))
                })
                .collect();
            let spec = BottomSheetSpec::new("issues-mobile-status-sheet")
                .header(SheetHeader::with_icon(
                    I::Issues,
                    SheetBadgeTone::Accent,
                    store.tr("issuesPropStatus"),
                    None,
                    Some("issues-sheet-status-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-status-bd"),
                Some("issues-sheet-status-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetPriority { issue_id } => {
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .map(|i| i.priority.clone())
            });
            let rows: Vec<SheetRow> = ALL_PICKABLE_PRIORITIES
                .iter()
                .map(|&prio| {
                    let (ic, fg, _) = priority_icon_and_colors(prio);
                    let pr_val = prio.to_string();
                    SheetRow::action(
                        format!("issues-sheet-pr-{prio}"),
                        ic,
                        store.tr(priority_label_key(prio)),
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    priority: Some(pr_val.clone()),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_icon_color(fg)
                    .with_selected(current.as_deref() == Some(prio))
                })
                .collect();
            let spec = BottomSheetSpec::new("issues-mobile-priority-sheet")
                .header(SheetHeader::with_icon(
                    I::AlertTriangle,
                    SheetBadgeTone::Amber,
                    store.tr("issuesPropPriority"),
                    None,
                    Some("issues-sheet-prio-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-prio-bd"),
                Some("issues-sheet-prio-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetAssignee { issue_id } => {
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .and_then(|i| i.assignee_id)
            });
            let mut rows = vec![
                SheetRow::action(
                    "issues-sheet-assign-none",
                    I::User,
                    store.tr("issuesUnassigned"),
                    move || {
                        st.close_modal();
                        issues_api::update_issue_fields(
                            store,
                            issue_id,
                            UpdateIssueRequest {
                                assignee_id: Some(None),
                                ..Default::default()
                            },
                            false,
                        );
                    },
                )
                .with_selected(current.is_none()),
            ];
            let members: Vec<(Uuid, String)> = store
                .members
                .with_untracked(|ms| ms.iter().map(|m| (m.id, m.display_name.clone())).collect());
            for (uid, uname) in members {
                rows.push(
                    SheetRow::action(
                        format!("issues-sheet-assign-{uid}"),
                        I::User,
                        uname,
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    assignee_id: Some(Some(uid)),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_selected(current == Some(uid)),
                );
            }
            let spec = BottomSheetSpec::new("issues-mobile-assignee-sheet")
                .header(SheetHeader::with_icon(
                    I::Users,
                    SheetBadgeTone::Accent,
                    store.tr("issuesPropAssignee"),
                    None,
                    Some("issues-sheet-assign-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-assign-bd"),
                Some("issues-sheet-assign-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetCycle { issue_id } => {
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .and_then(|i| i.cycle_id)
            });
            let mut rows = vec![
                SheetRow::action(
                    "issues-sheet-cycle-none",
                    I::RefreshCw,
                    store.tr("issuesNoCycle"),
                    move || {
                        st.close_modal();
                        issues_api::update_issue_fields(
                            store,
                            issue_id,
                            UpdateIssueRequest {
                                cycle_id: Some(None),
                                ..Default::default()
                            },
                            false,
                        );
                    },
                )
                .with_selected(current.is_none()),
            ];
            let cycles: Vec<(Uuid, String)> = st
                .cycles
                .with_untracked(|cs| cs.iter().map(|c| (c.id, c.name.clone())).collect());
            for (cid, cname) in cycles {
                rows.push(
                    SheetRow::action(
                        format!("issues-sheet-cycle-{cid}"),
                        I::RefreshCw,
                        cname,
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    cycle_id: Some(Some(cid)),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_selected(current == Some(cid)),
                );
            }
            let spec = BottomSheetSpec::new("issues-mobile-cycle-sheet")
                .header(SheetHeader::with_icon(
                    I::RefreshCw,
                    SheetBadgeTone::Accent,
                    store.tr("issuesPropCycle"),
                    None,
                    Some("issues-sheet-cycle-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-cycle-bd"),
                Some("issues-sheet-cycle-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetProject { issue_id } => {
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .and_then(|i| i.project_id)
            });
            let mut rows = vec![
                SheetRow::action(
                    "issues-sheet-project-none",
                    I::Layers,
                    store.tr("issuesNoProject"),
                    move || {
                        st.close_modal();
                        issues_api::update_issue_fields(
                            store,
                            issue_id,
                            UpdateIssueRequest {
                                project_id: Some(None),
                                ..Default::default()
                            },
                            false,
                        );
                    },
                )
                .with_selected(current.is_none()),
            ];
            let projs: Vec<(Uuid, String)> = st
                .projects
                .with_untracked(|ps| ps.iter().map(|p| (p.id, p.name.clone())).collect());
            for (pid, pname) in projs {
                rows.push(
                    SheetRow::action(
                        format!("issues-sheet-project-{pid}"),
                        I::Layers,
                        pname,
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    project_id: Some(Some(pid)),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_selected(current == Some(pid)),
                );
            }
            let spec = BottomSheetSpec::new("issues-mobile-project-sheet")
                .header(SheetHeader::with_icon(
                    I::Layers,
                    SheetBadgeTone::Accent,
                    store.tr("issuesPropProject"),
                    None,
                    Some("issues-sheet-project-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-project-bd"),
                Some("issues-sheet-project-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetChannel { issue_id } => {
            let current = st.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == issue_id)
                    .and_then(|i| i.channel_id)
            });
            let mut rows = Vec::new();
            if !store.is_workspace_guest_untracked() {
                rows.push(
                    SheetRow::action(
                        "issues-sheet-channel-none",
                        I::Hash,
                        store.tr("issuesTriageNoChannel"),
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    channel_id: Some(None),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_selected(current.is_none()),
                );
            }
            let channels: Vec<(Uuid, String)> = store.channels.with_untracked(|chs| {
                chs.iter()
                    .filter(|c| !c.is_direct())
                    .map(|c| (c.id, c.name.clone()))
                    .collect()
            });
            for (cid, cname) in channels {
                rows.push(
                    SheetRow::action(
                        format!("issues-sheet-channel-{cid}"),
                        I::Hash,
                        cname,
                        move || {
                            st.close_modal();
                            issues_api::update_issue_fields(
                                store,
                                issue_id,
                                UpdateIssueRequest {
                                    channel_id: Some(Some(cid)),
                                    ..Default::default()
                                },
                                false,
                            );
                        },
                    )
                    .with_selected(current == Some(cid)),
                );
            }
            let spec = BottomSheetSpec::new("issues-mobile-channel-sheet")
                .header(SheetHeader::with_icon(
                    I::Hash,
                    SheetBadgeTone::Accent,
                    store.tr("issuesPropChannel"),
                    None,
                    Some("issues-sheet-channel-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-channel-bd"),
                Some("issues-sheet-channel-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetLabels {
            issue_id,
            for_create,
        } => {
            let is_guest = store.is_workspace_guest_untracked();
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            let (_, _, safe_b) = safe_insets();

            let close_mobile_labels = move || {
                st.label_picker_query.set(String::new());
                dismiss();
            };

            let header = ui_row(10.0)
                .w_full()
                .px(px(16.0))
                .pb(px(12.0))
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    ui_row(10.0)
                        .items_center()
                        .child(
                            view()
                                .w(px(32.0))
                                .h(px(32.0))
                                .rounded(px(R::SM))
                                .bg(P::accent_soft())
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Bookmark, 15.0, P::accent())),
                        )
                        .child(
                            ui_col(1.5)
                                .child(ui_txt(
                                    store.tr("issuesPropLabels"),
                                    T::SUBHEAD,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(dynamic(move || {
                                    let cnt = if for_create {
                                        st.draft_labels.with(Vec::len)
                                    } else if let Some(iid) = issue_id {
                                        st.issues.with(|l| {
                                            l.iter()
                                                .find(|i| i.id == iid)
                                                .map_or(0, |i| i.labels.len())
                                        })
                                    } else {
                                        0
                                    };
                                    ui_txt(
                                        store.tr_args(
                                            "issuesLabelCapCount",
                                            &[
                                                ("count", &cnt.to_string()),
                                                ("max", &MAX_LABELS_PER_ISSUE.to_string()),
                                            ],
                                        ),
                                        T::MICRO,
                                        FontWeight::MEDIUM,
                                        if cnt >= MAX_LABELS_PER_ISSUE {
                                            P::amber_text()
                                        } else {
                                            P::ink3()
                                        },
                                    )
                                })),
                        ),
                )
                .child(
                    ui_pressable("issues-sheet-labels-close", close_mobile_labels)
                        .h(px(30.0))
                        .px(px(12.0))
                        .rounded(px(R::FULL))
                        .bg(P::brand_surface())
                        .hover(|s| s.bg(P::brand_surface_deep()))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("issuesMobileNavDone"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::on_brand(),
                        )),
                );

            let sheet_body = ui_col(10.0)
                .w_full()
                .px(px(14.0))
                .pt(px(10.0))
                .pb(px(18.0 + safe_b))
                .child(oarchat_search_input(
                    "issues-m-labels-search",
                    Some("issues-m-labels-search-clear"),
                    st.label_picker_query,
                    &store.tr("issuesLabelSearchPlaceholder"),
                    vp,
                ))
                .child(dynamic(move || {
                    if is_guest {
                        return view();
                    }
                    let clean_q: String = st
                        .label_picker_query
                        .get()
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if clean_q.is_empty() || clean_q.chars().count() > 32 {
                        return view();
                    }
                    let q_lower = clean_q.to_ascii_lowercase();
                    let sel: Vec<String> = if for_create {
                        st.draft_labels.get()
                    } else if let Some(iid) = issue_id {
                        st.issues.with(|l| {
                            l.iter()
                                .find(|i| i.id == iid)
                                .map(|i| i.labels.clone())
                                .unwrap_or_default()
                        })
                    } else {
                        Vec::new()
                    };
                    let exists = sel.iter().any(|s| s.trim().to_ascii_lowercase() == q_lower)
                        || st.workspace_labels.with(|lbs| {
                            lbs.iter()
                                .any(|l| l.name.trim().to_ascii_lowercase() == q_lower)
                        });
                    if exists || sel.len() >= MAX_LABELS_PER_ISSUE {
                        return view();
                    }
                    let nm_btn = clean_q.clone();
                    ui_col(8.0)
                        .test_id("issues-m-labels-inline-create")
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(R::MD))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::accent_border())
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(
                                    ui_txt(
                                        store.tr_args(
                                            "issuesLabelCreateInline",
                                            &[("name", &clean_q)],
                                        ),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::accent(),
                                    )
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                                )
                                .child(
                                    ui_pressable("issues-m-labels-create-submit", move || {
                                        let tone = st.label_picker_new_tone.get_untracked();
                                        issues_api::create_workspace_label(
                                            store,
                                            nm_btn.clone(),
                                            tone,
                                            String::new(),
                                            issue_id,
                                            for_create,
                                            Vec::new(),
                                        );
                                        st.label_picker_query.set(String::new());
                                    })
                                    .flex_shrink_0()
                                    .h(px(28.0))
                                    .px(px(11.0))
                                    .rounded(px(R::SM))
                                    .bg(P::brand_surface())
                                    .items_center()
                                    .justify_center()
                                    .child(ui_txt(
                                        store.tr("issuesLabelCreateBtn"),
                                        T::CAPTION,
                                        FontWeight::SEMIBOLD,
                                        P::on_brand(),
                                    )),
                                ),
                        )
                        .child(render_label_tone_swatches(
                            "issues-m-labels-tone",
                            st.label_picker_new_tone,
                        ))
                }))
                .child(dynamic(move || {
                    let q = st.label_picker_query.get().trim().to_ascii_lowercase();
                    let selected_names: Vec<String> = if for_create {
                        st.draft_labels.get()
                    } else if let Some(iid) = issue_id {
                        st.issues.with(|l| {
                            l.iter()
                                .find(|i| i.id == iid)
                                .map(|i| i.labels.clone())
                                .unwrap_or_default()
                        })
                    } else {
                        Vec::new()
                    };
                    let at_cap = selected_names.len() >= MAX_LABELS_PER_ISSUE;
                    let catalog = st.workspace_labels.get();

                    let mut sel_items: Vec<(String, String, u32)> = Vec::new();
                    let mut seen = std::collections::HashSet::new();
                    for name in &selected_names {
                        let k = name.trim().to_ascii_lowercase();
                        if seen.insert(k.clone()) && (q.is_empty() || k.contains(&q)) {
                            let (tone, cnt) = catalog
                                .iter()
                                .find(|c| c.name.trim().to_ascii_lowercase() == k)
                                .map(|c| (c.color_token.clone(), c.issue_count))
                                .unwrap_or_else(|| (default_issue_label_tone(name).to_string(), 1));
                            sel_items.push((name.clone(), tone, cnt));
                        }
                    }
                    let mut unsel_items: Vec<(String, String, u32)> = Vec::new();
                    for c in &catalog {
                        let k = c.name.trim().to_ascii_lowercase();
                        if seen.insert(k.clone()) && (q.is_empty() || k.contains(&q)) {
                            unsel_items.push((
                                c.name.clone(),
                                c.color_token.clone(),
                                c.issue_count,
                            ));
                        }
                    }

                    let make_sheet_row = |name: String, tone: String, cnt: u32, is_on: bool| {
                        let disabled = !is_on && at_cap;
                        let click_name = name.clone();
                        let mut btn =
                            ui_pressable(&format!("issues-sheet-lbl-{name}"), move || {
                                if disabled {
                                    return;
                                }
                                if for_create {
                                    issues_api::toggle_draft_label(store, &click_name);
                                } else if let Some(iid) = issue_id {
                                    issues_api::toggle_issue_label(store, iid, &click_name);
                                }
                            })
                            .w_full()
                            .min_h(px(44.0))
                            .px(px(14.0))
                            .py(px(8.0))
                            .border_b_1()
                            .border_color(P::line())
                            .bg(P::transparent())
                            .hover(|s| s.bg(P::subtle()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0));
                        if disabled {
                            btn = btn.opacity(0.42_f32);
                        }
                        btn.child(
                            ui_row(9.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_center()
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(7.5))
                                        .h(px(7.5))
                                        .rounded(px(R::FULL))
                                        .bg(label_tone_color(&tone)),
                                )
                                .child(
                                    ui_txt(
                                        name,
                                        T::SUBHEAD,
                                        if is_on {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        P::ink(),
                                    )
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                                ),
                        )
                        .child(if is_on {
                            tide_icon(I::Check, 15.0, P::accent()).into_element()
                        } else {
                            text(cnt.to_string())
                                .font_family(F::MONO)
                                .text_size(px(11.0))
                                .text_color(P::ink4())
                                .into_element()
                        })
                    };

                    let mut groups = ui_col(10.0).w_full();
                    if !sel_items.is_empty() {
                        let mut grp = ui_col(0.0)
                            .w_full()
                            .rounded(px(R::MD))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .overflow_hidden();
                        for (n, t, c) in sel_items {
                            grp = grp.child(make_sheet_row(n, t, c, true));
                        }
                        groups = groups.child(
                            ui_col(5.0)
                                .w_full()
                                .child(ui_eyebrow(
                                    store.tr("issuesLabelSelectedSection"),
                                    P::ink3(),
                                ))
                                .child(grp),
                        );
                    }
                    if !unsel_items.is_empty() {
                        let mut grp = ui_col(0.0)
                            .w_full()
                            .rounded(px(R::MD))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .overflow_hidden();
                        for (n, t, c) in unsel_items {
                            grp = grp.child(make_sheet_row(n, t, c, false));
                        }
                        groups = groups.child(
                            ui_col(5.0)
                                .w_full()
                                .child(ui_eyebrow(
                                    store.tr("issuesLabelWorkspaceSection"),
                                    P::ink3(),
                                ))
                                .child(grp),
                        );
                    }
                    if !is_guest {
                        groups = groups.child(
                            ui_pressable("issues-m-sheet-manage-labels", move || {
                                batch(|| {
                                    st.label_picker_query.set(String::new());
                                    st.label_mgr_search.set(String::new());
                                    st.label_mgr_edit_id.set(None);
                                    st.modal.set(IssuesModal::ManageLabels);
                                });
                            })
                            .w_full()
                            .min_h(px(44.0))
                            .px(px(14.0))
                            .rounded(px(R::MD))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .hover(|s| s.bg(P::subtle()))
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(8.0)
                                    .items_center()
                                    .child(tide_icon(I::Sliders, 15.0, P::accent()))
                                    .child(ui_txt(
                                        store.tr("issuesLabelManageEntry"),
                                        T::SUBHEAD,
                                        FontWeight::SEMIBOLD,
                                        P::accent(),
                                    )),
                            )
                            .child(tide_icon(
                                I::ChevronRight,
                                15.0,
                                P::accent(),
                            )),
                        );
                    }
                    groups
                }));

            let sheet_h = (store.viewport_height.get_untracked() * 0.80).clamp(260.0, 660.0);
            let sheet = ui_col(0.0)
                .test_id("issues-mobile-labels-sheet")
                .w_full()
                .h(px(sheet_h))
                .max_h(relative(0.84))
                .rounded_t(px(20.0))
                .bg(P::sheet_bg())
                .border_t_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .on_press(|_: &()| {})
                .child(
                    view().w_full().py(px(8.0)).items_center().child(
                        view()
                            .w(px(36.0))
                            .h(px(4.0))
                            .rounded(px(R::FULL))
                            .bg(P::ink4()),
                    ),
                )
                .child(header)
                .child(
                    scroll()
                        .w_full()
                        .flex_1()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(sheet_body),
                );

            view()
                .test_id("issues-sheet-labels-bd")
                .absolute()
                .inset_0()
                .bg(P::backdrop())
                .justify_end()
                .on_press(move |_: &()| close_mobile_labels())
                .child(sheet)
        }
        IssuesModal::MobileSheetLabelFilter => {
            let cur_filter = st.filter_label.get().map(|s| s.trim().to_ascii_lowercase());
            let catalog = st.workspace_labels.get();
            let mut rows = vec![
                SheetRow::action(
                    "issues-m-filter-lbl-all",
                    I::Bookmark,
                    store.tr("issuesLabelFilterClear"),
                    move || {
                        st.filter_label.set(None);
                        st.close_modal();
                    },
                )
                .with_selected(cur_filter.is_none()),
            ];
            for lb in catalog {
                let is_sel = cur_filter
                    .as_deref()
                    .is_some_and(|f| f == lb.name.trim().to_ascii_lowercase());
                let pick = lb.name.clone();
                rows.push(
                    SheetRow::action(
                        format!("issues-m-filter-lbl-{}", lb.name),
                        I::Bookmark,
                        lb.name,
                        move || {
                            st.filter_label.set(Some(pick.clone()));
                            st.close_modal();
                        },
                    )
                    .with_icon_color(label_tone_color(&lb.color_token))
                    .with_trailing(lb.issue_count.to_string())
                    .with_selected(is_sel),
                );
            }
            let spec = BottomSheetSpec::new("issues-mobile-label-filter-sheet")
                .header(SheetHeader::with_icon(
                    I::Bookmark,
                    SheetBadgeTone::Accent,
                    store.tr("issuesLabelFilterAll"),
                    None,
                    Some("issues-m-filter-lbl-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-label-filter-bd"),
                Some("issues-sheet-label-filter-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileTriageFilters => {
            let urgent_on = st.filter_priority.get().as_deref() == Some(ISSUE_PRIORITY_URGENT);
            let unassigned_on = st.triage_unassigned_only.get();
            let snoozed_cnt = st.snoozed_triage_count();
            let viewing_snoozed = st.triage_show_snoozed.get();
            let cur_sort = st.triage_sort.get();
            let has_any_filter = urgent_on
                || unassigned_on
                || viewing_snoozed
                || st.triage_source_filter.get() != TriageSourceFilter::All
                || !st.mobile_search_query.get().trim().is_empty();

            let mut filter_rows = vec![
                SheetRow::action(
                    "issues-m-sheet-filter-urgent",
                    I::AlertTriangle,
                    store.tr("issuesTriageFilterUrgent"),
                    move || {
                        if st.filter_priority.get_untracked().as_deref()
                            == Some(ISSUE_PRIORITY_URGENT)
                        {
                            st.filter_priority.set(None);
                        } else {
                            st.filter_priority.set(Some(ISSUE_PRIORITY_URGENT.into()));
                        }
                    },
                )
                .with_icon_color(P::red_text())
                .with_selected(urgent_on),
                SheetRow::action(
                    "issues-m-sheet-filter-unassigned",
                    I::User,
                    store.tr("issuesTriageFilterUnassigned"),
                    move || {
                        st.triage_unassigned_only.update(|v| *v = !*v);
                    },
                )
                .with_selected(unassigned_on),
            ];
            if snoozed_cnt > 0 || viewing_snoozed {
                filter_rows.push(
                    SheetRow::action(
                        "issues-m-sheet-filter-snoozed",
                        I::Clock,
                        store.tr_args(
                            "issuesTriageSnoozedBadge",
                            &[("n", &snoozed_cnt.to_string())],
                        ),
                        move || {
                            st.triage_show_snoozed.update(|v| *v = !*v);
                        },
                    )
                    .with_selected(viewing_snoozed),
                );
            }

            let sort_rows = vec![
                SheetRow::action(
                    "issues-m-sheet-sort-priority",
                    I::ArrowUpDown,
                    store.tr("issuesTriageSortPriority"),
                    move || {
                        st.triage_sort.set(TriageSort::Priority);
                        st.close_modal();
                    },
                )
                .with_selected(cur_sort == TriageSort::Priority),
                SheetRow::action(
                    "issues-m-sheet-sort-newest",
                    I::Clock,
                    store.tr("issuesTriageSortNewest"),
                    move || {
                        st.triage_sort.set(TriageSort::Newest);
                        st.close_modal();
                    },
                )
                .with_selected(cur_sort == TriageSort::Newest),
                SheetRow::action(
                    "issues-m-sheet-sort-oldest",
                    I::Clock,
                    store.tr("issuesTriageSortOldest"),
                    move || {
                        st.triage_sort.set(TriageSort::Oldest);
                        st.close_modal();
                    },
                )
                .with_selected(cur_sort == TriageSort::Oldest),
            ];

            let mut spec = BottomSheetSpec::new("issues-mobile-triage-filters-sheet")
                .header(SheetHeader::with_icon(
                    I::Sliders,
                    SheetBadgeTone::Accent,
                    store.tr("issuesTriageFiltersBtn"),
                    None,
                    Some("issues-sheet-triage-filters-close".into()),
                    store.tr("close"),
                ))
                .group(filter_rows)
                .group(sort_rows);
            if has_any_filter {
                spec = spec.group(vec![
                    SheetRow::action(
                        "issues-m-sheet-filter-reset",
                        I::RotateCcw,
                        store.tr("issuesTriageResetFilters"),
                        move || {
                            batch(|| {
                                st.mobile_search_query.set(String::new());
                                st.filter_priority.set(None);
                                st.triage_source_filter.set(TriageSourceFilter::All);
                                st.triage_unassigned_only.set(false);
                                st.triage_show_snoozed.set(false);
                            });
                            st.close_modal();
                        },
                    )
                    .with_icon_color(P::accent()),
                ]);
            }
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-triage-filters-bd"),
                Some("issues-sheet-triage-filters-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileTriageActions { issue_id } => {
            let key_hint = st
                .issues
                .with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.key.clone())
                })
                .unwrap_or_default();
            let next_cycle = st.cycles.with_untracked(|cs| {
                cs.iter()
                    .find(|c| c.status == "upcoming")
                    .or_else(|| cs.iter().find(|c| c.status != "active"))
                    .map(|c| (c.id, c.name.clone()))
            });
            let mut group1 = vec![SheetRow::action(
                "issues-m-sheet-accept-progress",
                I::RefreshCw,
                store.tr("issuesTriageAcceptProgress"),
                move || {
                    st.close_modal();
                    issues_api::triage_decide(store, issue_id, "accept_progress");
                },
            )];
            if let Some((nc_id, nc_name)) = next_cycle {
                group1.push(
                    SheetRow::action(
                        "issues-m-sheet-accept-next",
                        I::Clock,
                        store.tr("issuesTriageAcceptNextCycle"),
                        move || {
                            st.close_modal();
                            issues_api::triage_decide_ext(
                                store,
                                issue_id,
                                "accept_cycle",
                                Some(nc_id),
                                None,
                                None,
                                None,
                            );
                        },
                    )
                    .with_trailing(nc_name),
                );
            }
            group1.push(SheetRow::action(
                "issues-m-sheet-merge",
                I::Link,
                store.tr("issuesTriageMergeBtn"),
                move || st.modal.set(IssuesModal::MobileTriageMerge { issue_id }),
            ));
            group1.push(SheetRow::action(
                "issues-m-sheet-snooze",
                I::Clock,
                store.tr("issuesTriageSnoozeBtn"),
                move || st.modal.set(IssuesModal::MobileTriageSnooze { issue_id }),
            ));
            let del_key_hint = key_hint.clone();
            let group2 = vec![
                SheetRow::action(
                    "issues-m-sheet-archive",
                    I::Close,
                    store.tr("issuesTriageDeclineArchive"),
                    move || {
                        st.close_modal();
                        issues_api::triage_decide(store, issue_id, "cancel");
                    },
                ),
                SheetRow::danger(
                    "issues-m-sheet-delete",
                    I::Trash,
                    store.tr("issuesTriageDeclineDelete"),
                    move || {
                        st.modal.set(IssuesModal::ConfirmDelete {
                            issue_ids: vec![issue_id],
                            key_hint: del_key_hint.clone(),
                        });
                    },
                ),
            ];
            let spec = BottomSheetSpec::new("issues-mobile-triage-actions-sheet")
                .header(SheetHeader::with_icon(
                    I::Inbox,
                    SheetBadgeTone::Amber,
                    store.tr("issuesTriageMoreSheetTitle"),
                    Some(key_hint),
                    Some("issues-sheet-triage-actions-close".into()),
                    store.tr("close"),
                ))
                .group(group1)
                .group(group2);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-triage-actions-bd"),
                Some("issues-sheet-triage-actions-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileTriageSnooze { issue_id } => {
            let rows: Vec<SheetRow> = compute_snooze_presets()
                .into_iter()
                .map(|(slug, key, until)| {
                    SheetRow::action(
                        format!("issues-m-sheet-snooze-{slug}"),
                        I::Clock,
                        store.tr(key),
                        move || {
                            st.close_modal();
                            issues_api::triage_decide_ext(
                                store,
                                issue_id,
                                "snooze",
                                None,
                                None,
                                Some(until),
                                None,
                            );
                        },
                    )
                })
                .collect();
            let spec = BottomSheetSpec::new("issues-mobile-triage-snooze-sheet")
                .header(SheetHeader::with_icon(
                    I::Clock,
                    SheetBadgeTone::Amber,
                    store.tr("issuesTriageSnoozeTitle"),
                    None,
                    Some("issues-sheet-triage-snooze-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-triage-snooze-bd"),
                Some("issues-sheet-triage-snooze-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileSheetCycleSwitcher => {
            let current_id = super::resolved_active_cycle(store).map(|c| c.id);
            let is_guest = store.is_workspace_guest_untracked();
            let cycles = st.cycles.get_untracked();
            let mut rows: Vec<SheetRow> = Vec::new();
            for cyc in cycles {
                let cid = cyc.id;
                let selected = current_id == Some(cid);
                let (total, done) = st.issues.with_untracked(|iss| {
                    let mut tot = 0usize;
                    let mut dn = 0usize;
                    for i in iss {
                        if i.cycle_id == Some(cid) && i.status != ISSUE_STATUS_TRIAGE {
                            tot += 1;
                            if i.status == oarchat_protocol::ISSUE_STATUS_DONE {
                                dn += 1;
                            }
                        }
                    }
                    (tot, dn)
                });
                let pct = (done * 100).checked_div(total).unwrap_or(0);
                let ic_col = match cyc.status.as_str() {
                    "active" => P::green(),
                    "upcoming" => P::amber(),
                    _ => P::ink4(),
                };
                let status_key = match cyc.status.as_str() {
                    "active" => "issuesCycleStatusActive",
                    "upcoming" => "issuesCycleStatusUpcoming",
                    _ => "issuesCycleStatusCompleted",
                };
                let sub = format!(
                    "{} · {} — {}",
                    store.tr(status_key),
                    cyc.starts_at.format("%m/%d"),
                    cyc.ends_at.format("%m/%d")
                );
                let mut row = SheetRow::action(
                    format!("issues-m-sheet-cyc-{cid}"),
                    I::RefreshCw,
                    cyc.name,
                    move || {
                        batch(|| {
                            st.selected_cycle_id.set(Some(cid));
                            st.mobile_cycle_status_filter.set(None);
                            st.close_modal();
                        });
                    },
                )
                .with_icon_color(ic_col)
                .with_subtitle(sub)
                .with_selected(selected);
                if !selected {
                    row = row.with_trailing(format!("{pct}%"));
                }
                rows.push(row);
            }
            if rows.is_empty() {
                rows.push(
                    SheetRow::action(
                        "issues-m-sheet-cyc-empty",
                        I::Info,
                        store.tr("issuesCycleNoCycles"),
                        move || st.close_modal(),
                    )
                    .with_disabled(true),
                );
            }
            let mut spec = BottomSheetSpec::new("issues-mobile-cycle-switcher-sheet")
                .header(SheetHeader::with_icon(
                    I::RefreshCw,
                    SheetBadgeTone::Accent,
                    store.tr("issuesCycleSwitchTitle"),
                    None,
                    Some("issues-sheet-cyc-switch-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            if !is_guest {
                spec = spec.group(vec![
                    SheetRow::action(
                        "issues-m-sheet-new-cycle",
                        I::Plus,
                        store.tr("issuesCycleNewAction"),
                        move || {
                            batch(|| {
                                st.close_modal();
                                st.draft_cycle_name.set(String::new());
                                st.modal.set(IssuesModal::CreateCycle);
                            });
                        },
                    )
                    .with_icon_color(P::accent()),
                ]);
            }
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-cyc-switch-bd"),
                Some("issues-sheet-cyc-switch-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
        IssuesModal::MobileTriageMerge { issue_id } => {
            let src_issue = st
                .issues
                .with_untracked(|l| l.iter().find(|i| i.id == issue_id).cloned());
            let top_match = src_issue
                .as_ref()
                .and_then(|iss| find_similar_issue_for_triage(store, iss));
            let mut candidates: Vec<(Uuid, String, String, bool)> = Vec::new();
            if let Some((mid, mkey, mtitle)) = top_match {
                candidates.push((mid, mkey, mtitle, true));
            }
            st.issues.with_untracked(|list| {
                for i in list {
                    if i.id != issue_id
                        && i.status != ISSUE_STATUS_TRIAGE
                        && i.status != ISSUE_STATUS_CANCELED
                        && !candidates.iter().any(|c| c.0 == i.id)
                    {
                        candidates.push((i.id, i.key.clone(), i.title.clone(), false));
                        if candidates.len() >= 10 {
                            break;
                        }
                    }
                }
            });
            let rows: Vec<SheetRow> = if candidates.is_empty() {
                vec![
                    SheetRow::action(
                        "issues-m-sheet-merge-empty",
                        I::Info,
                        store.tr("issuesTriageMergeEmpty"),
                        move || st.close_modal(),
                    )
                    .with_disabled(true),
                ]
            } else {
                candidates
                    .into_iter()
                    .map(|(tid, tkey, ttitle, is_match)| {
                        let tk_click = tkey.clone();
                        let row = SheetRow::action(
                            format!("issues-m-sheet-merge-{tkey}"),
                            if is_match { I::Sparkles } else { I::Link },
                            format!("{tkey} · {ttitle}"),
                            move || {
                                st.close_modal();
                                issues_api::triage_decide_ext(
                                    store,
                                    issue_id,
                                    "merge_duplicate",
                                    None,
                                    Some((tid, tk_click.clone())),
                                    None,
                                    None,
                                );
                            },
                        );
                        if is_match {
                            row.with_trailing(store.tr("issuesTriageDupMergeOneClick"))
                        } else {
                            row
                        }
                    })
                    .collect()
            };
            let spec = BottomSheetSpec::new("issues-mobile-triage-merge-sheet")
                .header(SheetHeader::with_icon(
                    I::Link,
                    SheetBadgeTone::Accent,
                    store.tr("issuesTriageMergeTitle"),
                    None,
                    Some("issues-sheet-triage-merge-close".into()),
                    store.tr("close"),
                ))
                .group(rows);
            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("issues-sheet-triage-merge-bd"),
                Some("issues-sheet-triage-merge-scrim"),
                spec,
                vp,
                safe_insets,
                dismiss,
            )
        }
    }
}
