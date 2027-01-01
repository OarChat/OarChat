//! Async API client & local SQLite FTS5 cache bridge for OarChat Issues.

use crate::issues_state::{
    IssuesGitConfigTab, IssuesModal, IssuesNavSection, TriageUndoEntry, build_demo_issues_fixture,
    build_workspace_labels_from_issues, is_issue_active_triage,
};
use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::state::ClientStore;
use chrono::{DateTime, Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    BatchDeleteIssuesRequest, BatchDeleteIssuesResponse, BatchUpdateIssuesRequest,
    BatchUpdateIssuesResponse, CreateIssueCommentRequest, CreateIssueCycleRequest,
    CreateIssueGitWebhookRequest, CreateIssueGitWebhookResponse, CreateIssueLabelRequest,
    CreateIssueProjectRequest, CreateIssueRequest, CreateIssueResponse, CreateIssueSubtaskRequest,
    DeleteIssueLabelResponse, DeleteIssueProjectResponse, ISSUE_LABEL_TONES,
    ISSUE_PROJECT_STATUS_PLANNED, ISSUE_STATUS_BACKLOG, ISSUE_STATUS_CANCELED, ISSUE_STATUS_DONE,
    ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE, IssueActivityDto,
    IssueBurnupPointDto, IssueCycleDto, IssueDto, IssueGitBranchConfigDto, IssueGitWebhookDto,
    IssueLabelDto, IssueProjectDto, IssueSubtaskDto, IssuesWorkspaceOverviewResponse,
    MAX_LABELS_PER_ISSUE, TriageDecisionRequest, TriageDecisionResponse,
    UpdateIssueGitBranchConfigRequest, UpdateIssueLabelRequest, UpdateIssueProjectRequest,
    UpdateIssueRequest, UpdateIssueSubtaskRequest, default_issue_label_tone,
    generate_issue_git_branch, normalize_issue_branch_prefix, normalize_issue_key_prefix,
    normalize_project_iso_date, sanitize_custom_git_branch,
};
use oarchat_theme::OpsToastTone;
use uuid::Uuid;

fn next_seq(sig: Signal<u64>) -> u64 {
    let mut next = 0u64;
    sig.update(|n| {
        *n = n.wrapping_add(1);
        next = *n;
    });
    next
}

fn same_ws_session(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen
        && store.current_workspace_generation_untracked() == wgen
        && store.active_workspace_id.get_untracked() == ws_id
}

/// Recomputes live `issue_count` & `done_count` on `st.projects` for specific affected projects
/// whenever local issues are created, moved between projects, transitioned to/from Done, or deleted.
fn sync_project_counts_for(store: ClientStore, affected_project_ids: &[Uuid]) {
    if affected_project_ids.is_empty() {
        return;
    }
    let st = store.issues;
    let counts: std::collections::HashMap<Uuid, (u32, u32)> = st.issues.with_untracked(|list| {
        let mut map = std::collections::HashMap::<Uuid, (u32, u32)>::new();
        for &pid in affected_project_ids {
            map.entry(pid).or_insert((0, 0));
        }
        for iss in list {
            if let Some(pid) = iss.project_id
                && let Some(entry) = map.get_mut(&pid)
            {
                entry.0 += 1;
                if iss.status == ISSUE_STATUS_DONE {
                    entry.1 += 1;
                }
            }
        }
        map
    });
    st.projects.update(|ps| {
        for p in ps.iter_mut() {
            if let Some(&(total, done)) = counts.get(&p.id) {
                p.issue_count = total;
                p.done_count = done;
            }
        }
    });
}

fn bump_issue_mutation_seq(store: ClientStore, issue_id: Uuid) -> u64 {
    let mut next = 0u64;
    store.issues.issue_mutation_seq.update(|m| {
        let e = m.entry(issue_id).or_insert(0);
        *e = e.wrapping_add(1);
        next = *e;
    });
    next
}

fn upsert_issue_in_signal(store: ClientStore, iss: IssueDto) {
    upsert_issue_in_signal_checked(store, iss, true, None);
}

fn upsert_issue_in_signal_checked(
    store: ClientStore,
    iss: IssueDto,
    is_server_authoritative: bool,
    expected_mutation_seq: Option<u64>,
) {
    let id = iss.id;
    // Never resurrect an issue that has already been deleted locally or over WS.
    if store
        .issues
        .deleted_issue_ids
        .with_untracked(|deleted| deleted.contains(&id))
    {
        return;
    }
    if let Some(exp_seq) = expected_mutation_seq {
        let cur_seq = store
            .issues
            .issue_mutation_seq
            .with_untracked(|m| m.get(&id).copied().unwrap_or(0));
        if cur_seq != exp_seq {
            return;
        }
    }
    if is_server_authoritative {
        let prev_server_ts = store
            .issues
            .server_updated_at
            .with_untracked(|m| m.get(&id).copied());
        if let Some(prev) = prev_server_ts
            && iss.updated_at < prev
        {
            return;
        }
        store.issues.server_updated_at.update(|m| {
            m.insert(id, iss.updated_at);
        });
    }

    let card = iss.to_card();
    let card_msg_id = iss.card_message_id;
    let mut affected_projects = Vec::new();
    let mut old_title_opt: Option<String> = None;
    let mut old_desc_opt: Option<String> = None;
    if let Some(pid) = iss.project_id {
        affected_projects.push(pid);
    }
    store.issues.issues.update(|list| {
        if let Some(pos) = list.iter().position(|x| x.id == id) {
            old_title_opt = Some(list[pos].title.clone());
            old_desc_opt = Some(list[pos].description.clone());
            if let Some(old_pid) = list[pos].project_id
                && !affected_projects.contains(&old_pid)
            {
                affected_projects.push(old_pid);
            }
            list[pos] = iss.clone();
        } else {
            list.insert(0, iss.clone());
        }
    });
    // Keep inspector / triage title & description drafts synchronized with remote updates
    // whenever the user is not actively mid-edit on a dirty local draft.
    if store.issues.selected_issue_id.get_untracked() == Some(id) {
        if let Some(ref old_t) = old_title_opt
            && store.issues.inspector_title_draft.get_untracked() == *old_t
            && iss.title != *old_t
        {
            store.issues.inspector_title_draft.set(iss.title.clone());
        }
        if !store.issues.inspector_editing_desc.get_untracked()
            && old_desc_opt.as_deref() != Some(iss.description.as_str())
        {
            store
                .issues
                .inspector_desc_draft
                .set(iss.description.clone());
        }
    }
    if store.issues.selected_triage_id.get_untracked() == Some(id) {
        if !store.issues.triage_editing_title.get_untracked()
            && old_title_opt.as_deref() != Some(iss.title.as_str())
        {
            store.issues.triage_title_draft.set(iss.title.clone());
        }
        if !store.issues.triage_editing_desc.get_untracked()
            && old_desc_opt.as_deref() != Some(iss.description.as_str())
        {
            store.issues.triage_desc_draft.set(iss.description.clone());
        }
    }
    sync_project_counts_for(store, &affected_projects);
    if let Some(mid) = card_msg_id {
        store.issue_cards.update(|m| {
            m.insert(mid, card);
        });
    }
    crate::local_cache::upsert_issues_cache_async(vec![iss]);
}

fn remove_issues_in_signal(store: ClientStore, ids: &[Uuid]) {
    if ids.is_empty() {
        return;
    }
    store.issues.deleted_issue_ids.update(|d| {
        for &id in ids {
            d.insert(id);
        }
    });
    store.issues.issue_mutation_seq.update(|m| {
        for &id in ids {
            let e = m.entry(id).or_insert(0);
            *e = e.wrapping_add(1);
        }
    });
    let mut affected_projects = Vec::new();
    store.issues.issues.update(|list| {
        for i in list.iter() {
            if ids.contains(&i.id)
                && let Some(pid) = i.project_id
                && !affected_projects.contains(&pid)
            {
                affected_projects.push(pid);
            }
        }
        list.retain(|i| !ids.contains(&i.id));
    });
    sync_project_counts_for(store, &affected_projects);
    store.issues.checked_ids.update(|set| {
        for id in ids {
            set.remove(id);
        }
    });
    store.issues.triage_undo_stack.update(|stack| {
        stack.retain(|e| !ids.contains(&e.issue.id));
    });
    if store
        .issues
        .selected_issue_id
        .get_untracked()
        .is_some_and(|sel| ids.contains(&sel))
    {
        store.issues.selected_issue_id.set(None);
        store.issues.inspector_open.set(false);
        store.issues.mobile_detail_open.set(false);
    }
    if store
        .issues
        .selected_triage_id
        .get_untracked()
        .is_some_and(|sel| ids.contains(&sel))
    {
        let now = Utc::now();
        let next_triage = store.issues.issues.with_untracked(|list| {
            list.iter()
                .find(|i| is_issue_active_triage(i, now))
                .map(|i| i.id)
        });
        store.issues.selected_triage_id.set(next_triage);
        if next_triage.is_none() {
            store.issues.triage_narrow_detail_open.set(false);
        }
    }
    let ws_id = store.active_workspace_id.get_untracked();
    for id in ids {
        crate::local_cache::delete_issue_cache_async(ws_id, *id);
    }
}

/// Keeps selected inspector/triage drafts synchronized after a full list hydrate when the user
/// is not actively editing a dirty draft (e.g. cold-start deep link from a channel issue card).
fn sync_selected_drafts_after_hydrate(
    st: crate::issues_state::IssuesClientState,
    prev_selected_issue: Option<(Uuid, String)>,
) {
    if let Some(sid) = st.selected_issue_id.get_untracked()
        && let Some(iss) = st
            .issues
            .with_untracked(|list| list.iter().find(|i| i.id == sid).cloned())
    {
        let cur_title_draft = st.inspector_title_draft.get_untracked();
        let is_clean_title = cur_title_draft.is_empty()
            || prev_selected_issue
                .as_ref()
                .is_some_and(|(prev_id, prev_t)| *prev_id == sid && cur_title_draft == *prev_t);
        if is_clean_title && cur_title_draft != iss.title {
            st.inspector_title_draft.set(iss.title.clone());
        }
        if !st.inspector_editing_desc.get_untracked()
            && st.inspector_desc_draft.get_untracked() != iss.description
        {
            st.inspector_desc_draft.set(iss.description.clone());
        }
    }
    if let Some(tid) = st.selected_triage_id.get_untracked()
        && let Some(iss) = st
            .issues
            .with_untracked(|list| list.iter().find(|i| i.id == tid).cloned())
    {
        if !st.triage_editing_title.get_untracked()
            && st.triage_title_draft.get_untracked() != iss.title
        {
            st.triage_title_draft.set(iss.title.clone());
        }
        if !st.triage_editing_desc.get_untracked()
            && st.triage_desc_draft.get_untracked() != iss.description
        {
            st.triage_desc_draft.set(iss.description.clone());
        }
    }
}

