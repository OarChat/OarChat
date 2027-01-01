//! Desktop Floating Island View for OarChat Issues (Quiet Precision v5.0 · Scheme A).
//!
//! Layout:
//! - Canvas Sidebar (`224pt`, `issues_desktop_canvas_sidebar`): Rests directly on `P::canvas()`
//!   beside the Left Icon Rail (1:1 matching Home & Live Support, zero double sidebar / card-in-card
//!   borders) with an anchored `[Issues ▾]` App Switcher + Pin-to-Rail + Collapse toggle in header.
//! - Main Ceramic Island (`issues_desktop_island_body`): Flush inside `desktop-floating-island`
//!   with Header (`Display`, `List`/`Board`, sole `V::Primary` CTA) + Search/Filter bar +
//!   Collapsible Grouped List / Kanban Board / Triage Split / Active Cycle KPIs / Projects +
//!   Floating Batch Bar. When the sidebar is collapsed or in Pad drawer mode, the header seamlessly
//!   exposes the reopen button + inline `[Issues ▾]` App Switcher + Pin toggle.
//! - Docked Right Inspector (`364pt`): Flush inside the ceramic island behind a crisp `1px`
//!   `border_l_1` hairline, hosting Inline Title/Desc, Anchored Property Menus, Sub-issues,
//!   OarChat Ecosystem Links, Activity Timeline & Comment Composer, and Centered Confirm Delete.

use crate::apps_view::{
    apps_header_pin_button, apps_switcher_menu_host_with_ref, apps_switcher_trigger_with_ref,
};
use crate::issues_api;
use crate::issues_state::{
    IssuesGitConfigTab, IssuesGroupBy, IssuesModal, IssuesNavSection, IssuesPopover,
    IssuesPopoverAnchor, IssuesProjectsViewMode, IssuesViewMode, TriageSort, TriageSourceFilter,
    is_issue_active_triage, is_issue_snoozed_triage,
};
use crate::issues_view::activity::{
    ActivitySurfaceMode, issues_activity_section, issues_comment_composer,
};
use crate::issues_view::dialogs::render_anchored_issues_menu;
use crate::issues_view::git_branch::issue_git_branch_card;
use crate::issues_view::projects::{
    project_micro_ring, render_desktop_projects_view, sorted_sidebar_projects,
};
use crate::issues_view::{
    WORKFLOW_STATUS_ORDER, copy_to_clipboard_with_toast, cycle_countdown_label,
    filter_issues_for_desktop, find_similar_issue_for_triage, flex_min0, format_relative_short,
    jump_to_channel, jump_to_issue_source, label_tone_color, priority_icon_and_colors,
    priority_label_key, priority_pill, priority_signal_icon, quiet_label_chip_for,
    quiet_label_chip_removable, render_cycle_burnup_svg, resolved_active_cycle,
    resolved_label_tone, source_badge, source_micro_tag, status_icon_and_color, status_label_key,
    status_pill, triage_source_counts, trunc_flex, trunc_shrink,
};
use crate::row_hover_wash;
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use chrono::Utc;
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_PRIORITY_HIGH, ISSUE_PRIORITY_URGENT, ISSUE_STATUS_BACKLOG, ISSUE_STATUS_DONE,
    ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE,
    IssueDto, UpdateIssueRequest,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, PopoverAnimGuard, TideAdaptivePalette as P,
    TideIcon as I, enter_floating_pill, oarchat_action_button, oarchat_button, oarchat_filter_chip,
    oarchat_input, oarchat_search_input, oarchat_textarea, oarchat_tooltip, tide_icon, ui_card,
    ui_col, ui_divider, ui_eyebrow, ui_heading, ui_icon_btn, ui_pressable, ui_row, ui_txt,
};
use std::collections::BTreeMap;
use uuid::Uuid;

#[derive(Clone, Copy, PartialEq, Eq)]
struct KanbanDragIssue(Uuid);

fn default_create_channel(store: ClientStore) -> Option<Uuid> {
    match store.issues.active_nav.get_untracked() {
        IssuesNavSection::Channel(cid) => Some(cid),
        _ if store.is_workspace_guest_untracked() => store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id)),
        _ => None,
    }
}

fn register_issues_keyboard_shortcuts(store: ClientStore) {
    let st = store.issues;
    let not_editing = KeyOptions {
        when: nsh_core::keymap::When::NotEditing,
        ..Default::default()
    };
    let is_issues_active = move || {
        store.rail_view.get_untracked() == RailView::Apps
            && store.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Issues)
            && !store.settings_open.get_untracked()
            && !store.command_palette_open.get_untracked()
            && !store.apps_switcher_menu_open.get_untracked()
            && store.overlay.with_untracked(Option::is_none)
            && !st.has_open_modal_or_popover_untracked()
    };

    on_key_with("c", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        let default_ch = default_create_channel(store);
        let default_status = if st.active_nav.get_untracked() == IssuesNavSection::Triage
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
        st.modal.set(IssuesModal::CreateIssue);
    });

    let active_target_id = move || {
        if st.active_nav.get_untracked() == IssuesNavSection::Triage {
            st.selected_triage_id
                .get_untracked()
                .or_else(|| filter_issues_for_desktop(store).first().map(|i| i.id))
        } else {
            st.selected_issue_id.get_untracked()
        }
    };

    on_key_with("s", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        let in_triage = st.active_nav.get_untracked() == IssuesNavSection::Triage;
        let targets: Vec<Uuid> = if in_triage {
            Vec::new()
        } else {
            st.checked_ids
                .with_untracked(|s| s.iter().copied().collect())
        };
        let ids = if !targets.is_empty() {
            targets
        } else if let Some(id) = active_target_id() {
            vec![id]
        } else {
            return;
        };
        st.popover.set(IssuesPopover::Status {
            target_ids: ids,
            for_create: false,
            anchor: IssuesPopoverAnchor::Keyboard,
        });
    });

    on_key_with("p", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        let in_triage = st.active_nav.get_untracked() == IssuesNavSection::Triage;
        let targets: Vec<Uuid> = if in_triage {
            Vec::new()
        } else {
            st.checked_ids
                .with_untracked(|s| s.iter().copied().collect())
        };
        let ids = if !targets.is_empty() {
            targets
        } else if let Some(id) = active_target_id() {
            vec![id]
        } else {
            return;
        };
        st.popover.set(IssuesPopover::Priority {
            target_ids: ids,
            for_create: false,
            anchor: IssuesPopoverAnchor::Keyboard,
        });
    });

    on_key_with("a", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        let in_triage = st.active_nav.get_untracked() == IssuesNavSection::Triage;
        let targets: Vec<Uuid> = if in_triage {
            Vec::new()
        } else {
            st.checked_ids
                .with_untracked(|s| s.iter().copied().collect())
        };
        let ids = if !targets.is_empty() {
            targets
        } else if let Some(id) = active_target_id() {
            vec![id]
        } else {
            return;
        };
        st.popover.set(IssuesPopover::Assignee {
            target_ids: ids,
            for_create: false,
            anchor: IssuesPopoverAnchor::Keyboard,
        });
    });

    on_key_with("l", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        let in_triage = st.active_nav.get_untracked() == IssuesNavSection::Triage;
        let targets: Vec<Uuid> = if in_triage {
            Vec::new()
        } else {
            st.checked_ids
                .with_untracked(|s| s.iter().copied().collect())
        };
        let ids = if !targets.is_empty() && !store.is_workspace_guest_untracked() {
            targets
        } else if let Some(id) = active_target_id() {
            vec![id]
        } else {
            return;
        };
        st.label_picker_query.set(String::new());
        st.popover.set(IssuesPopover::Labels {
            target_ids: ids,
            for_create: false,
            anchor: IssuesPopoverAnchor::Keyboard,
        });
    });

    on_key_with("x", not_editing, move |_: &str| {
        if !is_issues_active() || store.is_workspace_guest_untracked() {
            return;
        }
        if st.active_nav.get_untracked() == IssuesNavSection::Triage {
            return;
        }
        if let Some(id) = st.selected_issue_id.get_untracked() {
            st.checked_ids.update(|set| {
                if !set.remove(&id) {
                    set.insert(id);
                }
            });
        }
    });

    for (key, delta) in [
        ("j", 1isize),
        ("k", -1isize),
        ("down", 1isize),
        ("up", -1isize),
    ] {
        let triage_only = matches!(key, "down" | "up");
        on_key_with(key, not_editing, move |_: &str| {
            if !is_issues_active() {
                return;
            }
            let is_triage = st.active_nav.get_untracked() == IssuesNavSection::Triage;
            if triage_only && !is_triage {
                return;
            }
            let list = filter_issues_for_desktop(store);
            if list.is_empty() {
                return;
            }
            let cur = if is_triage {
                st.selected_triage_id.get_untracked()
            } else {
                st.selected_issue_id.get_untracked()
            };
            let cur_idx = cur
                .and_then(|id| list.iter().position(|i| i.id == id))
                .map(|i| i as isize)
                .unwrap_or(-1);
            let next_idx = if delta > 0 {
                (cur_idx + 1).rem_euclid(list.len() as isize) as usize
            } else if cur_idx <= 0 {
                list.len() - 1
            } else {
                (cur_idx - 1) as usize
            };
            if is_triage {
                st.select_triage_issue(list[next_idx].id, false);
            } else {
                st.select_issue(list[next_idx].id, true);
            }
        });
    }

    // Dedicated rapid-triage shortcuts when Triage inbox is active
    on_key_with("e", not_editing, move |_: &str| {
        if !is_issues_active()
            || store.is_workspace_guest_untracked()
            || st.active_nav.get_untracked() != IssuesNavSection::Triage
        {
            return;
        }
        if let Some(id) = active_target_id() {
            issues_api::triage_decide(store, id, "accept_cycle");
        }
    });

    on_key_with("b", not_editing, move |_: &str| {
        if !is_issues_active()
            || store.is_workspace_guest_untracked()
            || st.active_nav.get_untracked() != IssuesNavSection::Triage
        {
            return;
        }
        if let Some(id) = active_target_id() {
            issues_api::triage_decide(store, id, "move_backlog");
        }
    });

    on_key_with("m", not_editing, move |_: &str| {
        if !is_issues_active()
            || store.is_workspace_guest_untracked()
            || st.active_nav.get_untracked() != IssuesNavSection::Triage
        {
            return;
        }
        if let Some(id) = active_target_id() {
            st.triage_merge_query.set(String::new());
            st.popover.set(IssuesPopover::TriageMerge {
                issue_id: id,
                anchor: IssuesPopoverAnchor::Keyboard,
            });
        }
    });

    on_key_with("h", not_editing, move |_: &str| {
        if !is_issues_active()
            || store.is_workspace_guest_untracked()
            || st.active_nav.get_untracked() != IssuesNavSection::Triage
        {
            return;
        }
        if let Some(id) = active_target_id() {
            st.popover.set(IssuesPopover::TriageSnooze {
                issue_id: id,
                anchor: IssuesPopoverAnchor::Keyboard,
            });
        }
    });

    on_key_with("d", not_editing, move |_: &str| {
        if !is_issues_active()
            || store.is_workspace_guest_untracked()
            || st.active_nav.get_untracked() != IssuesNavSection::Triage
        {
            return;
        }
        if let Some(id) = active_target_id() {
            issues_api::triage_decide(store, id, "cancel");
        }
    });

    for undo_chord in ["cmd+z", "ctrl+z"] {
        on_key_with(undo_chord, not_editing, move |_: &str| {
            if !is_issues_active()
                || store.is_workspace_guest_untracked()
                || st.active_nav.get_untracked() != IssuesNavSection::Triage
            {
                return;
            }
            if !st.triage_undo_stack.with_untracked(Vec::is_empty) {
                issues_api::undo_last_triage(store);
            }
        });
    }

    on_key_with("[", not_editing, move |_: &str| {
        if !is_issues_active() {
            return;
        }
        store.apps_switcher_menu_open.set(false);
        if store.issues_triage_sidebar_uses_drawer_untracked() {
            let next = !store.pad_sidebar_drawer_open.get_untracked();
            store.pad_sidebar_drawer_open.set(next);
        } else {
            let w = store.viewport.get_untracked().width;
            if st.active_nav.get_untracked() == IssuesNavSection::Triage
                && (960.0..1080.0).contains(&w)
                && st.triage_sidebar_pinned.get_untracked()
            {
                st.triage_sidebar_pinned.set(false);
            } else {
                store.apps_sidebar_collapsed.update(|v| *v = !*v);
            }
        }
    });

    on_key_with("shift+/", not_editing, move |_: &str| {
        if is_issues_active() {
            st.modal.set(IssuesModal::Shortcuts);
        }
    });
}

/// Pure ceramic-surface (`P::surface()`) Issues main list/board + optional right inspector hosted
/// directly inside `desktop-floating-island` (Scheme A: Sidebar Takeover, zero card-in-card borders).
pub fn issues_desktop_island_body(store: ClientStore) -> View {
    issues_api::hydrate_issues(store, false);
    register_issues_keyboard_shortcuts(store);
    let st = store.issues;
    let main_col = render_main_island(store);
    let inspector_visible = computed(move || {
        st.inspector_open.get()
            && st.selected_issue_id.get().is_some()
            && !matches!(
                st.active_nav.get(),
                IssuesNavSection::Triage | IssuesNavSection::Projects
            )
    });
    let inspector_docked_slot = when(
        move || inspector_visible.get() && triage_island_width(store) >= 840.0,
        move || {
            dynamic(move || {
                let Some(id) = st.selected_issue_id.get() else {
                    return view();
                };
                render_right_inspector(store, id)
            })
        },
    );
    // On narrow windows (< 840pt island), float the issue inspector cleanly over the
    // island with a click-away scrim so the main header/list NEVER get crushed or clipped.
    let inspector_overlay_slot = when(
        move || inspector_visible.get() && triage_island_width(store) < 840.0,
        move || {
            ui_row(0.0)
                .test_id("issues-right-inspector-overlay")
                .absolute()
                .inset_0()
                .child(
                    ui_pressable("issues-insp-overlay-scrim", move || {
                        st.inspector_open.set(false);
                        st.dismiss_popovers();
                    })
                    .flex_1()
                    .h_full()
                    .bg(P::backdrop()),
                )
                .child(dynamic(move || {
                    let Some(id) = st.selected_issue_id.get() else {
                        return view();
                    };
                    render_right_inspector(store, id)
                        .max_w(relative(0.88))
                        .shadow_lg()
                }))
        },
    );

    view()
        .test_id("issues-pane-root")
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(P::surface())
        .flex_row()
        .child(main_col)
        .child(inspector_docked_slot)
        .child(inspector_overlay_slot)
}

pub enum IssuesSidebarMount {
    /// Borderless `P::canvas()` sidebar directly beside the Left Icon Rail on Desktop Flat shell.
    DockedCanvas(f32),
    /// Embedded `P::sheet_bg()` sidebar inside Book / Tabletop / standalone views.
    Embedded,
    /// Full-width `P::canvas()` sidebar inside Pad Portrait `pad-sidebar-drawer`.
    Drawer,
}
/// Unified Desktop Issues workspace used on Book / Tabletop / standalone fallback views where
/// `desktop_island_shell` does not dock `apps_desktop_sidebar` outside the floating island.
pub fn issues_desktop_workspace(store: ClientStore) -> View {
    let embedded_sidebar = when(
        move || !store.apps_sidebar_collapsed.get() && !store.apps_sidebar_uses_drawer(),
        move || issues_desktop_canvas_sidebar(store, IssuesSidebarMount::Embedded),
    );
    ui_row(0.0)
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(P::surface())
        .child(embedded_sidebar)
        .child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .child(issues_desktop_island_body(store)),
        )
}

/// Borderless `P::canvas()` Issues navigation sidebar taking over the left canvas sidebar slot
/// on Desktop Flat Floating Island (or `P::sheet_bg()` / `P::canvas()` inside Book/Tabletop/Drawer).
pub fn issues_desktop_canvas_sidebar(store: ClientStore, mount: IssuesSidebarMount) -> View {
    let docked_on_canvas = matches!(mount, IssuesSidebarMount::DockedCanvas(_));
    let on_canvas_surface = matches!(
        mount,
        IssuesSidebarMount::DockedCanvas(_) | IssuesSidebarMount::Drawer
    );
    let top_inset = match mount {
        IssuesSidebarMount::DockedCanvas(t) => t,
        _ => 0.0,
    };
    let st = store.issues;
    let vp_now = store.viewport.get_untracked();
    let touch = vp_now.is_touch;
    let sb_hover_gate = crate::message_stream::StreamHoverGate::new(Owner::current());
    sb_hover_gate.on_scroll_offset(0.0);
    let sidebar_w = move || px(issues_sidebar_width_pt(store.viewport.get().width));

    let is_drawer_mount = matches!(mount, IssuesSidebarMount::Drawer);
    let switcher_trigger_ref = element_ref();
    let switcher_menu_host = apps_switcher_menu_host_with_ref(
        store,
        WorkspaceAppId::Issues,
        switcher_trigger_ref,
        move || !store.is_workspace_guest(),
    );
    let switcher_slot = dynamic(move || {
        if store.is_workspace_guest() {
            let desc = WorkspaceAppId::Issues.descriptor();
            ui_row(7.0)
                .h(px(if on_canvas_surface {
                    if vp_now.is_touch { 36.0 } else { 32.0 }
                } else {
                    vp_now.control_height()
                }))
                .px(px(8.0))
                .items_center()
                .child(tide_icon(desc.icon, 15.0, P::accent()))
                .child(
                    ui_txt(
                        store.tr(desc.title_key),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .min_w(px(0.0))
                    .truncate(),
                )
        } else {
            apps_switcher_trigger_with_ref(
                store,
                WorkspaceAppId::Issues,
                on_canvas_surface,
                vp_now,
                &switcher_trigger_ref,
            )
        }
    });
    let pin_btn = when(
        move || !store.is_workspace_guest(),
        move || apps_header_pin_button(store, WorkspaceAppId::Issues, on_canvas_surface, vp_now),
    );
    let dock_btn = when(
        move || {
            is_drawer_mount
                && st.active_nav.get() == IssuesNavSection::Triage
                && !store.viewport_flags_memo.get().sidebar_as_drawer
                && (960.0..1080.0).contains(&store.viewport.get().width)
        },
        move || {
            ui_pressable("apps-sidebar-dock-btn", move || {
                store.apps_switcher_menu_open.set(false);
                st.triage_sidebar_pinned.set(true);
                store.close_pad_sidebar_drawer();
            })
            .w(px(if touch { 36.0 } else { 28.0 }))
            .h(px(if touch { 36.0 } else { 28.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(move || store.tr("issuesTriageDockSidebar")))
            .child(tide_icon(I::PanelLeft, 15.0, P::accent()))
        },
    );
    let collapse_btn = ui_pressable("apps-sidebar-collapse-btn", move || {
        store.apps_switcher_menu_open.set(false);
        if store.apps_sidebar_uses_drawer_untracked() {
            store.close_pad_sidebar_drawer();
        } else {
            let w = store.viewport.get_untracked().width;
            if st.active_nav.get_untracked() == IssuesNavSection::Triage
                && (960.0..1080.0).contains(&w)
                && st.triage_sidebar_pinned.get_untracked()
            {
                st.triage_sidebar_pinned.set(false);
            } else {
                store.apps_sidebar_collapsed.set(true);
            }
        }
    })
    .w(px(if touch { 36.0 } else { 28.0 }))
    .h(px(if touch { 36.0 } else { 28.0 }))
    .rounded(px(R::SM))
    .items_center()
    .justify_center()
    .hover(|s| s.bg(row_hover_wash()))
    .tooltip(oarchat_tooltip(move || store.tr("appsCollapseSidebar")))
    .child(tide_icon(
        if is_drawer_mount {
            I::Close
        } else {
            I::PanelLeft
        },
        15.0,
        P::ink3(),
    ));

    let header = ui_row(6.0)
        .flex_shrink_0()
        .w_full()
        .px(px(if docked_on_canvas { 4.0 } else { 8.0 }))
        .min_h(px(if docked_on_canvas { 44.0 } else { 42.0 }))
        .items_center()
        .justify_between()
        .window_drag(docked_on_canvas && !touch)
        .child(switcher_slot)
        .child(
            ui_row(2.0)
                .flex_shrink_0()
                .items_center()
                .child(pin_btn)
                .child(dock_btn)
                .child(collapse_btn),
        );

    let nav_list = dynamic(move || {
        let cur = st.active_nav.get();
        let is_guest = store.is_workspace_guest();
        let me_id = store.current_user_id.get();
        let active_cyc = resolved_active_cycle(store).map(|c| c.id);
        let (triage_n, mine_n, all_n, cycle_n, proj_n, ch_counts) = st.issues.with(|list| {
            let mut tr = 0usize;
            let mut mi = 0usize;
            let mut al = 0usize;
            let mut cy = 0usize;
            let mut ch_map: BTreeMap<Uuid, usize> = BTreeMap::new();
            let now = Utc::now();
            for i in list {
                if i.status == ISSUE_STATUS_TRIAGE {
                    if is_issue_active_triage(i, now) {
                        tr += 1;
                    }
                } else {
                    al += 1;
                    if me_id.is_some() && i.assignee_id == me_id {
                        mi += 1;
                    }
                    if active_cyc.is_some() && i.cycle_id == active_cyc {
                        cy += 1;
                    }
                    if let Some(cid) = i.channel_id {
                        *ch_map.entry(cid).or_insert(0) += 1;
                    }
                }
            }
            let pn = st.projects.with(Vec::len);
            (tr, mi, al, cy, pn, ch_map)
        });

        let ws_collapsed = st.sb_workspace_collapsed.get();
        let proj_collapsed = st.sb_projects_collapsed.get();
        let ch_collapsed = st.sb_channels_collapsed.get();

        let mut col = ui_col(2.0)
            .w_full()
            .px(px(if docked_on_canvas { 0.0 } else { 8.0 }))
            .py(px(if docked_on_canvas { 2.0 } else { 8.0 }));

        let row_h = if touch { 42.0 } else { 32.0 };
        let nav_row = |id: &str,
                       icon: I,
                       label: String,
                       count: usize,
                       amber_badge: bool,
                       target: IssuesNavSection| {
            let active = cur == target;
            let mut r = ui_pressable(id, move || {
                batch(|| {
                    if st.active_nav.get_untracked() != target {
                        st.checked_ids.set(std::collections::HashSet::new());
                    }
                    st.active_nav.set(target);
                    st.popover.set(IssuesPopover::None);
                    if target == IssuesNavSection::Triage {
                        st.triage_narrow_detail_open.set(false);
                        if st.selected_triage_id.get_untracked().is_none() {
                            let now = Utc::now();
                            let first = st.issues.with_untracked(|l| {
                                l.iter()
                                    .find(|i| is_issue_active_triage(i, now))
                                    .map(|i| i.id)
                            });
                            st.selected_triage_id.set(first);
                        }
                    }
                    if store.apps_sidebar_uses_drawer_untracked()
                        || store.pad_sidebar_drawer_open.get_untracked()
                    {
                        store.close_pad_sidebar_drawer();
                    }
                });
            })
            .w_full()
            .h(px(row_h))
            .rounded(px(R::SM))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0));
            r = if active {
                r.px(px(9.0))
                    .border_1()
                    .border_color(P::line())
                    .bg(P::active_pill())
            } else {
                r.px(px(10.0))
                    .bg(P::transparent())
                    .hover(|s| s.bg(row_hover_wash()))
            };
            r = r.child(
                flex_min0(ui_row(8.0).items_center())
                    .child(
                        // Unified 16px optical icon rail locks all icons, project rings & #hash onto ONE axis
                        view()
                            .w(px(16.0))
                            .h(px(16.0))
                            .flex_shrink_0()
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                icon,
                                14.5,
                                if active { P::accent() } else { P::ink3() },
                            )),
                    )
                    .child(trunc_flex(ui_txt(
                        label,
                        T::SUBHEAD,
                        if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if active { P::ink() } else { P::ink2() },
                    ))),
            );
            if count > 0 {
                if amber_badge {
                    // Tier 1 count: actionable attention pill ONLY for Triage & Guest 403
                    r = r.child(
                        view()
                            .flex_shrink_0()
                            .min_w(px(20.0))
                            .h(px(18.0))
                            .px(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::amber_soft())
                            .items_center()
                            .justify_center()
                            .child(
                                text(count.to_string())
                                    .font_family(F::MONO)
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(P::amber_text()),
                            ),
                    );
                } else {
                    // Tier 2 count: quiet borderless tabular mono text — zero gray pill noise
                    r = r.child(
                        text(count.to_string())
                            .font_family(F::MONO)
                            .text_size(px(11.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if active { P::ink3() } else { P::ink4() })
                            .flex_shrink_0(),
                    );
                }
            }
            r
        };

        let cat_hdr_h = if touch { 34.0 } else { 26.0 };
        let section_hdr = |id: &str,
                           label: String,
                           collapsed: bool,
                           sig: Signal<bool>,
                           trailing: Option<View>| {
            let chev_ic = if collapsed {
                I::ChevronRight
            } else {
                I::ChevronDown
            };
            let tog = ui_pressable(id, move || sig.update(|v| *v = !*v))
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .px(px(2.0))
                .py(px(2.0))
                .rounded(px(R::XS))
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .child(
                    view()
                        .flex_shrink_0()
                        .opacity(if collapsed { 1.0_f32 } else { 0.55_f32 })
                        .child(tide_icon(chev_ic, 13.0, P::ink3())),
                )
                .child(trunc_flex(ui_eyebrow(label, P::ink3())));
            let mut row = ui_row(4.0)
                .w_full()
                .h(px(cat_hdr_h))
                .px(px(6.0))
                .mt(px(12.0))
                .rounded(px(6.0))
                .bg(P::transparent())
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_between()
                .child(tog);
            if let Some(tr_el) = trailing {
                row = row.child(tr_el);
            }
            row
        };

        if !is_guest {
            // Group 1: Personal Focus (top-level zero-chrome access, Linear Inbox / My Issues style)
            col = col
                .child(nav_row(
                    "issues-nav-triage",
                    I::Inbox,
                    store.tr("issuesTriage"),
                    triage_n,
                    true,
                    IssuesNavSection::Triage,
                ))
                .child(nav_row(
                    "issues-nav-mine",
                    I::User,
                    store.tr("issuesMyIssues"),
                    mine_n,
                    false,
                    IssuesNavSection::MyIssues,
                ));

            // Group 2: Workspace Views (collapsible)
            col = col.child(section_hdr(
                "issues-sb-sec-workspace",
                store.tr("issuesSidebarGroupWorkspace"),
                ws_collapsed,
                st.sb_workspace_collapsed,
                None,
            ));
            if !ws_collapsed {
                col = col
                    .child(nav_row(
                        "issues-nav-all",
                        I::ListChecks,
                        store.tr("issuesAllIssues"),
                        all_n,
                        false,
                        IssuesNavSection::AllIssues,
                    ))
                    .child(nav_row(
                        "issues-nav-cycle",
                        I::RefreshCw,
                        store.tr("issuesActiveCycle"),
                        cycle_n,
                        false,
                        IssuesNavSection::ActiveCycle,
                    ))
                    .child(nav_row(
                        "issues-nav-projects",
                        I::Layers,
                        store.tr("issuesProjects"),
                        proj_n,
                        false,
                        IssuesNavSection::Projects,
                    ));
            }
        }

        // Group 3: Projects (collapsible, active-first sorted, 16px micro progress ring, hover edit)
        if !is_guest {
            let sorted_projs = st.projects.with(|ps| sorted_sidebar_projects(ps));
            let total_projs = sorted_projs.len();
            let add_btn = ui_icon_btn(
                "issues-sb-new-project-btn",
                I::Plus,
                if touch { 16.0 } else { 14.0 },
                if touch { 34.0 } else { 22.0 },
                R::FULL,
                P::ink3(),
                false,
                move || {
                    st.prepare_create_project_draft();
                    st.modal.set(IssuesModal::CreateProject);
                },
            )
            .tooltip(oarchat_tooltip(move || store.tr("issuesNewProject")));

            col = col.child(section_hdr(
                "issues-sb-sec-projects",
                store.tr("issuesSidebarGroupProjects"),
                proj_collapsed,
                st.sb_projects_collapsed,
                Some(add_btn),
            ));

            if !proj_collapsed {
                let shown_limit = 6usize;
                for proj in sorted_projs.into_iter().take(shown_limit) {
                    let pid = proj.id;
                    let active = cur == IssuesNavSection::Project(pid);
                    let cnt_str = if proj.issue_count > 0 {
                        format!("{}/{}", proj.done_count, proj.issue_count)
                    } else {
                        "0".to_string()
                    };
                    let proj_for_edit = proj.clone();
                    let hovered = signal(false);

                    let open_proj = move || {
                        batch(|| {
                            if st.active_nav.get_untracked() != IssuesNavSection::Project(pid) {
                                st.checked_ids.set(std::collections::HashSet::new());
                            }
                            st.active_nav.set(IssuesNavSection::Project(pid));
                            st.popover.set(IssuesPopover::None);
                            if store.apps_sidebar_uses_drawer_untracked()
                                || store.pad_sidebar_drawer_open.get_untracked()
                            {
                                store.close_pad_sidebar_drawer();
                            }
                        });
                    };

                    let count_layer = view()
                        .h_full()
                        .pr(px(2.0))
                        .flex_row()
                        .items_center()
                        .justify_end()
                        .cursor_pointer()
                        .window_drag(false)
                        .opacity(move || {
                            if !touch && hovered.get() {
                                0.0_f32
                            } else {
                                1.0_f32
                            }
                        })
                        .pointer_events(move || {
                            if !touch && hovered.get() {
                                PointerEvents::None
                            } else {
                                PointerEvents::Auto
                            }
                        })
                        .on_press(move |_: &()| open_proj())
                        .child(
                            text(cnt_str.clone())
                                .font_family(F::MONO)
                                .text_size(px(11.0))
                                .font_weight(if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if active { P::ink3() } else { P::ink4() }),
                        );

                    let mut right_slot = view()
                        .test_id(&format!("issues-sb-proj-right-{pid}"))
                        .relative()
                        .flex_shrink_0()
                        .min_w(px(28.0))
                        .h(px(24.0))
                        .items_center()
                        .justify_end()
                        .child(count_layer);

                    if !touch {
                        let p_ed = proj_for_edit.clone();
                        let edit_btn = view()
                            .test_id(&format!("issues-sb-proj-edit-{pid}"))
                            .role(AccessibilityRole::Button)
                            .cursor_pointer()
                            .window_drag(false)
                            .absolute()
                            .right_0()
                            .top_0()
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(R::XS))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .hover(|s| s.bg(P::accent_soft()).border_color(P::accent_border()))
                            .active(|s| s.opacity(0.84))
                            .opacity(move || if hovered.get() { 1.0_f32 } else { 0.0_f32 })
                            .pointer_events(move || {
                                if hovered.get() {
                                    PointerEvents::Auto
                                } else {
                                    PointerEvents::None
                                }
                            })
                            .items_center()
                            .justify_center()
                            .label(SharedString::from(store.tr("issuesProjectEditTitle")))
                            .on_press(move |_: &()| {
                                sb_hover_gate.leave_item(pid, hovered);
                                st.prepare_edit_project_draft(&p_ed);
                                st.modal.set(IssuesModal::EditProject { project_id: pid });
                            })
                            .child(tide_icon(I::Edit, 12.0, P::ink2()));
                        right_slot = right_slot.child(edit_btn);
                    }

                    // Non-button outer wrapper avoids nested AccessibilityRole::Button with hover edit icon.
                    // Statically mounted count + edit layers toggled via opacity/pointer_events avoid
                    // GTK4 dynamic widget mount/unmount flicker and shadow texture cache glitches.
                    let mut proj_row = view()
                        .test_id(&format!("issues-sb-proj-row-{pid}"))
                        .w_full()
                        .h(px(row_h))
                        .rounded(px(R::SM))
                        .bg(move || {
                            if active {
                                P::active_pill()
                            } else if !touch && hovered.get() {
                                row_hover_wash()
                            } else {
                                P::transparent()
                            }
                        })
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0));
                    proj_row = if active {
                        proj_row
                            .pl(px(9.0))
                            .pr(px(7.0))
                            .border_1()
                            .border_color(P::line())
                    } else {
                        proj_row.pl(px(10.0)).pr(px(8.0))
                    };
                    if !touch {
                        proj_row = proj_row
                            .on_mouse_enter(move |_: &MouseEvent| {
                                sb_hover_gate.enter_item(pid, hovered);
                            })
                            .on_mouse_leave(move |_: &MouseEvent| {
                                sb_hover_gate.leave_item(pid, hovered);
                            });
                    }
                    col = col.child(
                        proj_row
                            .child(
                                flex_min0(
                                    ui_pressable(&format!("issues-sb-proj-{pid}"), open_proj)
                                        .h_full()
                                        .flex_row()
                                        .items_center()
                                        .gap(px(8.0)),
                                )
                                .child(project_micro_ring(&proj))
                                .child(
                                    trunc_flex(ui_txt(
                                        proj.name.clone(),
                                        T::SUBHEAD,
                                        if active {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        if active { P::ink() } else { P::ink2() },
                                    ))
                                    .test_id(&format!("issues-sb-proj-label-{pid}")),
                                ),
                            )
                            .child(right_slot),
                    );
                }
                if total_projs > shown_limit {
                    let total_s = total_projs.to_string();
                    col = col.child(
                        ui_pressable("issues-sb-view-all-projects", move || {
                            st.active_nav.set(IssuesNavSection::Projects);
                        })
                        .w_full()
                        .h(px(28.0))
                        .px(px(9.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            view()
                                .w(px(16.0))
                                .h(px(16.0))
                                .flex_shrink_0()
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::ChevronRight, 11.5, P::ink3())),
                        )
                        .child(ui_txt(
                            store.tr_args("issuesSidebarViewAllProjects", &[("count", &total_s)]),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                    );
                }
            }
        }

        // Group 4: Linked Channels (collapsible)
        let channels: Vec<(Uuid, String)> = store.channels.with(|chs| {
            chs.iter()
                .filter(|c| !c.is_direct())
                .map(|c| (c.id, c.name.clone()))
                .take(8)
                .collect()
        });
        if !channels.is_empty() {
            col = col.child(section_hdr(
                "issues-sb-sec-channels",
                store.tr("issuesLinkedChannels"),
                ch_collapsed,
                st.sb_channels_collapsed,
                None,
            ));
            if !ch_collapsed {
                for (cid, cname) in channels {
                    let cnt = ch_counts.get(&cid).copied().unwrap_or(0);
                    col = col.child(nav_row(
                        &format!("issues-nav-ch-{cid}"),
                        I::Hash,
                        cname,
                        cnt,
                        false,
                        IssuesNavSection::Channel(cid),
                    ));
                }
            }
        }
        col
    });

    let footer = ui_col(4.0)
        .flex_shrink_0()
        .w_full()
        .pt(px(8.0))
        .px(px(if docked_on_canvas { 6.0 } else { 12.0 }))
        .pb(px(if docked_on_canvas { 0.0 } else { 8.0 }))
        .border_t_1()
        .border_color(P::line())
        .child(dynamic(move || {
            if store.is_workspace_guest() {
                return view();
            }
            let lbl_cnt = st.workspace_labels.with(Vec::len);
            ui_pressable("issues-labels-manager-btn", move || {
                batch(|| {
                    st.dismiss_popovers();
                    st.label_mgr_search.set(String::new());
                    st.label_mgr_edit_id.set(None);
                    st.modal.set(IssuesModal::ManageLabels);
                });
            })
            .w_full()
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .overflow_hidden()
            .bg(P::transparent())
            .hover(|s| s.bg(row_hover_wash()))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                flex_min0(ui_row(6.0).items_center())
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::Bookmark, 13.5, P::ink3())),
                    )
                    .child(trunc_flex(ui_txt(
                        store.tr("issuesLabelManageEntry"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ))),
            )
            .child(
                ui_row(4.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(
                        text(lbl_cnt.to_string())
                            .font_family(F::MONO)
                            .text_size(px(10.5))
                            .text_color(P::ink4()),
                    )
                    .child(tide_icon(I::ChevronRight, 12.0, P::ink4())),
            )
        }))
        .child(dynamic(move || {
            if !store.is_workspace_admin_or_owner() {
                return view();
            }
            ui_pressable("issues-git-webhooks-btn", move || {
                issues_api::open_git_integration_modal(store, IssuesGitConfigTab::BranchRules);
            })
            .w_full()
            .h(px(30.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .overflow_hidden()
            .bg(P::transparent())
            .hover(|s| s.bg(row_hover_wash()))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(6.0))
            .child(
                flex_min0(ui_row(6.0).items_center())
                    .child(
                        view()
                            .flex_shrink_0()
                            .child(tide_icon(I::BrandGithub, 13.5, P::ink3())),
                    )
                    .child(trunc_flex(ui_txt(
                        store.tr("issuesGitIntegrationEntry"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ))),
            )
            .child(view().flex_shrink_0().child(tide_icon(
                I::ChevronRight,
                12.0,
                P::ink4(),
            )))
        }))
        .child(
            ui_row(6.0)
                .w_full()
                .px(px(4.0))
                .items_center()
                .justify_between()
                .child(
                    ui_row(5.0)
                        .items_center()
                        .child(
                            view()
                                .w(px(6.0))
                                .h(px(6.0))
                                .rounded(px(R::FULL))
                                .bg(P::green_dot()),
                        )
                        .child(ui_txt(
                            store.tr("issuesOfflineReady"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                )
                .child(ui_icon_btn(
                    "issues-shortcuts-btn",
                    I::Keyboard,
                    13.0,
                    26.0,
                    R::SM,
                    P::ink3(),
                    false,
                    move || st.modal.set(IssuesModal::Shortcuts),
                )),
        );

    let base = ui_col(0.0)
        .test_id("apps-desktop-sidebar")
        .relative()
        .flex_shrink_0()
        .h_full()
        .gap(px(6.0));
    let styled = match mount {
        IssuesSidebarMount::DockedCanvas(_) => base
            .w(sidebar_w)
            .bg(P::canvas())
            .pt(px(top_inset))
            .pl(px(4.0))
            .pr(px(10.0))
            .pb(px(10.0)),
        IssuesSidebarMount::Drawer => base
            .w_full()
            .bg(P::canvas())
            .pt(px(8.0))
            .px(px(8.0))
            .pb(px(10.0)),
        IssuesSidebarMount::Embedded => base
            .w(sidebar_w)
            .border_r_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .pt(px(4.0)),
    };

    styled
        .child(header)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .on_scroll(move |ev: &ScrollEvent| {
                    sb_hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .child(nav_list),
        )
        .child(footer)
        .child(switcher_menu_host)
}

/// Responsive width of the docked Issues left canvas sidebar (`208pt` on compact desktop, `224pt` on wide desktop).
fn issues_sidebar_width_pt(viewport_width: f32) -> f32 {
    if viewport_width < 1240.0 {
        208.0
    } else {
        224.0
    }
}

/// Responsive width of the Triage queue column inside the ceramic island.
fn triage_queue_width_pt(island_w: f32) -> f32 {
    if island_w >= 1040.0 {
        284.0
    } else if island_w >= 900.0 {
        256.0
    } else {
        248.0
    }
}

/// Computes the live usable width of the Issues main ceramic island across Desktop, Pad, and Split View.
fn triage_island_width(store: ClientStore) -> f32 {
    let vp = store.viewport.get();
    let vf = store.viewport_flags_memo.get();
    let rail_w = if vf.is_compact_shell { 0.0 } else { 56.0 };
    let sidebar_visible =
        !store.apps_sidebar_collapsed.get() && !store.issues_triage_sidebar_uses_drawer();
    let sidebar_w = if !sidebar_visible {
        0.0
    } else {
        issues_sidebar_width_pt(vp.width)
    };
    (vp.width - rail_w - sidebar_w - 8.0).max(320.0)
}

fn render_main_island(store: ClientStore) -> View {
    let st = store.issues;
    let vp_now = store.viewport.get_untracked();
    let display_ref = element_ref();
    let cycle_switcher_ref = element_ref();
    let label_filter_ref = element_ref();
    let inline_switcher_ref = element_ref();

    let is_triage_active = computed(move || {
        st.active_nav.get() == IssuesNavSection::Triage && !store.is_workspace_guest()
    });
    let sidebar_hidden = computed(move || {
        store.apps_sidebar_collapsed.get() || store.viewport_flags_memo.get().sidebar_as_drawer
    });

    let display_menu_ref = display_ref;
    let display_menu_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || !is_triage_active.get() && st.popover.get() == IssuesPopover::Display,
            move || {
                render_anchored_issues_menu(
                    store,
                    &display_menu_ref,
                    Placement::Bottom,
                    Align::End,
                    IssuesPopover::Display,
                    false,
                )
            },
        ));

    let cycle_sw_menu_ref = cycle_switcher_ref;
    let cycle_switcher_menu_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || !is_triage_active.get() && st.popover.get() == IssuesPopover::CycleSwitcher,
            move || {
                render_anchored_issues_menu(
                    store,
                    &cycle_sw_menu_ref,
                    Placement::Bottom,
                    Align::Start,
                    IssuesPopover::CycleSwitcher,
                    false,
                )
            },
        ));

    let label_flt_menu_ref = label_filter_ref;
    let label_filter_menu_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || !is_triage_active.get() && st.popover.get() == IssuesPopover::LabelFilter,
            move || {
                render_anchored_issues_menu(
                    store,
                    &label_flt_menu_ref,
                    Placement::Bottom,
                    Align::End,
                    IssuesPopover::LabelFilter,
                    false,
                )
            },
        ));

    let inline_switcher_btn_ref = inline_switcher_ref;
    let inline_switcher_menu_host = apps_switcher_menu_host_with_ref(
        store,
        WorkspaceAppId::Issues,
        inline_switcher_ref,
        move || {
            !store.is_workspace_guest()
                && !is_triage_active.get()
                && sidebar_hidden.get()
                && !store.pad_sidebar_drawer_open.get()
        },
    );

    // Outer 48pt header is hidden in active Triage so Triage owns the full top-to-bottom island
    // with a single pixel-aligned 48pt hairline across Left Queue & Right Decision Bar (Quiet Precision v2).
    let header_display_ref = display_ref;
    let header_cycle_sw_ref = cycle_switcher_ref;
    let header_switcher_ref = inline_switcher_btn_ref;
    let header = when(
        move || !is_triage_active.get(),
        move || {
            let sw_ref = header_switcher_ref;
            let disp_ref = header_display_ref;
            let cyc_sw_ref = header_cycle_sw_ref;
            let collapsed_chrome_slot = when(
                move || sidebar_hidden.get(),
                move || {
                    let vp = store.viewport.get_untracked();
                    let sw_inner = sw_ref;
                    let reopen_btn = ui_icon_btn(
                        "apps-reopen-sidebar-btn",
                        I::PanelLeft,
                        14.5,
                        vp.control_height(),
                        R::SM,
                        P::ink2(),
                        true,
                        move || {
                            store.apps_switcher_menu_open.set(false);
                            if store.viewport_flags_memo.get_untracked().sidebar_as_drawer {
                                store.pad_sidebar_drawer_open.set(true);
                            } else {
                                store.apps_sidebar_collapsed.set(false);
                            }
                        },
                    )
                    .tooltip(oarchat_tooltip(move || store.tr("appsExpandSidebar")));
                    let extra_breadcrumb = when(
                        move || !store.is_workspace_guest() && triage_island_width(store) >= 680.0,
                        move || {
                            let switcher_btn = apps_switcher_trigger_with_ref(
                                store,
                                WorkspaceAppId::Issues,
                                false,
                                vp,
                                &sw_inner,
                            );
                            let pin_btn =
                                apps_header_pin_button(store, WorkspaceAppId::Issues, false, vp);
                            ui_row(6.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(switcher_btn)
                                .child(pin_btn)
                                .child(ui_txt("/", T::SUBHEAD, FontWeight::NORMAL, P::ink4()))
                        },
                    );
                    ui_row(6.0)
                        .flex_shrink_0()
                        .mr(px(8.0))
                        .items_center()
                        .child(reopen_btn)
                        .child(extra_breadcrumb)
                },
            );

            // Keep header chrome stably mounted so typing in Search or editing issues never remounts
            // the Display button or inline App Switcher (preserving anchored overlays) or flashes CTA.
            let header_title_count = dynamic(move || {
                let nav = st.active_nav.get();
                let is_projects = nav == IssuesNavSection::Projects;
                let island_w = triage_island_width(store);

                if nav == IssuesNavSection::ActiveCycle {
                    let cyc_meta = resolved_active_cycle(store);
                    let cyc_title = cyc_meta
                        .as_ref()
                        .map(|c| c.name.clone())
                        .unwrap_or_else(|| store.tr("issuesActiveCycle"));
                    let dot_col = match cyc_meta.as_ref().map(|c| c.status.as_str()) {
                        Some("active") => P::green_dot(),
                        Some("upcoming") => P::amber(),
                        _ => P::ink4(),
                    };
                    let cyc_open =
                        computed(move || st.popover.get() == IssuesPopover::CycleSwitcher);
                    let switcher_btn = ui_pressable("issues-cycle-switcher-btn", move || {
                        let next = if st.popover.get_untracked() == IssuesPopover::CycleSwitcher {
                            IssuesPopover::None
                        } else {
                            IssuesPopover::CycleSwitcher
                        };
                        st.popover.set(next);
                    })
                    .element_ref(&cyc_sw_ref)
                    .h(px(30.0))
                    .px(px(8.0))
                    .rounded(px(R::SM))
                    .bg(move || {
                        if cyc_open.get() {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        }
                    })
                    .hover(move |s| {
                        if cyc_open.get_untracked() {
                            s.bg(P::accent_soft())
                        } else {
                            s.bg(row_hover_wash())
                        }
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(7.0))
                            .h(px(7.0))
                            .rounded(px(R::FULL))
                            .bg(dot_col),
                    )
                    .child(trunc_shrink(
                        ui_heading(cyc_title, T::SUBHEAD, P::ink()).test_id("issues-header-title"),
                    ))
                    .child(tide_icon(I::ChevronDown, 13.0, P::ink3()));

                    let mut row = flex_min0(ui_row(8.0).items_center()).child(switcher_btn);
                    if let Some(ref cyc) = cyc_meta
                        && island_w >= 640.0
                    {
                        let date_str = format!(
                            "{} — {}",
                            cyc.starts_at.format("%m/%d"),
                            cyc.ends_at.format("%m/%d")
                        );
                        let countdown = cycle_countdown_label(store, cyc);
                        row = row.child(
                            ui_row(6.0)
                                .test_id("issues-cycle-date-pill")
                                .flex_shrink_0()
                                .h(px(24.0))
                                .px(px(8.5))
                                .rounded(px(R::FULL))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .items_center()
                                .child(tide_icon(I::Calendar, 11.5, P::ink3()))
                                .child(
                                    text(date_str)
                                        .font_family(F::MONO)
                                        .text_size(px(T::MICRO))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(P::ink2()),
                                )
                                .child(ui_txt("·", T::MICRO, FontWeight::NORMAL, P::ink4()))
                                .child(ui_txt(
                                    countdown,
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                        );
                    }
                    return row;
                }

                let filtered_count = if is_projects {
                    st.projects.with(Vec::len)
                } else {
                    filter_issues_for_desktop(store).len()
                };
                let title = match nav {
                    IssuesNavSection::Triage => store.tr("issuesTriage"),
                    IssuesNavSection::MyIssues => store.tr("issuesMyIssues"),
                    IssuesNavSection::AllIssues => store.tr("issuesAllIssues"),
                    IssuesNavSection::ActiveCycle => store.tr("issuesActiveCycle"),
                    IssuesNavSection::Projects => store.tr("issuesProjects"),
                    IssuesNavSection::Channel(cid) => store
                        .channels
                        .with(|chs| {
                            chs.iter()
                                .find(|c| c.id == cid)
                                .map(|c| format!("#{}", c.name))
                        })
                        .unwrap_or_else(|| store.tr("issuesAllIssues")),
                    IssuesNavSection::Project(pid) => st
                        .projects
                        .with(|ps| ps.iter().find(|p| p.id == pid).map(|p| p.name.clone()))
                        .unwrap_or_else(|| store.tr("issuesProjects")),
                };

                let mut row = flex_min0(ui_row(8.0).items_center());
                if matches!(nav, IssuesNavSection::Project(_)) {
                    row = row.child(
                        ui_icon_btn(
                            "issues-proj-back-btn",
                            I::ArrowLeft,
                            14.0,
                            28.0,
                            R::SM,
                            P::ink2(),
                            true,
                            move || st.active_nav.set(IssuesNavSection::Projects),
                        )
                        .flex_shrink_0(),
                    );
                }
                let heading = trunc_shrink(
                    ui_heading(title, T::SUBHEAD, P::ink()).test_id("issues-header-title"),
                );
                row = row.child(heading).child(
                    view()
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::well())
                        .child(ui_txt(
                            filtered_count.to_string(),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::ink3(),
                        )),
                );

                if let IssuesNavSection::Project(pid) = nav
                    && !store.is_workspace_guest()
                {
                    row = row.child(
                        ui_icon_btn(
                            "issues-proj-header-edit-btn",
                            I::Edit,
                            13.5,
                            28.0,
                            R::SM,
                            P::ink2(),
                            false,
                            move || {
                                if let Some(proj) = st
                                    .projects
                                    .with_untracked(|ps| ps.iter().find(|p| p.id == pid).cloned())
                                {
                                    st.prepare_edit_project_draft(&proj);
                                    st.modal.set(IssuesModal::EditProject { project_id: pid });
                                }
                            },
                        )
                        .tooltip(oarchat_tooltip(move || store.tr("issuesProjectEditTitle"))),
                    );
                }

                if is_projects && !store.is_workspace_guest() {
                    let cur_pm = st.projects_view_mode.get();
                    row = row.child(
                        ui_row(2.0)
                            .test_id("issues-projects-view-toggle")
                            .ml(px(4.0))
                            .p(px(2.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                ui_pressable("issues-proj-mode-timeline", move || {
                                    st.projects_view_mode.set(IssuesProjectsViewMode::Timeline);
                                })
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded(px(R::XS))
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .bg(if cur_pm == IssuesProjectsViewMode::Timeline {
                                    P::surface()
                                } else {
                                    P::transparent()
                                })
                                .child(tide_icon(
                                    I::GanttChart,
                                    12.0,
                                    if cur_pm == IssuesProjectsViewMode::Timeline {
                                        P::ink()
                                    } else {
                                        P::ink3()
                                    },
                                ))
                                .child(ui_txt(
                                    store.tr("issuesProjectsViewRoadmap"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    if cur_pm == IssuesProjectsViewMode::Timeline {
                                        P::ink()
                                    } else {
                                        P::ink3()
                                    },
                                )),
                            )
                            .child(
                                ui_pressable("issues-proj-mode-list", move || {
                                    st.projects_view_mode.set(IssuesProjectsViewMode::List);
                                })
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded(px(R::XS))
                                .flex_row()
                                .items_center()
                                .gap(px(4.0))
                                .bg(if cur_pm == IssuesProjectsViewMode::List {
                                    P::surface()
                                } else {
                                    P::transparent()
                                })
                                .child(tide_icon(
                                    I::ListBulleted,
                                    12.0,
                                    if cur_pm == IssuesProjectsViewMode::List {
                                        P::ink()
                                    } else {
                                        P::ink3()
                                    },
                                ))
                                .child(ui_txt(
                                    store.tr("issuesProjectsViewList"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    if cur_pm == IssuesProjectsViewMode::List {
                                        P::ink()
                                    } else {
                                        P::ink3()
                                    },
                                )),
                            ),
                    );
                }
                row
            });

            let header_left = flex_min0(ui_row(0.0).items_center())
                .child(collapsed_chrome_slot)
                .child(flex_min0(view()).child(header_title_count));

            let display_btn_slot = when(
                move || {
                    !matches!(
                        st.active_nav.get(),
                        IssuesNavSection::Triage | IssuesNavSection::Projects
                    )
                },
                move || {
                    ui_row(8.0)
                        .items_center()
                        .child(
                            ui_pressable("issues-display-btn", move || {
                                let cur = st.popover.get_untracked();
                                st.popover.set(if cur == IssuesPopover::Display {
                                    IssuesPopover::None
                                } else {
                                    IssuesPopover::Display
                                });
                            })
                            .element_ref(&disp_ref)
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .h(px(30.0))
                            .px(move || {
                                px(if triage_island_width(store) < 580.0 {
                                    8.0
                                } else {
                                    10.0
                                })
                            })
                            .rounded(px(R::SM))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .hover(|s| s.bg(P::subtle()))
                            .tooltip(oarchat_tooltip(move || store.tr("issuesGroupBy")))
                            .child(tide_icon(I::Sliders, 13.0, P::ink2()))
                            .child(when(
                                move || triage_island_width(store) >= 580.0,
                                move || {
                                    ui_txt(
                                        store.tr("issuesGroupBy"),
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink2(),
                                    )
                                },
                            )),
                        )
                        .child(
                            ui_row(2.0)
                                .p(px(2.0))
                                .rounded(px(R::SM))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(
                                    ui_pressable("issues-mode-list", move || {
                                        st.view_mode.set(IssuesViewMode::List);
                                    })
                                    .h(px(24.0))
                                    .px(px(9.0))
                                    .rounded(px(R::XS))
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        if st.view_mode.get() == IssuesViewMode::List {
                                            P::surface()
                                        } else {
                                            P::transparent()
                                        }
                                    })
                                    .child(
                                        text(store.tr("issuesViewList"))
                                            .text_size(px(T::MICRO))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || {
                                                if st.view_mode.get() == IssuesViewMode::List {
                                                    P::ink()
                                                } else {
                                                    P::ink3()
                                                }
                                            }),
                                    ),
                                )
                                .child(
                                    ui_pressable("issues-mode-board", move || {
                                        st.view_mode.set(IssuesViewMode::Board);
                                    })
                                    .h(px(24.0))
                                    .px(px(9.0))
                                    .rounded(px(R::XS))
                                    .items_center()
                                    .justify_center()
                                    .bg(move || {
                                        if st.view_mode.get() == IssuesViewMode::Board {
                                            P::surface()
                                        } else {
                                            P::transparent()
                                        }
                                    })
                                    .child(
                                        text(store.tr("issuesViewBoard"))
                                            .text_size(px(T::MICRO))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(move || {
                                                if st.view_mode.get() == IssuesViewMode::Board {
                                                    P::ink()
                                                } else {
                                                    P::ink3()
                                                }
                                            }),
                                    ),
                                ),
                        )
                },
            );

            let new_cta_slot = dynamic(move || {
                let vp = store.viewport.get();
                let is_projects = st.active_nav.get() == IssuesNavSection::Projects;
                if is_projects && !store.is_workspace_guest() {
                    return oarchat_action_button(
                        "issues-new-project-btn",
                        Some(I::Plus),
                        store.tr("issuesNewProject"),
                        V::Primary,
                        vp,
                        true,
                        false,
                        false,
                        move || {
                            st.prepare_create_project_draft();
                            st.modal.set(IssuesModal::CreateProject);
                        },
                    );
                }
                oarchat_action_button(
                    "issues-new-btn",
                    Some(I::Plus),
                    store.tr("issuesNewBtn"),
                    V::Primary,
                    vp,
                    true,
                    false,
                    false,
                    move || {
                        let default_ch = default_create_channel(store);
                        st.prepare_create_draft(
                            String::new(),
                            String::new(),
                            ISSUE_STATUS_TODO,
                            ISSUE_PRIORITY_HIGH,
                            default_ch,
                            None,
                            None,
                            None,
                            None,
                            false,
                        );
                        st.modal.set(IssuesModal::CreateIssue);
                    },
                )
            });

            ui_row(12.0)
                .flex_shrink_0()
                .w_full()
                .h(px(48.0))
                .px(px(18.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(P::line())
                .child(header_left)
                .child(
                    ui_row(8.0)
                        .flex_shrink_0()
                        .items_center()
                        .child(display_btn_slot)
                        .child(new_cta_slot),
                )
        },
    );

    let show_search_bar = computed(move || {
        !is_triage_active.get() && st.active_nav.get() != IssuesNavSection::Projects
    });

    // Stably mounted search input + single-row filter chips (+ inline Cycle Telemetry on ActiveCycle!)
    let search_bar = when(
        move || show_search_bar.get(),
        move || {
            let cycle_telemetry_slot = when(
                move || st.active_nav.get() == IssuesNavSection::ActiveCycle,
                move || {
                    dynamic(move || {
                        let items = filter_issues_for_desktop(store);
                        let total = items.len();
                        let done = items
                            .iter()
                            .filter(|i| i.status == ISSUE_STATUS_DONE)
                            .count();
                        let active = items
                            .iter()
                            .filter(|i| {
                                matches!(
                                    i.status.as_str(),
                                    ISSUE_STATUS_IN_PROGRESS | ISSUE_STATUS_IN_REVIEW
                                )
                            })
                            .count();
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
                        let collapsed = st.cycle_summary_collapsed.get();
                        let island_w = triage_island_width(store);

                        let mut bar = ui_row(10.0)
                            .test_id("issues-cycle-telemetry-ribbon")
                            .flex_shrink_0()
                            .items_center();

                        if island_w >= 760.0 {
                            bar = bar.child(
                                view()
                                    .flex_shrink_0()
                                    .w(px(96.0))
                                    .h(px(6.0))
                                    .rounded(px(R::FULL))
                                    .bg(P::well())
                                    .overflow_hidden()
                                    .flex_row()
                                    .child(view().h_full().w(relative(done_frac)).bg(P::green()))
                                    .child(
                                        view().h_full().w(relative(active_frac)).bg(P::accent()),
                                    ),
                            );
                        }
                        if island_w >= 960.0 {
                            bar = bar
                                .child(
                                    ui_row(4.0)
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
                                    ui_row(4.0)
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
                                    ui_row(4.0)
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
                                );
                        } else {
                            bar = bar.child(
                                text(format!("{done}/{total} · {pct}%"))
                                    .font_family(F::MONO)
                                    .text_size(px(T::MICRO))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(P::ink2()),
                            );
                        }

                        bar.child(
                            ui_pressable("issues-cycle-summary-toggle", move || {
                                st.cycle_summary_collapsed
                                    .set(!st.cycle_summary_collapsed.get_untracked());
                            })
                            .flex_shrink_0()
                            .h(px(26.0))
                            .px(px(8.5))
                            .rounded(px(R::SM))
                            .border_1()
                            .bg(if collapsed {
                                P::surface()
                            } else {
                                P::accent_soft()
                            })
                            .border_color(if collapsed {
                                P::line()
                            } else {
                                P::accent_border()
                            })
                            .hover(move |s| {
                                if collapsed {
                                    s.bg(P::subtle()).border_color(P::line_strong())
                                } else {
                                    s.bg(P::accent_soft()).border_color(P::accent_border())
                                }
                            })
                            .flex_row()
                            .items_center()
                            .gap(px(4.5))
                            .child(tide_icon(
                                I::TrendingUp,
                                12.0,
                                if collapsed { P::ink2() } else { P::accent() },
                            ))
                            .child(ui_txt(
                                store.tr(if collapsed {
                                    "issuesCycleBurnupBtn"
                                } else {
                                    "issuesCycleBurnupHideBtn"
                                }),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                if collapsed { P::ink2() } else { P::accent() },
                            ))
                            .child(tide_icon(
                                if collapsed {
                                    I::ChevronDown
                                } else {
                                    I::ChevronUp
                                },
                                11.5,
                                if collapsed { P::ink3() } else { P::accent() },
                            )),
                        )
                    })
                },
            );

            ui_row(8.0)
                .test_id("issues-filter-toolbar")
                .flex_shrink_0()
                .w_full()
                .px(px(16.0))
                .py(px(7.0))
                .items_center()
                .justify_between()
                .border_b_1()
                .border_color(P::line())
                .bg(P::sheet_bg())
                .child(
                    view()
                        .flex_shrink_0()
                        .w(move || {
                            let w = triage_island_width(store);
                            if w < 640.0 {
                                px(152.0)
                            } else if st.active_nav.get() == IssuesNavSection::ActiveCycle {
                                px(196.0)
                            } else {
                                px(220.0)
                            }
                        })
                        .child(oarchat_search_input(
                            "issues-search-input",
                            Some("issues-search-clear"),
                            st.search_query,
                            &store.tr("issuesSearchPlaceholder"),
                            vp_now,
                        )),
                )
                .child(
                    scroll()
                        .test_id("issues-filter-chips-scroll")
                        .flex_1()
                        .min_w(px(0.0))
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .scrollbar(nsh_core::ScrollbarSetting::Hidden)
                        .fading_edge_length(|| nsh_core::FadingEdge::both(px(10.0)))
                        .child(dynamic(move || {
                            let vp = store.viewport.get();
                            let fp = st.filter_priority.get();
                            let fm = st.filter_mine_only.get();
                            let fl = st.filter_label.get();
                            let has_filters = fp.is_some()
                                || fm
                                || fl.is_some()
                                || !st.search_query.get().trim().is_empty();
                            let is_cycle = st.active_nav.get() == IssuesNavSection::ActiveCycle;
                            let mut chips = ui_row(6.0).items_center();
                            if !is_cycle {
                                chips = chips.justify_end();
                            }
                            let label_chip_active =
                                fl.is_some() || st.popover.get() == IssuesPopover::LabelFilter;
                            let label_chip_txt = match fl.as_deref() {
                                Some(name) => {
                                    store.tr_args("issuesLabelFilterActive", &[("name", name)])
                                }
                                None => store.tr("issuesLabelFilterAll"),
                            };
                            let mut label_filter_btn =
                                ui_pressable("issues-filter-label", move || {
                                    if st.popover.get_untracked() == IssuesPopover::LabelFilter {
                                        st.dismiss_popovers();
                                    } else {
                                        st.label_picker_query.set(String::new());
                                        st.popover.set(IssuesPopover::LabelFilter);
                                    }
                                })
                                .element_ref(&label_filter_ref)
                                .flex_shrink_0()
                                .h(px(if vp.is_touch { 32.0 } else { 26.0 }))
                                .px(px(9.5))
                                .rounded(px(R::FULL))
                                .border_1()
                                .bg(if label_chip_active {
                                    P::accent_soft()
                                } else {
                                    P::surface()
                                })
                                .border_color(if label_chip_active {
                                    P::accent_border()
                                } else {
                                    P::line_strong()
                                })
                                .hover(move |s| {
                                    if label_chip_active {
                                        s.bg(P::accent_soft()).border_color(P::accent_border())
                                    } else {
                                        s.bg(P::subtle()).border_color(P::line_strong())
                                    }
                                })
                                .flex_row()
                                .items_center()
                                .gap(px(5.0));
                            if let Some(ref active_name) = fl {
                                let dot_col =
                                    label_tone_color(&resolved_label_tone(store, active_name));
                                label_filter_btn = label_filter_btn.child(
                                    view()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(R::FULL))
                                        .bg(dot_col),
                                );
                            } else {
                                label_filter_btn = label_filter_btn.child(tide_icon(
                                    I::Bookmark,
                                    11.5,
                                    if label_chip_active {
                                        P::accent()
                                    } else {
                                        P::ink3()
                                    },
                                ));
                            }
                            label_filter_btn = label_filter_btn
                                .child(ui_txt(
                                    label_chip_txt,
                                    T::MICRO,
                                    if label_chip_active {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    if label_chip_active {
                                        P::accent()
                                    } else {
                                        P::ink2()
                                    },
                                ))
                                .child(tide_icon(
                                    I::ChevronDown,
                                    11.0,
                                    if label_chip_active {
                                        P::accent()
                                    } else {
                                        P::ink3()
                                    },
                                ));

                            chips = chips
                                .child(oarchat_filter_chip(
                                    "issues-filter-urgent",
                                    store.tr("issuesFilterUrgent"),
                                    signal(fp.as_deref() == Some(ISSUE_PRIORITY_URGENT)),
                                    vp,
                                    move || {
                                        if st.filter_priority.get_untracked().as_deref()
                                            == Some(ISSUE_PRIORITY_URGENT)
                                        {
                                            st.filter_priority.set(None);
                                        } else {
                                            st.filter_priority
                                                .set(Some(ISSUE_PRIORITY_URGENT.into()));
                                        }
                                    },
                                ))
                                .child(oarchat_filter_chip(
                                    "issues-filter-high",
                                    store.tr("issuesFilterHigh"),
                                    signal(fp.as_deref() == Some(ISSUE_PRIORITY_HIGH)),
                                    vp,
                                    move || {
                                        if st.filter_priority.get_untracked().as_deref()
                                            == Some(ISSUE_PRIORITY_HIGH)
                                        {
                                            st.filter_priority.set(None);
                                        } else {
                                            st.filter_priority
                                                .set(Some(ISSUE_PRIORITY_HIGH.into()));
                                        }
                                    },
                                ))
                                .child(oarchat_filter_chip(
                                    "issues-filter-mine",
                                    store.tr("issuesFilterMine"),
                                    signal(fm),
                                    vp,
                                    move || st.filter_mine_only.update(|v| *v = !*v),
                                ))
                                .child(label_filter_btn);
                            if has_filters {
                                chips = chips.child(oarchat_button(
                                    "issues-filter-reset",
                                    store.tr("issuesResetFilters"),
                                    V::Ghost,
                                    vp,
                                    move || {
                                        batch(|| {
                                            st.search_query.set(String::new());
                                            st.filter_priority.set(None);
                                            st.filter_mine_only.set(false);
                                            st.filter_label.set(None);
                                        });
                                    },
                                ));
                            }
                            chips
                        })),
                )
                .child(cycle_telemetry_slot)
        },
    );

    let body = dynamic(move || {
        let nav = st.active_nav.get();
        if store.is_workspace_guest() && !matches!(nav, IssuesNavSection::Channel(_)) {
            return render_guest_rbac_gate(store);
        }
        match nav {
            IssuesNavSection::Triage => render_triage_split(store),
            IssuesNavSection::Projects => render_projects_view(store),
            IssuesNavSection::ActiveCycle => render_active_cycle_view(store),
            _ => {
                if st.view_mode.get() == IssuesViewMode::Board {
                    render_kanban_board(store)
                } else {
                    render_grouped_list(store)
                }
            }
        }
    });

    // Mount floating batch bar once per non-empty selection so toggling additional checkboxes
    // updates only the selected count and NEVER replays `enter_floating_pill` or tears down menus.
    let has_checked = computed(move || {
        !store.is_workspace_guest() && !st.checked_ids.with(std::collections::HashSet::is_empty)
    });
    let batch_bar = when(
        move || has_checked.get(),
        move || {
            let vp = store.viewport.get_untracked();
            let st_ref = element_ref();
            let pr_ref = element_ref();
            let as_ref = element_ref();
            let cy_ref = element_ref();
            let lb_ref = element_ref();

            let checked_vec = move || {
                st.checked_ids
                    .with_untracked(|s| s.iter().copied().collect::<Vec<_>>())
            };

            let batch_menus_host = view()
                .absolute()
                .inset_0()
                .pointer_events(PointerEvents::BoxNone)
                .child(when(
                    move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Status {
                                anchor: IssuesPopoverAnchor::BatchBar,
                                ..
                            } | IssuesPopover::Priority {
                                anchor: IssuesPopoverAnchor::BatchBar,
                                ..
                            } | IssuesPopover::Assignee {
                                anchor: IssuesPopoverAnchor::BatchBar,
                                ..
                            } | IssuesPopover::Cycle {
                                anchor: IssuesPopoverAnchor::BatchBar,
                                ..
                            } | IssuesPopover::Labels {
                                anchor: IssuesPopoverAnchor::BatchBar,
                                ..
                            }
                        )
                    },
                    move || {
                        dynamic(move || {
                            let pop = st.popover.get();
                            let anchor = match &pop {
                                IssuesPopover::Status {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                } => &st_ref,
                                IssuesPopover::Priority {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                } => &pr_ref,
                                IssuesPopover::Assignee {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                } => &as_ref,
                                IssuesPopover::Cycle {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                } => &cy_ref,
                                IssuesPopover::Labels {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                } => &lb_ref,
                                _ => return view().into_element(),
                            };
                            render_anchored_issues_menu(
                                store,
                                anchor,
                                Placement::Top,
                                Align::Center,
                                pop,
                                false,
                            )
                            .into_element()
                        })
                    },
                ));

            let pill = ui_row(8.0)
                .test_id("issues-batch-bar")
                .max_w(relative(0.94))
                .flex_wrap()
                .justify_center()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .items_center()
                .child(
                    view()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .child(dynamic(move || {
                            let n = st.checked_ids.with(std::collections::HashSet::len);
                            ui_txt(
                                store.tr_args("issuesBatchSelected", &[("n", &n.to_string())]),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )
                        })),
                )
                .child(
                    oarchat_button(
                        "issues-batch-status",
                        store.tr("issuesBatchStatus"),
                        V::Secondary,
                        vp,
                        move || {
                            st.popover.set(IssuesPopover::Status {
                                target_ids: checked_vec(),
                                for_create: false,
                                anchor: IssuesPopoverAnchor::BatchBar,
                            });
                        },
                    )
                    .element_ref(&st_ref),
                )
                .child(
                    oarchat_button(
                        "issues-batch-priority",
                        store.tr("issuesBatchPriority"),
                        V::Secondary,
                        vp,
                        move || {
                            st.popover.set(IssuesPopover::Priority {
                                target_ids: checked_vec(),
                                for_create: false,
                                anchor: IssuesPopoverAnchor::BatchBar,
                            });
                        },
                    )
                    .element_ref(&pr_ref),
                )
                .child(
                    oarchat_button(
                        "issues-batch-assign",
                        store.tr("issuesBatchAssign"),
                        V::Secondary,
                        vp,
                        move || {
                            st.popover.set(IssuesPopover::Assignee {
                                target_ids: checked_vec(),
                                for_create: false,
                                anchor: IssuesPopoverAnchor::BatchBar,
                            });
                        },
                    )
                    .element_ref(&as_ref),
                )
                .child(
                    oarchat_button(
                        "issues-batch-cycle",
                        store.tr("issuesBatchCycle"),
                        V::Secondary,
                        vp,
                        move || {
                            st.popover.set(IssuesPopover::Cycle {
                                target_ids: checked_vec(),
                                for_create: false,
                                anchor: IssuesPopoverAnchor::BatchBar,
                            });
                        },
                    )
                    .element_ref(&cy_ref),
                )
                .child(
                    oarchat_button(
                        "issues-batch-labels",
                        store.tr("issuesLabelBatchBtn"),
                        V::Secondary,
                        vp,
                        move || {
                            let is_open = matches!(
                                st.popover.get_untracked(),
                                IssuesPopover::Labels {
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                    ..
                                }
                            );
                            if is_open {
                                st.dismiss_popovers();
                            } else {
                                st.label_picker_query.set(String::new());
                                st.popover.set(IssuesPopover::Labels {
                                    target_ids: checked_vec(),
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::BatchBar,
                                });
                            }
                        },
                    )
                    .element_ref(&lb_ref),
                )
                .child(oarchat_button(
                    "issues-batch-delete",
                    store.tr("issuesBatchDelete"),
                    V::DangerSoft,
                    vp,
                    move || {
                        st.dismiss_popovers();
                        st.modal.set(IssuesModal::ConfirmDelete {
                            issue_ids: checked_vec(),
                            key_hint: String::new(),
                        });
                    },
                ))
                .child(ui_icon_btn(
                    "issues-batch-clear",
                    I::Close,
                    14.0,
                    28.0,
                    R::FULL,
                    P::ink3(),
                    false,
                    move || {
                        batch(|| {
                            st.checked_ids.set(std::collections::HashSet::new());
                            st.dismiss_popovers();
                        });
                    },
                ));

            view()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(16.0))
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::BoxNone)
                .child(enter_floating_pill(pill, vp.reduce_motion))
                .child(batch_menus_host)
        },
    );

    view()
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(P::surface())
        .flex_col()
        .overflow_hidden()
        .child(header)
        .child(search_bar)
        .child(
            view()
                .flex_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .overflow_hidden()
                .child(body),
        )
        .child(batch_bar)
        .child(display_menu_host)
        .child(cycle_switcher_menu_host)
        .child(label_filter_menu_host)
        .child(inline_switcher_menu_host)
}