pub fn hydrate_issues(store: ClientStore, force: bool) {
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let st = store.issues;
    if !force && st.hydrated_workspace_id.get_untracked() == Some(ws_id) {
        return;
    }

    if !store.live_mode.get_untracked() {
        let channels: Vec<(Uuid, String)> = store
            .channels
            .with_untracked(|chs| chs.iter().map(|c| (c.id, c.name.clone())).collect());
        let me_id = store.current_user_id.get_untracked();
        let me_name = store.current_user_name.get_untracked();
        let (mut issues, projects, cycles) =
            build_demo_issues_fixture(ws_id, &channels, me_id, &me_name);
        let is_guest = store.is_workspace_guest_untracked();
        if is_guest {
            issues.retain(|i| {
                i.channel_id.is_some()
                    && i.status != ISSUE_STATUS_TRIAGE
                    && i.source_type.as_deref() != Some("beacon")
            });
            for i in &mut issues {
                i.project_id = None;
                i.cycle_id = None;
                i.cycle_name = None;
                i.notebook_note_id = None;
                i.notebook_title = None;
                i.source_beacon_node_id = None;
            }
        }
        let now = Utc::now();
        let first_id = issues
            .iter()
            .find(|i| i.status != ISSUE_STATUS_TRIAGE)
            .map(|i| i.id);
        let first_triage = issues
            .iter()
            .find(|i| is_issue_active_triage(i, now))
            .map(|i| i.id);
        let labels = build_workspace_labels_from_issues(ws_id, &issues, !is_guest);
        let prev_sel = st.selected_issue_id.get_untracked().and_then(|sid| {
            st.issues.with_untracked(|l| {
                l.iter()
                    .find(|i| i.id == sid)
                    .map(|i| (sid, i.title.clone()))
            })
        });
        batch(|| {
            st.issues.set(issues);
            st.projects
                .set(if is_guest { Vec::new() } else { projects });
            st.cycles.set(if is_guest { Vec::new() } else { cycles });
            st.workspace_labels.set(labels);
            st.hydrated_workspace_id.set(Some(ws_id));
            if st.selected_issue_id.get_untracked().is_none()
                && let Some(id) = first_id
            {
                st.select_issue(id, false);
            } else {
                sync_selected_drafts_after_hydrate(st, prev_sel);
            }
            if st.selected_triage_id.get_untracked().is_none() {
                st.selected_triage_id.set(first_triage);
            }
        });
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(st.hydrate_seq);
    st.loading.set(true);
    st.error_msg.set(None);

    let uid = store.current_user_id.get_untracked();
    let api_base = store.api_base_url.get_untracked();

    // 0ms local SQLite WAL warm paint before live HTTP refresh returns (strictly Guest-filtered).
    spawn_app(async move {
        let mut cached = crate::local_cache::load_cached_issues_async(ws_id, uid, api_base).await;
        if store.is_workspace_guest_untracked() {
            let allowed_chs: std::collections::HashSet<Uuid> = store
                .channels
                .with_untracked(|chs| chs.iter().map(|c| c.id).collect());
            cached.retain(|i| {
                i.channel_id.is_some_and(|cid| allowed_chs.contains(&cid))
                    && i.status != ISSUE_STATUS_TRIAGE
                    && i.source_type.as_deref() != Some("beacon")
            });
            for i in &mut cached {
                i.project_id = None;
                i.cycle_id = None;
                i.cycle_name = None;
                i.notebook_note_id = None;
                i.notebook_title = None;
                i.source_beacon_node_id = None;
            }
        }
        if same_ws_session(store, sgen, wgen, ws_id)
            && st.hydrate_seq.get_untracked() == seq
            && !cached.is_empty()
            && st.issues.with_untracked(Vec::is_empty)
        {
            batch(|| {
                st.issues.set(cached);
                sync_selected_drafts_after_hydrate(st, None);
            });
        }

        let path = format!("/v1/workspaces/{ws_id}/issues");
        match authed_request_typed::<IssuesWorkspaceOverviewResponse>(store, "GET", &path, None)
            .await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || st.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                let is_guest = store.is_workspace_guest_untracked();
                let now = Utc::now();
                let first_triage = resp
                    .issues
                    .iter()
                    .find(|i| is_issue_active_triage(i, now))
                    .map(|i| i.id);
                let first_active = resp
                    .issues
                    .iter()
                    .find(|i| i.status != ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id);
                crate::local_cache::replace_workspace_issues_cache_async(
                    ws_id,
                    resp.issues.clone(),
                );
                let merged_labels = merge_live_workspace_labels(ws_id, resp.labels, &resp.issues);
                let mut server_ts_map = std::collections::HashMap::with_capacity(resp.issues.len());
                for iss in &resp.issues {
                    server_ts_map.insert(iss.id, iss.updated_at);
                }
                let prev_sel = st.selected_issue_id.get_untracked().and_then(|sid| {
                    st.issues.with_untracked(|l| {
                        l.iter()
                            .find(|i| i.id == sid)
                            .map(|i| (sid, i.title.clone()))
                    })
                });
                batch(|| {
                    st.deleted_issue_ids.set(std::collections::HashSet::new());
                    st.server_updated_at.set(server_ts_map);
                    st.key_prefix.set(resp.key_prefix);
                    st.git_branch_config.set(resp.git_branch_config);
                    st.issues.set(resp.issues);
                    st.projects
                        .set(if is_guest { Vec::new() } else { resp.projects });
                    st.cycles
                        .set(if is_guest { Vec::new() } else { resp.cycles });
                    st.workspace_labels.set(merged_labels);
                    st.hydrated_workspace_id.set(Some(ws_id));
                    st.loading.set(false);
                    if st.selected_triage_id.get_untracked().is_none() {
                        st.selected_triage_id.set(first_triage);
                    }
                    if st.selected_issue_id.get_untracked().is_none()
                        && let Some(id) = first_active
                    {
                        st.select_issue(id, false);
                    } else {
                        sync_selected_drafts_after_hydrate(st, prev_sel);
                    }
                });
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && st.hydrate_seq.get_untracked() == seq
                {
                    st.loading.set(false);
                    st.error_msg.set(Some(err.message));
                }
            }
        }
    });
}

pub fn submit_create_issue(store: ClientStore) {
    let st = store.issues;
    let title = st.draft_title.get_untracked().trim().to_string();
    if title.is_empty() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let desc = st.draft_desc.get_untracked().trim().to_string();
    let status = st.draft_status.get_untracked();
    let priority = st.draft_priority.get_untracked();
    let assignee_id = st.draft_assignee_id.get_untracked();
    let channel_id = st.draft_channel_id.get_untracked();
    let cycle_id = st.draft_cycle_id.get_untracked();
    let project_id = if store.is_workspace_guest_untracked() {
        None
    } else {
        st.draft_project_id.get_untracked()
    };
    let labels = normalize_client_labels(&st.draft_labels.get_untracked());
    let source_type = st.draft_source_type.get_untracked();
    let source_label = st.draft_source_label.get_untracked();
    let source_quote = st.draft_source_quote.get_untracked();
    let source_message_id = st.draft_source_message_id.get_untracked();
    let source_beacon_node_id = st.draft_source_beacon_node_id.get_untracked();
    let source_support_session_id = st.draft_source_support_session_id.get_untracked();
    let post_card = st.draft_post_card.get_untracked();
    let create_more = st.draft_create_more.get_untracked();

    if !store.live_mode.get_untracked() {
        let mut num = 155;
        st.next_local_number.update(|n| {
            num = *n;
            *n += 1;
        });
        let prefix = st.key_prefix.get_untracked();
        let key = format!("{prefix}-{num}");
        let ch_name = channel_id.and_then(|cid| {
            store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
        });
        let assignee_name = assignee_id.and_then(|uid| {
            store
                .member_index_memo
                .with_untracked(|ix| ix.by_id(uid).map(|m| m.display_name.clone()))
                .or_else(|| {
                    (store.current_user_id.get_untracked() == Some(uid))
                        .then(|| store.current_user_name.get_untracked())
                })
        });
        let now = Utc::now();
        let id = Uuid::new_v4();
        let generated_branch = generate_issue_git_branch(
            &st.git_branch_config.get_untracked(),
            &key,
            &title,
            &labels,
            Some(&store.current_user_name.get_untracked()),
        );
        let new_iss = IssueDto {
            id,
            workspace_id: ws_id,
            number: num,
            key: key.clone(),
            title,
            description: desc,
            status,
            priority,
            assignee_id,
            assignee_name,
            creator_id: store.current_user_id.get_untracked(),
            creator_name: store.current_user_name.get_untracked(),
            channel_id,
            channel_name: ch_name,
            project_id,
            cycle_id,
            cycle_name: cycle_id.and_then(|cid| {
                st.cycles
                    .with_untracked(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
            }),
            labels,
            source_type,
            source_label,
            source_quote,
            source_message_id,
            source_beacon_node_id,
            source_support_session_id,
            snoozed_until: None,
            notebook_note_id: None,
            notebook_title: None,
            git_branch: generated_branch,
            git_branch_custom: false,
            pr_ref: None,
            card_message_id: None,
            subtasks: Vec::new(),
            activities: vec![IssueActivityDto {
                id: Uuid::new_v4(),
                issue_id: id,
                actor_id: store.current_user_id.get_untracked(),
                actor_name: store.current_user_name.get_untracked(),
                kind: "system".into(),
                body: format!("Created {key}"),
                created_at: now,
            }],
            created_at: now,
            updated_at: now,
        };
        let is_triage_created = new_iss.status == ISSUE_STATUS_TRIAGE;
        upsert_issue_in_signal(store, new_iss);
        sync_workspace_label_counts(store);
        if is_triage_created {
            st.select_triage_issue(id, false);
        } else {
            st.select_issue(id, true);
        }
        store.show_toast(
            store.tr_args("issuesToastCreated", &[("key", &key)]),
            OpsToastTone::Success,
        );
        if create_more && !post_card {
            st.draft_title.set(String::new());
            st.draft_desc.set(String::new());
        } else {
            st.close_modal();
        }
        return;
    }

    let req = CreateIssueRequest {
        title,
        description: desc,
        status: Some(status),
        priority: Some(priority),
        assignee_id,
        channel_id,
        project_id,
        cycle_id,
        labels,
        source_type,
        source_label,
        source_quote,
        source_message_id,
        source_beacon_node_id,
        source_support_session_id,
        notebook_note_id: None,
        notebook_title: None,
        post_card_to_channel: post_card,
    };

    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issues");
        let res = authed_request_typed::<CreateIssueResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(resp) => {
                let key = resp.issue.key.clone();
                let id = resp.issue.id;
                let is_triage_created = resp.issue.status == ISSUE_STATUS_TRIAGE;
                upsert_issue_in_signal(store, resp.issue);
                if is_triage_created {
                    st.select_triage_issue(id, false);
                } else {
                    st.select_issue(id, true);
                }
                store.show_toast(
                    store.tr_args("issuesToastCreated", &[("key", &key)]),
                    OpsToastTone::Success,
                );
                if create_more && !post_card {
                    st.draft_title.set(String::new());
                    st.draft_desc.set(String::new());
                } else {
                    st.close_modal();
                }
            }
            Err(err) => {
                store.show_toast(err.message, OpsToastTone::Error);
            }
        }
    });
}

pub fn update_issue_fields(
    store: ClientStore,
    issue_id: Uuid,
    req: UpdateIssueRequest,
    toast: bool,
) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();

    // Optimistic local mutation for instant 60fps Linear feel.
    let mut updated_key = String::new();
    let mut affected_projects = Vec::new();
    let actor_id = store.current_user_id.get_untracked();
    let actor_name = store.current_user_name.get_untracked();
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            if let Some(old_pid) = iss.project_id {
                affected_projects.push(old_pid);
            }
            let now = Utc::now();
            let mut new_acts: Vec<String> = Vec::new();
            if let Some(ref t) = req.title {
                iss.title = t.clone();
            }
            if let Some(ref d) = req.description {
                iss.description = d.clone();
            }
            if let Some(ref s) = req.status {
                if iss.status != *s {
                    new_acts.push(format!("Changed status from {} to {s}", iss.status));
                }
                iss.status = s.clone();
                iss.snoozed_until = None;
            }
            if let Some(ref p) = req.priority {
                if iss.priority != *p {
                    new_acts.push(format!("Changed priority from {} to {p}", iss.priority));
                }
                iss.priority = p.clone();
            }
            if let Some(aid) = req.assignee_id {
                let prev_id = iss.assignee_id;
                let prev_name = iss.assignee_name.clone();
                let next_name = aid.and_then(|u| {
                    store
                        .member_index_memo
                        .with_untracked(|ix| ix.by_id(u).map(|m| m.display_name.clone()))
                });
                if prev_id != aid {
                    let msg = match (prev_name.as_deref(), next_name.as_deref()) {
                        (Some(old), Some(new)) => format!("Changed assignee from {old} to {new}"),
                        (None, Some(new)) => format!("Assigned to {new}"),
                        (Some(old), None) => format!("Unassigned {old}"),
                        (None, None) => "Cleared assignee".to_string(),
                    };
                    new_acts.push(msg);
                }
                iss.assignee_id = aid;
                iss.assignee_name = next_name;
            }
            if let Some(cid) = req.channel_id {
                let prev_id = iss.channel_id;
                let prev_name = iss.channel_name.clone();
                let next_name = cid.and_then(|c| {
                    store.channels.with_untracked(|chs| {
                        chs.iter().find(|x| x.id == c).map(|x| x.name.clone())
                    })
                });
                if prev_id != cid {
                    let msg = match (prev_name.as_deref(), next_name.as_deref()) {
                        (Some(old), Some(new)) => format!("Changed channel from #{old} to #{new}"),
                        (None, Some(new)) => format!("Linked channel #{new}"),
                        (Some(old), None) => format!("Unlinked channel #{old}"),
                        (None, None) => "Unlinked channel".to_string(),
                    };
                    new_acts.push(msg);
                }
                iss.channel_id = cid;
                iss.channel_name = next_name;
            }
            if let Some(cyid) = req.cycle_id {
                let prev_id = iss.cycle_id;
                let prev_name = iss.cycle_name.clone();
                let next_name = cyid.and_then(|id| {
                    st.cycles
                        .with_untracked(|cs| cs.iter().find(|c| c.id == id).map(|c| c.name.clone()))
                });
                if prev_id != cyid {
                    let msg = match (prev_name.as_deref(), next_name.as_deref()) {
                        (Some(old), Some(new)) => format!("Changed cycle from {old} to {new}"),
                        (None, Some(new)) => format!("Added to cycle {new}"),
                        (Some(old), None) => format!("Removed from cycle {old}"),
                        (None, None) => "Cleared cycle".to_string(),
                    };
                    new_acts.push(msg);
                }
                iss.cycle_id = cyid;
                iss.cycle_name = next_name;
            }
            if let Some(pid) = req.project_id {
                let prev_id = iss.project_id;
                if prev_id != pid {
                    let prev_name = prev_id.and_then(|id| {
                        st.projects.with_untracked(|ps| {
                            ps.iter().find(|p| p.id == id).map(|p| p.name.clone())
                        })
                    });
                    let next_name = pid.and_then(|id| {
                        st.projects.with_untracked(|ps| {
                            ps.iter().find(|p| p.id == id).map(|p| p.name.clone())
                        })
                    });
                    let msg = match (prev_name.as_deref(), next_name.as_deref()) {
                        (Some(old), Some(new)) => format!("Changed project from {old} to {new}"),
                        (None, Some(new)) => format!("Added to project {new}"),
                        (Some(old), None) => format!("Removed from project {old}"),
                        (None, None) => "Cleared project".to_string(),
                    };
                    new_acts.push(msg);
                }
                iss.project_id = pid;
                if let Some(new_pid) = pid
                    && !affected_projects.contains(&new_pid)
                {
                    affected_projects.push(new_pid);
                }
            }
            if let Some(ref lbs) = req.labels {
                if iss.labels != *lbs {
                    let msg = if lbs.is_empty() {
                        "Cleared labels".to_string()
                    } else {
                        format!("Updated labels: {}", lbs.join(", "))
                    };
                    new_acts.push(msg);
                }
                iss.labels = lbs.clone();
            }
            if let Some(ref gb) = req.git_branch {
                match gb {
                    Some(custom) => {
                        iss.git_branch = custom.clone();
                        iss.git_branch_custom = true;
                    }
                    None => {
                        let cfg = st.git_branch_config.get_untracked();
                        let author_hint = if !iss.creator_name.trim().is_empty() {
                            Some(iss.creator_name.as_str())
                        } else {
                            None
                        };
                        iss.git_branch = generate_issue_git_branch(
                            &cfg,
                            &iss.key,
                            &iss.title,
                            &iss.labels,
                            author_hint,
                        );
                        iss.git_branch_custom = false;
                    }
                }
            } else if !iss.git_branch_custom && (req.title.is_some() || req.labels.is_some()) {
                let cfg = st.git_branch_config.get_untracked();
                let author_hint = if !iss.creator_name.trim().is_empty() {
                    Some(iss.creator_name.as_str())
                } else {
                    None
                };
                iss.git_branch =
                    generate_issue_git_branch(&cfg, &iss.key, &iss.title, &iss.labels, author_hint);
            }
            for body in new_acts {
                iss.activities.push(IssueActivityDto {
                    id: Uuid::new_v4(),
                    issue_id,
                    actor_id,
                    actor_name: actor_name.clone(),
                    kind: "system".into(),
                    body,
                    created_at: now,
                });
            }
            iss.updated_at = now;
            updated_key = iss.key.clone();
            if let Some(mid) = iss.card_message_id {
                let card = iss.to_card();
                store.issue_cards.update(|m| {
                    m.insert(mid, card);
                });
            }
        }
    });
    if req.status.is_some() || req.project_id.is_some() {
        sync_project_counts_for(store, &affected_projects);
    }
    if req.labels.is_some() {
        sync_workspace_label_counts(store);
    }

    if toast && !updated_key.is_empty() {
        store.show_toast(
            store.tr_args("issuesToastUpdated", &[("key", &updated_key)]),
            OpsToastTone::Success,
        );
    }

    if !store.live_mode.get_untracked() {
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}");
        match authed_request_typed::<IssueDto>(
            store,
            "PATCH",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(server_iss) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    upsert_issue_in_signal_checked(store, server_iss, true, Some(mut_seq));
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

pub fn batch_update_issues(store: ClientStore, req: BatchUpdateIssuesRequest) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let n = req.issue_ids.len();
    if n == 0 {
        return;
    }

    let mut affected_projects = Vec::new();
    st.issues.update(|list| {
        for iss in list.iter_mut() {
            if !req.issue_ids.contains(&iss.id) {
                continue;
            }
            if let Some(pid) = iss.project_id
                && !affected_projects.contains(&pid)
            {
                affected_projects.push(pid);
            }
            if let Some(ref s) = req.status {
                iss.status = s.clone();
                iss.snoozed_until = None;
            }
            if let Some(ref p) = req.priority {
                iss.priority = p.clone();
            }
            if let Some(aid) = req.assignee_id {
                iss.assignee_id = aid;
                iss.assignee_name = aid.and_then(|u| {
                    store
                        .member_index_memo
                        .with_untracked(|ix| ix.by_id(u).map(|m| m.display_name.clone()))
                });
            }
            if let Some(cid) = req.cycle_id {
                iss.cycle_id = cid;
                iss.cycle_name = cid.and_then(|id| {
                    st.cycles
                        .with_untracked(|cs| cs.iter().find(|c| c.id == id).map(|c| c.name.clone()))
                });
            }
            let add_lbs = req
                .add_labels
                .as_deref()
                .map(normalize_client_labels)
                .unwrap_or_default();
            let rem_lbs = req
                .remove_labels
                .as_deref()
                .map(normalize_client_labels)
                .unwrap_or_default();
            if !add_lbs.is_empty() || !rem_lbs.is_empty() {
                let rem_keys: std::collections::HashSet<String> =
                    rem_lbs.iter().map(|l| l.to_ascii_lowercase()).collect();
                let mut next: Vec<String> = iss
                    .labels
                    .iter()
                    .filter(|l| !rem_keys.contains(&l.trim().to_ascii_lowercase()))
                    .cloned()
                    .collect();
                next.extend(add_lbs);
                let normalized = normalize_client_labels(&next);
                if normalized != iss.labels {
                    iss.labels = normalized;
                    if !iss.git_branch_custom {
                        let cfg = st.git_branch_config.get_untracked();
                        let hint = (!iss.creator_name.trim().is_empty())
                            .then_some(iss.creator_name.as_str());
                        iss.git_branch = generate_issue_git_branch(
                            &cfg,
                            &iss.key,
                            &iss.title,
                            &iss.labels,
                            hint,
                        );
                    }
                }
            }
            iss.updated_at = Utc::now();
        }
    });
    if req.status.is_some() {
        sync_project_counts_for(store, &affected_projects);
    }
    let is_label_only_batch = (req.add_labels.is_some() || req.remove_labels.is_some())
        && req.status.is_none()
        && req.priority.is_none()
        && req.assignee_id.is_none()
        && req.cycle_id.is_none();
    if req.add_labels.is_some() || req.remove_labels.is_some() {
        sync_workspace_label_counts(store);
    }
    if !is_label_only_batch {
        batch(|| {
            st.checked_ids.set(std::collections::HashSet::new());
            st.dismiss_popovers();
        });
    }
    store.show_toast(
        store.tr_args("issuesToastBatchUpdated", &[("n", &n.to_string())]),
        OpsToastTone::Success,
    );

    if !store.live_mode.get_untracked() {
        return;
    }
    let expected_seqs: std::collections::HashMap<Uuid, u64> = req
        .issue_ids
        .iter()
        .map(|&id| (id, bump_issue_mutation_seq(store, id)))
        .collect();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issues/batch");
        match authed_request_typed::<BatchUpdateIssuesResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(resp) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    for iss in resp.updated {
                        let exp = expected_seqs.get(&iss.id).copied();
                        upsert_issue_in_signal_checked(store, iss, true, exp);
                    }
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

pub fn delete_issues(store: ClientStore, issue_ids: Vec<Uuid>, key_hint: String) {
    let ws_id = store.active_workspace_id.get_untracked();
    if issue_ids.is_empty() {
        return;
    }
    remove_issues_in_signal(store, &issue_ids);
    sync_workspace_label_counts(store);
    store.issues.close_modal();
    let msg = if issue_ids.len() == 1 && !key_hint.is_empty() {
        store.tr_args("issuesToastDeleted", &[("key", &key_hint)])
    } else {
        store.tr_args(
            "issuesToastBatchUpdated",
            &[("n", &issue_ids.len().to_string())],
        )
    };
    store.show_toast(msg, OpsToastTone::Success);

    if !store.live_mode.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        if issue_ids.len() == 1 {
            let path = format!("/v1/issues/{}", issue_ids[0]);
            if let Err(err) =
                authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await
                && same_ws_session(store, sgen, wgen, ws_id)
            {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
        } else {
            let path = format!("/v1/workspaces/{ws_id}/issues/batch-delete");
            let req = BatchDeleteIssuesRequest { issue_ids };
            if let Err(err) = authed_request_typed::<BatchDeleteIssuesResponse>(
                store,
                "POST",
                &path,
                serde_json::to_value(&req).ok(),
            )
            .await
                && same_ws_session(store, sgen, wgen, ws_id)
            {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
        }
    });
}

pub fn triage_decide(store: ClientStore, issue_id: Uuid, action: &'static str) {
    triage_decide_ext(store, issue_id, action, None, None, None, None);
}

pub fn triage_decide_ext(
    store: ClientStore,
    issue_id: Uuid,
    action: &'static str,
    cycle_id_override: Option<Uuid>,
    duplicate_target: Option<(Uuid, String)>,
    snoozed_until: Option<DateTime<Utc>>,
    reason: Option<String>,
) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let now = Utc::now();
    let active_cycle_id = st
        .cycles
        .with_untracked(|cs| cs.iter().find(|c| c.status == "active").map(|c| c.id));
    let resolved_cycle_id = cycle_id_override.or(active_cycle_id);
    let prev_issue = st
        .issues
        .with_untracked(|list| list.iter().find(|i| i.id == issue_id).cloned());
    let key = prev_issue
        .as_ref()
        .map(|i| i.key.clone())
        .unwrap_or_default();
    let prev_triage_ids: Vec<Uuid> = st.issues.with_untracked(|list| {
        list.iter()
            .filter(|i| is_issue_active_triage(i, now))
            .map(|i| i.id)
            .collect()
    });
    let prev_idx = prev_triage_ids.iter().position(|&id| id == issue_id);

    let effective_snooze = if action == "snooze" {
        Some(snoozed_until.unwrap_or_else(|| now + Duration::hours(1)))
    } else {
        None
    };

    if action == "decline" {
        remove_issues_in_signal(store, &[issue_id]);
        st.triage_stats.update(|s| s.declined += 1);
        store.show_toast(
            store.tr_args("issuesToastDeleted", &[("key", &key)]),
            OpsToastTone::Success,
        );
    } else {
        if let Some(prev) = prev_issue.clone() {
            st.triage_undo_stack.update(|stack| {
                stack.push(TriageUndoEntry {
                    issue: prev,
                    action,
                });
                if stack.len() > 16 {
                    stack.remove(0);
                }
            });
        }
        let target_id = duplicate_target.as_ref().map(|(tid, _)| *tid);
        let target_key = duplicate_target
            .as_ref()
            .map(|(_, tk)| tk.clone())
            .unwrap_or_default();
        let actor_name = store.current_user_name.get_untracked();
        let actor_id = store.current_user_id.get_untracked();

        st.issues.update(|list| {
            let mut src_summary: Option<String> = None;
            if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
                match action {
                    "accept_cycle" => {
                        iss.status = ISSUE_STATUS_TODO.to_string();
                        iss.snoozed_until = None;
                        iss.cycle_id = resolved_cycle_id;
                        iss.cycle_name = resolved_cycle_id.and_then(|cid| {
                            st.cycles.with_untracked(|cs| {
                                cs.iter().find(|c| c.id == cid).map(|c| c.name.clone())
                            })
                        });
                    }
                    "accept_progress" => {
                        iss.status = ISSUE_STATUS_IN_PROGRESS.to_string();
                        iss.snoozed_until = None;
                        iss.cycle_id = resolved_cycle_id;
                        iss.cycle_name = resolved_cycle_id.and_then(|cid| {
                            st.cycles.with_untracked(|cs| {
                                cs.iter().find(|c| c.id == cid).map(|c| c.name.clone())
                            })
                        });
                    }
                    "move_backlog" => {
                        iss.status = ISSUE_STATUS_BACKLOG.to_string();
                        iss.snoozed_until = None;
                        iss.cycle_id = None;
                        iss.cycle_name = None;
                    }
                    "merge_duplicate" => {
                        iss.status = ISSUE_STATUS_CANCELED.to_string();
                        iss.snoozed_until = None;
                        src_summary = Some(format!("Merged duplicate {} ({})", iss.key, iss.title));
                        iss.activities.insert(
                            0,
                            IssueActivityDto {
                                id: Uuid::new_v4(),
                                issue_id,
                                actor_id,
                                actor_name: actor_name.clone(),
                                kind: "system".into(),
                                body: format!("Merged into {target_key}"),
                                created_at: now,
                            },
                        );
                    }
                    "snooze" => {
                        iss.status = ISSUE_STATUS_TRIAGE.to_string();
                        iss.snoozed_until = effective_snooze;
                    }
                    "cancel" => {
                        iss.status = ISSUE_STATUS_CANCELED.to_string();
                        iss.snoozed_until = None;
                    }
                    _ => {
                        iss.status = ISSUE_STATUS_BACKLOG.to_string();
                        iss.snoozed_until = None;
                    }
                }
                iss.updated_at = now;
                if let Some(mid) = iss.card_message_id {
                    let card = iss.to_card();
                    store.issue_cards.update(|m| {
                        m.insert(mid, card);
                    });
                }
            }
            if let (Some(tid), Some(summary)) = (target_id, src_summary)
                && let Some(target) = list.iter_mut().find(|i| i.id == tid)
            {
                target.activities.insert(
                    0,
                    IssueActivityDto {
                        id: Uuid::new_v4(),
                        issue_id: tid,
                        actor_id,
                        actor_name,
                        kind: "system".into(),
                        body: summary,
                        created_at: now,
                    },
                );
                target.updated_at = now;
            }
        });

        st.triage_stats.update(|s| match action {
            "accept_cycle" | "accept_progress" => s.accepted += 1,
            "move_backlog" => s.backlog += 1,
            "merge_duplicate" => s.merged += 1,
            "snooze" => s.snoozed += 1,
            "cancel" => s.declined += 1,
            _ => {}
        });

        let toast_msg = match action {
            "accept_cycle" => store.tr_args("issuesToastAccepted", &[("key", &key)]),
            "accept_progress" => {
                store.tr_args("issuesTriageToastAcceptedProgress", &[("key", &key)])
            }
            "move_backlog" => store.tr_args("issuesToastMovedBacklog", &[("key", &key)]),
            "merge_duplicate" => store.tr_args(
                "issuesTriageToastMerged",
                &[("key", &key), ("target", &target_key)],
            ),
            "snooze" => store.tr_args("issuesTriageToastSnoozed", &[("key", &key)]),
            "cancel" => store.tr_args("issuesTriageToastArchived", &[("key", &key)]),
            _ => store.tr_args("issuesToastMovedBacklog", &[("key", &key)]),
        };
        store.show_toast(toast_msg, OpsToastTone::Success);
    }

    // Advance triage selection smoothly to next active triage item
    let remaining: Vec<Uuid> = st.issues.with_untracked(|list| {
        list.iter()
            .filter(|i| is_issue_active_triage(i, Utc::now()))
            .map(|i| i.id)
            .collect()
    });
    let next_triage = if remaining.is_empty() {
        None
    } else if let Some(idx) = prev_idx {
        Some(remaining[idx.min(remaining.len() - 1)])
    } else {
        remaining.first().copied()
    };
    batch(|| {
        st.dismiss_popovers();
        st.triage_editing_title.set(false);
        st.triage_editing_desc.set(false);
        st.selected_triage_id.set(next_triage);
        if next_triage.is_none() {
            st.triage_narrow_detail_open.set(false);
        }
        // If user triaged from Mobile Detail Screen, advance seamlessly to next triage item or close
        if st.mobile_detail_open.get_untracked()
            && st.selected_issue_id.get_untracked() == Some(issue_id)
        {
            if let Some(nid) = next_triage {
                st.select_issue(nid, false);
            } else {
                st.mobile_detail_open.set(false);
            }
        }
    });

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let target_mut_seq = duplicate_target
        .as_ref()
        .map(|(tid, _)| bump_issue_mutation_seq(store, *tid));
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let req = TriageDecisionRequest {
        action: action.to_string(),
        cycle_id: if matches!(action, "accept_cycle" | "accept_progress") {
            resolved_cycle_id
        } else {
            None
        },
        priority: None,
        assignee_id: None,
        duplicate_of_issue_id: duplicate_target.map(|(tid, _)| tid),
        snoozed_until: effective_snooze,
        reason,
    };
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/triage");
        match authed_request_typed::<TriageDecisionResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(resp) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    if let Some(iss) = resp.issue {
                        upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
                    }
                    if let Some(target) = resp.target_issue {
                        upsert_issue_in_signal_checked(store, target, true, target_mut_seq);
                    }
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