fn render_grouped_list_content(store: ClientStore) -> AnyElement {
    let st = store.issues;
    // Keep `scroll()` stably mounted outside `dynamic` so clicking a row, checking a box, or
    // editing an issue NEVER recreates the scroll view or resets scroll position.
    dynamic(move || {
        let items = filter_issues_for_desktop(store);
        if items.is_empty() {
            return view()
                .w_full()
                .py(px(64.0))
                .items_center()
                .justify_center()
                .child(
                    ui_col(8.0)
                        .items_center()
                        .child(tide_icon(I::Issues, 28.0, P::ink4()))
                        .child(ui_txt(
                            store.tr("issuesEmptyFilter"),
                            T::SUBHEAD,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )),
                );
        }

        let group_by = st.group_by.get();
        let collapsed = st.collapsed_groups.get();

        let mut groups: Vec<(String, String, Vec<IssueDto>)> = Vec::new();
        match group_by {
            IssuesGroupBy::Status => {
                for &status in WORKFLOW_STATUS_ORDER {
                    let bucket: Vec<IssueDto> = items
                        .iter()
                        .filter(|i| i.status == status)
                        .cloned()
                        .collect();
                    if !bucket.is_empty() {
                        groups.push((
                            status.to_string(),
                            store.tr(status_label_key(status)),
                            bucket,
                        ));
                    }
                }
            }
            IssuesGroupBy::Priority => {
                for &prio in crate::issues_view::ALL_PICKABLE_PRIORITIES {
                    let bucket: Vec<IssueDto> = items
                        .iter()
                        .filter(|i| i.priority == prio)
                        .cloned()
                        .collect();
                    if !bucket.is_empty() {
                        groups.push((prio.to_string(), store.tr(priority_label_key(prio)), bucket));
                    }
                }
            }
            IssuesGroupBy::Assignee => {
                let mut map: BTreeMap<String, Vec<IssueDto>> = BTreeMap::new();
                for iss in items {
                    let k = iss
                        .assignee_name
                        .clone()
                        .unwrap_or_else(|| store.tr("issuesUnassigned"));
                    map.entry(k).or_default().push(iss);
                }
                for (k, v) in map {
                    groups.push((k.clone(), k, v));
                }
            }
            IssuesGroupBy::Channel => {
                let mut map: BTreeMap<String, Vec<IssueDto>> = BTreeMap::new();
                for iss in items {
                    let k = iss
                        .channel_name
                        .as_ref()
                        .map(|c| format!("#{c}"))
                        .unwrap_or_else(|| store.tr("issuesAllIssues"));
                    map.entry(k).or_default().push(iss);
                }
                for (k, v) in map {
                    groups.push((k.clone(), k, v));
                }
            }
        }

        let mut list_col = ui_col(0.0).w_full().pb(px(72.0));
        let default_ch_for_add = default_create_channel(store);
        for (gk, glabel, bucket) in groups {
            let is_collapsed = collapsed.contains(&gk);
            let gk_toggle = gk.clone();
            let gk_add = gk.clone();
            let add_btn = ui_icon_btn(
                &format!("issues-grp-add-{gk}"),
                I::Plus,
                13.0,
                24.0,
                R::XS,
                P::ink3(),
                false,
                move || {
                    let (st_val, pr_val) = match group_by {
                        IssuesGroupBy::Status => (gk_add.as_str(), ISSUE_PRIORITY_HIGH),
                        IssuesGroupBy::Priority => (ISSUE_STATUS_TODO, gk_add.as_str()),
                        _ => (ISSUE_STATUS_TODO, ISSUE_PRIORITY_HIGH),
                    };
                    st.prepare_create_draft(
                        String::new(),
                        String::new(),
                        st_val,
                        pr_val,
                        default_ch_for_add,
                        None,
                        None,
                        None,
                        None,
                        false,
                    );
                    st.modal.set(IssuesModal::CreateIssue);
                },
            );
            let hdr = ui_row(8.0)
                .w_full()
                .h(px(34.0))
                .px(px(16.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    ui_pressable(&format!("issues-grp-{gk}"), move || {
                        st.collapsed_groups.update(|set| {
                            if !set.remove(&gk_toggle) {
                                set.insert(gk_toggle.clone());
                            }
                        });
                    })
                    .flex_1()
                    .h_full()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(tide_icon(
                        if is_collapsed {
                            I::ChevronRight
                        } else {
                            I::ChevronDown
                        },
                        13.0,
                        P::ink3(),
                    ))
                    .child(ui_txt(glabel, T::CAPTION, FontWeight::SEMIBOLD, P::ink()))
                    .child(ui_txt(
                        bucket.len().to_string(),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
                )
                .child(add_btn);
            list_col = list_col.child(hdr);

            if !is_collapsed {
                for iss in bucket {
                    list_col = list_col.child(render_issue_list_row(store, iss));
                }
            }
        }
        list_col
    })
}

fn render_grouped_list(store: ClientStore) -> View {
    view().size_full().min_h(px(0.0)).min_w(px(0.0)).child(
        scroll()
            .size_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(render_grouped_list_content(store)),
    )
}

fn render_issue_list_row(store: ClientStore, iss: IssueDto) -> View {
    let st = store.issues;
    let id = iss.id;
    let (st_icon, st_col) = status_icon_and_color(&iss.status);
    let (pr_icon, pr_fg, pr_bg) = priority_icon_and_colors(&iss.priority);
    let sub_done = iss.subtasks.iter().filter(|s| s.done).count();
    let sub_total = iss.subtasks.len();

    let st_ref = element_ref();
    let pr_ref = element_ref();
    let as_ref = element_ref();

    let is_guest = store.is_workspace_guest();
    let check_btn = if is_guest {
        view()
    } else {
        ui_pressable(&format!("issues-chk-{}", iss.key), move || {
            st.checked_ids.update(|set| {
                if !set.remove(&id) {
                    set.insert(id);
                }
            });
        })
        .w(px(18.0))
        .h(px(18.0))
        .rounded(px(4.0))
        .border_1()
        .border_color(move || {
            if st.checked_ids.with(|s| s.contains(&id)) {
                P::accent()
            } else {
                P::line_strong()
            }
        })
        .bg(move || {
            if st.checked_ids.with(|s| s.contains(&id)) {
                P::accent()
            } else {
                P::surface()
            }
        })
        .items_center()
        .justify_center()
        .child(dynamic(move || {
            if st.checked_ids.with(|s| s.contains(&id)) {
                tide_icon(I::Check, 11.0, P::on_brand())
            } else {
                view()
            }
        }))
    };

    let status_btn = ui_pressable(&format!("issues-st-{}", iss.key), move || {
        st.popover.set(IssuesPopover::Status {
            target_ids: vec![id],
            for_create: false,
            anchor: IssuesPopoverAnchor::ListRow(id),
        });
    })
    .element_ref(&st_ref)
    .w(px(24.0))
    .h(px(24.0))
    .rounded(px(R::XS))
    .items_center()
    .justify_center()
    .hover(|s| s.bg(P::well()))
    .child(tide_icon(st_icon, 14.0, st_col));

    let prio_btn = ui_pressable(&format!("issues-pr-{}", iss.key), move || {
        st.popover.set(IssuesPopover::Priority {
            target_ids: vec![id],
            for_create: false,
            anchor: IssuesPopoverAnchor::ListRow(id),
        });
    })
    .element_ref(&pr_ref)
    .flex_row()
    .items_center()
    .gap(px(4.0))
    .px(px(6.0))
    .py(px(2.0))
    .rounded(px(R::FULL))
    .bg(pr_bg)
    .child(tide_icon(pr_icon, 11.0, pr_fg))
    .child(ui_txt(
        store.tr(priority_label_key(&iss.priority)),
        T::MICRO,
        FontWeight::MEDIUM,
        pr_fg,
    ));

    let assignee_lbl = iss
        .assignee_name
        .clone()
        .unwrap_or_else(|| store.tr("issuesUnassigned"));
    let assign_btn = ui_pressable(&format!("issues-as-{}", iss.key), move || {
        st.popover.set(IssuesPopover::Assignee {
            target_ids: vec![id],
            for_create: false,
            anchor: IssuesPopoverAnchor::ListRow(id),
        });
    })
    .element_ref(&as_ref)
    .flex_shrink_0()
    .max_w(px(124.0))
    .overflow_hidden()
    .px(px(7.0))
    .py(px(2.0))
    .rounded(px(R::FULL))
    .bg(P::well())
    .hover(|s| s.bg(P::active_pill()))
    .flex_row()
    .items_center()
    .child(trunc_shrink(ui_txt(
        assignee_lbl,
        T::MICRO,
        FontWeight::MEDIUM,
        P::ink2(),
    )));

    let row_menus_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || {
                matches!(
                    st.popover.get(),
                    IssuesPopover::Status { anchor, .. }
                    | IssuesPopover::Priority { anchor, .. }
                    | IssuesPopover::Assignee { anchor, .. }
                        if anchor == IssuesPopoverAnchor::ListRow(id)
                )
            },
            move || {
                dynamic(move || {
                    let pop = st.popover.get();
                    match &pop {
                        IssuesPopover::Status { anchor, .. }
                            if *anchor == IssuesPopoverAnchor::ListRow(id) =>
                        {
                            render_anchored_issues_menu(
                                store,
                                &st_ref,
                                Placement::Bottom,
                                Align::Start,
                                pop,
                                false,
                            )
                            .into_element()
                        }
                        IssuesPopover::Priority { anchor, .. }
                            if *anchor == IssuesPopoverAnchor::ListRow(id) =>
                        {
                            render_anchored_issues_menu(
                                store,
                                &pr_ref,
                                Placement::Bottom,
                                Align::End,
                                pop,
                                false,
                            )
                            .into_element()
                        }
                        IssuesPopover::Assignee { anchor, .. }
                            if *anchor == IssuesPopoverAnchor::ListRow(id) =>
                        {
                            render_anchored_issues_menu(
                                store,
                                &as_ref,
                                Placement::Bottom,
                                Align::End,
                                pop,
                                false,
                            )
                            .into_element()
                        }
                        _ => view().into_element(),
                    }
                })
            },
        ));

    let show_extra_meta = triage_island_width(store) >= 700.0;
    let mut right = ui_row(6.0).flex_shrink_0().items_center();
    if show_extra_meta {
        for lb in iss.labels.iter().take(2) {
            right = right.child(quiet_label_chip_for(store, lb));
        }
        if iss.labels.len() > 2 {
            right = right.child(ui_txt(
                format!("+{}", iss.labels.len() - 2),
                T::MICRO,
                FontWeight::MEDIUM,
                P::ink3(),
            ));
        }
        if let Some(ref ch) = iss.channel_name {
            right = right.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(ui_txt(
                        format!("#{ch}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
            );
        }
        if sub_total > 0 {
            right = right.child(
                ui_row(3.0)
                    .items_center()
                    .child(tide_icon(I::ListChecks, 11.0, P::ink3()))
                    .child(ui_txt(
                        format!("{sub_done}/{sub_total}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
            );
        }
        if let Some(ref pr) = iss.pr_ref {
            right = right.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::purple_soft())
                    .child(ui_txt(
                        pr.clone(),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::purple(),
                    )),
            );
        }
    }
    right = right.child(prio_btn).child(assign_btn);

    let main_tap = ui_pressable(&format!("issues-row-{}", iss.key), move || {
        st.select_issue(id, true);
    })
    .flex_1()
    .min_w(px(0.0))
    .flex_row()
    .items_center()
    .gap(px(10.0))
    .child(
        ui_txt(iss.key.clone(), T::CAPTION, FontWeight::MEDIUM, P::ink3())
            .w(px(66.0))
            .flex_shrink_0(),
    )
    .child(
        ui_txt(iss.title.clone(), T::CAPTION, FontWeight::MEDIUM, P::ink())
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
    );

    let mut row = ui_row(8.0)
        .relative()
        .w_full()
        .h(px(40.0))
        .px(px(16.0))
        .items_center()
        .border_b_1()
        .border_color(P::line())
        .bg(move || {
            if st.selected_issue_id.get() == Some(id) {
                P::selection_card_bg()
            } else {
                P::surface()
            }
        })
        .hover(move |s| {
            s.bg(if st.selected_issue_id.get_untracked() == Some(id) {
                P::selection_card_bg()
            } else {
                P::subtle()
            })
        });
    if !is_guest {
        row = row.child(check_btn);
    }
    row.child(status_btn)
        .child(main_tap)
        .child(right)
        .child(row_menus_host)
}

fn render_kanban_board(store: ClientStore) -> View {
    let st = store.issues;
    let items = filter_issues_for_desktop(store);
    let is_active_cycle = st.active_nav.get() == IssuesNavSection::ActiveCycle;
    let island_w = triage_island_width(store);

    let columns = [
        ISSUE_STATUS_BACKLOG,
        ISSUE_STATUS_TODO,
        ISSUE_STATUS_IN_PROGRESS,
        ISSUE_STATUS_IN_REVIEW,
        ISSUE_STATUS_DONE,
    ];

    let backlog_empty = items.iter().all(|i| i.status != ISSUE_STATUS_BACKLOG);
    let backlog_collapsed = is_active_cycle
        && backlog_empty
        && !st
            .kanban_expanded_empty_cols
            .with(|set| set.contains(ISSUE_STATUS_BACKLOG));

    // When 0-item Backlog folds into a 36px vertical rail on wide desktop (>= 1040px island),
    // equalize the 4 active columns to fill 100% of the viewport cleanly with zero horizontal clipping.
    let col_w = if is_active_cycle && backlog_collapsed && island_w >= 1040.0 {
        ((island_w - 28.0 - 36.0 - 40.0) / 4.0).clamp(240.0, 320.0)
    } else {
        264.0
    };

    let mut board_row = ui_row(10.0)
        .h_full()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(14.0))
        .items_start();

    for status in columns {
        let bucket: Vec<IssueDto> = items
            .iter()
            .filter(|i| i.status == status)
            .cloned()
            .collect();
        let (st_icon, st_col) = status_icon_and_color(status);
        let status_owned = status.to_string();

        // Compact 36px Vertical Rail for empty Backlog column in Active Cycle (click or drop to expand!)
        if status == ISSUE_STATUS_BACKLOG && backlog_collapsed {
            let lbl_text = store.tr(status_label_key(status));
            let tip_lbl = store.tr_args("issuesCycleEmptyRailTip", &[("label", &lbl_text)]);
            let mut vertical_chars = ui_col(2.0).items_center();
            for ch in lbl_text.chars() {
                vertical_chars = vertical_chars.child(ui_txt(
                    ch.to_string(),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                ));
            }
            let rail = ui_pressable("issues-board-col-backlog", move || {
                st.kanban_expanded_empty_cols.update(|s| {
                    s.insert(ISSUE_STATUS_BACKLOG.to_string());
                });
            })
            .w(px(36.0))
            .flex_shrink_0()
            .h_full()
            .py(px(10.0))
            .rounded(px(R::MD))
            .bg(P::sheet_bg())
            .border_1()
            .border_color(move || {
                if st.kanban_drop_status.get().as_deref() == Some(ISSUE_STATUS_BACKLOG) {
                    P::accent()
                } else {
                    P::line_strong()
                }
            })
            .hover(|s| s.bg(P::subtle()).border_color(P::accent_border()))
            .tooltip(oarchat_tooltip(move || tip_lbl.clone()))
            .flex_col()
            .items_center()
            .gap(px(8.0))
            .can_drop(CanDrop::new(|val: &DragValue| {
                val.downcast_ref::<KanbanDragIssue>().is_some()
            }))
            .on_drag_over(move |ev: &DragEvent| {
                if ev.value.downcast_ref::<KanbanDragIssue>().is_some() {
                    st.kanban_drop_status
                        .set(Some(ISSUE_STATUS_BACKLOG.to_string()));
                }
            })
            .on_drag_leave(move |_: &DragEvent| {
                if st.kanban_drop_status.get_untracked().as_deref() == Some(ISSUE_STATUS_BACKLOG) {
                    st.kanban_drop_status.set(None);
                }
            })
            .on_drop(move |ev: &DragEvent| {
                st.kanban_drop_status.set(None);
                if let Some(KanbanDragIssue(dragged_id)) =
                    ev.value.downcast_ref::<KanbanDragIssue>()
                {
                    let already_same = st.issues.with_untracked(|list| {
                        list.iter()
                            .find(|i| i.id == *dragged_id)
                            .is_some_and(|i| i.status == ISSUE_STATUS_BACKLOG)
                    });
                    if !already_same {
                        issues_api::update_issue_fields(
                            store,
                            *dragged_id,
                            UpdateIssueRequest {
                                status: Some(ISSUE_STATUS_BACKLOG.to_string()),
                                ..Default::default()
                            },
                            false,
                        );
                    }
                }
            })
            .child(tide_icon(st_icon, 13.5, st_col))
            .child(
                view()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(R::FULL))
                    .bg(P::well())
                    .child(
                        text("0")
                            .font_family(F::MONO)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::ink3()),
                    ),
            )
            .child(vertical_chars);

            board_row = board_row.child(rail);
            continue;
        }

        let mut hdr_actions = ui_row(2.0).flex_shrink_0().items_center();
        if is_active_cycle && status == ISSUE_STATUS_BACKLOG && bucket.is_empty() {
            hdr_actions = hdr_actions.child(
                ui_icon_btn(
                    "issues-board-collapse-backlog",
                    I::ChevronLeft,
                    12.5,
                    22.0,
                    R::XS,
                    P::ink3(),
                    false,
                    move || {
                        st.kanban_expanded_empty_cols.update(|s| {
                            s.remove(ISSUE_STATUS_BACKLOG);
                        });
                    },
                )
                .tooltip(oarchat_tooltip(move || {
                    store.tr("issuesCycleCollapseRailTip")
                })),
            );
        }
        hdr_actions = hdr_actions.child(ui_icon_btn(
            &format!("issues-board-add-{status}"),
            I::Plus,
            13.0,
            24.0,
            R::XS,
            P::ink3(),
            false,
            move || {
                st.prepare_create_draft(
                    String::new(),
                    String::new(),
                    &status_owned,
                    ISSUE_PRIORITY_HIGH,
                    default_create_channel(store),
                    None,
                    None,
                    None,
                    None,
                    false,
                );
                st.modal.set(IssuesModal::CreateIssue);
            },
        ));

        let col_hdr = ui_row(8.0)
            .flex_shrink_0()
            .w_full()
            .h(px(38.0))
            .px(px(10.0))
            .items_center()
            .justify_between()
            .child(
                ui_row(6.0)
                    .items_center()
                    .child(tide_icon(st_icon, 14.0, st_col))
                    .child(ui_txt(
                        store.tr(status_label_key(status)),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(
                        text(bucket.len().to_string())
                            .font_family(F::MONO)
                            .text_size(px(T::MICRO))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::ink3()),
                    ),
            )
            .child(hdr_actions);

        let mut cards_col = ui_col(7.0).w_full().pt(px(2.0)).px(px(8.0)).pb(px(12.0));
        if bucket.is_empty() {
            cards_col = cards_col.child(
                view()
                    .w_full()
                    .py(px(24.0))
                    .px(px(8.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr("issuesCycleKanbanEmptyCol"),
                        T::MICRO,
                        FontWeight::NORMAL,
                        P::ink4(),
                    )),
            );
        }
        for iss in bucket {
            let id = iss.id;
            let drag_preview = ui_row(6.0)
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::accent_border())
                .shadow_lg()
                .items_center()
                .child(ui_txt(
                    iss.key.clone(),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                ))
                .child(
                    ui_txt(iss.title.clone(), T::CAPTION, FontWeight::MEDIUM, P::ink())
                        .max_w(px(180.0))
                        .truncate(),
                );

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
                let tip_name = aname.clone();
                quiet_initial_avatar(aname, 20.0).tooltip(oarchat_tooltip(move || tip_name.clone()))
            } else {
                view()
                    .flex_shrink_0()
                    .w(px(20.0))
                    .h(px(20.0))
                    .rounded(px(R::FULL))
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(ui_txt("–", T::MICRO, FontWeight::NORMAL, P::ink4()))
            };

            let mut tag_row = ui_row(4.0)
                .flex_1()
                .min_w(px(0.0))
                .flex_wrap()
                .items_center();
            for lb in iss.labels.iter().take(2) {
                tag_row = tag_row.child(quiet_label_chip_for(store, lb));
            }
            if iss.labels.len() > 2 {
                tag_row = tag_row.child(
                    text(format!("+{}", iss.labels.len() - 2))
                        .font_family(F::MONO)
                        .text_size(px(10.0))
                        .text_color(P::ink4()),
                );
            }

            let mut footer_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(tag_row);
            if let Some(ref ch) = iss.channel_name {
                footer_row = footer_row.child(
                    ui_txt(format!("#{ch}"), T::MICRO, FontWeight::NORMAL, P::ink4())
                        .flex_shrink_0(),
                );
            }

            let card = ui_pressable(&format!("issues-card-{}", iss.key), move || {
                st.select_issue(id, true);
            })
            .w_full()
            .px(px(11.0))
            .py(px(10.0))
            .rounded(px(9.0))
            .bg(P::surface())
            .border_1()
            .border_color(move || {
                if st.selected_issue_id.get() == Some(id) {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .hover(move |s| {
                if st.selected_issue_id.get_untracked() == Some(id) {
                    s.border_color(P::selection_border())
                } else {
                    s.border_color(P::line_strong())
                }
            })
            .drag_value(DragValue::new(KanbanDragIssue(id)))
            .drag_preview(drag_preview)
            .child(
                ui_col(7.0)
                    .w_full()
                    .child(
                        ui_row(6.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_row(6.0)
                                    .items_center()
                                    .child(
                                        text(iss.key.clone())
                                            .font_family(F::MONO)
                                            .text_size(px(T::MICRO))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(P::ink3()),
                                    )
                                    .child(prio_cue),
                            )
                            .child(assignee_av),
                    )
                    .child(ui_txt(
                        iss.title.clone(),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink(),
                    ))
                    .child(footer_row),
            );
            cards_col = cards_col.child(card);
        }

        let drop_status_over = status.to_string();
        let drop_status_leave = status.to_string();
        let drop_status_commit = status.to_string();
        let drop_status_border = status.to_string();
        let col_shell = view()
            .test_id(&format!("issues-board-col-{status}"))
            .w(px(col_w))
            .flex_shrink_0()
            .h_full()
            .rounded(px(R::MD))
            .bg(P::sheet_bg())
            .border_1()
            .border_color(move || {
                if st.kanban_drop_status.get().as_deref() == Some(drop_status_border.as_str()) {
                    P::accent()
                } else {
                    P::line()
                }
            })
            .can_drop(CanDrop::new(|val: &DragValue| {
                val.downcast_ref::<KanbanDragIssue>().is_some()
            }))
            .on_drag_over(move |ev: &DragEvent| {
                if ev.value.downcast_ref::<KanbanDragIssue>().is_some() {
                    st.kanban_drop_status.set(Some(drop_status_over.clone()));
                }
            })
            .on_drag_leave(move |_: &DragEvent| {
                if st.kanban_drop_status.get_untracked().as_deref()
                    == Some(drop_status_leave.as_str())
                {
                    st.kanban_drop_status.set(None);
                }
            })
            .on_drop(move |ev: &DragEvent| {
                st.kanban_drop_status.set(None);
                if let Some(KanbanDragIssue(dragged_id)) =
                    ev.value.downcast_ref::<KanbanDragIssue>()
                {
                    let already_same = st.issues.with_untracked(|list| {
                        list.iter()
                            .find(|i| i.id == *dragged_id)
                            .is_some_and(|i| i.status == drop_status_commit)
                    });
                    if !already_same {
                        issues_api::update_issue_fields(
                            store,
                            *dragged_id,
                            UpdateIssueRequest {
                                status: Some(drop_status_commit.clone()),
                                ..Default::default()
                            },
                            false,
                        );
                    }
                }
            })
            .flex_col()
            .overflow_hidden()
            .child(col_hdr)
            .child(
                scroll()
                    .flex_1()
                    .w_full()
                    .min_h(px(0.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(cards_col),
            );

        board_row = board_row.child(col_shell);
    }

    view().size_full().min_w(px(0.0)).min_h(px(0.0)).child(
        scroll()
            .test_id("issues-kanban-scroll")
            .size_full()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
            .child(board_row),
    )
}

fn render_guest_rbac_gate(store: ClientStore) -> View {
    view()
        .test_id("issues-guest-rbac-gate")
        .size_full()
        .items_center()
        .justify_center()
        .p(px(32.0))
        .child(
            ui_card(24.0, R::LG)
                .max_w(px(420.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_col(10.0)
                        .items_center()
                        .child(
                            view()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(R::MD))
                                .bg(P::amber_soft())
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Lock, 20.0, P::amber_text())),
                        )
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
        )
}

fn triage_top_bar_height(vp: oarchat_ui::ViewportProfile) -> f32 {
    if vp.is_touch { 52.0 } else { 48.0 }
}

fn quiet_initial_avatar(name: &str, size: f32) -> View {
    let initial = name
        .trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string());
    view()
        .flex_shrink_0()
        .w(px(size))
        .h(px(size))
        .rounded(px(R::FULL))
        .bg(P::well())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(ui_txt(initial, T::MICRO, FontWeight::SEMIBOLD, P::ink2()))
}

fn render_triage_empty_state(store: ClientStore) -> View {
    let st = store.issues;
    let vp = store.viewport.get();
    let total_active = st.triage_count();
    let stats = st.triage_stats.get();
    let has_stats =
        stats.accepted + stats.backlog + stats.merged + stats.declined + stats.snoozed > 0;
    if total_active > 0 {
        return view()
            .test_id("issues-triage-filter-empty")
            .size_full()
            .items_center()
            .justify_center()
            .p(px(32.0))
            .child(
                ui_col(12.0)
                    .items_center()
                    .max_w(px(360.0))
                    .child(tide_icon(I::Search, 28.0, P::ink3()))
                    .child(ui_heading(
                        store.tr("issuesEmptyFilter"),
                        T::SUBHEAD,
                        P::ink(),
                    ))
                    .child(oarchat_button(
                        "issues-triage-empty-reset",
                        store.tr("issuesTriageResetFilters"),
                        V::Secondary,
                        vp,
                        move || {
                            batch(|| {
                                st.search_query.set(String::new());
                                st.filter_priority.set(None);
                                st.filter_mine_only.set(false);
                                st.filter_label.set(None);
                                st.triage_source_filter.set(TriageSourceFilter::All);
                                st.triage_unassigned_only.set(false);
                                st.triage_show_snoozed.set(false);
                            });
                        },
                    )),
            );
    }

    let mut col = ui_col(12.0)
        .items_center()
        .max_w(px(420.0))
        .child(
            view()
                .w(px(48.0))
                .h(px(48.0))
                .rounded(px(R::FULL))
                .bg(P::green_soft())
                .items_center()
                .justify_center()
                .child(tide_icon(I::CheckCircle, 24.0, P::green())),
        )
        .child(ui_heading(
            store.tr("issuesTriageEmptyTitle"),
            T::TITLE,
            P::ink(),
        ))
        .child(ui_txt(
            store.tr("issuesTriageEmptyBody"),
            T::CAPTION,
            FontWeight::NORMAL,
            P::ink3(),
        ));

    if has_stats {
        col = col.child(
            view()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(ui_txt(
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
                )),
        );
    }

    let snoozed_cnt = st.snoozed_triage_count();
    let mut zero_actions = ui_row(8.0).pt(px(4.0)).items_center().child(oarchat_button(
        "issues-triage-goto-cycle",
        store.tr("issuesTriageViewActiveCycle"),
        V::Secondary,
        vp,
        move || st.active_nav.set(IssuesNavSection::ActiveCycle),
    ));
    if snoozed_cnt > 0 {
        zero_actions = zero_actions.child(oarchat_button(
            "issues-triage-zero-view-snoozed",
            store.tr_args(
                "issuesTriageSnoozedBadge",
                &[("n", &snoozed_cnt.to_string())],
            ),
            V::Ghost,
            vp,
            move || st.triage_show_snoozed.set(true),
        ));
    }
    col = col.child(zero_actions);

    view()
        .test_id("issues-triage-zero")
        .size_full()
        .items_center()
        .justify_center()
        .p(px(32.0))
        .child(col)
}

fn render_triage_split(store: ClientStore) -> View {
    if store.is_workspace_guest() {
        return render_guest_rbac_gate(store);
    }
    let st = store.issues;
    let vp_now = store.viewport.get_untracked();
    let sidebar_hidden = computed(move || {
        store.apps_sidebar_collapsed.get() || store.issues_triage_sidebar_uses_drawer()
    });

    // Stably allocate all anchored ElementRefs once so opening/closing any popover or
    // editing any field NEVER remounts triggers, resets scroll, or causes button jitter.
    let accept_more_ref = element_ref();
    let more_actions_ref = element_ref();
    let merge_ref = element_ref();
    let snooze_ref = element_ref();
    let decline_ref = element_ref();
    let triage_filters_ref = element_ref();
    let prio_ref = element_ref();
    let assign_ref = element_ref();
    let cycle_ref = element_ref();
    let proj_ref = element_ref();
    let ch_ref = element_ref();
    let labels_ref = element_ref();

    let am_ref_h = accept_more_ref;
    let ma_ref_h = more_actions_ref;
    let mg_ref_h = merge_ref;
    let sn_ref_h = snooze_ref;
    let dc_ref_h = decline_ref;
    let tf_ref_h = triage_filters_ref;
    let pr_ref_h = prio_ref;
    let as_ref_h = assign_ref;
    let cy_ref_h = cycle_ref;
    let pj_ref_h = proj_ref;
    let ch_ref_h = ch_ref;
    let lb_ref_h = labels_ref;

    let triage_menus_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || {
                matches!(
                    st.popover.get(),
                    IssuesPopover::Priority {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::Assignee {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::Cycle {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::Project {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::Channel {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::Labels {
                        anchor: IssuesPopoverAnchor::Triage,
                        ..
                    } | IssuesPopover::TriageAcceptMore { .. }
                        | IssuesPopover::TriageMoreActions { .. }
                        | IssuesPopover::TriageSnooze {
                            anchor: IssuesPopoverAnchor::Triage | IssuesPopoverAnchor::TriageMore,
                            ..
                        }
                        | IssuesPopover::TriageMerge {
                            anchor: IssuesPopoverAnchor::Triage | IssuesPopoverAnchor::TriageMore,
                            ..
                        }
                        | IssuesPopover::TriageDecline { .. }
                        | IssuesPopover::TriageFilters
                )
            },
            move || {
                let am_r = am_ref_h;
                let ma_r = ma_ref_h;
                let mg_r = mg_ref_h;
                let sn_r = sn_ref_h;
                let dc_r = dc_ref_h;
                let tf_r = tf_ref_h;
                let pr_r = pr_ref_h;
                let as_r = as_ref_h;
                let cy_r = cy_ref_h;
                let pj_r = pj_ref_h;
                let ch_r = ch_ref_h;
                let lb_r = lb_ref_h;
                dynamic(move || {
                    let pop = st.popover.get();
                    let (anchor, align) = match &pop {
                        IssuesPopover::Priority {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&pr_r, Align::Start),
                        IssuesPopover::Assignee {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&as_r, Align::Start),
                        IssuesPopover::Cycle {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&cy_r, Align::Start),
                        IssuesPopover::Project {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&pj_r, Align::Start),
                        IssuesPopover::Channel {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&ch_r, Align::Start),
                        IssuesPopover::Labels {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&lb_r, Align::Start),
                        IssuesPopover::TriageAcceptMore { .. } => (&am_r, Align::Start),
                        IssuesPopover::TriageMoreActions { .. } => (&ma_r, Align::Start),
                        IssuesPopover::TriageSnooze {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&sn_r, Align::Start),
                        IssuesPopover::TriageSnooze {
                            anchor: IssuesPopoverAnchor::TriageMore,
                            ..
                        } => (&ma_r, Align::Start),
                        IssuesPopover::TriageMerge {
                            anchor: IssuesPopoverAnchor::Triage,
                            ..
                        } => (&mg_r, Align::Start),
                        IssuesPopover::TriageMerge {
                            anchor: IssuesPopoverAnchor::TriageMore,
                            ..
                        } => (&ma_r, Align::Start),
                        IssuesPopover::TriageDecline { .. } => (&dc_r, Align::End),
                        IssuesPopover::TriageFilters => (&tf_r, Align::End),
                        _ => return view().into_element(),
                    };
                    render_anchored_issues_menu(store, anchor, Placement::Bottom, align, pop, false)
                        .into_element()
                })
            },
        ));

    // Keep Left Queue stably mounted even on 0 results so typing in Search NEVER loses focus.
    // On Tier 4 single-pane (`< 636pt`), Queue hides only while an active Detail item is open.
    let queue_visible = computed(move || {
        let single_pane = triage_island_width(store) < 636.0;
        if !single_pane {
            return true;
        }
        let items_empty = filter_issues_for_desktop(store).is_empty();
        items_empty || !st.triage_narrow_detail_open.get()
    });

    let detail_visible = computed(move || {
        let single_pane = triage_island_width(store) < 636.0;
        if !single_pane {
            return true;
        }
        !filter_issues_for_desktop(store).is_empty() && st.triage_narrow_detail_open.get()
    });

    let tf_btn_q = triage_filters_ref;
    let queue_pane = when(
        move || queue_visible.get(),
        move || {
            let tf_btn_r = tf_btn_q;
            // 48pt (52pt touch) Queue Header — pixel-aligned with Right Decision Bar!
            let queue_header = dynamic(move || {
                let vp = store.viewport.get();
                let bar_h = triage_top_bar_height(vp);
                let icon_btn_sz = if vp.is_touch { 34.0 } else { 28.0 };
                let items_len = filter_issues_for_desktop(store).len();
                let snoozed = st.snoozed_triage_count();
                let viewing_snoozed = st.triage_show_snoozed.get();
                let sort = st.triage_sort.get();
                let sort_tip = match sort {
                    TriageSort::Priority => store.tr("issuesTriageSortPriority"),
                    TriageSort::Newest => store.tr("issuesTriageSortNewest"),
                    TriageSort::Oldest => store.tr("issuesTriageSortOldest"),
                };
                let open_create = move || {
                    let default_ch = default_create_channel(store);
                    st.prepare_create_draft(
                        String::new(),
                        String::new(),
                        ISSUE_STATUS_TRIAGE,
                        ISSUE_PRIORITY_HIGH,
                        default_ch,
                        None,
                        None,
                        None,
                        None,
                        false,
                    );
                    st.modal.set(IssuesModal::CreateIssue);
                };

                let mut left = flex_min0(ui_row(7.0).items_center());
                if sidebar_hidden.get() {
                    left = left.child(
                        ui_icon_btn(
                            "apps-reopen-sidebar-btn",
                            I::PanelLeft,
                            14.5,
                            icon_btn_sz,
                            R::SM,
                            P::ink2(),
                            false,
                            move || {
                                store.apps_switcher_menu_open.set(false);
                                if store.issues_triage_sidebar_uses_drawer_untracked() {
                                    store.pad_sidebar_drawer_open.set(true);
                                } else {
                                    store.apps_sidebar_collapsed.set(false);
                                }
                            },
                        )
                        .tooltip(oarchat_tooltip(move || store.tr("appsExpandSidebar"))),
                    );
                }
                left = left
                    .child(trunc_shrink(
                        ui_heading(store.tr("issuesTriage"), T::SUBHEAD, P::ink())
                            .test_id("issues-header-title"),
                    ))
                    .child(
                        view()
                            .flex_shrink_0()
                            .px(px(6.5))
                            .py(px(1.5))
                            .rounded(px(R::FULL))
                            .bg(P::well())
                            .child(ui_txt(
                                items_len.to_string(),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            )),
                    );

                let mut right = ui_row(2.0).flex_shrink_0().items_center();
                if snoozed > 0 || viewing_snoozed {
                    let snooze_tip =
                        store.tr_args("issuesTriageSnoozedBadge", &[("n", &snoozed.to_string())]);
                    right = right.child(
                        ui_pressable("issues-triage-snoozed-toggle", move || {
                            st.triage_show_snoozed.update(|v| *v = !*v);
                            st.triage_narrow_detail_open.set(false);
                        })
                        .flex_shrink_0()
                        .h(px(icon_btn_sz))
                        .px(px(7.0))
                        .rounded(px(R::SM))
                        .bg(if viewing_snoozed {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .gap(px(3.5))
                        .tooltip(oarchat_tooltip(move || snooze_tip.clone()))
                        .child(tide_icon(
                            I::Clock,
                            12.0,
                            if viewing_snoozed {
                                P::accent()
                            } else {
                                P::ink3()
                            },
                        ))
                        .child(ui_txt(
                            snoozed.to_string(),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            if viewing_snoozed {
                                P::accent()
                            } else {
                                P::ink3()
                            },
                        )),
                    );
                }
                right = right
                    .child(
                        ui_icon_btn(
                            "issues-triage-sort-btn",
                            I::ArrowUpDown,
                            13.5,
                            icon_btn_sz,
                            R::SM,
                            P::ink3(),
                            false,
                            move || {
                                let next = match st.triage_sort.get_untracked() {
                                    TriageSort::Priority => TriageSort::Newest,
                                    TriageSort::Newest => TriageSort::Oldest,
                                    TriageSort::Oldest => TriageSort::Priority,
                                };
                                st.triage_sort.set(next);
                            },
                        )
                        .tooltip(oarchat_tooltip(move || sort_tip.clone())),
                    )
                    .child(
                        ui_icon_btn(
                            "issues-new-btn",
                            I::Plus,
                            15.0,
                            icon_btn_sz,
                            R::SM,
                            P::ink2(),
                            false,
                            open_create,
                        )
                        .tooltip(oarchat_tooltip(move || store.tr("issuesNewBtn"))),
                    );

                ui_row(6.0)
                    .test_id("issues-triage-queue-hdr")
                    .flex_shrink_0()
                    .w_full()
                    .h(px(bar_h))
                    .px(px(12.0))
                    .items_center()
                    .justify_between()
                    .border_b_1()
                    .border_color(P::line())
                    .bg(P::surface())
                    .child(left)
                    .child(right)
            });

            // Stably mounted Queue Search + Independent Filter Button + Full-Fit 4-Cell Source Rail
            // (ZERO horizontal right-edge clipping at 248pt+!)
            let filter_btn_sz = if vp_now.is_touch { 34.0 } else { 30.0 };
            let queue_controls = ui_col(7.0)
                .test_id("issues-filter-toolbar")
                .flex_shrink_0()
                .w_full()
                .px(px(10.0))
                .pt(px(8.0))
                .pb(px(8.0))
                .border_b_1()
                .border_color(P::line())
                .bg(P::subtle())
                .child(
                    ui_row(5.0)
                        .w_full()
                        .items_center()
                        .child(view().flex_1().min_w(px(0.0)).child(oarchat_search_input(
                            "issues-search-input",
                            Some("issues-triage-search-clear"),
                            st.search_query,
                            &store.tr("issuesSearchPlaceholder"),
                            vp_now,
                        )))
                        .child({
                            let has_sec = computed(move || {
                                st.filter_priority.get().as_deref() == Some(ISSUE_PRIORITY_URGENT)
                                    || st.triage_unassigned_only.get()
                                    || st.triage_show_snoozed.get()
                            });
                            let is_open =
                                computed(move || st.popover.get() == IssuesPopover::TriageFilters);
                            ui_pressable("issues-triage-filter-btn", move || {
                                let cur = st.popover.get_untracked();
                                st.popover.set(if cur == IssuesPopover::TriageFilters {
                                    IssuesPopover::None
                                } else {
                                    IssuesPopover::TriageFilters
                                });
                            })
                            .element_ref(&tf_btn_r)
                            .relative()
                            .flex_shrink_0()
                            .w(px(filter_btn_sz))
                            .h(px(filter_btn_sz))
                            .rounded(px(R::SM))
                            .bg(move || {
                                if has_sec.get() || is_open.get() {
                                    P::accent_soft()
                                } else {
                                    P::surface()
                                }
                            })
                            .border_1()
                            .border_color(move || {
                                if has_sec.get() || is_open.get() {
                                    P::accent_border()
                                } else {
                                    P::line()
                                }
                            })
                            .hover(|s| s.bg(row_hover_wash()))
                            .items_center()
                            .justify_center()
                            .tooltip(oarchat_tooltip(move || store.tr("issuesTriageFiltersBtn")))
                            .child(tide_icon(I::Sliders, 13.5, move || {
                                if has_sec.get() || is_open.get() {
                                    P::accent()
                                } else {
                                    P::ink3()
                                }
                            }))
                            .child(when(
                                move || has_sec.get(),
                                move || {
                                    view()
                                        .absolute()
                                        .top(px(4.0))
                                        .right(px(4.0))
                                        .w(px(5.5))
                                        .h(px(5.5))
                                        .rounded(px(R::FULL))
                                        .bg(P::accent())
                                },
                            ))
                        }),
                )
                .child(dynamic(move || {
                    let vp = store.viewport.get();
                    let tab_h = if vp.is_touch { 30.0 } else { 24.0 };
                    let src = st.triage_source_filter.get();
                    let fp = st.filter_priority.get();
                    let unass = st.triage_unassigned_only.get();
                    let snoozed_on = st.triage_show_snoozed.get();
                    let (cnt_all, cnt_beacon, cnt_support, cnt_chat) = triage_source_counts(store);

                    let mut seg = ui_row(2.0)
                        .test_id("issues-triage-source-seg")
                        .w_full()
                        .p(px(2.0))
                        .rounded(px(R::SM))
                        .bg(P::well())
                        .border_1()
                        .border_color(P::line())
                        .items_center();

                    for (cid, lbl_key, cnt, variant) in [
                        (
                            "issues-triage-src-all",
                            "issuesTriageFilterAll",
                            cnt_all,
                            TriageSourceFilter::All,
                        ),
                        (
                            "issues-triage-src-beacon",
                            "issuesTriageFilterBeaconShort",
                            cnt_beacon,
                            TriageSourceFilter::Beacon,
                        ),
                        (
                            "issues-triage-src-support",
                            "issuesTriageFilterSupportShort",
                            cnt_support,
                            TriageSourceFilter::Support,
                        ),
                        (
                            "issues-triage-src-chat",
                            "issuesTriageFilterChatShort",
                            cnt_chat,
                            TriageSourceFilter::Chat,
                        ),
                    ] {
                        let active = src == variant;
                        let mut tab = ui_pressable(cid, move || {
                            st.triage_source_filter.set(variant);
                        })
                        .flex_auto()
                        .min_w(px(0.0))
                        .h(px(tab_h))
                        .px(px(4.0))
                        .rounded(px(R::XS))
                        .bg(if active {
                            P::surface()
                        } else {
                            P::transparent()
                        })
                        .hover(move |s| {
                            s.bg(if active {
                                P::surface()
                            } else {
                                row_hover_wash()
                            })
                        })
                        .flex_row()
                        .overflow_hidden()
                        .items_center()
                        .justify_center()
                        .gap(px(2.5))
                        .child(trunc_shrink(ui_txt(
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
                            tab = tab.child(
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
                            tab = tab.shadow_xs();
                        }
                        seg = seg.child(tab);
                    }

                    let mut out = ui_col(6.0).w_full().child(seg);

                    let urgent_on = fp.as_deref() == Some(ISSUE_PRIORITY_URGENT);
                    if urgent_on || unass || snoozed_on {
                        let mut active_row = ui_row(4.0)
                            .test_id("issues-triage-active-filters")
                            .w_full()
                            .flex_wrap()
                            .items_center();
                        let make_active_chip =
                            |id: &str, label: String, on_clear: Box<dyn Fn()>| {
                                ui_pressable(id, on_clear)
                                    .flex_shrink_0()
                                    .h(px(22.0))
                                    .px(px(7.0))
                                    .rounded(px(R::FULL))
                                    .bg(P::accent_soft())
                                    .border_1()
                                    .border_color(P::accent_border())
                                    .flex_row()
                                    .items_center()
                                    .gap(px(4.0))
                                    .child(ui_txt(label, T::MICRO, FontWeight::MEDIUM, P::accent()))
                                    .child(tide_icon(I::Close, 10.0, P::accent()))
                            };
                        if urgent_on {
                            active_row = active_row.child(make_active_chip(
                                "issues-triage-active-urgent",
                                store.tr("issuesTriageFilterUrgent"),
                                Box::new(move || st.filter_priority.set(None)),
                            ));
                        }
                        if unass {
                            active_row = active_row.child(make_active_chip(
                                "issues-triage-active-unassigned",
                                store.tr("issuesTriageFilterUnassigned"),
                                Box::new(move || st.triage_unassigned_only.set(false)),
                            ));
                        }
                        if snoozed_on {
                            active_row = active_row.child(make_active_chip(
                                "issues-triage-active-snoozed",
                                store.tr_args(
                                    "issuesTriageSnoozedBadge",
                                    &[("n", &st.snoozed_triage_count().to_string())],
                                ),
                                Box::new(move || st.triage_show_snoozed.set(false)),
                            ));
                        }
                        out = out.child(active_row);
                    }
                    out
                }));

            // Inset Floating Queue Cards (Apple Mail / Things 3 / Linear Quiet Precision v2)
            let queue_list = dynamic(move || {
                let triage_items = filter_issues_for_desktop(store);
                let single_pane = triage_island_width(store) < 636.0;
                if triage_items.is_empty() {
                    if single_pane {
                        return render_triage_empty_state(store);
                    }
                    let msg = if st.triage_count() > 0 {
                        store.tr("issuesEmptyFilter")
                    } else {
                        store.tr("issuesTriageEmptyTitle")
                    };
                    return view()
                        .w_full()
                        .px(px(16.0))
                        .py(px(36.0))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(msg, T::CAPTION, FontWeight::MEDIUM, P::ink4()));
                }
                let vp = store.viewport.get();
                let sel_id = st
                    .selected_triage_id
                    .get()
                    .filter(|id| triage_items.iter().any(|i| i.id == *id))
                    .unwrap_or(triage_items[0].id);

                let mut col = ui_col(4.0).w_full().p(px(8.0));
                for iss in &triage_items {
                    let id = iss.id;
                    let is_sel = id == sel_id && !single_pane;
                    let mut inner = ui_col(5.5)
                        .w_full()
                        .pl(px(if is_sel { 13.0 } else { 14.0 }))
                        .pr(px(if is_sel { 10.0 } else { 11.0 }))
                        .py(px(
                            if vp.is_touch { 12.0 } else { 9.5 } + if is_sel { 0.0 } else { 1.0 }
                        ))
                        .child(
                            ui_row(6.0)
                                .w_full()
                                .items_center()
                                .justify_between()
                                .child(
                                    ui_row(5.0)
                                        .items_center()
                                        .child(priority_signal_icon(&iss.priority))
                                        .child(ui_txt(
                                            iss.key.clone(),
                                            T::MICRO,
                                            FontWeight::SEMIBOLD,
                                            P::ink3(),
                                        )),
                                )
                                .child(ui_txt(
                                    format_relative_short(store, iss.created_at),
                                    T::MICRO,
                                    FontWeight::NORMAL,
                                    P::ink4(),
                                )),
                        )
                        .child(ui_txt(
                            iss.title.clone(),
                            if vp.is_touch { T::SUBHEAD } else { T::CAPTION },
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        ));

                    if single_pane
                        && let Some(ref q) = iss.source_quote
                        && !q.trim().is_empty()
                    {
                        inner = inner.child(
                            ui_txt(q.clone(), T::CAPTION, FontWeight::NORMAL, P::ink3())
                                .w_full()
                                .min_w(px(0.0))
                                .truncate(),
                        );
                    }

                    let mut footer = ui_row(8.0).w_full().items_center().justify_between().child(
                        if let Some(ref src) = iss.source_type {
                            source_micro_tag(store, src, iss.source_label.as_deref())
                        } else {
                            view()
                        },
                    );
                    if single_pane {
                        footer = footer.child(
                            ui_row(3.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(ui_txt(
                                    store.tr("issuesTriageReviewCta"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                ))
                                .child(tide_icon(I::ChevronRight, 12.0, P::accent())),
                        );
                    } else if let Some(ref aname) = iss.assignee_name {
                        let tip_name = aname.clone();
                        footer = footer.child(
                            quiet_initial_avatar(aname, 19.0)
                                .tooltip(oarchat_tooltip(move || tip_name.clone())),
                        );
                    }
                    inner = inner.child(footer);

                    let inset_rail = view()
                        .absolute()
                        .left(px(4.0))
                        .top(px(10.0))
                        .bottom(px(10.0))
                        .w(px(2.5))
                        .rounded(px(R::FULL))
                        .bg(if is_sel {
                            P::accent()
                        } else {
                            P::transparent()
                        });

                    let mut card =
                        ui_pressable(&format!("issues-triage-item-{}", iss.key), move || {
                            st.select_triage_issue(id, single_pane);
                        })
                        .relative()
                        .w_full()
                        .rounded(px(10.0));
                    card = if is_sel {
                        card.border_1()
                            .border_color(P::line_strong())
                            .bg(P::surface())
                            .shadow_xs()
                    } else {
                        card.bg(P::transparent()).hover(|s| s.bg(row_hover_wash()))
                    };
                    card = card.child(inset_rail).child(inner);
                    col = col.child(card);
                }
                col
            });

            ui_col(0.0)
                .test_id("issues-triage-queue-pane")
                .w(move || {
                    let island_w = triage_island_width(store);
                    if island_w < 636.0 {
                        relative(1.0)
                    } else {
                        px(triage_queue_width_pt(island_w)).into()
                    }
                })
                .flex_shrink_0()
                .h_full()
                .min_h(px(0.0))
                .bg(P::subtle())
                .border_r_1()
                .border_color(move || {
                    if triage_island_width(store) < 636.0 {
                        P::transparent()
                    } else {
                        P::line()
                    }
                })
                .child(queue_header)
                .child(queue_controls)
                .child(
                    scroll()
                        .test_id("issues-triage-queue-scroll")
                        .flex_1()
                        .w_full()
                        .min_h(px(0.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(queue_list),
                )
        },
    );

    let am_ref_d = accept_more_ref;
    let ma_ref_d = more_actions_ref;
    let mg_ref_d = merge_ref;
    let sn_ref_d = snooze_ref;
    let dc_ref_d = decline_ref;
    let pr_ref_d = prio_ref;
    let as_ref_d = assign_ref;
    let cy_ref_d = cycle_ref;
    let pj_ref_d = proj_ref;
    let ch_ref_d = ch_ref;
    let lb_ref_d = labels_ref;

    let detail_pane = when(
        move || detail_visible.get(),
        move || {
            let am_r = am_ref_d;
            let ma_r = ma_ref_d;
            let mg_r = mg_ref_d;
            let sn_r = sn_ref_d;
            let dc_r = dc_ref_d;
            let pr_f = pr_ref_d;
            let as_f = as_ref_d;
            let cy_f = cy_ref_d;
            let pj_f = pj_ref_d;
            let ch_f = ch_ref_d;
            let lb_f = lb_ref_d;

            // 1. Unified 48pt (52pt touch) Top Decision Bar — pixel-aligned with Left Queue Header!
            let decision_bar = dynamic(move || {
                let vp = store.viewport.get();
                let bar_h = triage_top_bar_height(vp);
                let triage_items = filter_issues_for_desktop(store);
                if triage_items.is_empty() {
                    return view()
                        .test_id("issues-triage-decision-bar")
                        .flex_shrink_0()
                        .w_full()
                        .h(px(bar_h))
                        .border_b_1()
                        .border_color(P::line())
                        .bg(P::surface());
                }
                let sel_id = st
                    .selected_triage_id
                    .get()
                    .filter(|id| triage_items.iter().any(|i| i.id == *id))
                    .unwrap_or(triage_items[0].id);
                let cur_idx = triage_items
                    .iter()
                    .position(|i| i.id == sel_id)
                    .unwrap_or(0);
                let prev_id =
                    triage_items[(cur_idx + triage_items.len() - 1) % triage_items.len()].id;
                let next_id = triage_items[(cur_idx + 1) % triage_items.len()].id;
                let is_snoozed_item = triage_items
                    .iter()
                    .find(|i| i.id == sel_id)
                    .is_some_and(|i| is_issue_snoozed_triage(i, Utc::now()));
                let island_w = triage_island_width(store);
                let single_pane = island_w < 636.0;
                let queue_w = triage_queue_width_pt(island_w);
                let detail_w = if single_pane {
                    island_w
                } else {
                    (island_w - queue_w).max(320.0)
                };
                // Account for the single-pane Back button so toolbar controls NEVER collide.
                let effective_bar_w = detail_w - if single_pane { 86.0 } else { 0.0 };
                let compact_bar = effective_bar_w < 600.0;
                let tight_bar = effective_bar_w < 510.0;
                let btn_h = if vp.is_touch { 34.0 } else { 30.0 };

                let accept_lbl = if compact_bar {
                    store.tr("issuesTriageAcceptShort")
                } else {
                    store.tr("issuesTriageAcceptCycle")
                };
                let backlog_lbl = if compact_bar {
                    store.tr("issuesTriageBacklogShort")
                } else {
                    store.tr("issuesTriageMoveBacklog")
                };

                let mut left_actions = ui_row(if tight_bar { 4.0 } else { 6.0 })
                    .items_center()
                    .flex_1()
                    .min_w(px(0.0));

                if single_pane {
                    let back_lbl = store.tr_args(
                        "issuesTriageBackToQueue",
                        &[("n", &triage_items.len().to_string())],
                    );
                    let back_tip = back_lbl.clone();
                    let mut back_btn = ui_pressable("issues-triage-back-queue", move || {
                        st.triage_narrow_detail_open.set(false);
                    })
                    .flex_shrink_0()
                    .h(px(btn_h))
                    .px(px(if tight_bar { 7.0 } else { 9.0 }))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .tooltip(oarchat_tooltip(move || back_tip.clone()))
                    .child(tide_icon(I::ArrowLeft, 13.5, P::ink2()));
                    if !tight_bar {
                        back_btn = back_btn.child(ui_txt(
                            back_lbl,
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ));
                    }
                    left_actions = left_actions
                        .child(back_btn)
                        .child(view().w(px(1.0)).h(px(16.0)).bg(P::line()));
                }

                // Unified Seamless Split Primary CTA (`✓ Accept | ▾`) — SOLE Primary in viewport
                let split_primary = ui_row(0.0)
                    .flex_shrink_0()
                    .h(px(btn_h))
                    .rounded(px(R::SM))
                    .bg(P::brand_surface())
                    .overflow_hidden()
                    .items_center()
                    .child(
                        ui_pressable("issues-triage-accept", move || {
                            issues_api::triage_decide(store, sel_id, "accept_cycle");
                        })
                        .h_full()
                        .px(px(if tight_bar { 9.0 } else { 11.0 }))
                        .bg(P::transparent())
                        .hover(|s| s.bg(P::brand_surface_deep()))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .tooltip(oarchat_tooltip(move || {
                            format!("{} (E)", store.tr("issuesTriageAcceptCycle"))
                        }))
                        .child(tide_icon(I::Check, 13.5, P::on_brand()))
                        .child(ui_txt(
                            accept_lbl,
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::on_brand(),
                        )),
                    )
                    .child(
                        view()
                            .w(px(1.0))
                            .h(px(16.0))
                            .bg(P::on_brand())
                            .opacity(0.22_f32),
                    )
                    .child(
                        ui_pressable("issues-triage-accept-more", move || {
                            let cur = st.popover.get_untracked();
                            let target = IssuesPopover::TriageAcceptMore { issue_id: sel_id };
                            st.popover.set(if cur == target {
                                IssuesPopover::None
                            } else {
                                target
                            });
                        })
                        .element_ref(&am_r)
                        .w(px(if vp.is_touch { 30.0 } else { 24.0 }))
                        .h_full()
                        .bg(P::transparent())
                        .hover(|s| s.bg(P::brand_surface_deep()))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(
                            I::ChevronDown,
                            12.0,
                            P::on_brand(),
                        )),
                    );

                let backlog_btn = ui_pressable("issues-triage-backlog", move || {
                    issues_api::triage_decide(store, sel_id, "move_backlog");
                })
                .flex_shrink_0()
                .h(px(btn_h))
                .px(px(if tight_bar { 9.0 } else { 11.0 }))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_center()
                .tooltip(oarchat_tooltip(move || {
                    format!("{} (B)", store.tr("issuesTriageMoveBacklog"))
                }))
                .child(ui_txt(
                    backlog_lbl,
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink(),
                ));

                left_actions = left_actions.child(split_primary).child(backlog_btn);

                if is_snoozed_item {
                    left_actions = left_actions.child(oarchat_action_button(
                        "issues-triage-wake-btn",
                        Some(I::RotateCcw),
                        store.tr("issuesTriageWakeNow"),
                        V::Secondary,
                        vp,
                        true,
                        false,
                        false,
                        move || issues_api::wake_snoozed_triage(store, sel_id),
                    ));
                } else if compact_bar {
                    let mut more_btn = ui_pressable("issues-triage-more-actions", move || {
                        let cur = st.popover.get_untracked();
                        let target = IssuesPopover::TriageMoreActions { issue_id: sel_id };
                        st.popover.set(if cur == target {
                            IssuesPopover::None
                        } else {
                            target
                        });
                    })
                    .element_ref(&ma_r)
                    .flex_shrink_0()
                    .h(px(btn_h))
                    .px(px(if tight_bar { 8.0 } else { 9.0 }))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .hover(|s| s.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(4.0))
                    .tooltip(oarchat_tooltip(move || store.tr("issuesTriageMoreActions")))
                    .child(tide_icon(I::MoreHoriz, 15.0, P::ink2()));
                    if !tight_bar {
                        more_btn = more_btn.child(ui_txt(
                            store.tr("issuesTriageMoreActions"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        ));
                    }
                    left_actions = left_actions.child(more_btn);
                } else {
                    left_actions = left_actions
                        .child(view().w(px(1.0)).h(px(16.0)).mx(px(2.0)).bg(P::line()))
                        .child(
                            ui_pressable("issues-triage-merge", move || {
                                st.triage_merge_query.set(String::new());
                                st.popover.set(IssuesPopover::TriageMerge {
                                    issue_id: sel_id,
                                    anchor: IssuesPopoverAnchor::Triage,
                                });
                            })
                            .element_ref(&mg_r)
                            .flex_shrink_0()
                            .h(px(btn_h))
                            .px(px(8.0))
                            .rounded(px(R::SM))
                            .bg(P::transparent())
                            .hover(|s| s.bg(row_hover_wash()))
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .tooltip(oarchat_tooltip(move || {
                                format!("{} (M)", store.tr("issuesTriageMergeBtn"))
                            }))
                            .child(tide_icon(I::Link, 13.0, P::ink3()))
                            .child(ui_txt(
                                store.tr("issuesTriageMergeBtn"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )),
                        )
                        .child(
                            ui_pressable("issues-triage-snooze", move || {
                                st.popover.set(IssuesPopover::TriageSnooze {
                                    issue_id: sel_id,
                                    anchor: IssuesPopoverAnchor::Triage,
                                });
                            })
                            .element_ref(&sn_r)
                            .flex_shrink_0()
                            .h(px(btn_h))
                            .px(px(8.0))
                            .rounded(px(R::SM))
                            .bg(P::transparent())
                            .hover(|s| s.bg(row_hover_wash()))
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .tooltip(oarchat_tooltip(move || {
                                format!("{} (H)", store.tr("issuesTriageSnoozeBtn"))
                            }))
                            .child(tide_icon(I::Clock, 13.0, P::ink3()))
                            .child(ui_txt(
                                store.tr("issuesTriageSnoozeBtn"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )),
                        )
                        .child(
                            ui_pressable("issues-triage-decline", move || {
                                let cur = st.popover.get_untracked();
                                let target = IssuesPopover::TriageDecline { issue_id: sel_id };
                                st.popover.set(if cur == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                });
                            })
                            .element_ref(&dc_r)
                            .flex_shrink_0()
                            .h(px(btn_h))
                            .px(px(8.0))
                            .rounded(px(R::SM))
                            .bg(P::transparent())
                            .hover(|s| s.bg(P::red_soft()))
                            .flex_row()
                            .items_center()
                            .gap(px(4.5))
                            .tooltip(oarchat_tooltip(move || {
                                format!("{} (D)", store.tr("issuesTriageDeclineShort"))
                            }))
                            .child(tide_icon(I::Close, 13.0, P::red_text()))
                            .child(ui_txt(
                                store.tr("issuesTriageDeclineShort"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::red_text(),
                            )),
                        );
                }

                // Right Group: Inline `1 / N ↑ ↓` Stepper (Properties live inline on the canvas!)
                let step_btn_sz = if vp.is_touch { 30.0 } else { 24.0 };
                let right_group = ui_row(2.0)
                    .test_id("issues-triage-stepper")
                    .flex_shrink_0()
                    .items_center()
                    .child(view().px(px(4.0)).child(ui_txt(
                        store.tr_args(
                            "issuesTriageStepOf",
                            &[
                                ("cur", &(cur_idx + 1).to_string()),
                                ("total", &triage_items.len().to_string()),
                            ],
                        ),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::ink3(),
                    )))
                    .child(ui_icon_btn(
                        "issues-triage-prev-btn",
                        I::ChevronUp,
                        13.0,
                        step_btn_sz,
                        R::SM,
                        P::ink3(),
                        false,
                        move || st.select_triage_issue(prev_id, single_pane),
                    ))
                    .child(ui_icon_btn(
                        "issues-triage-next-btn",
                        I::ChevronDown,
                        13.0,
                        step_btn_sz,
                        R::SM,
                        P::ink3(),
                        false,
                        move || st.select_triage_issue(next_id, single_pane),
                    ));

                ui_row(6.0)
                    .test_id("issues-triage-decision-bar")
                    .flex_shrink_0()
                    .w_full()
                    .h(px(bar_h))
                    .px(px(if tight_bar { 10.0 } else { 16.0 }))
                    .border_b_1()
                    .border_color(P::line())
                    .bg(P::surface())
                    .items_center()
                    .justify_between()
                    .child(left_actions)
                    .child(right_group)
            });

            // 2. Main Editorial Reading Canvas (3-Column Quiet Precision v5 — Zero 4th Column!)
            // Centers a 720pt editorial column inside Column 3 with an always-accessible
            // 2-row Inline Triage Properties Bar directly beneath the title.
            let main_canvas_content = dynamic(move || {
                let triage_items = filter_issues_for_desktop(store);
                if triage_items.is_empty() {
                    return render_triage_empty_state(store);
                }
                let sel_id = st
                    .selected_triage_id
                    .get()
                    .filter(|id| triage_items.iter().any(|i| i.id == *id))
                    .unwrap_or(triage_items[0].id);
                let Some(active_item) = triage_items.iter().find(|i| i.id == sel_id).cloned()
                else {
                    return view();
                };
                let aid = active_item.id;
                let vp = store.viewport.get();
                let island_w = triage_island_width(store);
                let key_copy = active_item.key.clone();
                let title_for_edit = active_item.title.clone();
                let desc_for_edit = active_item.description.clone();
                let editing_title = st.triage_editing_title.get();
                let editing_desc = st.triage_editing_desc.get();
                let arrived = format_relative_short(store, active_item.created_at);
                let submitted_meta = if !active_item.creator_name.trim().is_empty() {
                    store.tr_args(
                        "issuesTriageSubmittedAt",
                        &[
                            ("name", active_item.creator_name.as_str()),
                            ("time", arrived.as_str()),
                        ],
                    )
                } else {
                    arrived
                };

                let meta_header = ui_row(8.0)
                    .w_full()
                    .items_center()
                    .flex_wrap()
                    .child(
                        ui_pressable("issues-triage-copy-key", move || {
                            copy_to_clipboard_with_toast(
                                store,
                                key_copy.clone(),
                                "issuesCopiedKey",
                            );
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .px(px(4.0))
                        .py(px(2.0))
                        .rounded(px(R::XS))
                        .hover(|s| s.bg(row_hover_wash()))
                        .child(ui_txt(
                            active_item.key.clone(),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink3(),
                        ))
                        .child(tide_icon(I::Copy, 11.0, P::ink4())),
                    )
                    .child(status_pill(store, &active_item.status))
                    .child(ui_txt("·", T::MICRO, FontWeight::NORMAL, P::ink4()))
                    .child(
                        ui_txt(submitted_meta, T::MICRO, FontWeight::NORMAL, P::ink3())
                            .test_id("issues-triage-submitted-meta"),
                    );

                let title_section = if editing_title {
                    ui_row(6.0)
                        .w_full()
                        .items_center()
                        .child(
                            oarchat_input(
                                "issues-triage-title-input",
                                st.triage_title_draft,
                                &store.tr("issuesTitlePlaceholder"),
                                vp,
                                false,
                            )
                            .on_submit(move |_: &str| {
                                let clean =
                                    st.triage_title_draft.get_untracked().trim().to_string();
                                st.triage_editing_title.set(false);
                                if !clean.is_empty() {
                                    issues_api::update_issue_fields(
                                        store,
                                        aid,
                                        UpdateIssueRequest {
                                            title: Some(clean),
                                            ..Default::default()
                                        },
                                        true,
                                    );
                                }
                            })
                            .flex_1(),
                        )
                        .child(oarchat_button(
                            "issues-triage-title-save",
                            store.tr("issuesSave"),
                            V::Secondary,
                            vp,
                            move || {
                                let clean =
                                    st.triage_title_draft.get_untracked().trim().to_string();
                                st.triage_editing_title.set(false);
                                if !clean.is_empty() {
                                    issues_api::update_issue_fields(
                                        store,
                                        aid,
                                        UpdateIssueRequest {
                                            title: Some(clean),
                                            ..Default::default()
                                        },
                                        true,
                                    );
                                }
                            },
                        ))
                        .child(ui_icon_btn(
                            "issues-triage-title-cancel",
                            I::Close,
                            13.0,
                            28.0,
                            R::SM,
                            P::ink3(),
                            false,
                            move || st.triage_editing_title.set(false),
                        ))
                } else {
                    ui_pressable("issues-triage-title-display", move || {
                        st.triage_title_draft.set(title_for_edit.clone());
                        st.triage_editing_title.set(true);
                    })
                    .w_full()
                    .px(px(4.0))
                    .py(px(3.0))
                    .rounded(px(R::SM))
                    .bg(P::transparent())
                    .hover(|s| s.bg(P::subtle()))
                    .child(ui_heading(
                        active_item.title.clone(),
                        T::TITLE_LG,
                        P::ink(),
                    ))
                };

                let h_pad = if island_w < 540.0 { 16.0 } else { 32.0 };
                let mut canvas = ui_col(20.0)
                    .w_full()
                    .max_w(px(720.0))
                    .px(px(h_pad))
                    .pt(px(24.0))
                    .pb(px(64.0))
                    .child(ui_col(8.0).w_full().child(meta_header).child(title_section));

                // Always-visible 2-Row Inline Triage Properties Bar (eliminates the cramped 4th column!)
                {
                    let chip_h = if vp.is_touch { 32.0 } else { 28.0 };
                    let cyc_muted = active_item.cycle_name.is_none();
                    let cyc_lbl = active_item
                        .cycle_name
                        .clone()
                        .unwrap_or_else(|| store.tr("issuesNoCycle"));
                    let proj_opt = active_item.project_id.and_then(|pid| {
                        st.projects
                            .with(|ps| ps.iter().find(|p| p.id == pid).map(|p| p.name.clone()))
                    });
                    let proj_muted = proj_opt.is_none();
                    let proj_lbl = proj_opt.unwrap_or_else(|| store.tr("issuesNoProject"));
                    let ch_muted = active_item.channel_name.is_none();
                    let ch_lbl = active_item
                        .channel_name
                        .clone()
                        .unwrap_or_else(|| store.tr("issuesTriageNoChannel"));

                    let prio_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Priority {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });
                    let assign_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Assignee {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });
                    let cycle_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Cycle {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });
                    let proj_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Project {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });
                    let ch_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Channel {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });
                    let labels_open = computed(move || {
                        matches!(
                            st.popover.get(),
                            IssuesPopover::Labels {
                                anchor: IssuesPopoverAnchor::Triage,
                                ..
                            }
                        )
                    });

                    let make_flow_chip =
                        |id: &str,
                         anchor: &ElementRef,
                         is_open: Memo<bool>,
                         inner: View,
                         on_press: Box<dyn Fn()>| {
                            ui_pressable(id, on_press)
                                .element_ref(anchor)
                                .flex_shrink_0()
                                .h(px(chip_h))
                                .px(px(9.0))
                                .rounded(px(R::SM))
                                .border_1()
                                .bg(move || {
                                    if is_open.get() {
                                        P::accent_soft()
                                    } else {
                                        P::surface()
                                    }
                                })
                                .border_color(move || {
                                    if is_open.get() {
                                        P::accent()
                                    } else {
                                        P::line()
                                    }
                                })
                                .hover(move |s| {
                                    if is_open.get_untracked() {
                                        s.bg(P::accent_soft()).border_color(P::accent())
                                    } else {
                                        s.bg(P::subtle()).border_color(P::line_strong())
                                    }
                                })
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(inner)
                        };

                    let assignee_chip_inner = if let Some(ref aname) = active_item.assignee_name {
                        ui_row(5.0)
                            .items_center()
                            .child(quiet_initial_avatar(aname, 17.0))
                            .child(
                                ui_txt(aname.clone(), T::CAPTION, FontWeight::MEDIUM, P::ink())
                                    .max_w(px(136.0))
                                    .truncate(),
                            )
                    } else {
                        ui_row(4.5)
                            .items_center()
                            .child(tide_icon(I::User, 12.0, P::ink4()))
                            .child(ui_txt(
                                store.tr("issuesUnassigned"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            ))
                    };

                    let props_row = ui_row(6.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .child(make_flow_chip(
                            "issues-triage-inline-prio",
                            &pr_f,
                            prio_open,
                            ui_row(5.0)
                                .items_center()
                                .child(ui_txt(
                                    store.tr("issuesPropPriority"),
                                    T::MICRO,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                ))
                                .child(priority_signal_icon(&active_item.priority))
                                .child(ui_txt(
                                    store.tr(priority_label_key(&active_item.priority)),
                                    T::CAPTION,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                )),
                            Box::new(move || {
                                let target = IssuesPopover::Priority {
                                    target_ids: vec![aid],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Triage,
                                };
                                let next = if st.popover.get_untracked() == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                };
                                st.popover.set(next);
                            }),
                        ))
                        .child(make_flow_chip(
                            "issues-triage-inline-assign",
                            &as_f,
                            assign_open,
                            assignee_chip_inner,
                            Box::new(move || {
                                let target = IssuesPopover::Assignee {
                                    target_ids: vec![aid],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Triage,
                                };
                                let next = if st.popover.get_untracked() == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                };
                                st.popover.set(next);
                            }),
                        ))
                        .child(make_flow_chip(
                            "issues-triage-inline-cycle",
                            &cy_f,
                            cycle_open,
                            ui_row(4.5)
                                .items_center()
                                .child(tide_icon(
                                    I::RefreshCw,
                                    12.0,
                                    if cyc_muted { P::ink4() } else { P::ink3() },
                                ))
                                .child(
                                    ui_txt(
                                        cyc_lbl,
                                        T::CAPTION,
                                        if cyc_muted {
                                            FontWeight::NORMAL
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        if cyc_muted { P::ink3() } else { P::ink() },
                                    )
                                    .max_w(px(172.0))
                                    .truncate(),
                                ),
                            Box::new(move || {
                                let target = IssuesPopover::Cycle {
                                    target_ids: vec![aid],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Triage,
                                };
                                let next = if st.popover.get_untracked() == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                };
                                st.popover.set(next);
                            }),
                        ))
                        .child(make_flow_chip(
                            "issues-triage-inline-project",
                            &pj_f,
                            proj_open,
                            ui_row(4.5)
                                .items_center()
                                .child(tide_icon(
                                    I::Layers,
                                    12.0,
                                    if proj_muted { P::ink4() } else { P::ink3() },
                                ))
                                .child(
                                    ui_txt(
                                        proj_lbl,
                                        T::CAPTION,
                                        if proj_muted {
                                            FontWeight::NORMAL
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        if proj_muted { P::ink3() } else { P::ink() },
                                    )
                                    .test_id("issues-triage-prop-project-val")
                                    .max_w(px(240.0))
                                    .truncate(),
                                ),
                            Box::new(move || {
                                let target = IssuesPopover::Project {
                                    target_ids: vec![aid],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Triage,
                                };
                                let next = if st.popover.get_untracked() == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                };
                                st.popover.set(next);
                            }),
                        ))
                        .child(make_flow_chip(
                            "issues-triage-inline-channel",
                            &ch_f,
                            ch_open,
                            ui_row(4.0)
                                .items_center()
                                .child(tide_icon(
                                    I::Hash,
                                    12.0,
                                    if ch_muted { P::ink4() } else { P::ink3() },
                                ))
                                .child(
                                    ui_txt(
                                        ch_lbl,
                                        T::CAPTION,
                                        if ch_muted {
                                            FontWeight::NORMAL
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        if ch_muted { P::ink3() } else { P::ink() },
                                    )
                                    .max_w(px(164.0))
                                    .truncate(),
                                ),
                            Box::new(move || {
                                let target = IssuesPopover::Channel {
                                    target_ids: vec![aid],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Triage,
                                };
                                let next = if st.popover.get_untracked() == target {
                                    IssuesPopover::None
                                } else {
                                    target
                                };
                                st.popover.set(next);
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
                    if active_item.labels.is_empty() {
                        tags_row = tags_row.child(ui_txt(
                            store.tr("issuesTriageNoLabels"),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink4(),
                        ));
                    } else {
                        for lb in &active_item.labels {
                            let lb_rm = lb.clone();
                            tags_row = tags_row.child(quiet_label_chip_removable(
                                store,
                                lb,
                                format!("issues-triage-rm-lbl-{lb}"),
                                move || issues_api::toggle_issue_label(store, aid, &lb_rm),
                            ));
                        }
                    }
                    let edit_labels_btn = ui_pressable("issues-triage-inline-labels", move || {
                        let target = IssuesPopover::Labels {
                            target_ids: vec![aid],
                            for_create: false,
                            anchor: IssuesPopoverAnchor::Triage,
                        };
                        let next = if st.popover.get_untracked() == target {
                            IssuesPopover::None
                        } else {
                            st.label_picker_query.set(String::new());
                            target
                        };
                        st.popover.set(next);
                    })
                    .element_ref(&lb_f)
                    .flex_shrink_0()
                    .h(px(22.0))
                    .px(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(move || {
                        if labels_open.get() {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        }
                    })
                    .hover(|s| s.bg(P::accent_soft()))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        format!("+ {}", store.tr("issuesTriageEditLabels")),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::accent(),
                    ));
                    tags_row = tags_row.child(edit_labels_btn);

                    canvas = canvas.child(
                        ui_col(8.0)
                            .test_id("issues-triage-props-flow")
                            .w_full()
                            .px(px(12.0))
                            .py(px(10.0))
                            .rounded(px(R::MD))
                            .bg(P::sheet_bg())
                            .border_1()
                            .border_color(P::line())
                            .child(props_row)
                            .child(tags_row),
                    );
                }

                // Live OarChat Ecosystem Source Card with Borderless Ghost Jump Link
                if let Some(ref src) = active_item.source_type {
                    let (bar_col, jump_key) = match src.as_str() {
                        "beacon" => (P::red(), "issuesTriageOpenSourceBeacon"),
                        "support" => (P::amber(), "issuesTriageOpenSourceSupport"),
                        _ => (P::accent(), "issuesTriageOpenSourceChat"),
                    };
                    let can_jump = match src.as_str() {
                        "beacon" | "support" => true,
                        _ => active_item.channel_id.is_some(),
                    };
                    let iss_for_jump = active_item.clone();
                    let mut src_top = ui_row(8.0).w_full().items_center().justify_between().child(
                        source_badge(store, src, active_item.source_label.as_deref())
                            .test_id("issues-triage-detail-source-badge"),
                    );
                    if can_jump {
                        src_top = src_top.child(
                            ui_pressable("issues-triage-jump-source", move || {
                                jump_to_issue_source(store, &iss_for_jump);
                            })
                            .flex_shrink_0()
                            .flex_row()
                            .items_center()
                            .gap(px(4.0))
                            .px(px(7.0))
                            .py(px(3.0))
                            .rounded(px(R::SM))
                            .bg(P::transparent())
                            .hover(|s| s.bg(P::accent_soft()))
                            .child(ui_txt(
                                store.tr(jump_key),
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::accent(),
                            ))
                            .child(tide_icon(
                                I::ArrowUpRight,
                                11.5,
                                P::accent(),
                            )),
                        );
                    }
                    let mut src_inner = ui_col(8.0)
                        .w_full()
                        .pl(px(15.0))
                        .pr(px(12.0))
                        .py(px(12.0))
                        .child(src_top);
                    if let Some(ref q) = active_item.source_quote
                        && !q.trim().is_empty()
                    {
                        src_inner = src_inner.child(ui_txt(
                            q.clone(),
                            T::BODY_DESKTOP,
                            FontWeight::NORMAL,
                            P::ink2(),
                        ));
                    }
                    canvas = canvas.child(
                        view()
                            .test_id("issues-triage-source-card")
                            .relative()
                            .w_full()
                            .rounded(px(R::MD))
                            .bg(P::subtle())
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
                            .child(src_inner),
                    );
                }

                // Calm Duplicate Similarity Card (neutral ceramic tone, zero screaming yellow!)
                if let Some((dup_id, dup_key, dup_title)) =
                    find_similar_issue_for_triage(store, &active_item)
                {
                    let dup_key_merge = dup_key.clone();
                    canvas = canvas.child(
                        ui_row(10.0)
                            .test_id("issues-triage-dup-banner")
                            .w_full()
                            .px(px(12.0))
                            .py(px(9.0))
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
                                    .child(tide_icon(I::Sparkles, 13.5, P::accent()))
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
                                ui_pressable("issues-triage-dup-merge", move || {
                                    issues_api::triage_decide_ext(
                                        store,
                                        aid,
                                        "merge_duplicate",
                                        None,
                                        Some((dup_id, dup_key_merge.clone())),
                                        None,
                                        None,
                                    );
                                })
                                .flex_shrink_0()
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(R::SM))
                                .bg(P::transparent())
                                .hover(|s| s.bg(P::accent_soft()))
                                .child(ui_txt(
                                    store.tr("issuesTriageDupMergeOneClick"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                            ),
                    );
                }

                // Borderless Editorial Description (Linear prose canvas — zero white form box!)
                let desc_section = ui_col(6.0)
                    .w_full()
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(ui_eyebrow(store.tr("issuesTriageDescHeading"), P::ink4()))
                            .child(if !editing_desc {
                                let d_clone = desc_for_edit.clone();
                                ui_pressable("issues-triage-desc-edit-btn", move || {
                                    st.triage_desc_draft.set(d_clone.clone());
                                    st.triage_editing_desc.set(true);
                                })
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(R::XS))
                                .bg(P::transparent())
                                .hover(|s| s.bg(row_hover_wash()))
                                .child(ui_txt(
                                    store.tr("issuesEditDesc"),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                ))
                            } else {
                                view()
                            }),
                    )
                    .child(if editing_desc {
                        ui_col(8.0)
                            .w_full()
                            .child(
                                oarchat_textarea(
                                    "issues-triage-desc-input",
                                    st.triage_desc_draft,
                                    &store.tr("issuesDescPlaceholder"),
                                    vp,
                                    84.0,
                                    220.0,
                                )
                                .w_full(),
                            )
                            .child(
                                ui_row(6.0)
                                    .justify_end()
                                    .child(oarchat_button(
                                        "issues-triage-desc-cancel",
                                        store.tr("cancel"),
                                        V::Ghost,
                                        vp,
                                        move || st.triage_editing_desc.set(false),
                                    ))
                                    .child(oarchat_button(
                                        "issues-triage-desc-save",
                                        store.tr("issuesSave"),
                                        V::Secondary,
                                        vp,
                                        move || {
                                            let next = st.triage_desc_draft.get_untracked();
                                            st.triage_editing_desc.set(false);
                                            issues_api::update_issue_fields(
                                                store,
                                                aid,
                                                UpdateIssueRequest {
                                                    description: Some(next),
                                                    ..Default::default()
                                                },
                                                true,
                                            );
                                        },
                                    )),
                            )
                    } else {
                        let d_click = desc_for_edit.clone();
                        let has_desc = !active_item.description.trim().is_empty();
                        ui_pressable("issues-triage-desc-display", move || {
                            st.triage_desc_draft.set(d_click.clone());
                            st.triage_editing_desc.set(true);
                        })
                        .w_full()
                        .px(px(6.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(P::transparent())
                        .hover(|s| s.bg(P::subtle()))
                        .child(ui_txt(
                            if has_desc {
                                active_item.description.clone()
                            } else {
                                store.tr("issuesTriageDescEmpty")
                            },
                            T::BODY_DESKTOP,
                            FontWeight::NORMAL,
                            if has_desc { P::ink() } else { P::ink4() },
                        ))
                    });
                canvas = canvas.child(desc_section);

                // Unified Quiet Precision Activity Timeline + Single-Border Multiline Composer
                let act_col = ui_col(12.0)
                    .w_full()
                    .child(issues_activity_section(
                        store,
                        aid,
                        ActivitySurfaceMode::DesktopCanvas,
                    ))
                    .child(issues_comment_composer(
                        store,
                        Some(aid),
                        st.triage_comment_draft,
                        "issues-triage-note-input",
                        "issues-triage-note-send",
                        "issuesTriageNotePlaceholder",
                        ActivitySurfaceMode::DesktopCanvas,
                    ));

                ui_col(0.0)
                    .w_full()
                    .items_center()
                    .child(canvas.child(act_col))
            });

            ui_col(0.0)
                .test_id("issues-triage-detail-pane")
                .relative()
                .flex_1()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .h_full()
                .bg(P::surface())
                .child(decision_bar)
                .child(
                    scroll()
                        .test_id("issues-triage-detail-scroll")
                        .flex_1()
                        .w_full()
                        .min_w(px(0.0))
                        .min_h(px(0.0))
                        .h_full()
                        .bounces(false)
                        .oarchat_vertical_scroll(true)
                        .child(main_canvas_content),
                )
        },
    );

    // Floating Undo Pill whenever recent triage decisions can be undone
    let undo_bar = when(
        move || !st.triage_undo_stack.with(Vec::is_empty),
        move || {
            let vp = store.viewport.get_untracked();
            let pill = ui_row(8.0)
                .test_id("issues-triage-undo-bar")
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .items_center()
                .child(tide_icon(I::RotateCcw, 13.0, P::accent()))
                .child(dynamic(move || {
                    let last_key = st
                        .triage_undo_stack
                        .with(|s| s.last().map(|e| e.issue.key.clone()).unwrap_or_default());
                    ui_txt(last_key, T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                }))
                .child(oarchat_button(
                    "issues-triage-undo-btn",
                    store.tr("issuesTriageUndo"),
                    V::Secondary,
                    vp,
                    move || issues_api::undo_last_triage(store),
                ));
            view()
                .absolute()
                .right(px(16.0))
                .bottom(px(16.0))
                .pointer_events(PointerEvents::BoxNone)
                .child(enter_floating_pill(pill, vp.reduce_motion))
        },
    );

    ui_row(0.0)
        .test_id("issues-triage-root")
        .relative()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(queue_pane)
        .child(detail_pane)
        .child(undo_bar)
        .child(triage_menus_host)
}

fn render_active_cycle_view(store: ClientStore) -> View {
    if store.is_workspace_guest() {
        return render_guest_rbac_gate(store);
    }
    let st = store.issues;
    let collapsed = st.cycle_summary_collapsed.get();

    let insights_panel = if collapsed {
        view()
    } else {
        let items = filter_issues_for_desktop(store);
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
        let active = in_prog + in_rev;
        let todo_cnt = items
            .iter()
            .filter(|i| i.status == ISSUE_STATUS_TODO)
            .count();
        let urgent_todo = items
            .iter()
            .filter(|i| i.status == ISSUE_STATUS_TODO && i.priority == ISSUE_PRIORITY_URGENT)
            .count();
        let pct = (done * 100).checked_div(total).unwrap_or(0);
        let cycle_meta = resolved_active_cycle(store);
        let points = cycle_meta
            .as_ref()
            .map(|c| c.burnup_points.clone())
            .unwrap_or_default();
        let island_w = triage_island_width(store);
        let wide_insights = island_w >= 820.0;

        let stat_cell = |dot_col: Option<AdaptiveColor>,
                         label: String,
                         value: String,
                         val_col: AdaptiveColor,
                         sub: Option<String>| {
            let mut k_row = ui_row(5.0).items_center();
            if let Some(dc) = dot_col {
                k_row = k_row.child(
                    view()
                        .flex_shrink_0()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(dc),
                );
            }
            k_row = k_row.child(ui_txt(label, T::MICRO, FontWeight::MEDIUM, P::ink3()));
            let mut col = ui_col(2.0).flex_1().min_w(px(0.0)).child(k_row).child(
                text(value)
                    .font_family(F::MONO)
                    .text_size(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(val_col),
            );
            if let Some(s) = sub {
                col = col.child(ui_txt(s, 10.5, FontWeight::NORMAL, P::ink4()).truncate());
            }
            col
        };

        let metrics_grid = ui_col(10.0)
            .child(
                ui_row(14.0)
                    .w_full()
                    .child(stat_cell(
                        None,
                        store.tr("issuesKpiScope"),
                        total.to_string(),
                        P::ink(),
                        cycle_meta.as_ref().map(|c| {
                            format!(
                                "{} — {}",
                                c.starts_at.format("%m/%d"),
                                c.ends_at.format("%m/%d")
                            )
                        }),
                    ))
                    .child(stat_cell(
                        Some(P::green()),
                        store.tr("issuesKpiDone"),
                        format!("{done} · {pct}%"),
                        P::green_text(),
                        None,
                    )),
            )
            .child(
                ui_row(14.0)
                    .w_full()
                    .child(stat_cell(
                        Some(P::accent()),
                        store.tr("issuesKpiActive"),
                        active.to_string(),
                        P::accent(),
                        Some(store.tr_args(
                            "issuesCycleStatActiveSplit",
                            &[("prog", &in_prog.to_string()), ("rev", &in_rev.to_string())],
                        )),
                    ))
                    .child(stat_cell(
                        Some(P::ink4()),
                        store.tr("issuesCycleStatTodo"),
                        todo_cnt.to_string(),
                        P::ink(),
                        (urgent_todo > 0).then(|| {
                            store.tr_args(
                                "issuesCycleStatUrgentNote",
                                &[("n", &urgent_todo.to_string())],
                            )
                        }),
                    )),
            );

        let legend_item = |color: AdaptiveColor, label: String| {
            ui_row(4.5)
                .items_center()
                .child(view().w(px(10.0)).h(px(2.5)).rounded(px(R::FULL)).bg(color))
                .child(ui_txt(label, 10.5, FontWeight::NORMAL, P::ink3()))
        };

        let chart_section = ui_col(6.0)
            .flex_1()
            .min_w(px(0.0))
            .child(
                ui_row(10.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(ui_txt(
                        store.tr("issuesCycleBurnup"),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(
                        ui_row(10.0)
                            .items_center()
                            .flex_wrap()
                            .child(legend_item(P::ink3(), store.tr("issuesCycleLegendScope")))
                            .child(legend_item(P::ink4(), store.tr("issuesCycleLegendIdeal")))
                            .child(legend_item(
                                P::accent(),
                                store.tr("issuesCycleLegendActive"),
                            ))
                            .child(legend_item(P::green(), store.tr("issuesCycleLegendDone"))),
                    ),
            )
            .child(render_cycle_burnup_svg(&points, 88.0));

        let card_body = if wide_insights {
            ui_row(18.0)
                .w_full()
                .items_center()
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(268.0))
                        .pr(px(16.0))
                        .border_r_1()
                        .border_color(P::line())
                        .child(metrics_grid),
                )
                .child(chart_section)
        } else {
            ui_col(12.0)
                .w_full()
                .child(metrics_grid)
                .child(ui_divider())
                .child(chart_section)
        };

        view()
            .test_id("issues-cycle-insights")
            .flex_shrink_0()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .child(
                ui_card(14.0, R::MD)
                    .w_full()
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(card_body),
            )
    };

    if st.view_mode.get() == IssuesViewMode::Board {
        ui_col(0.0)
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .child(insights_panel)
            .child(
                view()
                    .flex_1()
                    .w_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .child(render_kanban_board(store)),
            )
    } else {
        view().size_full().min_w(px(0.0)).min_h(px(0.0)).child(
            scroll()
                .size_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(
                    ui_col(0.0)
                        .w_full()
                        .child(insights_panel)
                        .child(render_grouped_list_content(store)),
                ),
        )
    }
}

fn render_projects_view(store: ClientStore) -> View {
    if store.is_workspace_guest() {
        return render_guest_rbac_gate(store);
    }
    render_desktop_projects_view(store)
}

fn render_right_inspector(store: ClientStore, issue_id: Uuid) -> View {
    let st = store.issues;
    let vp_now = store.viewport.get_untracked();
    if st
        .issues
        .with_untracked(|list| !list.iter().any(|i| i.id == issue_id))
    {
        return view();
    }

    // Stably mounted property row anchors: editing status/priority/subtasks/labels/comments
    // NEVER tears down the Inspector shell, scroll position, input focus, or anchored menus.
    let status_ref = element_ref();
    let prio_ref = element_ref();
    let assign_ref = element_ref();
    let cycle_ref = element_ref();
    let proj_ref = element_ref();
    let ch_ref = element_ref();
    let labels_ref = element_ref();
    let labels_open_sig = signal(false);
    effect(move || {
        let is_open = matches!(
            st.popover.get(),
            IssuesPopover::Labels {
                ref target_ids,
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            } if target_ids.as_slice() == [issue_id]
        );
        if labels_open_sig.get_untracked() != is_open {
            labels_open_sig.set(is_open);
        }
    });
    let labels_anim_guard = PopoverAnimGuard::<()>::from_bool(labels_open_sig);

    let top_bar = ui_row(8.0)
        .flex_shrink_0()
        .w_full()
        .h(px(48.0))
        .px(px(14.0))
        .items_center()
        .justify_between()
        .border_b_1()
        .border_color(P::line())
        .child(
            ui_pressable("issues-insp-copy-key", move || {
                let key_copy = st.issues.with_untracked(|l| {
                    l.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.key.clone())
                        .unwrap_or_default()
                });
                if !key_copy.is_empty() {
                    copy_to_clipboard_with_toast(store, key_copy, "issuesCopiedKey");
                }
            })
            .flex_row()
            .items_center()
            .gap(px(6.0))
            .px(px(6.0))
            .py(px(3.0))
            .rounded(px(R::XS))
            .hover(|s| s.bg(P::subtle()))
            .child(dynamic(move || {
                let k = st.issues.with(|l| {
                    l.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.key.clone())
                        .unwrap_or_default()
                });
                ui_txt(k, T::CAPTION, FontWeight::SEMIBOLD, P::ink2())
            }))
            .child(tide_icon(I::Copy, 11.0, P::ink3())),
        )
        .child(
            ui_row(4.0)
                .items_center()
                .child(ui_icon_btn(
                    "issues-insp-delete",
                    I::Trash,
                    14.0,
                    28.0,
                    R::SM,
                    P::red_text(),
                    false,
                    move || {
                        let key_del = st.issues.with_untracked(|l| {
                            l.iter()
                                .find(|i| i.id == issue_id)
                                .map(|i| i.key.clone())
                                .unwrap_or_default()
                        });
                        st.modal.set(IssuesModal::ConfirmDelete {
                            issue_ids: vec![issue_id],
                            key_hint: key_del,
                        });
                    },
                ))
                .child(ui_icon_btn(
                    "issues-insp-close",
                    I::Close,
                    14.0,
                    28.0,
                    R::SM,
                    P::ink3(),
                    false,
                    move || st.inspector_open.set(false),
                )),
        );

    // Inline editable title (Enter or Save button commits)
    let title_input = oarchat_input(
        "issues-insp-title",
        st.inspector_title_draft,
        &store.tr("issuesTitlePlaceholder"),
        vp_now,
        false,
    )
    .on_submit(move |_: &str| {
        let next_t = st.inspector_title_draft.get_untracked().trim().to_string();
        if !next_t.is_empty() {
            issues_api::update_issue_fields(
                store,
                issue_id,
                UpdateIssueRequest {
                    title: Some(next_t),
                    ..Default::default()
                },
                true,
            );
        }
    })
    .w_full();
    let title_save_row = ui_row(6.0)
        .w_full()
        .items_center()
        .child(title_input)
        .child(ui_icon_btn(
            "issues-insp-title-save",
            I::Check,
            13.0,
            30.0,
            R::SM,
            P::accent(),
            true,
            move || {
                let next_t = st.inspector_title_draft.get_untracked().trim().to_string();
                if !next_t.is_empty() {
                    issues_api::update_issue_fields(
                        store,
                        issue_id,
                        UpdateIssueRequest {
                            title: Some(next_t),
                            ..Default::default()
                        },
                        true,
                    );
                }
            },
        ));

    let toggle_insp_pop = move |target: IssuesPopover| {
        if st.popover.get_untracked() == target {
            st.dismiss_popovers();
        } else {
            st.popover.set(target);
        }
    };

    let prop_row = move |id: &str,
                         label_key: &str,
                         anchor: &ElementRef,
                         val_view: AnyElement,
                         pop: IssuesPopover| {
        ui_pressable(id, move || toggle_insp_pop(pop.clone()))
            .element_ref(anchor)
            .w_full()
            .h(px(34.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .flex_row()
            .items_center()
            .justify_between()
            .hover(|s| s.bg(P::subtle()))
            .child(ui_txt(
                store.tr(label_key),
                T::CAPTION,
                FontWeight::MEDIUM,
                P::ink3(),
            ))
            .child(val_view)
    };

    // Out-of-flow portal host mounted on the Inspector shell so property rows keep strictly
    // 2 children (`label` + `value`) under `justify_between()` with zero layout jump on open.
    let inspector_menus_host = view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || {
                matches!(
                    st.popover.get(),
                    IssuesPopover::Status {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Priority {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Assignee {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Cycle {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Project {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Channel {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    } | IssuesPopover::Labels {
                        anchor: IssuesPopoverAnchor::Inspector,
                        ..
                    }
                )
            },
            move || {
                dynamic(move || {
                    let pop = st.popover.get();
                    let (anchor, skip) = match &pop {
                        IssuesPopover::Status {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&status_ref, false),
                        IssuesPopover::Priority {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&prio_ref, false),
                        IssuesPopover::Assignee {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&assign_ref, false),
                        IssuesPopover::Cycle {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&cycle_ref, false),
                        IssuesPopover::Project {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&proj_ref, false),
                        IssuesPopover::Channel {
                            anchor: IssuesPopoverAnchor::Inspector,
                            ..
                        } => (&ch_ref, false),
                        IssuesPopover::Labels {
                            target_ids,
                            for_create: false,
                            anchor: IssuesPopoverAnchor::Inspector,
                        } if target_ids.as_slice() == [issue_id] => {
                            (&labels_ref, labels_anim_guard.skip_enter(()))
                        }
                        _ => return view().into_element(),
                    };
                    render_anchored_issues_menu(
                        store,
                        anchor,
                        Placement::Bottom,
                        Align::End,
                        pop,
                        skip,
                    )
                    .into_element()
                })
            },
        ));

    let props_box = ui_col(2.0)
        .w_full()
        .child(prop_row(
            "issues-prop-status",
            "issuesPropStatus",
            &status_ref,
            dynamic(move || {
                let s = st.issues.with(|l| {
                    l.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.status.clone())
                        .unwrap_or_else(|| ISSUE_STATUS_TODO.into())
                });
                status_pill(store, &s)
            }),
            IssuesPopover::Status {
                target_ids: vec![issue_id],
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            },
        ))
        .child(prop_row(
            "issues-prop-priority",
            "issuesPropPriority",
            &prio_ref,
            dynamic(move || {
                let p = st.issues.with(|l| {
                    l.iter()
                        .find(|i| i.id == issue_id)
                        .map(|i| i.priority.clone())
                        .unwrap_or_else(|| ISSUE_PRIORITY_HIGH.into())
                });
                priority_pill(store, &p)
            }),
            IssuesPopover::Priority {
                target_ids: vec![issue_id],
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            },
        ))
        .child(prop_row(
            "issues-prop-assignee",
            "issuesPropAssignee",
            &assign_ref,
            dynamic(move || {
                let name = st
                    .issues
                    .with(|l| {
                        l.iter()
                            .find(|i| i.id == issue_id)
                            .and_then(|i| i.assignee_name.clone())
                    })
                    .unwrap_or_else(|| store.tr("issuesUnassigned"));
                ui_txt(name, T::CAPTION, FontWeight::MEDIUM, P::ink())
            }),
            IssuesPopover::Assignee {
                target_ids: vec![issue_id],
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            },
        ))
        .child(prop_row(
            "issues-prop-cycle",
            "issuesPropCycle",
            &cycle_ref,
            dynamic(move || {
                let name = st
                    .issues
                    .with(|l| {
                        l.iter()
                            .find(|i| i.id == issue_id)
                            .and_then(|i| i.cycle_name.clone())
                    })
                    .unwrap_or_else(|| store.tr("issuesNoCycle"));
                ui_txt(name, T::CAPTION, FontWeight::MEDIUM, P::ink2())
            }),
            IssuesPopover::Cycle {
                target_ids: vec![issue_id],
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            },
        ))
        .child(when(
            move || !store.is_workspace_guest(),
            move || {
                prop_row(
                    "issues-prop-project",
                    "issuesPropProject",
                    &proj_ref,
                    dynamic(move || {
                        let pid = st.issues.with(|l| {
                            l.iter()
                                .find(|i| i.id == issue_id)
                                .and_then(|i| i.project_id)
                        });
                        let pname = pid
                            .and_then(|id| {
                                st.projects.with(|ps| {
                                    ps.iter().find(|p| p.id == id).map(|p| p.name.clone())
                                })
                            })
                            .unwrap_or_else(|| store.tr("issuesNoProject"));
                        ui_txt(pname, T::CAPTION, FontWeight::MEDIUM, P::ink2())
                    }),
                    IssuesPopover::Project {
                        target_ids: vec![issue_id],
                        for_create: false,
                        anchor: IssuesPopoverAnchor::Inspector,
                    },
                )
            },
        ))
        .child(prop_row(
            "issues-prop-channel",
            "issuesPropChannel",
            &ch_ref,
            dynamic(move || {
                let cname = st
                    .issues
                    .with(|l| {
                        l.iter()
                            .find(|i| i.id == issue_id)
                            .and_then(|i| i.channel_name.clone())
                    })
                    .map(|c| format!("#{c}"))
                    .unwrap_or_else(|| "-".to_string());
                ui_txt(cname, T::CAPTION, FontWeight::MEDIUM, P::ink2())
            }),
            IssuesPopover::Channel {
                target_ids: vec![issue_id],
                for_create: false,
                anchor: IssuesPopoverAnchor::Inspector,
            },
        ))
        .child(
            ui_row(8.0)
                .test_id("issues-prop-labels-row")
                .w_full()
                .min_h(px(34.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(R::SM))
                .items_start()
                .justify_between()
                .child(view().flex_shrink_0().pt(px(3.0)).child(ui_txt(
                    store.tr("issuesPropLabels"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )))
                .child(
                    ui_row(4.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .flex_wrap()
                        .justify_end()
                        .items_center()
                        .child(dynamic(move || {
                            let labels = st.issues.with(|l| {
                                l.iter()
                                    .find(|i| i.id == issue_id)
                                    .map(|i| i.labels.clone())
                                    .unwrap_or_default()
                            });
                            let mut chips = ui_row(4.0).flex_wrap().justify_end().items_center();
                            for lb in &labels {
                                let lb_rm = lb.clone();
                                chips = chips.child(quiet_label_chip_removable(
                                    store,
                                    lb,
                                    format!("issues-insp-rm-lbl-{lb}"),
                                    move || issues_api::toggle_issue_label(store, issue_id, &lb_rm),
                                ));
                            }
                            chips
                        }))
                        .child(
                            ui_pressable("issues-prop-labels", move || {
                                st.label_picker_query.set(String::new());
                                toggle_insp_pop(IssuesPopover::Labels {
                                    target_ids: vec![issue_id],
                                    for_create: false,
                                    anchor: IssuesPopoverAnchor::Inspector,
                                });
                            })
                            .element_ref(&labels_ref)
                            .flex_shrink_0()
                            .h(px(22.0))
                            .px(px(8.0))
                            .rounded(px(R::FULL))
                            .border_1()
                            .bg(move || {
                                if labels_open_sig.get() {
                                    P::accent_soft()
                                } else {
                                    P::subtle()
                                }
                            })
                            .border_color(move || {
                                if labels_open_sig.get() {
                                    P::accent_border()
                                } else {
                                    P::line()
                                }
                            })
                            .hover(|s| s.bg(P::accent_soft()).border_color(P::accent_border()))
                            .items_center()
                            .justify_center()
                            .child(ui_txt(
                                format!("+ {}", store.tr("issuesPropLabels")),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )),
                        ),
                ),
        );

    // Reactive Sub-issues list + stably mounted inline add input
    let subs_list = dynamic(move || {
        let subtasks = st.issues.with(|l| {
            l.iter()
                .find(|i| i.id == issue_id)
                .map(|i| i.subtasks.clone())
                .unwrap_or_default()
        });
        let sub_done = subtasks.iter().filter(|s| s.done).count();
        let mut col = ui_col(6.0).w_full().child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(ui_eyebrow(
                    format!(
                        "{} ({}/{})",
                        store.tr("issuesSubtasks"),
                        sub_done,
                        subtasks.len()
                    ),
                    P::ink3(),
                )),
        );
        for sub in subtasks {
            let sid = sub.id;
            let done = sub.done;
            col = col.child(
                ui_row(4.0)
                    .w_full()
                    .items_center()
                    .child(
                        ui_pressable(&format!("issues-sub-{sid}"), move || {
                            issues_api::toggle_subtask(store, issue_id, sid);
                        })
                        .flex_1()
                        .min_w(px(0.0))
                        .py(px(5.0))
                        .px(px(6.0))
                        .rounded(px(R::SM))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .hover(|s| s.bg(P::subtle()))
                        .child(tide_icon(
                            if done { I::CheckCircle } else { I::ListChecks },
                            14.0,
                            if done { P::green() } else { P::ink3() },
                        ))
                        .child(ui_txt(
                            sub.title.clone(),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            if done { P::ink3() } else { P::ink() },
                        )),
                    )
                    .child({
                        let sub_title_del = sub.title.clone();
                        ui_icon_btn(
                            &format!("issues-sub-del-{sid}"),
                            I::Close,
                            12.0,
                            24.0,
                            R::XS,
                            P::ink4(),
                            false,
                            move || {
                                st.modal.set(IssuesModal::ConfirmDeleteSubtask {
                                    issue_id,
                                    subtask_id: sid,
                                    title: sub_title_del.clone(),
                                });
                            },
                        )
                    }),
            );
        }
        col
    });

    let subs_col = ui_col(6.0).w_full().child(subs_list).child(
        ui_row(6.0)
            .w_full()
            .items_center()
            .child(
                oarchat_input(
                    "issues-insp-subtask-input",
                    st.inspector_subtask_draft,
                    &store.tr("issuesSubtaskPlaceholder"),
                    vp_now,
                    false,
                )
                .on_submit(move |_: &str| {
                    let t = st.inspector_subtask_draft.get_untracked();
                    issues_api::add_subtask(store, issue_id, t);
                })
                .flex_1(),
            )
            .child(oarchat_button(
                "issues-insp-subtask-add",
                store.tr("issuesAddSubtask"),
                V::Secondary,
                vp_now,
                move || {
                    let t = st.inspector_subtask_draft.get_untracked();
                    issues_api::add_subtask(store, issue_id, t);
                },
            )),
    );

    // Reactive OarChat Ecosystem Links
    let eco = dynamic(move || {
        let Some(iss) = st
            .issues
            .with(|l| l.iter().find(|i| i.id == issue_id).cloned())
        else {
            return view();
        };
        let src_msg_opt = iss.source_message_id;
        let nb_note_opt = iss.notebook_note_id;

        let mut col = ui_col(6.0)
            .w_full()
            .child(ui_eyebrow(store.tr("issuesEcosystemLinks"), P::ink3()));
        if let (Some(cid), Some(cname)) = (iss.channel_id, iss.channel_name.as_deref()) {
            col = col.child(
                ui_pressable("issues-insp-open-ch", move || {
                    if let Some(mid) = src_msg_opt {
                        let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
                        batch(|| {
                            store.dismiss_workspace_app_transient_overlays(true);
                            store.active_workspace_app.set(None);
                            store.rail_view.set(RailView::Home);
                            store.jump_to_message(cid, mid);
                            if is_compact {
                                store.mobile_chat_open.set(true);
                            }
                        });
                    } else {
                        jump_to_channel(store, cid);
                    }
                })
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .items_center()
                        .child(tide_icon(I::Hash, 13.0, P::ink2()))
                        .child(ui_txt(
                            cname.to_string(),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink(),
                        )),
                )
                .child(tide_icon(I::ArrowUpRight, 12.0, P::ink3())),
            );
        }
        if let Some(ref nb) = iss.notebook_title {
            col = col.child(
                ui_pressable("issues-insp-open-nb", move || {
                    if let Some(nid) = nb_note_opt {
                        store.notebook.active_note_id.set(Some(nid));
                    }
                    store.rail_view.set(RailView::Notebook);
                })
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded(px(R::SM))
                .bg(P::accent_soft())
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    ui_row(6.0)
                        .items_center()
                        .child(tide_icon(I::BookOpen, 13.0, P::accent()))
                        .child(ui_txt(
                            nb.clone(),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::accent(),
                        )),
                )
                .child(tide_icon(I::ArrowUpRight, 12.0, P::accent())),
            );
        }
        col.child(
            view()
                .w_full()
                .pt(px(4.0))
                .child(issue_git_branch_card(store, issue_id, false)),
        )
    });

    // Unified Reactive Activity Timeline (shared Quiet Precision component)
    let act_col = issues_activity_section(store, issue_id, ActivitySurfaceMode::DesktopInspector);

    let comment_bar = view()
        .flex_shrink_0()
        .w_full()
        .p(px(10.0))
        .border_t_1()
        .border_color(P::line())
        .child(issues_comment_composer(
            store,
            Some(issue_id),
            st.inspector_comment_draft,
            "issues-insp-comment-input",
            "issues-insp-comment-send",
            "issuesCommentPlaceholder",
            ActivitySurfaceMode::DesktopInspector,
        ));

    let desc_block = dynamic(move || {
        let vp = store.viewport.get();
        if st.inspector_editing_desc.get() {
            ui_col(8.0)
                .w_full()
                .child(
                    oarchat_textarea(
                        "issues-insp-desc-input",
                        st.inspector_desc_draft,
                        &store.tr("issuesDescPlaceholder"),
                        vp,
                        84.0,
                        220.0,
                    )
                    .w_full(),
                )
                .child(
                    ui_row(6.0)
                        .justify_end()
                        .child(oarchat_button(
                            "issues-insp-desc-cancel",
                            store.tr("cancel"),
                            V::Ghost,
                            vp,
                            move || st.inspector_editing_desc.set(false),
                        ))
                        .child(oarchat_button(
                            "issues-insp-desc-save",
                            store.tr("issuesSave"),
                            V::Secondary,
                            vp,
                            move || {
                                let next_d = st.inspector_desc_draft.get_untracked();
                                st.inspector_editing_desc.set(false);
                                issues_api::update_issue_fields(
                                    store,
                                    issue_id,
                                    UpdateIssueRequest {
                                        description: Some(next_d),
                                        ..Default::default()
                                    },
                                    true,
                                );
                            },
                        )),
                )
        } else {
            let cur_d = st.issues.with(|l| {
                l.iter()
                    .find(|i| i.id == issue_id)
                    .map(|i| i.description.clone())
                    .unwrap_or_default()
            });
            let is_empty = cur_d.trim().is_empty();
            let d_click = cur_d.clone();
            ui_pressable("issues-insp-desc-edit-trigger", move || {
                st.inspector_desc_draft.set(d_click.clone());
                st.inspector_editing_desc.set(true);
            })
            .w_full()
            .p(px(8.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .hover(|s| s.bg(P::well()))
            .child(ui_txt(
                if is_empty {
                    store.tr("issuesEditDesc")
                } else {
                    cur_d
                },
                T::CAPTION,
                FontWeight::NORMAL,
                if is_empty { P::ink4() } else { P::ink2() },
            ))
        }
    });

    let source_slot = when(
        move || {
            st.issues.with(|l| {
                l.iter()
                    .find(|i| i.id == issue_id)
                    .is_some_and(|i| i.source_type.is_some())
            })
        },
        move || {
            dynamic(move || {
                let src_info = st.issues.with(|l| {
                    l.iter()
                        .find(|i| i.id == issue_id)
                        .and_then(|i| i.source_type.clone().map(|s| (s, i.source_label.clone())))
                });
                match src_info {
                    Some((src, lbl)) => source_badge(store, &src, lbl.as_deref()),
                    None => view(),
                }
            })
        },
    );

    let content = ui_col(16.0)
        .w_full()
        .p(px(16.0))
        .child(title_save_row)
        .child(desc_block)
        .child(source_slot)
        .child(ui_divider())
        .child(props_box)
        .child(ui_divider())
        .child(subs_col)
        .child(ui_divider())
        .child(eco)
        .child(ui_divider())
        .child(act_col);

    view()
        .test_id("issues-right-inspector")
        .relative()
        .w(move || px((store.viewport.get().width * 0.44).clamp(280.0, 364.0)))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .bg(P::surface())
        .border_l_1()
        .border_color(P::line())
        .flex_col()
        .overflow_hidden()
        .child(top_bar)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(content),
        )
        .child(comment_bar)
        .child(inspector_menus_host)
}