pub fn undo_last_triage(store: ClientStore) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let mut popped: Option<TriageUndoEntry> = None;
    st.triage_undo_stack.update(|stack| {
        popped = stack.pop();
    });
    let Some(entry) = popped else {
        return;
    };
    let issue_id = entry.issue.id;
    let key = entry.issue.key.clone();
    let restored = entry.issue.clone();

    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            iss.status = ISSUE_STATUS_TRIAGE.to_string();
            iss.snoozed_until = None;
            iss.cycle_id = restored.cycle_id;
            iss.cycle_name = restored.cycle_name.clone();
            iss.updated_at = Utc::now();
            if let Some(mid) = iss.card_message_id {
                let card = iss.to_card();
                store.issue_cards.update(|m| {
                    m.insert(mid, card);
                });
            }
        } else {
            list.insert(0, restored);
        }
    });
    st.triage_stats.update(|s| match entry.action {
        "accept_cycle" | "accept_progress" => s.accepted = s.accepted.saturating_sub(1),
        "move_backlog" => s.backlog = s.backlog.saturating_sub(1),
        "merge_duplicate" => s.merged = s.merged.saturating_sub(1),
        "snooze" => s.snoozed = s.snoozed.saturating_sub(1),
        "cancel" => s.declined = s.declined.saturating_sub(1),
        _ => {}
    });
    st.select_triage_issue(issue_id, false);
    store.show_toast(
        store.tr_args("issuesTriageToastRestored", &[("key", &key)]),
        OpsToastTone::Info,
    );

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let req = TriageDecisionRequest {
        action: "restore_triage".to_string(),
        cycle_id: entry.issue.cycle_id,
        priority: None,
        assignee_id: None,
        duplicate_of_issue_id: None,
        snoozed_until: None,
        reason: None,
    };
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/triage");
        match authed_request_typed::<TriageDecisionResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(resp) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && let Some(iss) = resp.issue
                {
                    upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

pub fn wake_snoozed_triage(store: ClientStore, issue_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let mut key = String::new();
    let mut prev_cycle = None;
    let mut affected_project = None;
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            key = iss.key.clone();
            prev_cycle = iss.cycle_id;
            affected_project = iss.project_id;
            iss.status = ISSUE_STATUS_TRIAGE.to_string();
            iss.snoozed_until = None;
            iss.updated_at = Utc::now();
            if let Some(mid) = iss.card_message_id {
                let card = iss.to_card();
                store.issue_cards.update(|m| {
                    m.insert(mid, card);
                });
            }
        }
    });
    if let Some(pid) = affected_project {
        sync_project_counts_for(store, &[pid]);
    }
    if key.is_empty() {
        return;
    }
    if st.snoozed_triage_count() == 0 {
        st.triage_show_snoozed.set(false);
    }
    st.select_triage_issue(issue_id, false);
    store.show_toast(
        store.tr_args("issuesTriageToastRestored", &[("key", &key)]),
        OpsToastTone::Info,
    );

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let req = TriageDecisionRequest {
        action: "restore_triage".to_string(),
        cycle_id: prev_cycle,
        priority: None,
        assignee_id: None,
        duplicate_of_issue_id: None,
        snoozed_until: None,
        reason: None,
    };
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/triage");
        match authed_request_typed::<TriageDecisionResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(resp) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && let Some(iss) = resp.issue
                {
                    upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

pub fn add_subtask(store: ClientStore, issue_id: Uuid, title: String) {
    let clean = title.trim().to_string();
    if clean.is_empty() {
        return;
    }
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let temp_id = Uuid::new_v4();
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            let order = iss.subtasks.len() as i32;
            iss.subtasks.push(IssueSubtaskDto {
                id: temp_id,
                issue_id,
                title: clean.clone(),
                done: false,
                sort_order: order,
                created_at: Utc::now(),
            });
            iss.updated_at = Utc::now();
        }
    });
    st.inspector_subtask_draft.set(String::new());
    st.inspector_adding_subtask.set(false);

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/subtasks");
        let req = CreateIssueSubtaskRequest { title: clean };
        match authed_request_typed::<IssueDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(iss) if same_ws_session(store, sgen, wgen, ws_id) => {
                upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
            }
            Err(err) if same_ws_session(store, sgen, wgen, ws_id) => {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
            _ => {}
        }
    });
}

pub fn toggle_subtask(store: ClientStore, issue_id: Uuid, subtask_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let mut next_done = false;
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id)
            && let Some(sub) = iss.subtasks.iter_mut().find(|s| s.id == subtask_id)
        {
            sub.done = !sub.done;
            next_done = sub.done;
            iss.updated_at = Utc::now();
        }
    });
    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issues/subtasks/{subtask_id}");
        let req = UpdateIssueSubtaskRequest {
            title: None,
            done: Some(next_done),
        };
        match authed_request_typed::<IssueDto>(
            store,
            "PATCH",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(iss) if same_ws_session(store, sgen, wgen, ws_id) => {
                upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
            }
            Err(err) if same_ws_session(store, sgen, wgen, ws_id) => {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
            _ => {}
        }
    });
}

pub fn delete_subtask(store: ClientStore, issue_id: Uuid, subtask_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            iss.subtasks.retain(|s| s.id != subtask_id);
            iss.updated_at = Utc::now();
        }
    });
    st.close_modal();
    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issues/subtasks/{subtask_id}");
        match authed_request_typed::<IssueDto>(store, "DELETE", &path, None).await {
            Ok(iss) if same_ws_session(store, sgen, wgen, ws_id) => {
                upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
            }
            Err(err) if same_ws_session(store, sgen, wgen, ws_id) => {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
            _ => {}
        }
    });
}

pub fn add_comment(store: ClientStore, issue_id: Uuid, body: String) {
    let trimmed = body.trim().to_string();
    if trimmed.is_empty() {
        return;
    }
    let st = store.issues;
    let active_quote = st
        .activity_quote
        .get_untracked()
        .filter(|q| q.issue_id == issue_id);
    let clean = match active_quote {
        Some(q) => format!("> **{}**: {}\n\n{}", q.actor_name, q.snippet, trimmed),
        None => trimmed,
    };
    let ws_id = store.active_workspace_id.get_untracked();
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            iss.activities.push(IssueActivityDto {
                id: Uuid::new_v4(),
                issue_id,
                actor_id: store.current_user_id.get_untracked(),
                actor_name: store.current_user_name.get_untracked(),
                kind: "comment".into(),
                body: clean.clone(),
                created_at: Utc::now(),
            });
            iss.updated_at = Utc::now();
        }
    });
    batch(|| {
        st.inspector_comment_draft.set(String::new());
        st.triage_comment_draft.set(String::new());
        st.activity_quote.set(None);
    });

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/comments");
        let req = CreateIssueCommentRequest { body: clean };
        match authed_request_typed::<IssueDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(iss) if same_ws_session(store, sgen, wgen, ws_id) => {
                upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
            }
            Err(err) if same_ws_session(store, sgen, wgen, ws_id) => {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
            _ => {}
        }
    });
}

pub fn can_delete_comment(store: ClientStore, act: &IssueActivityDto) -> bool {
    if act.kind != "comment" {
        return false;
    }
    if store.is_workspace_admin_or_owner() {
        return true;
    }
    let me_id = store.current_user_id.get_untracked();
    if let (Some(me), Some(aid)) = (me_id, act.actor_id) {
        return me == aid;
    }
    !store.live_mode.get_untracked()
        && act.actor_name.trim() == store.current_user_name.get_untracked().trim()
}

pub fn delete_comment(store: ClientStore, issue_id: Uuid, activity_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    st.issues.update(|list| {
        if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
            iss.activities.retain(|a| a.id != activity_id);
            iss.updated_at = Utc::now();
        }
    });
    if st
        .activity_quote
        .with_untracked(|q| q.as_ref().is_some_and(|x| x.activity_id == activity_id))
    {
        st.activity_quote.set(None);
    }
    st.close_modal();
    store.show_toast(store.tr("issuesActDeletedComment"), OpsToastTone::Success);

    if !store.live_mode.get_untracked() {
        return;
    }
    let mut_seq = bump_issue_mutation_seq(store, issue_id);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issues/{issue_id}/comments/{activity_id}");
        match authed_request_typed::<IssueDto>(store, "DELETE", &path, None).await {
            Ok(iss) if same_ws_session(store, sgen, wgen, ws_id) => {
                upsert_issue_in_signal_checked(store, iss, true, Some(mut_seq));
            }
            Err(err) if same_ws_session(store, sgen, wgen, ws_id) => {
                store.show_toast(err.message, OpsToastTone::Error);
                hydrate_issues(store, true);
            }
            _ => {}
        }
    });
}

pub fn open_convert_message_to_issue(
    store: ClientStore,
    channel_id: Uuid,
    message_id: Uuid,
    sender_name: &str,
    message_body: &str,
) {
    // Zero-Peek privacy boundary: private DM messages must NEVER leak into workspace issues.
    let is_dm = store.channels.with_untracked(|chs| {
        chs.iter()
            .find(|c| c.id == channel_id)
            .is_some_and(|c| c.is_direct())
    });
    if is_dm {
        return;
    }
    hydrate_issues(store, false);
    let ch_name = store.channels.with_untracked(|chs| {
        chs.iter()
            .find(|c| c.id == channel_id)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    });
    let first_line: String = message_body
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim()
        .chars()
        .take(80)
        .collect();
    let quote: String = message_body.trim().chars().take(400).collect();
    let src_label = if ch_name.is_empty() {
        sender_name.to_string()
    } else {
        format!("#{ch_name} · {sender_name}")
    };
    let default_status = if store.is_workspace_guest_untracked() {
        ISSUE_STATUS_TODO
    } else {
        ISSUE_STATUS_TRIAGE
    };
    store.issues.prepare_create_draft(
        first_line,
        quote.clone(),
        default_status,
        "high",
        Some(channel_id),
        Some("chat".into()),
        Some(src_label),
        Some(quote),
        Some(message_id),
        true,
    );
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    store.issues.modal.set(if is_compact {
        IssuesModal::MobileQuickCreate
    } else {
        IssuesModal::CreateIssue
    });
}

pub fn open_convert_message_by_id(store: ClientStore, message_id: Uuid) {
    let found = store.messages.with_untracked(|ms| {
        ms.iter()
            .find(|m| m.id == message_id || m.stable_key() == message_id)
            .map(|m| (m.channel_id, m.id, m.sender_name.clone(), m.body.clone()))
    });
    if let Some((cid, mid, sender, body)) = found {
        open_convert_message_to_issue(store, cid, mid, &sender, &body);
    }
}

/// Built-in `/issue <title>` slash command entry point: immediately creates a channel-scoped
/// issue and posts a live-synced `issue_card` back to the channel (or opens the create dialog
/// if no title argument was provided).
pub fn create_issue_from_slash_command(store: ClientStore, channel_id: Uuid, raw_title: &str) {
    // Zero-Peek privacy boundary: private DMs cannot be linked to workspace issues.
    let is_dm = store.channels.with_untracked(|chs| {
        chs.iter()
            .find(|c| c.id == channel_id)
            .is_some_and(|c| c.is_direct())
    });
    if is_dm {
        return;
    }
    hydrate_issues(store, false);
    let title = raw_title.trim();
    let ch_name = store.channels.with_untracked(|chs| {
        chs.iter()
            .find(|c| c.id == channel_id)
            .map(|c| c.name.clone())
            .unwrap_or_default()
    });
    let src_label = if ch_name.is_empty() {
        None
    } else {
        Some(format!("#{ch_name} · /issue"))
    };
    store.issues.prepare_create_draft(
        title.to_string(),
        String::new(),
        ISSUE_STATUS_TODO,
        "high",
        (!channel_id.is_nil()).then_some(channel_id),
        Some("chat".into()),
        src_label,
        None,
        None,
        true,
    );
    if title.is_empty() {
        let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
        store.issues.modal.set(if is_compact {
            IssuesModal::MobileQuickCreate
        } else {
            IssuesModal::CreateIssue
        });
    } else {
        submit_create_issue(store);
    }
}

/// Escalate a Beacon monitoring incident directly into Issues Triage.
pub fn open_escalate_from_beacon(
    store: ClientStore,
    node_id: String,
    node_name: String,
    title: String,
    quote: String,
) {
    hydrate_issues(store, false);
    let label = format!("Beacon · {node_name}");
    store.issues.prepare_create_draft(
        title,
        quote.clone(),
        ISSUE_STATUS_TRIAGE,
        "urgent",
        None,
        Some("beacon".into()),
        Some(label),
        Some(quote),
        None,
        false,
    );
    store.issues.draft_source_beacon_node_id.set(Some(node_id));
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    store.issues.modal.set(if is_compact {
        IssuesModal::MobileQuickCreate
    } else {
        IssuesModal::CreateIssue
    });
}

/// Escalate a Live Support customer session directly into Issues Triage.
pub fn open_escalate_from_support(
    store: ClientStore,
    session_id: Uuid,
    visitor_name: String,
    subject: String,
) {
    hydrate_issues(store, false);
    let label = format!("Live Support · {visitor_name}");
    let title = if subject.trim().is_empty() {
        format!("Support escalation: {visitor_name}")
    } else {
        subject.clone()
    };
    store.issues.prepare_create_draft(
        title,
        subject.clone(),
        ISSUE_STATUS_TRIAGE,
        "high",
        None,
        Some("support".into()),
        Some(label),
        Some(subject),
        None,
        false,
    );
    store
        .issues
        .draft_source_support_session_id
        .set(Some(session_id));
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    store.issues.modal.set(if is_compact {
        IssuesModal::MobileQuickCreate
    } else {
        IssuesModal::CreateIssue
    });
}

fn parse_project_draft_dates(
    store: ClientStore,
) -> Result<(Option<String>, Option<String>), String> {
    let st = store.issues;
    let raw_start = st.draft_project_start_date.get_untracked();
    let raw_target = st.draft_project_target_date.get_untracked();
    let start_date =
        normalize_project_iso_date(&raw_start).map_err(|_| store.tr("issuesProjectInvalidDate"))?;
    let target_date = normalize_project_iso_date(&raw_target)
        .map_err(|_| store.tr("issuesProjectInvalidDate"))?;
    if let (Some(s), Some(t)) = (start_date.as_deref(), target_date.as_deref())
        && s > t
    {
        return Err(store.tr("issuesProjectInvalidDateRange"));
    }
    Ok((start_date, target_date))
}

pub fn submit_create_project(store: ClientStore) {
    let st = store.issues;
    let name = st.draft_project_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let (start_date, target_date) = match parse_project_draft_dates(store) {
        Ok(pair) => {
            st.draft_project_date_error.set(None);
            pair
        }
        Err(msg) => {
            st.draft_project_date_error.set(Some(msg.clone()));
            store.show_toast(msg, OpsToastTone::Error);
            return;
        }
    };
    let desc = st.draft_project_desc.get_untracked().trim().to_string();
    let status = {
        let s = st.draft_project_status.get_untracked();
        if s.trim().is_empty() {
            ISSUE_PROJECT_STATUS_PLANNED.to_string()
        } else {
            s
        }
    };
    // Lead MUST strictly respect draft_project_lead_id (defaulting to None / Unassigned — NEVER self!).
    let lead_id = st.draft_project_lead_id.get_untracked();
    let lead_name = lead_id.and_then(|uid| {
        store.members.with_untracked(|ms| {
            ms.iter()
                .find(|m| m.id == uid)
                .map(|m| m.display_name.clone())
        })
    });
    let channel_id = st.draft_project_channel_id.get_untracked();
    let channel_name = channel_id.and_then(|cid| {
        store
            .channels
            .with_untracked(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
    });
    let notebook_note_id = st.draft_project_notebook_id.get_untracked();
    let notebook_title = st.draft_project_notebook_title.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();

    if !store.live_mode.get_untracked() {
        let proj = IssueProjectDto {
            id: Uuid::new_v4(),
            workspace_id: ws_id,
            name: name.clone(),
            description: desc,
            status,
            lead_id,
            lead_name,
            start_date,
            target_date,
            channel_id,
            channel_name,
            notebook_note_id,
            notebook_title,
            issue_count: 0,
            done_count: 0,
            created_at: Utc::now(),
        };
        st.projects.update(|ps| ps.insert(0, proj));
        st.prepare_create_project_draft();
        st.close_modal();
        store.show_toast(
            store.tr_args("issuesToastCreated", &[("key", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let req = CreateIssueProjectRequest {
        name,
        description: desc,
        status: Some(status),
        lead_id,
        start_date,
        target_date,
        channel_id,
        notebook_note_id,
        notebook_title,
    };
    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-projects");
        let res = authed_request_typed::<IssueProjectDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(proj) => {
                let pname = proj.name.clone();
                st.projects.update(|ps| ps.insert(0, proj));
                st.prepare_create_project_draft();
                st.close_modal();
                store.show_toast(
                    store.tr_args("issuesToastCreated", &[("key", &pname)]),
                    OpsToastTone::Success,
                );
            }
            Err(err) => store.show_toast(err.message, OpsToastTone::Error),
        }
    });
}

pub fn submit_update_project(store: ClientStore, project_id: Uuid) {
    let st = store.issues;
    let name = st.draft_project_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let (start_date, target_date) = match parse_project_draft_dates(store) {
        Ok(pair) => {
            st.draft_project_date_error.set(None);
            pair
        }
        Err(msg) => {
            st.draft_project_date_error.set(Some(msg.clone()));
            store.show_toast(msg, OpsToastTone::Error);
            return;
        }
    };
    let desc = st.draft_project_desc.get_untracked().trim().to_string();
    let status = st.draft_project_status.get_untracked();
    let lead_id = st.draft_project_lead_id.get_untracked();
    let lead_name = lead_id.and_then(|uid| {
        store.members.with_untracked(|ms| {
            ms.iter()
                .find(|m| m.id == uid)
                .map(|m| m.display_name.clone())
        })
    });
    let channel_id = st.draft_project_channel_id.get_untracked();
    let channel_name = channel_id.and_then(|cid| {
        store
            .channels
            .with_untracked(|cs| cs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
    });
    let notebook_note_id = st.draft_project_notebook_id.get_untracked();
    let notebook_title = st.draft_project_notebook_title.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();

    if !store.live_mode.get_untracked() {
        st.projects.update(|ps| {
            if let Some(p) = ps.iter_mut().find(|p| p.id == project_id) {
                p.name = name.clone();
                p.description = desc.clone();
                p.status = status.clone();
                p.lead_id = lead_id;
                p.lead_name = lead_name.clone();
                p.start_date = start_date.clone();
                p.target_date = target_date.clone();
                p.channel_id = channel_id;
                p.channel_name = channel_name.clone();
                p.notebook_note_id = notebook_note_id;
                p.notebook_title = notebook_title.clone();
            }
        });
        st.close_modal();
        store.show_toast(
            store.tr_args("issuesProjectToastUpdated", &[("name", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let req = UpdateIssueProjectRequest {
        name: Some(name),
        description: Some(desc),
        status: Some(status),
        lead_id: Some(lead_id),
        start_date: Some(start_date),
        target_date: Some(target_date),
        channel_id: Some(channel_id),
        notebook_note_id: Some(notebook_note_id),
        notebook_title: Some(notebook_title),
    };
    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issue-projects/{project_id}");
        let res = authed_request_typed::<IssueProjectDto>(
            store,
            "PATCH",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(updated) => {
                let pname = updated.name.clone();
                st.projects.update(|ps| {
                    if let Some(slot) = ps.iter_mut().find(|p| p.id == updated.id) {
                        *slot = updated;
                    } else {
                        ps.insert(0, updated);
                    }
                });
                st.close_modal();
                store.show_toast(
                    store.tr_args("issuesProjectToastUpdated", &[("name", &pname)]),
                    OpsToastTone::Success,
                );
            }
            Err(err) => store.show_toast(err.message, OpsToastTone::Error),
        }
    });
}

pub fn delete_project(store: ClientStore, project_id: Uuid, name: String) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let prev_projects = st.projects.get_untracked();
    let prev_issues = st.issues.get_untracked();

    batch(|| {
        st.projects.update(|ps| ps.retain(|p| p.id != project_id));
        st.issues.update(|list| {
            for iss in list.iter_mut() {
                if iss.project_id == Some(project_id) {
                    iss.project_id = None;
                }
            }
        });
        if st.active_nav.get_untracked() == IssuesNavSection::Project(project_id) {
            st.active_nav.set(IssuesNavSection::Projects);
        }
        if st.mobile_project_id.get_untracked() == Some(project_id) {
            st.mobile_project_id.set(None);
        }
        st.close_modal();
    });

    if !store.live_mode.get_untracked() {
        store.show_toast(
            store.tr_args("issuesProjectToastDeleted", &[("name", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issue-projects/{project_id}");
        let res =
            authed_request_typed::<DeleteIssueProjectResponse>(store, "DELETE", &path, None).await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(_) => {
                store.show_toast(
                    store.tr_args("issuesProjectToastDeleted", &[("name", &name)]),
                    OpsToastTone::Success,
                );
            }
            Err(err) => {
                batch(|| {
                    st.projects.set(prev_projects);
                    st.issues.set(prev_issues);
                });
                store.show_toast(err.message, OpsToastTone::Error);
            }
        }
    });
}

pub fn submit_create_cycle(store: ClientStore) {
    let st = store.issues;
    let name = st.draft_cycle_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let now = Utc::now();
    let ends = now + chrono::Duration::days(14);

    if !store.live_mode.get_untracked() {
        let cyc = IssueCycleDto {
            id: Uuid::new_v4(),
            workspace_id: ws_id,
            name: name.clone(),
            status: "active".into(),
            starts_at: now,
            ends_at: ends,
            total_count: 0,
            done_count: 0,
            in_progress_count: 0,
            burnup_points: vec![
                IssueBurnupPointDto {
                    label: "D1".into(),
                    scope: 0,
                    in_progress: 0,
                    completed: 0,
                },
                IssueBurnupPointDto {
                    label: "D7".into(),
                    scope: 0,
                    in_progress: 0,
                    completed: 0,
                },
                IssueBurnupPointDto {
                    label: "D14".into(),
                    scope: 0,
                    in_progress: 0,
                    completed: 0,
                },
            ],
        };
        let new_cid = cyc.id;
        st.cycles.update(|cs| {
            for c in cs.iter_mut() {
                if c.status == "active" {
                    c.status = "completed".into();
                }
            }
            cs.insert(0, cyc);
        });
        st.selected_cycle_id.set(Some(new_cid));
        st.close_modal();
        store.show_toast(
            store.tr_args("issuesToastCreated", &[("key", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let req = CreateIssueCycleRequest {
        name,
        starts_at: now,
        ends_at: ends,
        status: Some("active".into()),
    };
    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-cycles");
        let res = authed_request_typed::<IssueCycleDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(cyc) => {
                let cname = cyc.name.clone();
                let new_cid = cyc.id;
                st.cycles.update(|cs| {
                    for c in cs.iter_mut() {
                        if c.status == "active" {
                            c.status = "completed".into();
                        }
                    }
                    cs.insert(0, cyc);
                });
                st.selected_cycle_id.set(Some(new_cid));
                st.close_modal();
                store.show_toast(
                    store.tr_args("issuesToastCreated", &[("key", &cname)]),
                    OpsToastTone::Success,
                );
            }
            Err(err) => store.show_toast(err.message, OpsToastTone::Error),
        }
    });
}

pub fn handle_ws_issue_upserted(store: ClientStore, workspace_id: Uuid, issue: IssueDto) {
    if store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    if store.is_workspace_guest_untracked()
        && (issue.status == ISSUE_STATUS_TRIAGE || issue.source_type.as_deref() == Some("beacon"))
    {
        return;
    }
    let now = Utc::now();
    let issue_id = issue.id;
    let still_active_triage = is_issue_active_triage(&issue, now);
    upsert_issue_in_signal(store, issue);
    if !still_active_triage
        && store.issues.selected_triage_id.get_untracked() == Some(issue_id)
        && !store.issues.triage_show_snoozed.get_untracked()
    {
        let next_triage = store.issues.issues.with_untracked(|list| {
            list.iter()
                .find(|i| is_issue_active_triage(i, now))
                .map(|i| i.id)
        });
        store.issues.selected_triage_id.set(next_triage);
        if next_triage.is_none() {
            store.issues.triage_narrow_detail_open.set(false);
        }
    }
}

pub fn handle_ws_issue_deleted(store: ClientStore, workspace_id: Uuid, issue_id: Uuid) {
    if store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    remove_issues_in_signal(store, &[issue_id]);
}

pub fn open_git_integration_modal(store: ClientStore, tab: IssuesGitConfigTab) {
    let st = store.issues;
    let cfg = st.git_branch_config.get_untracked();
    batch(|| {
        st.git_cfg_tab.set(tab);
        st.git_cfg_key_prefix.set(cfg.key_prefix);
        st.git_cfg_format.set(cfg.branch_format);
        st.git_cfg_default_prefix.set(cfg.default_prefix);
        st.git_cfg_auto_fix.set(cfg.auto_fix_for_bug);
        st.git_cfg_cjk_key_only.set(cfg.cjk_key_only);
        st.last_created_webhook_url.set(None);
        st.popover.set(crate::issues_state::IssuesPopover::None);
        st.modal.set(IssuesModal::GitWebhooks);
    });
    if store.is_workspace_admin_or_owner() {
        load_git_webhooks(store);
    }
}

pub fn save_git_branch_config(store: ClientStore) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let key_prefix = match normalize_issue_key_prefix(&st.git_cfg_key_prefix.get_untracked()) {
        Ok(p) => p,
        Err(_) => {
            store.show_toast(store.tr("issuesGitKeyPrefixInvalid"), OpsToastTone::Error);
            return;
        }
    };
    let default_prefix =
        match normalize_issue_branch_prefix(&st.git_cfg_default_prefix.get_untracked()) {
            Ok(p) => p,
            Err(_) => {
                store.show_toast(
                    store.tr("issuesGitDefaultPrefixInvalid"),
                    OpsToastTone::Error,
                );
                return;
            }
        };
    let next_cfg = IssueGitBranchConfigDto {
        key_prefix: key_prefix.clone(),
        branch_format: st.git_cfg_format.get_untracked(),
        default_prefix: default_prefix.clone(),
        auto_fix_for_bug: st.git_cfg_auto_fix.get_untracked(),
        cjk_key_only: st.git_cfg_cjk_key_only.get_untracked(),
    };

    if !store.live_mode.get_untracked() {
        batch(|| {
            st.key_prefix.set(key_prefix);
            st.git_branch_config.set(next_cfg.clone());
            st.issues.update(|list| {
                for iss in list.iter_mut() {
                    if !iss.git_branch_custom {
                        let author_hint = if !iss.creator_name.trim().is_empty() {
                            Some(iss.creator_name.as_str())
                        } else {
                            None
                        };
                        iss.git_branch = generate_issue_git_branch(
                            &next_cfg,
                            &iss.key,
                            &iss.title,
                            &iss.labels,
                            author_hint,
                        );
                    }
                }
            });
            st.close_modal();
        });
        store.show_toast(store.tr("issuesGitRulesSaved"), OpsToastTone::Success);
        return;
    }

    let req = UpdateIssueGitBranchConfigRequest {
        key_prefix: Some(next_cfg.key_prefix.clone()),
        branch_format: Some(next_cfg.branch_format.clone()),
        default_prefix: Some(next_cfg.default_prefix.clone()),
        auto_fix_for_bug: Some(next_cfg.auto_fix_for_bug),
        cjk_key_only: Some(next_cfg.cjk_key_only),
    };
    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issues/git-config");
        let res = authed_request_typed::<IssueGitBranchConfigDto>(
            store,
            "PATCH",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(saved) => {
                batch(|| {
                    st.key_prefix.set(saved.key_prefix.clone());
                    st.git_branch_config.set(saved.clone());
                    st.issues.update(|list| {
                        for iss in list.iter_mut() {
                            if !iss.git_branch_custom {
                                let author_hint = if !iss.creator_name.trim().is_empty() {
                                    Some(iss.creator_name.as_str())
                                } else {
                                    None
                                };
                                iss.git_branch = generate_issue_git_branch(
                                    &saved,
                                    &iss.key,
                                    &iss.title,
                                    &iss.labels,
                                    author_hint,
                                );
                            }
                        }
                    });
                    st.close_modal();
                });
                hydrate_issues(store, true);
                store.show_toast(store.tr("issuesGitRulesSaved"), OpsToastTone::Success);
            }
            Err(err) => store.show_toast(err.message, OpsToastTone::Error),
        }
    });
}

pub fn update_issue_git_branch(store: ClientStore, issue_id: Uuid, custom: Option<String>) {
    let st = store.issues;
    match custom {
        Some(raw) => match sanitize_custom_git_branch(&raw) {
            Ok(clean) => {
                st.branch_editing_issue_id.set(None);
                update_issue_fields(
                    store,
                    issue_id,
                    UpdateIssueRequest {
                        git_branch: Some(Some(clean)),
                        ..Default::default()
                    },
                    false,
                );
                store.show_toast(store.tr("issuesGitBranchUpdated"), OpsToastTone::Success);
            }
            Err(_) => {
                store.show_toast(store.tr("issuesGitBranchInvalid"), OpsToastTone::Error);
            }
        },
        None => {
            st.branch_editing_issue_id.set(None);
            update_issue_fields(
                store,
                issue_id,
                UpdateIssueRequest {
                    git_branch: Some(None),
                    ..Default::default()
                },
                false,
            );
            store.show_toast(store.tr("issuesGitBranchResetDone"), OpsToastTone::Info);
        }
    }
}

pub fn load_git_webhooks(store: ClientStore) {
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() || !store.live_mode.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-webhooks");
        if let Ok(list) =
            authed_request_typed::<Vec<IssueGitWebhookDto>>(store, "GET", &path, None).await
            && same_ws_session(store, sgen, wgen, ws_id)
        {
            store.issues.git_webhooks.set(list);
        }
    });
}

pub fn create_git_webhook(store: ClientStore) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let raw_name = st.git_webhook_name_draft.get_untracked();
    let name = if raw_name.trim().is_empty() {
        "Git Auto-State".to_string()
    } else {
        raw_name.trim().to_string()
    };
    let api_base = store
        .api_base_url
        .get_untracked()
        .trim_end_matches('/')
        .to_string();

    if !store.live_mode.get_untracked() {
        let id = Uuid::new_v4();
        let fake_tok = format!("oarchat_git_demo_{}", &id.simple().to_string()[..12]);
        let full_url = if api_base.is_empty() {
            format!("/v1/issues/git-webhook/{fake_tok}")
        } else {
            format!("{api_base}/v1/issues/git-webhook/{fake_tok}")
        };
        st.git_webhooks.update(|list| {
            list.insert(
                0,
                IssueGitWebhookDto {
                    id,
                    workspace_id: ws_id,
                    name,
                    created_at: Utc::now(),
                },
            );
        });
        st.git_webhook_name_draft.set(String::new());
        st.last_created_webhook_url.set(Some(full_url));
        return;
    }

    let req = CreateIssueGitWebhookRequest { name };
    st.busy.set(true);
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-webhooks");
        let res = authed_request_typed::<CreateIssueGitWebhookResponse>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !same_ws_session(store, sgen, wgen, ws_id) {
            return;
        }
        st.busy.set(false);
        match res {
            Ok(resp) => {
                let full_url = if api_base.is_empty() {
                    resp.webhook_path
                } else {
                    format!("{api_base}{}", resp.webhook_path)
                };
                st.git_webhooks.update(|list| list.insert(0, resp.webhook));
                st.git_webhook_name_draft.set(String::new());
                st.last_created_webhook_url.set(Some(full_url));
            }
            Err(err) => store.show_toast(err.message, OpsToastTone::Error),
        }
    });
}

pub fn revoke_git_webhook(store: ClientStore, webhook_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    st.git_webhooks
        .update(|list| list.retain(|w| w.id != webhook_id));
    if !store.live_mode.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-webhooks/{webhook_id}");
        if let Err(err) =
            authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await
            && same_ws_session(store, sgen, wgen, ws_id)
        {
            store.show_toast(err.message, OpsToastTone::Error);
            load_git_webhooks(store);
        }
    });
}

// ---------------------------------------------------------------------------
// Workspace Labels Catalog, Case-Insensitive Multi-Select & CRUD
// ---------------------------------------------------------------------------

pub fn normalize_client_labels(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for l in raw {
        let clean: String = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.is_empty() || clean.chars().count() > 32 {
            continue;
        }
        let key = clean.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clean);
            if out.len() >= MAX_LABELS_PER_ISSUE {
                break;
            }
        }
    }
    out
}

fn merge_live_workspace_labels(
    ws_id: Uuid,
    mut catalog: Vec<IssueLabelDto>,
    issues: &[IssueDto],
) -> Vec<IssueLabelDto> {
    let mut usage: std::collections::HashMap<String, (String, u32)> =
        std::collections::HashMap::new();
    for iss in issues {
        for lb in &iss.labels {
            let key = lb.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let e = usage.entry(key).or_insert_with(|| (lb.clone(), 0));
            e.1 += 1;
        }
    }
    let mut seen = std::collections::HashSet::new();
    for lb in &mut catalog {
        let key = lb.name.trim().to_ascii_lowercase();
        seen.insert(key.clone());
        lb.issue_count = usage.get(&key).map_or(0, |v| v.1);
    }
    let now = Utc::now();
    for (key, (display, cnt)) in usage {
        if seen.insert(key) {
            catalog.push(IssueLabelDto {
                id: Uuid::new_v4(),
                workspace_id: ws_id,
                name: display.clone(),
                color_token: default_issue_label_tone(&display).to_string(),
                description: String::new(),
                issue_count: cnt,
                created_at: now,
                updated_at: now,
            });
        }
    }
    catalog.sort_by(|a, b| {
        b.issue_count.cmp(&a.issue_count).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    catalog
}

/// Recomputes live `issue_count` across `st.workspace_labels` and ensures any label attached
/// to an issue is represented in the workspace catalog.
pub fn sync_workspace_label_counts(store: ClientStore) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let usage: std::collections::HashMap<String, (String, u32)> =
        st.issues.with_untracked(|list| {
            let mut map = std::collections::HashMap::<String, (String, u32)>::new();
            for iss in list {
                for lb in &iss.labels {
                    let key = lb.trim().to_ascii_lowercase();
                    if key.is_empty() {
                        continue;
                    }
                    let e = map.entry(key).or_insert_with(|| (lb.clone(), 0));
                    e.1 += 1;
                }
            }
            map
        });
    let now = Utc::now();
    st.workspace_labels.update(|catalog| {
        let mut seen = std::collections::HashSet::new();
        for lb in catalog.iter_mut() {
            let key = lb.name.trim().to_ascii_lowercase();
            seen.insert(key.clone());
            lb.issue_count = usage.get(&key).map_or(0, |v| v.1);
        }
        for (key, (display, cnt)) in usage {
            if seen.insert(key) {
                catalog.push(IssueLabelDto {
                    id: Uuid::new_v4(),
                    workspace_id: ws_id,
                    name: display.clone(),
                    color_token: default_issue_label_tone(&display).to_string(),
                    description: String::new(),
                    issue_count: cnt,
                    created_at: now,
                    updated_at: now,
                });
            }
        }
        catalog.sort_by(|a, b| {
            b.issue_count.cmp(&a.issue_count).then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
        });
    });
}

/// Toggles a single label on an existing issue by reading live state at click time
/// (case-insensitive matching + 8-label cap + zero stale closure overwrite).
pub fn toggle_issue_label(store: ClientStore, issue_id: Uuid, label_name: &str) {
    let clean: String = label_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return;
    }
    let key = clean.to_ascii_lowercase();
    let current = store.issues.issues.with_untracked(|list| {
        list.iter()
            .find(|i| i.id == issue_id)
            .map(|i| i.labels.clone())
            .unwrap_or_default()
    });
    let exists = current
        .iter()
        .any(|lb| lb.trim().to_ascii_lowercase() == key);
    let next = if exists {
        current
            .into_iter()
            .filter(|lb| lb.trim().to_ascii_lowercase() != key)
            .collect()
    } else {
        if current.len() >= MAX_LABELS_PER_ISSUE {
            return;
        }
        let mut v = current;
        v.push(clean);
        normalize_client_labels(&v)
    };
    update_issue_fields(
        store,
        issue_id,
        UpdateIssueRequest {
            labels: Some(next),
            ..Default::default()
        },
        false,
    );
}

/// Toggles a label inside the Create Issue / Mobile Quick Create draft (case-insensitive, max 8).
pub fn toggle_draft_label(store: ClientStore, label_name: &str) {
    let clean: String = label_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return;
    }
    let key = clean.to_ascii_lowercase();
    store.issues.draft_labels.update(|cur| {
        let exists = cur.iter().any(|lb| lb.trim().to_ascii_lowercase() == key);
        if exists {
            cur.retain(|lb| lb.trim().to_ascii_lowercase() != key);
        } else if cur.len() < MAX_LABELS_PER_ISSUE {
            cur.push(clean);
        }
    });
}

/// Batch toggles a label across multiple selected issues: removes if every target already has it,
/// otherwise adds it (respecting 8-label cap per issue).
pub fn toggle_batch_label(store: ClientStore, target_ids: Vec<Uuid>, label_name: &str) {
    let clean: String = label_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || target_ids.is_empty() {
        return;
    }
    let key = clean.to_ascii_lowercase();
    let all_have = store.issues.issues.with_untracked(|list| {
        let matched: Vec<&IssueDto> = list.iter().filter(|i| target_ids.contains(&i.id)).collect();
        !matched.is_empty()
            && matched.iter().all(|i| {
                i.labels
                    .iter()
                    .any(|lb| lb.trim().to_ascii_lowercase() == key)
            })
    });
    let req = if all_have {
        BatchUpdateIssuesRequest {
            issue_ids: target_ids,
            remove_labels: Some(vec![clean]),
            ..Default::default()
        }
    } else {
        BatchUpdateIssuesRequest {
            issue_ids: target_ids,
            add_labels: Some(vec![clean]),
            ..Default::default()
        }
    };
    batch_update_issues(store, req);
}

/// Creates a new workspace label (with semantic color tone & optional description) and optionally
/// attaches it immediately to a target issue, Create draft, or multi-select batch.
pub fn create_workspace_label(
    store: ClientStore,
    raw_name: String,
    raw_tone: String,
    raw_desc: String,
    attach_issue: Option<Uuid>,
    attach_draft: bool,
    attach_batch: Vec<Uuid>,
) {
    let st = store.issues;
    if store.is_workspace_guest_untracked() {
        return;
    }
    let name: String = raw_name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 32 {
        return;
    }
    let name_lower = name.to_ascii_lowercase();
    let tone_lc = raw_tone.trim().to_ascii_lowercase();
    let color_token = if ISSUE_LABEL_TONES.contains(&tone_lc.as_str()) {
        tone_lc
    } else {
        default_issue_label_tone(&name).to_string()
    };
    let description: String = raw_desc.trim().chars().take(160).collect();

    let existing_name = st.workspace_labels.with_untracked(|lbs| {
        lbs.iter()
            .find(|l| l.name.trim().to_ascii_lowercase() == name_lower)
            .map(|l| l.name.clone())
    });
    if let Some(ex) = existing_name {
        if let Some(iid) = attach_issue {
            toggle_issue_label(store, iid, &ex);
        } else if attach_draft {
            toggle_draft_label(store, &ex);
        } else if !attach_batch.is_empty() {
            toggle_batch_label(store, attach_batch, &ex);
        }
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let temp_id = Uuid::new_v4();
    let now = Utc::now();
    let dto = IssueLabelDto {
        id: temp_id,
        workspace_id: ws_id,
        name: name.clone(),
        color_token: color_token.clone(),
        description: description.clone(),
        issue_count: 0,
        created_at: now,
        updated_at: now,
    };
    st.workspace_labels.update(|lbs| lbs.insert(0, dto));

    if let Some(iid) = attach_issue {
        toggle_issue_label(store, iid, &name);
    } else if attach_draft {
        toggle_draft_label(store, &name);
    } else if !attach_batch.is_empty() {
        toggle_batch_label(store, attach_batch, &name);
    }
    sync_workspace_label_counts(store);
    store.show_toast(
        store.tr_args("issuesLabelToastCreated", &[("name", &name)]),
        OpsToastTone::Success,
    );

    if !store.live_mode.get_untracked() || ws_id.is_nil() {
        return;
    }
    let req = CreateIssueLabelRequest {
        name: name.clone(),
        color_token: Some(color_token),
        description,
    };
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/issue-labels");
        match authed_request_typed::<IssueLabelDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
        {
            Ok(saved) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    st.workspace_labels.update(|lbs| {
                        if let Some(slot) = lbs.iter_mut().find(|l| l.id == temp_id) {
                            *slot = saved;
                        }
                    });
                    sync_workspace_label_counts(store);
                }
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id) {
                    store.show_toast(err.message, OpsToastTone::Error);
                    hydrate_issues(store, true);
                }
            }
        }
    });
}

/// Updates a workspace label's name, semantic color tone, and/or description (Admin/Owner),
/// atomically cascading any rename across local issues, drafts, and active label filter.
pub fn update_workspace_label(
    store: ClientStore,
    label_id: Uuid,
    new_name: Option<String>,
    new_tone: Option<String>,
    new_desc: Option<String>,
) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let existing = st
        .workspace_labels
        .with_untracked(|lbs| lbs.iter().find(|l| l.id == label_id).cloned());
    let Some(cur) = existing else {
        return;
    };
    let old_lower = cur.name.trim().to_ascii_lowercase();
    let clean_name = new_name
        .map(|n| n.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|n| !n.is_empty() && n.chars().count() <= 32);
    if let Some(ref cn) = clean_name {
        let cn_lower = cn.to_ascii_lowercase();
        if cn_lower != old_lower
            && st.workspace_labels.with_untracked(|lbs| {
                lbs.iter()
                    .any(|l| l.id != label_id && l.name.trim().to_ascii_lowercase() == cn_lower)
            })
        {
            store.show_toast(
                oarchat_i18n::api_error_text::api_error_text(
                    store.locale.get_untracked(),
                    "issue_label_exists",
                    None,
                ),
                OpsToastTone::Error,
            );
            return;
        }
    }
    let clean_tone = new_tone
        .map(|t| t.trim().to_ascii_lowercase())
        .filter(|t| ISSUE_LABEL_TONES.contains(&t.as_str()));
    let clean_desc = new_desc.map(|d| d.trim().chars().take(160).collect::<String>());

    let final_name = clean_name.clone().unwrap_or_else(|| cur.name.clone());
    let final_tone = clean_tone
        .clone()
        .unwrap_or_else(|| cur.color_token.clone());
    let final_desc = clean_desc
        .clone()
        .unwrap_or_else(|| cur.description.clone());

    st.workspace_labels.update(|lbs| {
        if let Some(slot) = lbs.iter_mut().find(|l| l.id == label_id) {
            slot.name = final_name.clone();
            slot.color_token = final_tone.clone();
            slot.description = final_desc.clone();
            slot.updated_at = Utc::now();
        }
    });

    if final_name != cur.name {
        st.issues.update(|list| {
            let cfg = st.git_branch_config.get_untracked();
            for iss in list.iter_mut() {
                if iss
                    .labels
                    .iter()
                    .any(|lb| lb.trim().to_ascii_lowercase() == old_lower)
                {
                    let replaced: Vec<String> = iss
                        .labels
                        .iter()
                        .map(|lb| {
                            if lb.trim().to_ascii_lowercase() == old_lower {
                                final_name.clone()
                            } else {
                                lb.clone()
                            }
                        })
                        .collect();
                    iss.labels = normalize_client_labels(&replaced);
                    if !iss.git_branch_custom {
                        let hint = (!iss.creator_name.trim().is_empty())
                            .then_some(iss.creator_name.as_str());
                        iss.git_branch = generate_issue_git_branch(
                            &cfg,
                            &iss.key,
                            &iss.title,
                            &iss.labels,
                            hint,
                        );
                    }
                }
            }
        });
        st.draft_labels.update(|lbs| {
            for lb in lbs.iter_mut() {
                if lb.trim().to_ascii_lowercase() == old_lower {
                    *lb = final_name.clone();
                }
            }
        });
        if st
            .filter_label
            .get_untracked()
            .as_deref()
            .is_some_and(|f| f.trim().to_ascii_lowercase() == old_lower)
        {
            st.filter_label.set(Some(final_name.clone()));
        }
    }
    sync_workspace_label_counts(store);
    store.show_toast(
        store.tr_args("issuesLabelToastUpdated", &[("name", &final_name)]),
        OpsToastTone::Success,
    );

    if !store.live_mode.get_untracked() || ws_id.is_nil() {
        return;
    }
    let req = UpdateIssueLabelRequest {
        name: clean_name,
        color_token: clean_tone,
        description: clean_desc,
    };
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issue-labels/{label_id}");
        if let Err(err) = authed_request_typed::<IssueLabelDto>(
            store,
            "PATCH",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await
            && same_ws_session(store, sgen, wgen, ws_id)
        {
            store.show_toast(err.message, OpsToastTone::Error);
            hydrate_issues(store, true);
        }
    });
}

/// Deletes a workspace label (Admin/Owner) and removes it from all local issues, drafts, and filters.
pub fn delete_workspace_label(store: ClientStore, label_id: Uuid) {
    let st = store.issues;
    let ws_id = store.active_workspace_id.get_untracked();
    let target = st
        .workspace_labels
        .with_untracked(|lbs| lbs.iter().find(|l| l.id == label_id).cloned());
    let Some(cur) = target else {
        return;
    };
    let target_lower = cur.name.trim().to_ascii_lowercase();

    st.workspace_labels
        .update(|lbs| lbs.retain(|l| l.id != label_id));
    st.issues.update(|list| {
        let cfg = st.git_branch_config.get_untracked();
        for iss in list.iter_mut() {
            if iss
                .labels
                .iter()
                .any(|lb| lb.trim().to_ascii_lowercase() == target_lower)
            {
                iss.labels
                    .retain(|lb| lb.trim().to_ascii_lowercase() != target_lower);
                if !iss.git_branch_custom {
                    let hint =
                        (!iss.creator_name.trim().is_empty()).then_some(iss.creator_name.as_str());
                    iss.git_branch =
                        generate_issue_git_branch(&cfg, &iss.key, &iss.title, &iss.labels, hint);
                }
            }
        }
    });
    st.draft_labels
        .update(|lbs| lbs.retain(|lb| lb.trim().to_ascii_lowercase() != target_lower));
    if st
        .filter_label
        .get_untracked()
        .as_deref()
        .is_some_and(|f| f.trim().to_ascii_lowercase() == target_lower)
    {
        st.filter_label.set(None);
    }
    st.modal.set(IssuesModal::ManageLabels);
    store.show_toast(
        store.tr_args("issuesLabelToastDeleted", &[("name", &cur.name)]),
        OpsToastTone::Success,
    );

    if !store.live_mode.get_untracked() || ws_id.is_nil() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/issue-labels/{label_id}");
        if let Err(err) =
            authed_request_typed::<DeleteIssueLabelResponse>(store, "DELETE", &path, None).await
            && same_ws_session(store, sgen, wgen, ws_id)
        {
            store.show_toast(err.message, OpsToastTone::Error);
            hydrate_issues(store, true);
        }
    });
}
