use super::*;

pub(super) fn is_transient_sync_error(err: &crate::live_api::ApiClientError) -> bool {
    err.status == 0 || err.status == 408 || err.status == 429 || err.status >= 500
}

fn is_version_conflict_error(err: &crate::live_api::ApiClientError) -> bool {
    err.status == 409 || err.code == "notebook_version_conflict"
}

/// Returns `true` when an incoming server `NotebookVaultDto` has the same
/// identity key (`key_fingerprint`) as a locally cached vault but a strictly
/// lower `vault_version` — indicating a server rollback attack (S4-2).
pub(crate) fn is_vault_version_rollback(
    cached: &NotebookVaultDto,
    incoming: &NotebookVaultDto,
) -> bool {
    cached.key_fingerprint == incoming.key_fingerprint
        && incoming.vault_version < cached.vault_version
}

/// Rejects server note DTOs whose `version` regressed below a cached DTO with
/// the same `id` and `workspace_id`, preserving the higher-version local copy (S4-2).
pub(crate) fn reject_note_version_regressions(
    server_notes: &mut [NotebookNoteDto],
    cached_notes: &[NotebookNoteDto],
) {
    if cached_notes.is_empty() || server_notes.is_empty() {
        return;
    }
    let cached_by_id: std::collections::HashMap<Uuid, &NotebookNoteDto> =
        cached_notes.iter().map(|n| (n.id, n)).collect();
    for slot in server_notes.iter_mut() {
        if let Some(cached) = cached_by_id.get(&slot.id)
            && cached.workspace_id == slot.workspace_id
            && slot.version < cached.version
        {
            *slot = (*cached).clone();
        }
    }
}

/// Rejects server folder DTOs whose `version` regressed below a cached DTO with
/// the same `id` and `workspace_id`, preserving the higher-version local copy (S4-2).
pub(crate) fn reject_folder_version_regressions(
    server_folders: &mut [NotebookFolderDto],
    cached_folders: &[NotebookFolderDto],
) {
    if cached_folders.is_empty() || server_folders.is_empty() {
        return;
    }
    let cached_by_id: std::collections::HashMap<Uuid, &NotebookFolderDto> =
        cached_folders.iter().map(|f| (f.id, f)).collect();
    for slot in server_folders.iter_mut() {
        if let Some(cached) = cached_by_id.get(&slot.id)
            && cached.workspace_id == slot.workspace_id
            && slot.version < cached.version
        {
            *slot = (*cached).clone();
        }
    }
}

/// Compares the active E2EE recipients (those with non-empty X25519 public
/// keys) between the snapshot previewed in the Share dialog and a fresh
/// `/member-keys` response so a TOCTOU recipient injection or key substitution
/// aborts sharing and refreshes the UI before wrapping DEKs (S4-3).
pub(crate) fn previewed_recipients_match(
    previewed: &[NotebookMemberKeyDto],
    fetched: &[NotebookMemberKeyDto],
) -> bool {
    let extract = |list: &[NotebookMemberKeyDto]| {
        list.iter()
            .filter(|m| !m.x25519_public_key_b64.trim().is_empty())
            .map(|m| {
                (
                    m.user_id,
                    m.x25519_public_key_b64.trim().to_string(),
                    m.key_fingerprint.trim().to_string(),
                )
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    extract(previewed) == extract(fetched)
}

fn note_needs_dek_rotation(nb: NotebookClientState, note: &DecryptedNotebookNote) -> bool {
    note.needs_dek_rotation() || nb.notes_needing_dek_rotation.with(|s| s.contains(&note.id))
}

fn encrypt_and_persist_local_note_snapshot(
    nb: NotebookClientState,
    note: &DecryptedNotebookNote,
    persist_disk: bool,
) -> Option<NotebookNoteDto> {
    if note_needs_dek_rotation(nb, note) {
        let secrets = nb.secrets.with(|s| s.clone())?;
        let next_epoch = note.key_epoch.saturating_add(1);
        let nctx = NoteCryptoContext {
            workspace_id: note.workspace_id,
            note_id: note.id,
            owner_id: note.owner_id,
            scope: "private",
            channel_id: None,
            key_epoch: next_epoch,
            is_locked: note.is_locked,
        };
        let enc =
            notebook_crypto::encrypt_note_payload(&note.payload, &nctx, &secrets, &[]).ok()?;
        let ct_len = enc.ciphertext_b64.len() as i64;
        let dto = NotebookNoteDto {
            id: note.id,
            workspace_id: note.workspace_id,
            owner_id: note.owner_id,
            scope: "private".to_string(),
            channel_id: None,
            archived_channel_id: note.archived_channel_id,
            folder_id: note.folder_id,
            is_pinned: note.is_pinned,
            is_starred: note.is_starred,
            is_locked: note.is_locked,
            key_epoch: next_epoch,
            cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string(),
            ciphertext_b64: enc.ciphertext_b64.clone(),
            ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
            content_size_bytes: ct_len,
            version: note.version,
            trashed_at: note.trashed_at,
            created_at: note.created_at,
            updated_at: note.updated_at,
            envelope: enc.envelopes.first().cloned(),
            member_count: 1,
        };
        upsert_raw_note_dto(nb, dto.clone());
        if persist_disk {
            crate::local_cache::upsert_notebook_notes_async(vec![dto.clone()]);
        }
        return Some(dto);
    }
    let dek = note.dek?;
    let nctx = note_crypto_ctx(note);
    let (ct, nonce) =
        notebook_crypto::encrypt_note_with_existing_dek(&note.payload, &dek, &nctx).ok()?;
    Some(persist_local_encrypted_note_snapshot(
        nb,
        note,
        ct,
        nonce,
        persist_disk,
    ))
}

fn is_note_locally_dirty(nb: NotebookClientState, note_id: Uuid) -> bool {
    nb.in_flight_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
        || nb.in_flight_shares.with(|s| s.contains(&note_id))
        || nb.pending_resave_after_save.with(|s| s.contains(&note_id))
        || nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.pending_offline_saves.with(|s| s.contains(&note_id))
        || nb.pending_note_trash_ops.with(|m| m.contains_key(&note_id))
        || nb.in_flight_trash_ops.with(|s| s.contains(&note_id))
        || nb.save_debounce_gen.with(|m| m.contains_key(&note_id))
        || nb.md_source_dirty_note.get() == Some(note_id)
}

fn close_overlays_targeting_notes(store: ClientStore, del_set: &std::collections::HashSet<Uuid>) {
    use crate::state::ActiveOverlay as Ov;
    let should_close = store.overlay.with_untracked(|ov| {
        matches!(
            ov,
            Some(
                Ov::NotebookShare(id)
                    | Ov::NotebookMoreSheet(id)
                    | Ov::NotebookMoveToFolder(id)
                    | Ov::ConfirmTrashNotebookNote(id)
                    | Ov::ConfirmDestroyNotebookNote(id)
                    | Ov::ConfirmDeleteNotebookBlock { note_id: id, .. }
                    | Ov::ConfirmDeleteNotebookImage { note_id: id, .. }
                    | Ov::ConfirmNotebookLocalFileDrop { note_id: id, .. }
            ) if del_set.contains(id)
        )
    });
    if should_close {
        store.close_overlay();
    }
}

fn apply_deleted_note_tombstones(store: ClientStore, workspace_id: Uuid, deleted_ids: &[Uuid]) {
    if deleted_ids.is_empty() {
        return;
    }
    let nb = store.notebook;
    let mut del_set: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
    let mut preserved_any_conflict = false;
    let mut deferred_any_locked = false;
    for &id in deleted_ids {
        let user_deleted_locally = nb.pending_offline_deletes.with(|s| s.contains(&id));
        if is_note_locally_dirty(nb, id) && !user_deleted_locally {
            let can_fork = nb.is_unlocked_untracked()
                && nb.find_any_note(id).is_some_and(|n| !n.is_locked_hidden());
            if can_fork {
                if nb.md_source_dirty_note.get() == Some(id) {
                    flush_markdown_source_if_active(store, Some(id));
                }
                if preserve_local_conflict_copy(store, id).is_some() {
                    preserved_any_conflict = true;
                    del_set.insert(id);
                } else {
                    // Vault secrets unavailable (e.g. locked mid-flight): defer
                    // tombstone wipe so unlocking retries and forks safely (S5B-4).
                    nb.pending_offline_saves.with(|s| {
                        s.insert(id);
                    });
                    deferred_any_locked = true;
                }
            } else {
                // Vault or note is locked (or conflict fork could not encrypt right now):
                // defer tombstone wipe and keep `id` queued so unlocking retries and forks
                // the Conflict Copy safely instead of destroying unsynced edits (S5B-4).
                nb.pending_offline_saves.with(|s| {
                    s.insert(id);
                });
                deferred_any_locked = true;
            }
        } else {
            del_set.insert(id);
        }
    }
    if deferred_any_locked {
        persist_offline_queue(store, workspace_id);
    }
    if preserved_any_conflict {
        store.show_toast(
            store.tr("notebookConflictPreservedToast"),
            OpsToastTone::Warning,
        );
    }
    if del_set.is_empty() {
        return;
    }
    let mut active_removed = false;
    let mut changed = false;
    for &nid in &del_set {
        crate::local_cache::delete_notebook_note_async(workspace_id, nid);
        if let Some(old) = nb.find_any_note(nid) {
            nb.purge_note_image_ram_caches(&old);
            changed = true;
        }
        nb.evict_note_markdown_cache(nid);
        nb.remove_note_from_index_async(nid);
    }
    nb.raw_encrypted_notes.with(|all| {
        let before = all.len();
        all.retain(|n| !del_set.contains(&n.id));
        if all.len() != before {
            changed = true;
        }
    });
    nb.pending_offline_creates.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.pending_offline_saves.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.pending_offline_deletes.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.pending_note_trash_ops.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.pending_note_folder_moves.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.pending_blob_deletes.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.pending_resave_after_save.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.pending_save_after_create.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.save_debounce_gen.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.lock_flushed_while_saving.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.in_flight_trash_ops.with(|s| {
        for nid in &del_set {
            s.remove(nid);
        }
    });
    nb.in_flight_note_folder_moves.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    nb.pending_note_folder_move_prev.with(|m| {
        for nid in &del_set {
            m.remove(nid);
        }
    });
    if nb
        .md_source_dirty_note
        .get()
        .is_some_and(|dirty_id| del_set.contains(&dirty_id))
    {
        nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
        nb.md_source_dirty_note.replace(None);
    }
    if nb.hydrated_workspace.get() == Some(workspace_id) {
        persist_offline_queue(store, workspace_id);
    } else if let Some(uid) = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())
    {
        // Unhydrated workspace: prune ONLY the deleted note IDs from the
        // persisted queue so unrelated offline entries are never wiped (W6-03).
        let origin = store.api_base_url.get_untracked();
        for &nid in &del_set {
            remove_note_from_persisted_notebook_offline_queue(uid, &origin, workspace_id, nid);
        }
    }
    close_overlays_targeting_notes(store, &del_set);
    if nb
        .tag_editor_note_id
        .get_untracked()
        .is_some_and(|tid| del_set.contains(&tid))
    {
        nb.tag_editor_note_id.set(None);
        nb.tag_draft_input.set(String::new());
    }
    if nb.context_menu.with_untracked(Option::is_some) {
        nb.context_menu.set(None);
    }
    nb.notes.update(|all| {
        let before = all.len();
        all.retain(|n| !del_set.contains(&n.id));
        if all.len() != before {
            changed = true;
        }
    });
    if nb
        .panel_preview_note
        .get_untracked()
        .is_some_and(|(_, pid)| del_set.contains(&pid))
    {
        nb.panel_preview_note.set(None);
        nb.panel_editing.set(false);
    }
    if nb
        .active_note_id
        .get_untracked()
        .is_some_and(|aid| del_set.contains(&aid))
    {
        active_removed = true;
        nb.mobile_detail_open.set(false);
        nb.mobile_editing.set(false);
        // Do NOT clear `active_note_id` before `sync_active_note_to_filtered()`,
        // otherwise removing the last visible note leaves `cur == resolved == None`
        // and skips clearing `md_source_draft` / `md_preserved_images` (W2b-22).
        nb.sync_active_note_to_filtered();
        if nb.active_note_id.get_untracked().is_none() {
            nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
            nb.md_source_dirty_note.replace(None);
            nb.md_source_draft.set(String::new());
            nb.md_preserved_images.with(|m| m.clear());
            nb.md_preserved_quotes.with(|q| q.clear());
        }
    }
    if changed || active_removed {
        nb.bump_structure();
    }
}

/// Unified WS handler for `WsServerEvent::NotebookNoteDeleted` (#028): cleans
/// local cache, in-memory & persisted offline queues (even for inactive
/// workspaces), note-targeted overlays, and re-syncs `active_note_id` to the
/// active filter instead of unfiltered notes.
pub fn handle_ws_note_deleted(store: ClientStore, workspace_id: Uuid, note_id: Uuid) {
    if store.active_workspace_id.get_untracked() == workspace_id {
        // `apply_deleted_note_tombstones` handles `delete_notebook_note_async`
        // ONLY for IDs that actually enter `del_set` (skipping deferred dirty
        // locked notes so unsynced local ciphertext is never wiped before
        // unlock, S5B-4) and guards `persist_offline_queue` on
        // `nb.hydrated_workspace == Some(workspace_id)` (W6-03).
        apply_deleted_note_tombstones(store, workspace_id, &[note_id]);
    } else if let Some(uid) = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())
    {
        let origin = store.api_base_url.get_untracked();
        let persisted_q = load_persisted_notebook_offline_queue(uid, &origin, workspace_id);
        let has_unsynced_local_edits = !persisted_q.pending_note_deletes.contains(&note_id)
            && (persisted_q.pending_note_creates.contains(&note_id)
                || persisted_q.pending_note_saves.contains(&note_id));
        if !has_unsynced_local_edits {
            crate::local_cache::delete_notebook_note_async(workspace_id, note_id);
            remove_note_from_persisted_notebook_offline_queue(uid, &origin, workspace_id, note_id);
        }
    } else {
        crate::local_cache::delete_notebook_note_async(workspace_id, note_id);
    }
}

/// Pulls incremental Notebook deltas (notes, tombstones, folders) after a WS
/// reconnect so edits/deletions from other devices during the outage converge
/// immediately without waiting for the user to reopen Notebook (#039).
pub fn catch_up_notebook_after_reconnect(store: ClientStore, ws_id: Uuid) {
    let nb = store.notebook;
    if !has_live_session(store)
        || ws_id.is_nil()
        || store.active_workspace_id.get_untracked() != ws_id
    {
        return;
    }
    let relevant = nb.hydrated_workspace.get() == Some(ws_id)
        || store.rail_view.get_untracked() == crate::state::RailView::Notebook
        || store.right_panel.get_untracked() == crate::state::RightPanel::ChannelNotebook
        || nb.is_unlocked_untracked();
    if !relevant {
        return;
    }
    // Always route reconnect catch-up through `hydrate_notebook` so vault key
    // rotation is checked AND offline-hydrated (`last_sync_seq == 0`) workspaces
    // run full reconciliation to prune remote deletions (W2b-23).
    hydrate_notebook(store);
}

/// Paginated fetch of workspace notes, folders, and tombstones using the
/// strict monotonic `sync_seq` cursor (`AND n.sync_seq > $since`) and
/// 401-refreshing auth.
///
/// Returns `(notes, folders, deleted_ids, latest_seq, has_more)`. When
/// `has_more` is `true` (e.g. a very large workspace hit the 50-page batch cap),
/// callers MUST NOT replace the full local cache and should continue draining
/// remaining pages asynchronously via `continue_paginated_notebook_hydration` (#8).
pub(super) async fn fetch_workspace_notebooks_paginated(
    store: ClientStore,
    ws_id: Uuid,
    since_version: Option<i64>,
) -> Result<
    (
        Vec<NotebookNoteDto>,
        Vec<NotebookFolderDto>,
        Vec<Uuid>,
        i64,
        bool,
    ),
    crate::live_api::ApiClientError,
> {
    let mut notes: Vec<NotebookNoteDto> = Vec::new();
    let mut note_index: std::collections::HashMap<Uuid, usize> = std::collections::HashMap::new();
    let mut folders: Vec<NotebookFolderDto> = Vec::new();
    let mut deleted_ids: Vec<Uuid> = Vec::new();
    let mut seen_deleted = std::collections::HashSet::new();
    let mut cursor = since_version;
    let mut latest_seq = since_version.unwrap_or(0);
    let mut has_more = false;

    for page in 0..50 {
        let mut path = format!("/v1/workspaces/{ws_id}/notebooks?include_trashed=true&limit=200");
        if let Some(sv) = cursor
            && sv > 0
        {
            path.push_str(&format!("&since_version={sv}"));
        }
        let resp = authed_request_typed::<NotebookListResponse>(store, "GET", &path, None).await?;
        if page == 0 {
            folders = resp.folders;
        }
        latest_seq = latest_seq.max(resp.sync_version);
        for did in resp.deleted_note_ids {
            if seen_deleted.insert(did) {
                deleted_ids.push(did);
            }
        }
        for n in resp.notes {
            if let Some(&idx) = note_index.get(&n.id) {
                notes[idx] = n;
            } else {
                note_index.insert(n.id, notes.len());
                notes.push(n);
            }
        }
        if resp.has_more != Some(true) {
            has_more = false;
            break;
        }
        // Backend uses strict `n.sync_seq > $4`, so pass `resp.sync_version`
        // directly without `+ 1` (avoids off-by-one skipping `sync_version + 1`).
        let next_cursor = resp.sync_version;
        if cursor.is_some_and(|c| next_cursor <= c) {
            has_more = false;
            break;
        }
        cursor = Some(next_cursor);
        has_more = true;
    }
    Ok((notes, folders, deleted_ids, latest_seq, has_more))
}

/// Continues draining additional notebook pages when a workspace exceeds the
/// 50-page batch window, merging every subsequent batch without truncating or
/// wiping local cache (#8).
pub(super) fn continue_paginated_notebook_hydration(
    store: ClientStore,
    ws_id: Uuid,
    sgen: u64,
    expected_hydrate_gen: u64,
    start_cursor: i64,
) {
    if start_cursor <= 0 || !has_live_session(store) {
        return;
    }
    spawn_app(async move {
        let nb = store.notebook;
        let mut cursor = start_cursor;
        loop {
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || nb.hydrate_gen.get() != expected_hydrate_gen
                || !has_live_session(store)
            {
                return;
            }
            let Ok((delta_notes, _folders, deleted_ids, latest_seq, has_more)) =
                fetch_workspace_notebooks_paginated(store, ws_id, Some(cursor)).await
            else {
                return;
            };
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || nb.hydrate_gen.get() != expected_hydrate_gen
            {
                return;
            }
            if !deleted_ids.is_empty() {
                apply_deleted_note_tombstones(store, ws_id, &deleted_ids);
            }
            let skipped =
                merge_server_notes_into_store_async(store, ws_id, sgen, delta_notes, None).await;
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || nb.hydrate_gen.get() != expected_hydrate_gen
            {
                return;
            }
            if !skipped {
                nb.last_sync_seq
                    .replace(nb.last_sync_seq.get().max(latest_seq));
            }
            if !has_more || latest_seq <= cursor {
                break;
            }
            cursor = latest_seq;
        }
    });
}

/// Hydrates the Notebook vault & encrypted notes when the user opens Notebook or
/// switches workspace. Offline-first with strict 401-refresh, session/workspace
/// stale-guard, and fail-closed error handling (never misclassifies 401/network
/// errors as a first-time `Setup`).
pub fn hydrate_notebook(store: ClientStore) {
    hydrate_notebook_inner(store, false);
}

/// Forces a full server snapshot reconciliation (`since_version = None`),
/// bypassing the `last_sync_seq > 0` incremental fast path so permanent failures
/// on queued note moves or offline folder deletions can restore authoritative
/// server `folder_id` assignments (W2b-07).
pub(super) fn force_full_notebook_reconcile(store: ClientStore, ws_id: Uuid) {
    if !ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id {
        return;
    }
    hydrate_notebook_inner(store, true);
}

fn hydrate_notebook_inner(store: ClientStore, force_full: bool) {
    let nb = store.notebook;
    if !has_live_session(store) {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let uid = store.current_user_id.get_untracked();
    let base_url = store.api_base_url.get_untracked();
    let key_scope = keychain_scope_for(store);
    let hgen = nb.hydrate_gen.with(|g| {
        *g = g.wrapping_add(1);
        *g
    });
    let is_still_current = move || {
        store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == ws_id
            && nb.hydrate_gen.with(|g| *g) == hgen
    };

    spawn_app(async move {
        let vault_res = authed_request_typed::<NotebookVaultResponse>(
            store,
            "GET",
            "/v1/me/notebook/vault",
            None,
        )
        .await;
        if !is_still_current() {
            return;
        }
        let vault = match vault_res {
            Ok(NotebookVaultResponse { vault: Some(v) }) => v,
            Ok(NotebookVaultResponse { vault: None }) => {
                // Server authoritatively confirmed user has not set up a vault yet.
                batch(|| {
                    nb.vault_dto.set(None);
                    nb.has_recovery_code.set(false);
                    nb.key_fingerprint.set(String::new());
                    nb.error_text.set(None);
                    nb.vault_stage.set(NotebookVaultStage::Setup);
                });
                return;
            }
            Err(err) => {
                let cached = if let Some(existing) = nb.vault_dto.get_untracked() {
                    Some(existing)
                } else if let Some(u) = uid {
                    crate::local_cache::load_notebook_vault_async(u, base_url.clone()).await
                } else {
                    None
                };
                if !is_still_current() {
                    return;
                }
                let Some(v) = cached else {
                    // Never send an existing user into `Setup` on 401/network failure!
                    let msg = if !err.message.is_empty() {
                        err.message
                    } else if !err.code.is_empty() {
                        err.code
                    } else {
                        store.tr("notebookOfflineSaved")
                    };
                    batch(|| {
                        nb.error_text.set(Some(msg));
                        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    });
                    return;
                };
                v
            }
        };

        // Detect cross-device vault reset / identity key rotation AND guard
        // against same-key `vault_version` rollback even when locked or on cold
        // start by inspecting both in-memory and disk-cached vaults BEFORE
        // overwriting cached state (W2b-11, S4-2).
        let mem_vault = nb.vault_dto.get_untracked();
        let disk_vault = if let Some(u) = uid {
            let v = crate::local_cache::load_notebook_vault_async(u, base_url.clone()).await;
            if !is_still_current() {
                return;
            }
            v
        } else {
            None
        };
        let cached_vault: Option<NotebookVaultDto> = match (mem_vault, disk_vault) {
            (Some(m), Some(d)) if m.key_fingerprint == d.key_fingerprint => {
                if d.vault_version > m.vault_version {
                    Some(d)
                } else {
                    Some(m)
                }
            }
            (Some(m), _) => Some(m),
            (None, Some(d)) => Some(d),
            (None, None) => None,
        };
        let prev_fp: Option<String> = nb
            .secrets
            .with(|s| s.as_ref().map(|sec| sec.key_fingerprint.clone()))
            .or_else(|| cached_vault.as_ref().map(|v| v.key_fingerprint.clone()))
            .or_else(|| {
                let kf = nb.key_fingerprint.get_untracked();
                (!kf.is_empty()).then_some(kf)
            });
        let fingerprint_rotated = prev_fp.is_some_and(|old| old != vault.key_fingerprint);
        // Security (S4-2): Reject server vault rollback when the same identity
        // key (`key_fingerprint`) is returned with a lower `vault_version`.
        if !fingerprint_rotated
            && let Some(ref cached_v) = cached_vault
            && is_vault_version_rollback(cached_v, &vault)
        {
            batch(|| {
                nb.has_recovery_code.set(cached_v.has_recovery_code);
                nb.key_fingerprint.set(cached_v.key_fingerprint.clone());
                nb.vault_dto.set(Some(cached_v.clone()));
                nb.error_text.set(Some(store.tr("errNetwork")));
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            });
            return;
        }
        if fingerprint_rotated {
            clear_keychain_on_logout(store);
            if let Some(u) = uid {
                clear_persisted_notebook_offline_queue_for_workspace(u, &base_url, ws_id);
            }
            crate::local_cache::clear_notebook_cache_async(uid, ws_id);
            nb.pending_offline_creates.with(|s| s.clear());
            nb.pending_offline_saves.with(|s| s.clear());
            nb.pending_offline_deletes.with(|s| s.clear());
            nb.pending_note_trash_ops.with(|m| m.clear());
            nb.pending_folder_creates.with(|s| s.clear());
            nb.pending_folder_updates.with(|s| s.clear());
            nb.pending_folder_deletes.with(|s| s.clear());
            nb.pending_note_folder_moves.with(|m| m.clear());
            nb.pending_note_folder_move_prev.with(|m| m.clear());
            nb.raw_encrypted_notes.replace(Vec::new());
            nb.raw_encrypted_folders.replace(Vec::new());
            nb.hydrated_workspace.replace(None);
            nb.last_sync_seq.replace(0);
            nb.wipe_decrypted_memory(NotebookVaultStage::NewDeviceUnlock);
        }

        if let Some(u) = uid {
            crate::local_cache::save_notebook_vault_async(u, vault.clone());
        }
        batch(|| {
            nb.has_recovery_code.set(vault.has_recovery_code);
            nb.key_fingerprint.set(vault.key_fingerprint.clone());
            nb.vault_dto.set(Some(vault.clone()));
            nb.error_text.set(None);
        });

        // If this workspace is ALREADY hydrated and unlocked (e.g. re-clicking
        // the Notebook rail tab or receiving `NotebookVaultUpdated`), perform
        // an incremental merge instead of a full `nb.notes.set(...)` overwrite
        // so active debounced edits and in-flight creates are never wiped (#011),
        // unless caller explicitly requested `force_full` reconciliation (W2b-07).
        if !force_full
            && !fingerprint_rotated
            && nb.hydrated_workspace.get() == Some(ws_id)
            && nb.is_unlocked_untracked()
            && nb.last_sync_seq.get() > 0
        {
            handle_ws_folders_updated(store, ws_id);
            flush_pending_offline_saves(store);
            return;
        }

        // Hydrate persisted offline sync queue for this (account, origin, workspace)
        // BEFORE fetching server state so un-uploaded notes, edits, deletes, and
        // folder mutations survive app restarts and workspace switches (H2 + H6 + M3).
        if !fingerprint_rotated && let Some(u) = uid {
            let persisted_q = load_persisted_notebook_offline_queue(u, &base_url, ws_id);
            nb.pending_offline_creates.with(|s| {
                s.extend(persisted_q.pending_note_creates);
            });
            nb.pending_offline_saves.with(|s| {
                s.extend(persisted_q.pending_note_saves);
            });
            nb.pending_offline_deletes.with(|s| {
                s.extend(persisted_q.pending_note_deletes);
            });
            nb.pending_note_trash_ops.with(|m| {
                for (nid, want_trash) in persisted_q.pending_note_trash_ops {
                    m.entry(nid).or_insert(want_trash);
                }
            });
            nb.pending_folder_creates.with(|s| {
                s.extend(persisted_q.pending_folder_creates);
            });
            nb.pending_folder_updates.with(|s| {
                s.extend(persisted_q.pending_folder_updates);
            });
            nb.pending_folder_deletes.with(|s| {
                s.extend(persisted_q.pending_folder_deletes);
            });
            nb.pending_note_folder_moves.with(|m| {
                for (nid, fid) in persisted_q.pending_note_folder_moves {
                    m.entry(nid).or_insert(fid);
                }
            });
            nb.pending_blob_deletes.with(|m| {
                for (nid, bids) in persisted_q.pending_blob_deletes {
                    let entry = m.entry(nid).or_default();
                    for bid in bids {
                        if !entry.contains(&bid) {
                            entry.push(bid);
                        }
                    }
                }
            });
        }

        let mut continuation_cursor: Option<i64> = None;
        let (fetched_notes, fetched_folders) =
            match fetch_workspace_notebooks_paginated(store, ws_id, None).await {
                Ok((mut server_notes, mut server_folders, _deleted_ids, latest_seq, has_more)) => {
                    if !is_still_current() {
                        return;
                    }
                    nb.last_sync_seq.replace(latest_seq);
                    // Before merging server_notes on the full path (e.g. `last_sync_seq == 0`
                    // or `force_full`), flush any active Markdown source draft and snapshot
                    // active debounced rich-block edits into `raw_encrypted_notes` so live
                    // typing is NEVER clobbered by full decryption (W2b-11).
                    if nb.is_unlocked_untracked() {
                        flush_markdown_source_if_active(store, None);
                        let mut live_dirty_ids: std::collections::HashSet<Uuid> =
                            std::collections::HashSet::new();
                        nb.save_debounce_gen
                            .with(|m| live_dirty_ids.extend(m.keys().copied()));
                        nb.pending_resave_after_save
                            .with(|s| live_dirty_ids.extend(s.iter().copied()));
                        nb.in_flight_saves.with(|m| {
                            live_dirty_ids.extend(
                                m.iter()
                                    .filter(|&(_, &(_, entry_ws))| entry_ws == ws_id)
                                    .map(|(&nid, _)| nid),
                            );
                        });
                        if let Some(dirty_md) = nb.md_source_dirty_note.get() {
                            live_dirty_ids.insert(dirty_md);
                        }
                        for did in live_dirty_ids {
                            if let Some(note) = nb.find_active_note(did)
                                && !note.is_locked_hidden()
                            {
                                let _ = encrypt_and_persist_local_note_snapshot(nb, &note, true);
                            }
                        }
                    }

                    let queue = snapshot_offline_queue(nb);
                    // Also collect ALL active in-flight / debounced / dirty note &
                    // folder IDs so concurrent hydration never clobbers live edits (#011).
                    let collect_active_dirty_notes = || {
                        let mut set: std::collections::HashSet<Uuid> =
                            std::collections::HashSet::new();
                        nb.save_debounce_gen.with(|m| set.extend(m.keys().copied()));
                        if let Some(dirty_md) = nb.md_source_dirty_note.get() {
                            set.insert(dirty_md);
                        }
                        nb.in_flight_creates.with(|s| set.extend(s.iter().copied()));
                        nb.in_flight_saves.with(|m| {
                            set.extend(
                                m.iter()
                                    .filter(|&(_, &(_, entry_ws))| entry_ws == ws_id)
                                    .map(|(&nid, _)| nid),
                            );
                        });
                        nb.pending_resave_after_save
                            .with(|s| set.extend(s.iter().copied()));
                        nb.in_flight_shares.with(|s| set.extend(s.iter().copied()));
                        set
                    };
                    let active_dirty_notes = collect_active_dirty_notes();
                    let mut active_deleting_notes = queue.pending_note_deletes.clone();
                    nb.in_flight_deletes
                        .with(|s| active_deleting_notes.extend(s.iter().copied()));
                    let active_in_flight_folders: std::collections::HashSet<Uuid> = nb
                        .in_flight_folder_ops
                        .with(|m| m.keys().copied().collect());
                    let active_in_flight_folder_deletes: std::collections::HashSet<Uuid> = nb
                        .in_flight_folder_deletes
                        .with(|m| m.keys().copied().collect());

                    let has_local_overrides = !queue.is_empty()
                        || !active_dirty_notes.is_empty()
                        || !active_deleting_notes.is_empty()
                        || !active_in_flight_folders.is_empty()
                        || !active_in_flight_folder_deletes.is_empty();
                    // Load cached disk folders & notes when identity key did not
                    // rotate so we both preserve offline/dirty overrides AND
                    // enforce monotonic version rollback defense across cold
                    // starts (W4a-F01, S4-2).
                    let (disk_folders, disk_notes) = if !fingerprint_rotated {
                        let df = crate::local_cache::load_notebook_folders_async(
                            ws_id,
                            uid,
                            base_url.clone(),
                        )
                        .await;
                        let dn = crate::local_cache::load_notebook_notes_async(
                            ws_id,
                            uid,
                            base_url.clone(),
                        )
                        .await;
                        if !is_still_current() {
                            return;
                        }
                        (df, dn)
                    } else {
                        (Vec::new(), Vec::new())
                    };
                    if has_local_overrides {
                        // Re-read persisted queue AND live dirty set AFTER async disk
                        // loads so PATCHes that converged while loading are no longer
                        // treated as pending stale saves (W4a-F01, W5-02).
                        let fresh_queue = uid
                            .map(|u| load_persisted_notebook_offline_queue(u, &base_url, ws_id))
                            .unwrap_or_default();
                        let fresh_active_dirty_notes = collect_active_dirty_notes();
                        let mut local_raw_notes = disk_notes.clone();
                        nb.raw_encrypted_notes.with(|ram| {
                            for n in ram {
                                if let Some(slot) =
                                    local_raw_notes.iter_mut().find(|x| x.id == n.id)
                                {
                                    if n.version >= slot.version {
                                        *slot = n.clone();
                                    }
                                } else {
                                    local_raw_notes.push(n.clone());
                                }
                            }
                        });
                        let mut local_raw_folders = disk_folders.clone();
                        nb.raw_encrypted_folders.with(|ram| {
                            for f in ram {
                                if let Some(slot) =
                                    local_raw_folders.iter_mut().find(|x| x.id == f.id)
                                {
                                    if f.version >= slot.version {
                                        *slot = f.clone();
                                    }
                                } else {
                                    local_raw_folders.push(f.clone());
                                }
                            }
                        });

                        // ALWAYS preserve local unsynced/dirty note DTOs (even when server
                        // version is newer!) so unlocking triggers PATCH -> 409 -> Conflict Copy
                        // instead of silently overwriting local offline/active edits (#4, #011),
                        // while never downgrading version when ciphertext is identical (W4a-F01).
                        let mut preserve_note_ids = fresh_queue.pending_note_saves.clone();
                        preserve_note_ids.extend(fresh_queue.pending_note_creates.iter().copied());
                        preserve_note_ids.extend(fresh_active_dirty_notes.iter().copied());
                        for pid in &preserve_note_ids {
                            if let Some(local_dto) = local_raw_notes.iter().find(|n| n.id == *pid) {
                                if let Some(slot) = server_notes.iter_mut().find(|n| n.id == *pid) {
                                    if !(local_dto.version < slot.version
                                        && local_dto.ciphertext_b64 == slot.ciphertext_b64
                                        && local_dto.ciphertext_nonce_b64
                                            == slot.ciphertext_nonce_b64)
                                    {
                                        *slot = local_dto.clone();
                                    }
                                } else {
                                    server_notes.push(local_dto.clone());
                                }
                            }
                        }
                        if !active_deleting_notes.is_empty() {
                            server_notes.retain(|n| !active_deleting_notes.contains(&n.id));
                        }
                        if !queue.pending_note_trash_ops.is_empty() {
                            let now = Utc::now();
                            for n in &mut server_notes {
                                if let Some(&want_trash) = queue.pending_note_trash_ops.get(&n.id) {
                                    n.trashed_at = want_trash.then_some(now);
                                }
                            }
                        }
                        if !queue.pending_note_folder_moves.is_empty() {
                            for n in &mut server_notes {
                                if let Some(&target_fid) =
                                    queue.pending_note_folder_moves.get(&n.id)
                                {
                                    n.folder_id = target_fid;
                                }
                            }
                        }

                        let mut deleting_folders = queue.pending_folder_deletes.clone();
                        deleting_folders.extend(active_in_flight_folder_deletes.iter().copied());
                        for &fid in &active_in_flight_folders {
                            if !queue.pending_folder_creates.contains(&fid)
                                && !local_raw_folders.iter().any(|f| f.id == fid)
                            {
                                deleting_folders.insert(fid);
                            }
                        }
                        let mut preserve_folder_ids = queue.pending_folder_updates.clone();
                        preserve_folder_ids.extend(queue.pending_folder_creates.iter().copied());
                        preserve_folder_ids.extend(active_in_flight_folders.iter().copied());
                        for fid in &preserve_folder_ids {
                            if deleting_folders.contains(fid) {
                                continue;
                            }
                            if let Some(local_f) = local_raw_folders.iter().find(|f| f.id == *fid) {
                                if let Some(slot) = server_folders.iter_mut().find(|f| f.id == *fid)
                                {
                                    if local_f.version >= slot.version {
                                        *slot = local_f.clone();
                                    }
                                } else {
                                    server_folders.push(local_f.clone());
                                }
                            }
                        }
                        if !deleting_folders.is_empty() {
                            server_folders.retain(|f| !deleting_folders.contains(&f.id));
                        }
                    }
                    // Security (S4-2) + W5-02: Never let a rolled-back or stale
                    // server response downgrade any note or folder below a
                    // higher-version cached copy in disk cache or RAM.
                    if !fingerprint_rotated {
                        reject_note_version_regressions(&mut server_notes, &disk_notes);
                        reject_folder_version_regressions(&mut server_folders, &disk_folders);
                        nb.raw_encrypted_notes.with(|ram| {
                            reject_note_version_regressions(&mut server_notes, ram);
                        });
                        nb.raw_encrypted_folders.with(|ram| {
                            reject_folder_version_regressions(&mut server_folders, ram);
                        });
                    }
                    if has_more {
                        // Never replace the full local cache with a truncated page batch (#8).
                        crate::local_cache::upsert_notebook_notes_async(server_notes.clone());
                        crate::local_cache::replace_notebook_folders_cache_async(
                            ws_id,
                            server_folders.clone(),
                        );
                        continuation_cursor = Some(latest_seq);
                    } else {
                        crate::local_cache::replace_notebook_workspace_cache_async(
                            ws_id,
                            server_notes.clone(),
                            server_folders.clone(),
                        );
                    }
                    (server_notes, server_folders)
                }
                Err(_) => (
                    crate::local_cache::load_notebook_notes_async(ws_id, uid, base_url.clone())
                        .await,
                    crate::local_cache::load_notebook_folders_async(ws_id, uid, base_url.clone())
                        .await,
                ),
            };
        if !is_still_current() {
            return;
        }
        nb.raw_encrypted_notes.replace(fetched_notes.clone());
        nb.raw_encrypted_folders.replace(fetched_folders.clone());
        nb.hydrated_workspace.replace(Some(ws_id));

        // Do NOT auto-decrypt and override `RecoveryOptional` while the user is
        // still on the one-time recovery code confirmation screen (W4a-F03).
        if nb.vault_stage.get_untracked() == NotebookVaultStage::RecoveryOptional {
            return;
        }
        if let Some(sec) = nb.secrets.with(|s| s.clone()) {
            // Pass `continuation_cursor` + `hgen` so page 51+ continuation starts
            // ONLY after pages 1..=50 commit and aborts on any re-hydration (#011, W2b-11).
            decrypt_raw_notes_into_store_async_with_continuation(
                store,
                fetched_notes,
                fetched_folders,
                sec,
                ws_id,
                sgen,
                continuation_cursor.map(|cur| (hgen, cur)),
            );
            return;
        }

        if let Some(next_cur) = continuation_cursor {
            continue_paginated_notebook_hydration(store, ws_id, sgen, hgen, next_cur);
        }

        // Returning device: probe hardware biometrics off the UI thread and ONLY
        // offer BiometricLocked when real hardware biometrics are available,
        // enabled, and a Keychain entry exists. NEVER auto-unlock without explicit auth.
        let bio_avail = run_cpu_task(|| {
            ensure_notebook_keychain_test_isolation();
            oarchat_nshm::is_biometric_available()
        })
        .await;
        if !is_still_current() {
            return;
        }
        let touch_pref = bio_avail && crate::notebook_state::load_persisted_touch_id_pref_flag();
        batch(|| {
            nb.biometric_available.set(bio_avail);
            nb.touch_id_enabled.set(touch_pref);
        });
        if !fingerprint_rotated
            && bio_avail
            && touch_pref
            && let Some(scope) = key_scope
        {
            let legacy_scope = legacy_keychain_scope_for(store);
            let has_key = run_cpu_task(move || {
                has_saved_keychain_key_with_legacy(&scope, legacy_scope.as_deref())
            })
            .await;
            if !is_still_current() {
                return;
            }
            if has_key && nb.secrets.with(|s| s.is_none()) {
                nb.vault_stage.set(NotebookVaultStage::BiometricLocked);
                return;
            }
        }

        if nb.secrets.with(|s| s.is_none()) {
            nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
        }
    });
}

/// Decrypts and merges a batch of server `NotebookNoteDto`s into `nb.notes`,
/// preserving any active debounced edits unless `force_overwrite_note` matches
/// (used for authoritative 409 version-conflict recovery).
///
/// Returns `true` if any note in `delta_notes` was skipped due to an active
/// local create/debounce edit, signalling callers NOT to advance `last_sync_seq`
/// past the skipped note.
async fn merge_server_notes_into_store_async(
    store: ClientStore,
    workspace_id: Uuid,
    sgen: u64,
    delta_notes: Vec<NotebookNoteDto>,
    force_overwrite_note: Option<Uuid>,
) -> bool {
    let nb = store.notebook;
    if delta_notes.is_empty() {
        return false;
    }
    let mut skipped_dirty = false;
    let mut eligible_notes = Vec::with_capacity(delta_notes.len());
    for mut dto in delta_notes {
        let forced = force_overwrite_note == Some(dto.id);
        if !forced
            && (nb.pending_offline_deletes.with(|s| s.contains(&dto.id))
                || nb.in_flight_deletes.with(|s| s.contains(&dto.id)))
        {
            continue;
        }
        if !forced && is_note_locally_dirty(nb, dto.id) {
            skipped_dirty = true;
            continue;
        }
        // Preserve locally queued or in-flight folder assignment (#012).
        if !forced {
            if let Some(pending_fid) = nb
                .pending_note_folder_moves
                .with(|m| m.get(&dto.id).copied())
            {
                dto.folder_id = pending_fid;
            } else if nb
                .in_flight_note_folder_moves
                .with(|m| m.contains_key(&dto.id))
                && let Some(local_fid) = nb.find_any_note(dto.id).map(|n| n.folder_id)
            {
                dto.folder_id = local_fid;
            }
        }
        let stale = !forced
            && (nb.notes.with_untracked(|all| {
                all.iter().find(|n| n.id == dto.id).is_some_and(|n| {
                    n.version > dto.version
                        || (n.version == dto.version && n.folder_id == dto.folder_id)
                })
            }) || nb.raw_encrypted_notes.with(|all| {
                all.iter()
                    .find(|n| n.id == dto.id)
                    .is_some_and(|r| r.version > dto.version)
            }));
        if stale {
            continue;
        }
        // Persist eligible ciphertext into `raw_encrypted_notes` BEFORE off-thread
        // decryption so locking the vault mid-decrypt never drops synced notes
        // while `last_sync_seq` advances past them.
        upsert_raw_note_dto(nb, dto.clone());
        eligible_notes.push(dto);
    }
    if eligible_notes.is_empty() {
        return skipped_dirty;
    }
    crate::local_cache::upsert_notebook_notes_async(eligible_notes.clone());
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return skipped_dirty;
    };
    let current_uid = notebook_owner_uid(store);
    let prev_unlocked: std::collections::HashSet<Uuid> = nb.notes.with_untracked(|all| {
        all.iter()
            .filter(|n| n.is_locked && n.unlocked_in_session)
            .map(|n| n.id)
            .collect()
    });
    let Some(decrypted_delta) = run_cpu_sliced_vec(
        eligible_notes,
        move |dto| {
            let unlocked = dto.is_locked && prev_unlocked.contains(&dto.id);
            let (dec, needs_rot) =
                decrypt_single_note_dto_with_status(&dto, &secrets, current_uid, unlocked)?;
            Some((dto, dec, needs_rot))
        },
        move || {
            store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == workspace_id
                && nb.secrets.with(|s| s.is_some())
        },
    )
    .await
    else {
        return skipped_dirty;
    };
    if store.session_generation.get_untracked() != sgen
        || store.active_workspace_id.get_untracked() != workspace_id
        || nb.secrets.with(|s| s.is_none())
    {
        return skipped_dirty;
    }
    let active_id = nb.active_note_id.get_untracked();
    let mut active_touched = false;
    let mut list_changed = false;
    let mut to_index = Vec::new();
    for (mut dto, mut dec, needs_rot) in decrypted_delta {
        let forced = force_overwrite_note == Some(dto.id);
        if !forced
            && (nb.pending_offline_deletes.with(|s| s.contains(&dto.id))
                || nb.in_flight_deletes.with(|s| s.contains(&dto.id)))
        {
            continue;
        }
        if !forced && is_note_locally_dirty(nb, dto.id) {
            skipped_dirty = true;
            continue;
        }
        if !forced {
            if let Some(pending_fid) = nb
                .pending_note_folder_moves
                .with(|m| m.get(&dto.id).copied())
            {
                dto.folder_id = pending_fid;
                dec.folder_id = pending_fid;
            } else if nb
                .in_flight_note_folder_moves
                .with(|m| m.contains_key(&dto.id))
                && let Some(local_fid) = nb.find_any_note(dto.id).map(|n| n.folder_id)
            {
                dto.folder_id = local_fid;
                dec.folder_id = local_fid;
            }
        }
        let skip = !forced
            && (nb.notes.with_untracked(|all| {
                all.iter().find(|n| n.id == dto.id).is_some_and(|n| {
                    n.version > dto.version
                        || (n.version == dto.version && n.folder_id == dto.folder_id)
                })
            }) || nb.raw_encrypted_notes.with(|all| {
                all.iter()
                    .find(|n| n.id == dto.id)
                    .is_some_and(|r| r.version > dto.version)
            }));
        if skip {
            continue;
        }
        nb.notes_needing_dek_rotation.with(|s| {
            if needs_rot {
                s.insert(dec.id);
            } else {
                s.remove(&dec.id);
            }
        });
        upsert_raw_note_dto(nb, dto);
        if Some(dec.id) == active_id {
            active_touched = true;
        }
        to_index.push(dec.clone());
        nb.notes.update(|all| {
            if let Some(slot) = all.iter_mut().find(|n| n.id == dec.id) {
                *slot = dec;
            } else {
                all.push(dec);
            }
            all.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
        });
        list_changed = true;
    }
    for n in &to_index {
        nb.index_decrypted_note_async(n);
    }
    if active_touched
        && (force_overwrite_note == active_id || nb.md_source_dirty_note.get() != active_id)
    {
        nb.md_source_dirty_note.replace(None);
        nb.sync_md_source_draft_for_active();
    }
    if active_touched || list_changed {
        nb.bump_structure();
    }
    skipped_dirty
}

/// Saves a local private Conflict Copy of `note_id` BEFORE pulling the
/// authoritative server version on `409 version_conflict` so multi-device
/// offline edits are NEVER silently overwritten (#4, #013).
pub(super) fn preserve_local_conflict_copy(store: ClientStore, note_id: Uuid) -> Option<Uuid> {
    let nb = store.notebook;
    let note = nb.find_any_note(note_id)?;
    if note.is_locked_hidden() {
        return None;
    }
    preserve_local_conflict_copy_from_note(store, &note)
}

fn preserve_local_conflict_copy_from_note(
    store: ClientStore,
    note: &DecryptedNotebookNote,
) -> Option<Uuid> {
    let nb = store.notebook;
    let secrets = nb.secrets.with(|s| s.clone())?;
    let ws_id = note.workspace_id;
    let owner_id = notebook_owner_uid(store);
    let now = Utc::now();
    let conflict_id = Uuid::new_v4();
    let suffix = store.tr("notebookConflictCopySuffix");
    let mut payload = note.payload.clone();
    // Stamp original owning `note_id` onto every cloned image so AEAD AAD
    // decryption remains valid immediately (offline & across lock/unlock) and
    // never hijacks the original note's blob context, until re-encrypted as
    // independent blobs once `conflict_id` exists on the server (#013).
    for b in &mut payload.blocks {
        if let NoteBlock::Images { items, .. } = b {
            for im in items.iter_mut() {
                if im.owner_note_id.is_none() {
                    im.owner_note_id = Some(note.id);
                }
            }
        }
    }
    let base_title = if payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        payload.title.trim().to_string()
    };
    payload.title = if base_title.ends_with(&suffix) {
        base_title
    } else {
        format!("{base_title}{suffix}")
    };
    let nctx = NoteCryptoContext {
        workspace_id: ws_id,
        note_id: conflict_id,
        owner_id,
        scope: "private",
        channel_id: None,
        key_epoch: 1,
        is_locked: false,
    };
    let enc = notebook_crypto::encrypt_note_payload(&payload, &nctx, &secrets, &[]).ok()?;
    let local_dto = NotebookNoteDto {
        id: conflict_id,
        workspace_id: ws_id,
        owner_id,
        scope: "private".to_string(),
        channel_id: None,
        archived_channel_id: None,
        folder_id: note.folder_id,
        is_pinned: false,
        is_starred: note.is_starred,
        is_locked: false,
        key_epoch: 1,
        cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
        ciphertext_b64: enc.ciphertext_b64.clone(),
        ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
        content_size_bytes: 0,
        version: 1,
        trashed_at: None,
        created_at: now,
        updated_at: now,
        envelope: enc.envelopes.first().cloned(),
        member_count: 1,
    };
    upsert_raw_note_dto(nb, local_dto.clone());
    let live = store.live_mode.get_untracked();
    if live {
        crate::local_cache::upsert_notebook_notes_async(vec![local_dto]);
    }
    let conflict_note = DecryptedNotebookNote {
        id: conflict_id,
        workspace_id: ws_id,
        owner_id,
        scope: "private".to_string(),
        channel_id: None,
        archived_channel_id: None,
        folder_id: note.folder_id,
        is_pinned: false,
        is_starred: note.is_starred,
        is_locked: false,
        unlocked_in_session: false,
        key_epoch: 1,
        version: 1,
        trashed_at: None,
        created_at: now,
        updated_at: now,
        member_count: 1,
        payload,
        dek: Some(enc.dek),
    };
    nb.notes.update(|all| {
        all.insert(0, conflict_note.clone());
    });
    nb.index_decrypted_note_async(&conflict_note);
    nb.bump_structure();
    if live {
        nb.pending_offline_creates.with(|s| {
            s.insert(conflict_id);
        });
        persist_offline_queue(store, ws_id);
        if has_live_session(store) {
            retry_offline_create(store, conflict_id);
        }
    }
    Some(conflict_id)
}

/// Authoritative 409 conflict recovery: performs a full snapshot pull
/// (`since_version = None`) instead of relying on `last_sync_seq` (which may
/// already have been advanced past the conflicting note's `sync_seq`), ensuring
/// `note.version` always converges to the server's latest version.
fn refresh_note_from_server_on_conflict(store: ClientStore, workspace_id: Uuid, note_id: Uuid) {
    let nb = store.notebook;
    if !has_live_session(store) || store.active_workspace_id.get_untracked() != workspace_id {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        let Ok((server_notes, _folders, _deleted_ids, latest_seq, has_more)) =
            fetch_workspace_notebooks_paginated(store, workspace_id, None).await
        else {
            return;
        };
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != workspace_id
        {
            return;
        }
        let skipped = merge_server_notes_into_store_async(
            store,
            workspace_id,
            sgen,
            server_notes,
            Some(note_id),
        )
        .await;
        if !skipped
            && store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == workspace_id
        {
            nb.last_sync_seq
                .replace(nb.last_sync_seq.get().max(latest_seq));
        }
        if has_more {
            let hgen = nb.hydrate_gen.get();
            continue_paginated_notebook_hydration(store, workspace_id, sgen, hgen, latest_seq);
        }
    });
}

/// Incremental WS handler for `NotebookNoteUpserted` — ignores self-echoes and
/// merges only remote updates without clobbering active typing or IME state.
pub fn handle_ws_note_upserted(
    store: ClientStore,
    workspace_id: Uuid,
    note_id: Uuid,
    incoming_version: i64,
) {
    let nb = store.notebook;
    if !has_live_session(store)
        || store.active_workspace_id.get_untracked() != workspace_id
        || nb.hydrated_workspace.get() != Some(workspace_id)
    {
        return;
    }
    if is_note_locally_dirty(nb, note_id)
        || nb.pending_offline_deletes.with(|s| s.contains(&note_id))
        || nb.in_flight_deletes.with(|s| s.contains(&note_id))
    {
        return;
    }
    let already_at_version = nb.notes.with_untracked(|all| {
        all.iter()
            .find(|n| n.id == note_id)
            .is_some_and(|n| n.version >= incoming_version)
    });
    if already_at_version {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    // Backend filters `AND n.sync_seq > $4`, so pass `last_sync_seq` directly.
    let since = nb.last_sync_seq.get();

    spawn_app(async move {
        let Ok((delta_notes, _folders, deleted_ids, latest_seq, has_more)) =
            fetch_workspace_notebooks_paginated(store, workspace_id, (since > 0).then_some(since))
                .await
        else {
            return;
        };
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != workspace_id
            || nb.hydrated_workspace.get() != Some(workspace_id)
        {
            return;
        }
        if !deleted_ids.is_empty() {
            apply_deleted_note_tombstones(store, workspace_id, &deleted_ids);
        }
        let skipped =
            merge_server_notes_into_store_async(store, workspace_id, sgen, delta_notes, None).await;
        if !skipped
            && store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == workspace_id
            && nb.hydrated_workspace.get() == Some(workspace_id)
        {
            nb.last_sync_seq
                .replace(nb.last_sync_seq.get().max(latest_seq));
        }
        if has_more && nb.hydrated_workspace.get() == Some(workspace_id) {
            let hgen = nb.hydrate_gen.get();
            continue_paginated_notebook_hydration(store, workspace_id, sgen, hgen, latest_seq);
        }
    });
}

/// Incremental WS handler for `NotebookFoldersUpdated` — replaces cached folders
/// (pruning deleted folders), clears stale `folder_id`s on local notes, AND
/// decrypts/merges any incremental `delta_notes` returned while advancing
/// `last_sync_seq` so note updates are never swallowed.
pub fn handle_ws_folders_updated(store: ClientStore, workspace_id: Uuid) {
    let nb = store.notebook;
    if !has_live_session(store)
        || store.active_workspace_id.get_untracked() != workspace_id
        || nb.hydrated_workspace.get() != Some(workspace_id)
    {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let since = nb.last_sync_seq.get();
    spawn_app(async move {
        let Ok((delta_notes, mut raw_folders, deleted_ids, latest_seq, has_more)) =
            fetch_workspace_notebooks_paginated(store, workspace_id, (since > 0).then_some(since))
                .await
        else {
            return;
        };
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != workspace_id
            || nb.hydrated_workspace.get() != Some(workspace_id)
        {
            return;
        }
        if !deleted_ids.is_empty() {
            apply_deleted_note_tombstones(store, workspace_id, &deleted_ids);
        }
        let current_hgen = nb.hydrate_gen.get();
        if has_more {
            continue_paginated_notebook_hydration(
                store,
                workspace_id,
                sgen,
                current_hgen,
                latest_seq,
            );
        }

        // Preserve locally queued/in-flight folder creates, updates, and deletes
        // so incremental folder refreshes never wipe offline folders or resurrect
        // online in-flight deletes (#051, W2b-24).
        let mut keep_local_folders: std::collections::HashSet<Uuid> =
            std::collections::HashSet::new();
        nb.pending_folder_creates
            .with(|s| keep_local_folders.extend(s.iter().copied()));
        nb.pending_folder_updates
            .with(|s| keep_local_folders.extend(s.iter().copied()));
        let in_flight_ops_before: std::collections::HashSet<Uuid> = nb
            .in_flight_folder_ops
            .with(|m| m.keys().copied().collect());
        keep_local_folders.extend(in_flight_ops_before.iter().copied());
        let mut deleting_folders: std::collections::HashSet<Uuid> =
            nb.pending_folder_deletes.with(|s| s.clone());
        nb.in_flight_folder_deletes
            .with(|m| deleting_folders.extend(m.keys().copied()));
        if !keep_local_folders.is_empty() || !deleting_folders.is_empty() {
            let local_ram_folders = nb.raw_encrypted_folders.with(|all| all.clone());
            for &fid in &in_flight_ops_before {
                if !nb.pending_folder_creates.with(|s| s.contains(&fid))
                    && !local_ram_folders.iter().any(|f| f.id == fid)
                {
                    deleting_folders.insert(fid);
                }
            }
            for fid in &keep_local_folders {
                if deleting_folders.contains(fid) {
                    continue;
                }
                if let Some(local_f) = local_ram_folders.iter().find(|f| f.id == *fid) {
                    if let Some(slot) = raw_folders.iter_mut().find(|f| f.id == *fid) {
                        if local_f.version >= slot.version {
                            *slot = local_f.clone();
                        }
                    } else {
                        raw_folders.push(local_f.clone());
                    }
                }
            }
            if !deleting_folders.is_empty() {
                raw_folders.retain(|f| !deleting_folders.contains(&f.id));
            }
        }

        // Security (S4-2): Guard folder cache updates against server version regressions.
        nb.raw_encrypted_folders.with(|ram| {
            reject_folder_version_regressions(&mut raw_folders, ram);
        });
        crate::local_cache::replace_notebook_folders_cache_async(workspace_id, raw_folders.clone());
        nb.raw_encrypted_folders.replace(raw_folders.clone());

        // Apply any updated `folder_id` assignments AND decrypt/merge full
        // `delta_notes` content/version updates before advancing further.
        let mut updated_note_folders: std::collections::HashMap<Uuid, Option<Uuid>> =
            std::collections::HashMap::new();
        for dto in &delta_notes {
            updated_note_folders.insert(dto.id, dto.folder_id);
        }
        let skipped =
            merge_server_notes_into_store_async(store, workspace_id, sgen, delta_notes, None).await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != workspace_id
            || nb.hydrated_workspace.get() != Some(workspace_id)
        {
            return;
        }
        if !skipped {
            nb.last_sync_seq
                .replace(nb.last_sync_seq.get().max(latest_seq));
        }

        let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
            return;
        };
        let Some(mut dec_folders) = run_cpu_sliced_vec(
            raw_folders,
            move |fdto| {
                let fp = notebook_crypto::decrypt_folder_payload(&fdto, &secrets).ok()?;
                Some(DecryptedNotebookFolder {
                    id: fdto.id,
                    workspace_id: fdto.workspace_id,
                    owner_id: fdto.owner_id,
                    parent_folder_id: fdto.parent_folder_id,
                    sort_order: fdto.sort_order,
                    version: fdto.version,
                    created_at: fdto.created_at,
                    updated_at: fdto.updated_at,
                    payload: fp,
                })
            },
            move || {
                store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == workspace_id
                    && nb.secrets.with(|s| s.is_some())
            },
        )
        .await
        else {
            return;
        };
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != workspace_id
            || nb.secrets.with(|s| s.is_none())
        {
            return;
        }
        // Re-merge any folder creates/renames/deletes that occurred while
        // `merge_server_notes_into_store_async` and `run_cpu_sliced_vec` were
        // awaiting so concurrent local folder mutations are never overwritten (W2b-24).
        let mut live_keep_folders: std::collections::HashSet<Uuid> =
            std::collections::HashSet::new();
        nb.pending_folder_creates
            .with(|s| live_keep_folders.extend(s.iter().copied()));
        nb.pending_folder_updates
            .with(|s| live_keep_folders.extend(s.iter().copied()));
        let live_in_flight_ops: std::collections::HashSet<Uuid> = nb
            .in_flight_folder_ops
            .with(|m| m.keys().copied().collect());
        live_keep_folders.extend(live_in_flight_ops.iter().copied());
        let mut live_del_folders: std::collections::HashSet<Uuid> =
            nb.pending_folder_deletes.with(|s| s.clone());
        nb.in_flight_folder_deletes
            .with(|m| live_del_folders.extend(m.keys().copied()));
        let current_dec_folders = nb.folders.get_untracked();
        for &fid in &live_in_flight_ops {
            if !nb.pending_folder_creates.with(|s| s.contains(&fid))
                && !current_dec_folders.iter().any(|f| f.id == fid)
            {
                live_del_folders.insert(fid);
            }
        }
        for fid in &live_keep_folders {
            if live_del_folders.contains(fid) {
                continue;
            }
            if let Some(local_f) = current_dec_folders.iter().find(|f| f.id == *fid) {
                if let Some(slot) = dec_folders.iter_mut().find(|f| f.id == *fid) {
                    if local_f.version >= slot.version {
                        *slot = local_f.clone();
                    }
                } else {
                    dec_folders.push(local_f.clone());
                }
            }
        }
        if !live_del_folders.is_empty() {
            dec_folders.retain(|f| !live_del_folders.contains(&f.id));
            nb.raw_encrypted_folders
                .with(|raws| raws.retain(|f| !live_del_folders.contains(&f.id)));
        }
        dec_folders.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });

        let valid_ids: std::collections::HashSet<Uuid> = dec_folders.iter().map(|f| f.id).collect();
        let pending_moves: std::collections::HashMap<Uuid, Option<Uuid>> =
            nb.pending_note_folder_moves.with(|m| m.clone());
        let in_flight_moves: std::collections::HashSet<Uuid> = nb
            .in_flight_note_folder_moves
            .with(|m| m.keys().copied().collect());
        nb.raw_encrypted_notes.with(|raws| {
            for r in raws.iter_mut() {
                if let Some(&target_fid) = pending_moves.get(&r.id) {
                    r.folder_id = target_fid;
                } else if !in_flight_moves.contains(&r.id) {
                    if let Some(&next_fid) = updated_note_folders.get(&r.id) {
                        r.folder_id = next_fid;
                    }
                    if r.folder_id.is_some_and(|fid| !valid_ids.contains(&fid)) {
                        r.folder_id = None;
                    }
                }
            }
        });
        batch(|| {
            if let NotebookScopeFilter::Folder(fid) = nb.scope_filter.get_untracked()
                && !valid_ids.contains(&fid)
            {
                nb.scope_filter.set(NotebookScopeFilter::All);
            }
            if let Some(fid) = nb.mobile_active_folder_id.get_untracked()
                && !valid_ids.contains(&fid)
            {
                nb.mobile_active_folder_id.set(None);
            }
            nb.notes.update(|all| {
                for n in all.iter_mut() {
                    if let Some(&target_fid) = pending_moves.get(&n.id) {
                        n.folder_id = target_fid;
                    } else if !in_flight_moves.contains(&n.id) {
                        if let Some(&next_fid) = updated_note_folders.get(&n.id) {
                            n.folder_id = next_fid;
                        }
                        if n.folder_id.is_some_and(|fid| !valid_ids.contains(&fid)) {
                            n.folder_id = None;
                        }
                    }
                }
            });
            nb.folders.set(dec_folders);
            nb.bump_structure();
        });
    });
}

pub fn create_encrypted_note(store: ClientStore, template: &str) {
    let nb = store.notebook;
    let target_ch = if template == "meeting" {
        let cid = match nb.scope_filter.get_untracked() {
            NotebookScopeFilter::Channel(cid) => cid,
            _ => store.active_channel_id.get_untracked(),
        };
        (!cid.is_nil()).then_some(cid)
    } else {
        None
    };
    let _ = create_encrypted_note_with_target(store, template, target_ch, None);
}

/// Explicitly creates an encrypted note scoped to `channel_id` (used by the
/// channel right panel so an older notebook directory filter never misroutes
/// newly created channel notes into a different channel — H5).
pub fn create_encrypted_note_in_channel(store: ClientStore, template: &str, channel_id: Uuid) {
    let target_ch = (!channel_id.is_nil()).then_some(channel_id);
    let _ = create_encrypted_note_with_target(store, template, target_ch, None);
}

pub(super) fn create_encrypted_note_with_target(
    store: ClientStore,
    template: &str,
    explicit_channel_id: Option<Uuid>,
    initial_extra_block: Option<NoteBlock>,
) -> Option<Uuid> {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return None;
    }
    let secrets = nb.secrets.with(|s| s.clone())?;
    let ws_id = store.active_workspace_id.get_untracked();
    let owner_id = notebook_owner_uid(store);
    let sgen = store.session_generation.get_untracked();
    flush_markdown_source_if_active(store, nb.active_note_id.get_untracked());

    let (scope, channel_id, is_locked, mut payload) = match template {
        "meeting" if explicit_channel_id.is_some() => (
            "channel".to_string(),
            explicit_channel_id,
            false,
            NotePlaintextPayload {
                title: store.tr("notebookTemplateMeeting"),
                tags: vec!["#meeting".to_string()],
                blocks: vec![
                    NoteBlock::Heading {
                        id: format!("h_{}", Uuid::new_v4().simple()),
                        level: 2,
                        text: String::new(),
                    },
                    NoteBlock::Todo {
                        id: format!("t_{}", Uuid::new_v4().simple()),
                        done: false,
                        text: String::new(),
                    },
                ],
            },
        ),
        "secret" => (
            "private".to_string(),
            None,
            true,
            NotePlaintextPayload {
                title: String::new(),
                tags: vec!["#private".to_string()],
                blocks: vec![NoteBlock::Paragraph {
                    id: format!("p_{}", Uuid::new_v4().simple()),
                    text: String::new(),
                }],
            },
        ),
        _ => (
            "private".to_string(),
            None,
            false,
            NotePlaintextPayload {
                title: String::new(),
                tags: Vec::new(),
                blocks: vec![NoteBlock::Paragraph {
                    id: format!("p_{}", Uuid::new_v4().simple()),
                    text: String::new(),
                }],
            },
        ),
    };
    if let Some(blk) = initial_extra_block {
        payload.blocks.push(blk);
    }

    let note_id = Uuid::new_v4();
    let now = Utc::now();
    let initial_folder_id = nb.mobile_active_folder_id.get_untracked().or_else(|| {
        match nb.scope_filter.get_untracked() {
            NotebookScopeFilter::Folder(fid) => Some(fid),
            _ => None,
        }
    });
    // Generate ONE single DEK synchronously and reuse this exact DEK for both
    // local state and the asynchronous POST request (eliminates dual-DEK corruption!).
    let dek = notebook_crypto::generate_note_dek().ok()?;
    let nctx = NoteCryptoContext {
        workspace_id: ws_id,
        note_id,
        owner_id,
        scope: &scope,
        channel_id,
        key_epoch: 1,
        is_locked,
    };
    let local_enc =
        notebook_crypto::encrypt_note_payload_with_dek(&payload, dek, &nctx, &secrets, &[]).ok()?;
    let local_dto = NotebookNoteDto {
        id: note_id,
        workspace_id: ws_id,
        owner_id,
        scope: scope.clone(),
        channel_id,
        archived_channel_id: None,
        folder_id: initial_folder_id,
        is_pinned: false,
        is_starred: false,
        is_locked,
        key_epoch: 1,
        cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
        ciphertext_b64: local_enc.ciphertext_b64.clone(),
        ciphertext_nonce_b64: local_enc.ciphertext_nonce_b64.clone(),
        content_size_bytes: 0,
        version: 1,
        trashed_at: None,
        created_at: now,
        updated_at: now,
        envelope: local_enc.envelopes.first().cloned(),
        member_count: 1,
    };
    upsert_raw_note_dto(nb, local_dto.clone());
    if !store.live_mode.get_untracked() {
        // Keep demo raw cache aligned too.
    } else {
        crate::local_cache::upsert_notebook_notes_async(vec![local_dto]);
    }

    let note = DecryptedNotebookNote {
        id: note_id,
        workspace_id: ws_id,
        owner_id,
        scope: scope.clone(),
        channel_id,
        archived_channel_id: None,
        folder_id: initial_folder_id,
        is_pinned: false,
        is_starred: false,
        is_locked,
        // Newly created `"secret"` notes start unlocked for the creator; normal
        // notes keep `unlocked_in_session = false` (M1).
        unlocked_in_session: is_locked,
        key_epoch: 1,
        version: 1,
        trashed_at: None,
        created_at: now,
        updated_at: now,
        member_count: 1,
        payload: payload.clone(),
        dek: Some(dek),
    };
    let initial_focus = if payload.title.trim().is_empty() {
        NB_FOCUS_TITLE.to_string()
    } else {
        payload
            .blocks
            .iter()
            .find(|b| is_focusable_notebook_block(b))
            .map_or_else(|| NB_FOCUS_TITLE.to_string(), |b| b.id().to_string())
    };
    batch(|| {
        let cur_scope = nb.scope_filter.get_untracked();
        let scope_matches = match cur_scope {
            NotebookScopeFilter::All => true,
            NotebookScopeFilter::Unfiled => note.folder_id.is_none(),
            NotebookScopeFilter::Private => note.scope == "private",
            NotebookScopeFilter::ChannelAll => note.scope == "channel",
            NotebookScopeFilter::Channel(cid) => {
                note.scope == "channel" && note.channel_id == Some(cid)
            }
            NotebookScopeFilter::Folder(fid) => note.folder_id == Some(fid),
            NotebookScopeFilter::Locked => note.is_locked,
            NotebookScopeFilter::Starred | NotebookScopeFilter::Trash => false,
        };
        if !scope_matches {
            nb.scope_filter.set(NotebookScopeFilter::All);
        }
        if !nb.search_query.with_untracked(|q| q.trim().is_empty()) {
            nb.set_search_query(String::new());
        }
        if let Some(active_tag) = nb.tag_filter.get_untracked()
            && !payload
                .tags
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&active_tag))
        {
            nb.tag_filter.set(None);
        }
        nb.notes.update(|all| all.insert(0, note.clone()));
        nb.active_note_id.set(Some(note_id));
        nb.mobile_detail_open.set(true);
        nb.mobile_editing.set(true);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        nb.set_pending_focus_block(initial_focus);
        nb.sync_md_source_draft_for_active();
        nb.bump_structure();
    });
    nb.index_decrypted_note_async(&note);

    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return Some(note_id);
    }
    let waiting_on_folder = initial_folder_id.is_some_and(|fid| {
        nb.pending_folder_creates.with(|s| s.contains(&fid))
            || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid))
    });
    if !has_live_session(store) || waiting_on_folder {
        nb.pending_offline_creates.with(|s| {
            s.insert(note_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        return Some(note_id);
    }

    // Serialize any edits made during POST so PATCH never overtakes POST.
    nb.in_flight_creates.with(|s| {
        s.insert(note_id);
    });
    spawn_app(async move {
        let mut recipients = Vec::new();
        if scope == "channel"
            && let Some(cid) = channel_id
        {
            match authed_request_typed::<NotebookChannelMemberKeysResponse>(
                store,
                "GET",
                &format!("/v1/channels/{cid}/notebook/member-keys"),
                None,
            )
            .await
            {
                Ok(resp) => recipients = resp.members,
                Err(err) => {
                    nb.in_flight_creates.with(|s| {
                        s.remove(&note_id);
                    });
                    if store.session_generation.get_untracked() == sgen
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        // Never POST a channel note with missing member envelopes (M2).
                        if is_transient_sync_error(&err) {
                            nb.pending_offline_creates.with(|s| {
                                s.insert(note_id);
                            });
                            persist_offline_queue(store, ws_id);
                            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                        } else {
                            // Permanent 4xx (e.g. 403 removed from channel / 404 channel deleted):
                            // destroy local ghost note so it never lingers and fails with 404 (W2b-25).
                            apply_local_note_destruction(store, ws_id, note_id);
                            persist_offline_queue(store, ws_id);
                            nb.sync_status.set(NotebookSyncStatus::Synced);
                            store.show_toast(
                                err.localized(store.locale.get_untracked()),
                                OpsToastTone::Error,
                            );
                        }
                    }
                    return;
                }
            }
        }
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            nb.in_flight_creates.with(|s| {
                s.remove(&note_id);
            });
            return;
        }
        // Snapshot the latest local payload right before encrypting POST so
        // immediate edits (e.g. title typing) are included with the exact `dek`.
        let latest_payload = nb
            .find_any_note(note_id)
            .map(|n| n.payload.clone())
            .unwrap_or(payload);
        let sec = secrets.clone();
        let scope_for_task = scope.clone();
        let enc_res = run_cpu_task(move || {
            let nctx_c = NoteCryptoContext {
                workspace_id: ws_id,
                note_id,
                owner_id,
                scope: &scope_for_task,
                channel_id,
                key_epoch: 1,
                is_locked,
            };
            notebook_crypto::encrypt_note_payload_with_dek(
                &latest_payload,
                dek,
                &nctx_c,
                &sec,
                &recipients,
            )
        })
        .await;
        let Ok(mut mat) = enc_res else {
            nb.in_flight_creates.with(|s| {
                s.remove(&note_id);
            });
            if store.session_generation.get_untracked() == sgen
                && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
            {
                nb.pending_offline_creates.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            return;
        };
        let req = CreateNotebookNoteRequest {
            id: Some(note_id),
            scope,
            channel_id,
            folder_id: initial_folder_id,
            is_pinned: false,
            is_starred: false,
            is_locked,
            key_epoch: 1,
            cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
            ciphertext_b64: std::mem::take(&mut mat.ciphertext_b64),
            ciphertext_nonce_b64: std::mem::take(&mut mat.ciphertext_nonce_b64),
            envelopes: std::mem::take(&mut mat.envelopes),
        };
        let post_res = authed_request_typed::<NotebookNoteDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/notebooks"),
            Some(json!(req)),
        )
        .await;
        nb.in_flight_creates.with(|s| {
            s.remove(&note_id);
        });
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match post_res {
            Ok(mut saved) => {
                nb.pending_offline_creates.with(|s| {
                    s.remove(&note_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.remove(&note_id);
                });
                let pending_trash = nb.pending_note_trash_ops.with(|m| m.get(&note_id).copied());
                if pending_trash == Some(true) {
                    saved.trashed_at = nb
                        .find_any_note(note_id)
                        .and_then(|n| n.trashed_at)
                        .or_else(|| Some(Utc::now()));
                }
                persist_offline_queue(store, ws_id);
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                        n.version = saved.version;
                        n.member_count = saved.member_count;
                    }
                });
                let needs_followup = nb.pending_save_after_create.with(|s| s.remove(&note_id));
                if needs_followup {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.member_count = saved.member_count;
                            if slot.envelope.is_none() {
                                slot.envelope = saved.envelope.clone();
                            }
                        } else {
                            all.push(saved.clone());
                        }
                    });
                    schedule_note_save(store, note_id);
                } else {
                    crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                    upsert_raw_note_dto(nb, saved.clone());
                    flush_deferred_blob_deletes_after_save(store, note_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                if let Some(want_trash) = pending_trash
                    && !needs_followup
                {
                    retry_offline_trash_op(store, note_id, want_trash);
                }
                if nb
                    .pending_note_folder_moves
                    .with(|m| m.contains_key(&note_id))
                {
                    flush_pending_folder_ops(store);
                }
            }
            Err(err) if err.code == "folder_not_found" => {
                // Mirror `retry_offline_create` (#052): if target folder is still
                // pending creation, queue note create; otherwise clear folder_id and retry.
                let still_pending_folder = initial_folder_id.is_some_and(|fid| {
                    nb.pending_folder_creates.with(|s| s.contains(&fid))
                        || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid))
                });
                if still_pending_folder {
                    nb.pending_offline_creates.with(|s| {
                        s.insert(note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                        }
                    });
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                        }
                    });
                    if let Some(raw) = nb
                        .raw_encrypted_notes
                        .with(|all| all.iter().find(|n| n.id == note_id).cloned())
                    {
                        crate::local_cache::upsert_notebook_notes_async(vec![raw]);
                    }
                    nb.pending_offline_creates.with(|s| {
                        s.insert(note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    retry_offline_create(store, note_id);
                }
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.pending_offline_creates.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                // Permanent 4xx failure (e.g. 402/403/400 quota/limit): surface
                // error toast and roll back the ghost local note instead of leaving
                // a permanent 404 OfflineSaved zombie (#052).
                apply_local_note_destruction(store, ws_id, note_id);
                nb.pending_offline_creates.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
    Some(note_id)
}

pub(super) fn persist_local_encrypted_note_snapshot(
    nb: NotebookClientState,
    note: &DecryptedNotebookNote,
    ct: String,
    nonce: String,
    persist_disk: bool,
) -> NotebookNoteDto {
    let (prev_env, prev_cipher_alg) = nb.raw_encrypted_notes.with(|all| {
        all.iter()
            .find(|n| n.id == note.id)
            .map(|n| (n.envelope.clone(), n.cipher_alg.clone()))
            .unwrap_or_else(|| (None, notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string()))
    });
    let dto = NotebookNoteDto {
        id: note.id,
        workspace_id: note.workspace_id,
        owner_id: note.owner_id,
        scope: note.scope.clone(),
        channel_id: note.channel_id,
        archived_channel_id: note.archived_channel_id,
        folder_id: note.folder_id,
        is_pinned: note.is_pinned,
        is_starred: note.is_starred,
        is_locked: note.is_locked,
        key_epoch: note.key_epoch,
        cipher_alg: prev_cipher_alg,
        ciphertext_b64: ct,
        ciphertext_nonce_b64: nonce,
        content_size_bytes: 0,
        version: note.version,
        trashed_at: note.trashed_at,
        created_at: note.created_at,
        updated_at: note.updated_at,
        envelope: prev_env,
        member_count: note.member_count,
    };
    upsert_raw_note_dto(nb, dto.clone());
    if persist_disk {
        crate::local_cache::upsert_notebook_notes_async(vec![dto.clone()]);
    }
    dto
}

pub(super) fn retry_offline_create(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let ws_id = store.active_workspace_id.get_untracked();
    // Never replay or prune offline create queue while vault is locked or
    // workspace has not finished hydrating (#1).
    if !has_live_session(store)
        || !nb.is_unlocked_untracked()
        || ws_id.is_nil()
        || nb.hydrated_workspace.get() != Some(ws_id)
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        return;
    }
    let Some(note) = nb.find_any_note(note_id) else {
        let has_raw = nb
            .raw_encrypted_notes
            .with(|all| all.iter().any(|n| n.id == note_id));
        if !has_raw {
            nb.pending_offline_creates.with(|s| {
                s.remove(&note_id);
            });
            persist_offline_queue(store, ws_id);
        }
        return;
    };
    // Enforce folder -> note topological dependency order (#5): wait until the
    // note's target folder has finished syncing to the server before POSTing.
    if let Some(fid) = note.folder_id
        && (nb.pending_folder_creates.with(|s| s.contains(&fid))
            || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid)))
    {
        return;
    }
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    let ws_id = note.workspace_id;
    let owner_id = note.owner_id;
    let sgen = store.session_generation.get_untracked();
    let scope = note.scope.clone();
    let channel_id = note.channel_id;
    let folder_id = note.folder_id;
    let is_pinned = note.is_pinned;
    let is_starred = note.is_starred;
    let is_locked = note.is_locked;
    let key_epoch = note.key_epoch;
    let raw_snapshot = nb
        .raw_encrypted_notes
        .with(|all| all.iter().find(|r| r.id == note_id).cloned());
    let dek_opt = note.dek;
    let payload_opt = (!note.is_locked_hidden()).then(|| note.payload.clone());

    nb.in_flight_creates.with(|s| {
        s.insert(note_id);
    });
    spawn_app(async move {
        let mut recipients = Vec::new();
        if scope == "channel"
            && let Some(cid) = channel_id
        {
            match authed_request_typed::<NotebookChannelMemberKeysResponse>(
                store,
                "GET",
                &format!("/v1/channels/{cid}/notebook/member-keys"),
                None,
            )
            .await
            {
                Ok(resp) => recipients = resp.members,
                Err(err) => {
                    nb.in_flight_creates.with(|s| {
                        s.remove(&note_id);
                    });
                    if store.session_generation.get_untracked() == sgen
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        // Never retry-POST a channel note without channel member keys (M2).
                        if is_transient_sync_error(&err) {
                            nb.pending_offline_creates.with(|s| {
                                s.insert(note_id);
                            });
                            persist_offline_queue(store, ws_id);
                            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                        } else {
                            apply_local_note_destruction(store, ws_id, note_id);
                            persist_offline_queue(store, ws_id);
                            nb.sync_status.set(NotebookSyncStatus::Synced);
                            store.show_toast(
                                err.localized(store.locale.get_untracked()),
                                OpsToastTone::Error,
                            );
                        }
                    }
                    return;
                }
            }
        }
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            nb.in_flight_creates.with(|s| {
                s.remove(&note_id);
            });
            return;
        }
        let req_opt = if let (Some(dek), Some(payload)) = (dek_opt, payload_opt) {
            let scope_c = scope.clone();
            let enc_res = run_cpu_task(move || {
                let nctx = NoteCryptoContext {
                    workspace_id: ws_id,
                    note_id,
                    owner_id,
                    scope: &scope_c,
                    channel_id,
                    key_epoch,
                    is_locked,
                };
                notebook_crypto::encrypt_note_payload_with_dek(
                    &payload,
                    dek,
                    &nctx,
                    &secrets,
                    &recipients,
                )
            })
            .await;
            enc_res.ok().map(|mut mat| CreateNotebookNoteRequest {
                id: Some(note_id),
                scope,
                channel_id,
                folder_id,
                is_pinned,
                is_starred,
                is_locked,
                key_epoch,
                cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
                ciphertext_b64: std::mem::take(&mut mat.ciphertext_b64),
                ciphertext_nonce_b64: std::mem::take(&mut mat.ciphertext_nonce_b64),
                envelopes: std::mem::take(&mut mat.envelopes),
            })
        } else {
            // Note was locked offline (DEK wiped from RAM): replay the already-encrypted
            // raw DTO + owner envelope saved before locking.
            raw_snapshot.and_then(|dto| {
                let env = dto.envelope?;
                Some(CreateNotebookNoteRequest {
                    id: Some(note_id),
                    scope: dto.scope,
                    channel_id: dto.channel_id,
                    folder_id: dto.folder_id,
                    is_pinned: dto.is_pinned,
                    is_starred: dto.is_starred,
                    is_locked: dto.is_locked,
                    key_epoch: dto.key_epoch,
                    cipher_alg: dto.cipher_alg,
                    ciphertext_b64: dto.ciphertext_b64,
                    ciphertext_nonce_b64: dto.ciphertext_nonce_b64,
                    envelopes: vec![env],
                })
            })
        };
        let Some(req) = req_opt else {
            nb.in_flight_creates.with(|s| {
                s.remove(&note_id);
            });
            return;
        };
        let post_res = authed_request_typed::<NotebookNoteDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/notebooks"),
            Some(json!(req)),
        )
        .await;
        nb.in_flight_creates.with(|s| {
            s.remove(&note_id);
        });
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match post_res {
            Ok(mut saved) => {
                nb.pending_offline_creates.with(|s| {
                    s.remove(&note_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.remove(&note_id);
                });
                let pending_trash = nb.pending_note_trash_ops.with(|m| m.get(&note_id).copied());
                if pending_trash == Some(true) {
                    saved.trashed_at = nb
                        .find_any_note(note_id)
                        .and_then(|n| n.trashed_at)
                        .or_else(|| Some(Utc::now()));
                }
                persist_offline_queue(store, ws_id);
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                        n.version = saved.version;
                        n.member_count = saved.member_count;
                        n.updated_at = saved.updated_at;
                    }
                });
                let needs_followup = nb.pending_save_after_create.with(|s| s.remove(&note_id));
                if needs_followup {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.member_count = saved.member_count;
                            if slot.envelope.is_none() {
                                slot.envelope = saved.envelope.clone();
                            }
                        } else {
                            all.push(saved.clone());
                        }
                    });
                    schedule_note_save(store, note_id);
                } else {
                    crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                    upsert_raw_note_dto(nb, saved.clone());
                    flush_deferred_blob_deletes_after_save(store, note_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                // Decouple any images cloned into a Conflict Copy now that the
                // conflict copy exists on the server (#013).
                reencrypt_cloned_conflict_images_async(store, note_id, ws_id, sgen);
                if let Some(want_trash) = pending_trash
                    && !needs_followup
                {
                    retry_offline_trash_op(store, note_id, want_trash);
                }
                if nb
                    .pending_note_folder_moves
                    .with(|m| m.contains_key(&note_id))
                {
                    flush_pending_folder_ops(store);
                }
            }
            Err(err) if err.status == 409 && err.code == "note_id_conflict" => {
                // Already created on server previously (e.g. initial POST committed
                // before client timed out): preserve local offline edits as a
                // private Conflict Copy BEFORE refreshing the server copy (#014).
                let preserved = preserve_local_conflict_copy(store, note_id).is_some();
                nb.pending_offline_creates.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                let msg = if preserved {
                    store.tr("notebookConflictPreservedToast")
                } else {
                    err.localized(store.locale.get_untracked())
                };
                store.show_toast(msg, OpsToastTone::Warning);
                refresh_note_from_server_on_conflict(store, ws_id, note_id);
            }
            Err(err) if err.code == "folder_not_found" => {
                // If target folder is still waiting to sync, retain note create in queue (#5);
                // otherwise the folder was deleted elsewhere — clear folder_id and retry Unfiled.
                let still_pending_folder = folder_id.is_some_and(|fid| {
                    nb.pending_folder_creates.with(|s| s.contains(&fid))
                        || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid))
                });
                if still_pending_folder {
                    nb.pending_offline_creates.with(|s| {
                        s.insert(note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                        }
                    });
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                        }
                    });
                    nb.pending_offline_creates.with(|s| {
                        s.insert(note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    retry_offline_create(store, note_id);
                }
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.pending_offline_creates.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                // Permanent 4xx failure on queued note create: destroy local ghost
                // note, clear offline queue, and inform the user (W2b-25).
                apply_local_note_destruction(store, ws_id, note_id);
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

fn retry_offline_delete(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    if !has_live_session(store) || !nb.in_flight_deletes.with(|s| s.insert(note_id)) {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        let res = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/{note_id}"),
            None,
        )
        .await;
        nb.in_flight_deletes.with(|s| {
            s.remove(&note_id);
        });
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(_) => {
                nb.pending_offline_deletes.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            Err(err) if err.status == 404 => {
                nb.pending_offline_deletes.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                // Non-transient failure (e.g. 403 Forbidden): drop from queue and re-sync
                // server truth so UI doesn't diverge permanently.
                nb.pending_offline_deletes.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                hydrate_notebook(store);
            }
        }
    });
}

/// Drains deferred remote blob deletions for `note_id` ONLY after the note's
/// `PATCH` / `POST` succeeded, double-checking across ALL loaded notes that no
/// queued blob is still referenced by `note_id` or any sibling/original note
/// (H4, W2b-10, S5B-6). Defers whenever any single-locked note is hidden so
/// shared Conflict-Copy blobs referenced by a locked note are never deleted!
pub(super) fn flush_deferred_blob_deletes_after_save(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    if !nb.pending_blob_deletes.with(|m| m.contains_key(&note_id)) {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let has_locked_hidden = !nb.is_unlocked_untracked()
        || nb
            .notes
            .with_untracked(|all| all.iter().any(|n| n.is_locked_hidden()));
    if has_locked_hidden || !has_live_session(store) {
        persist_offline_queue(store, ws_id);
        return;
    }
    let Some(queued) = nb.pending_blob_deletes.with(|m| m.remove(&note_id)) else {
        return;
    };
    persist_offline_queue(store, ws_id);
    if queued.is_empty() {
        return;
    }
    let mut still_referenced = std::collections::HashSet::new();
    nb.notes.with_untracked(|all| {
        for note in all {
            for b in &note.payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        still_referenced.insert(im.blob_id);
                        if let Some(tid) = im.thumb_blob_id {
                            still_referenced.insert(tid);
                        }
                    }
                }
            }
        }
    });
    let to_delete: Vec<Uuid> = queued
        .into_iter()
        .filter(|bid| !still_referenced.contains(bid))
        .collect();
    if to_delete.is_empty() {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        for blob_id in to_delete {
            if store.session_generation.get_untracked() != sgen || !has_live_session(store) {
                return;
            }
            let _ = authed_request_typed::<serde_json::Value>(
                store,
                "DELETE",
                &format!("/v1/notebooks/blobs/{blob_id}"),
                None,
            )
            .await;
        }
    });
}

/// Drains all persisted/deferred blob deletions for notes that have no pending
/// unsynced saves once all locked notes in the workspace are unlocked (S5B-6).
pub(super) fn flush_all_deferred_blob_deletes_if_safe(store: ClientStore) {
    let nb = store.notebook;
    if !has_live_session(store)
        || !nb.is_unlocked_untracked()
        || nb
            .notes
            .with_untracked(|all| all.iter().any(|n| n.is_locked_hidden()))
    {
        return;
    }
    let eligible: Vec<Uuid> = nb.pending_blob_deletes.with(|m| {
        m.keys()
            .copied()
            .filter(|nid| {
                !nb.pending_offline_creates.with(|s| s.contains(nid))
                    && !nb.pending_offline_saves.with(|s| s.contains(nid))
                    && !nb.in_flight_creates.with(|s| s.contains(nid))
                    && !nb.in_flight_saves.with(|m| m.contains_key(nid))
            })
            .collect()
    });
    for nid in eligible {
        flush_deferred_blob_deletes_after_save(store, nid);
    }
}

/// Synchronously encrypts and persists the latest snapshot of a single-locked
/// note BEFORE `relock_single_note` wipes its plaintext and DEK from RAM (#3).
pub(super) fn flush_single_note_before_relock(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        return;
    }
    flush_markdown_source_if_active(store, Some(note_id));
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let Some(_dek) = note.dek else {
        return;
    };
    let had_pending = nb.save_debounce_gen.with(|m| m.remove(&note_id).is_some())
        || nb.pending_resave_after_save.with(|s| s.contains(&note_id))
        || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
        || nb.pending_offline_saves.with(|s| s.contains(&note_id));

    let live = store.live_mode.get_untracked();
    let ws_id = note.workspace_id;
    let sgen = store.session_generation.get_untracked();
    if encrypt_and_persist_local_note_snapshot(nb, &note, live).is_none() {
        return;
    }
    if !live || !had_pending {
        return;
    }
    if nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        nb.pending_save_after_create.with(|s| {
            s.insert(note_id);
        });
        return;
    }
    nb.pending_offline_saves.with(|s| {
        s.insert(note_id);
    });
    persist_offline_queue(store, ws_id);
    if has_live_session(store) {
        // `execute_note_save` will reuse the freshly persisted `(ct, nonce)`
        // from `raw_encrypted_notes` even after `relock_single_note` wipes DEK.
        execute_note_save(store, note_id, sgen, ws_id);
    }
}

/// Synchronously encrypts and persists any pending debounced/in-flight edits
/// BEFORE `lock_vault_now` or `switch_workspace` wipes plaintext and DEKs from
/// RAM so locking or switching workspaces never loses the user's last edit (#2, H3).
pub(crate) fn flush_dirty_notes_before_lock(store: ClientStore) {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        return;
    }
    // Commit active Markdown source buffer into `nb.notes` first.
    flush_markdown_source_if_active(store, nb.active_note_id.get_untracked());

    let live = store.live_mode.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();
    let current_uid = store.current_user_id.get_untracked();
    let origin = store.api_base_url.get_untracked();

    let mut dirty_ids = std::collections::HashSet::new();
    nb.save_debounce_gen.with(|m| {
        dirty_ids.extend(m.keys().copied());
        m.clear();
    });
    nb.pending_resave_after_save.with(|s| {
        dirty_ids.extend(s.iter().copied());
    });
    // Filter `in_flight_saves` by current workspace so in-flight PATCHes from a
    // previous workspace never trigger an empty-queue overwrite of `ws_id` (W3-F1).
    nb.in_flight_saves.with(|m| {
        dirty_ids.extend(
            m.iter()
                .filter(|&(_, &(_, entry_ws))| ws_id.is_nil() || entry_ws == ws_id)
                .map(|(&nid, _)| nid),
        );
    });
    if dirty_ids.is_empty() {
        return;
    }

    let mut best_effort_patches: Vec<(Uuid, String, UpdateNotebookNoteRequest)> = Vec::new();
    let mut flushed_save_ids: Vec<Uuid> = Vec::new();
    let mut flushed_any = false;

    for note_id in dirty_ids {
        let Some(note) = nb.find_active_note(note_id) else {
            continue;
        };
        if note.is_locked_hidden() {
            continue;
        }
        let Some(_dek) = note.dek else {
            continue;
        };
        let needs_rot = note_needs_dek_rotation(nb, &note);
        let Some(snapshot_dto) = encrypt_and_persist_local_note_snapshot(nb, &note, live) else {
            continue;
        };
        let ct = snapshot_dto.ciphertext_b64.clone();
        let nonce = snapshot_dto.ciphertext_nonce_b64.clone();
        flushed_any = true;
        if live && !nb.pending_offline_creates.with(|s| s.contains(&note_id)) {
            nb.pending_offline_saves.with(|s| {
                s.insert(note_id);
            });
            flushed_save_ids.push(note_id);
            let already_saving = nb.in_flight_saves.with(|m| m.contains_key(&note_id));
            if already_saving {
                // Do NOT fire a duplicate concurrent same-version PATCH while a
                // PATCH is already in flight; store the fresher encrypted DTO
                // snapshot directly so switched-workspace convergence needs no
                // racy disk readback (#015, W2b-F2).
                nb.lock_flushed_while_saving.with(|m| {
                    m.insert(note_id, snapshot_dto);
                });
            } else if !needs_rot
                && has_live_session(store)
                && !nb.in_flight_creates.with(|s| s.contains(&note_id))
                && !nb.in_flight_shares.with(|s| s.contains(&note_id))
            {
                let is_owner = current_uid == Some(note.owner_id);
                best_effort_patches.push((
                    note_id,
                    ct.clone(),
                    UpdateNotebookNoteRequest {
                        expected_version: note.version,
                        is_pinned: Some(note.is_pinned),
                        is_starred: Some(note.is_starred),
                        is_locked: is_owner.then_some(note.is_locked),
                        cipher_alg: None,
                        ciphertext_b64: Some(ct),
                        ciphertext_nonce_b64: Some(nonce),
                        key_epoch: None,
                        envelopes: None,
                    },
                ));
            }
        }
    }
    // Only persist full in-memory offline queue when `ws_id` is hydrated and at
    // least one note was actually flushed; if unhydrated, merge individual flushed
    // note IDs into the persisted queue so pre-existing offline ops are never wiped (W3-F1).
    if live && flushed_any {
        if nb.hydrated_workspace.get() == Some(ws_id) {
            persist_offline_queue(store, ws_id);
        } else if !flushed_save_ids.is_empty()
            && let Some(uid) = current_uid.filter(|u| !u.is_nil())
        {
            let mut q = load_persisted_notebook_offline_queue(uid, &origin, ws_id);
            let mut changed = false;
            for nid in flushed_save_ids {
                if q.pending_note_saves.insert(nid) {
                    changed = true;
                }
            }
            if changed {
                save_persisted_notebook_offline_queue(uid, &origin, ws_id, &q);
            }
        }
    }
    // Fire best-effort ciphertext-only PATCHes (zero plaintext/DEK captured),
    // acquiring the unified token-guarded `NoteSaveGuard` (survives lock &
    // workspace switch) so quick unlock / ws A->B->A never overlaps same-version
    // PATCHes (W2b-F1).
    for (note_id, sent_ct, req) in best_effort_patches {
        let Some(save_guard) = NoteSaveGuard::try_acquire(store, sgen, ws_id, note_id) else {
            continue;
        };
        let origin_c = origin.clone();
        spawn_app(async move {
            let mut save_guard = Some(save_guard);
            let res = authed_request_typed::<NotebookNoteDto>(
                store,
                "PATCH",
                &format!("/v1/notebooks/{note_id}"),
                Some(json!(req)),
            )
            .await;
            if store.session_generation.get_untracked() != sgen {
                return;
            }
            let in_hydrated_ws = store.active_workspace_id.get_untracked() == ws_id
                && nb.hydrated_workspace.get() == Some(ws_id);
            match res {
                Ok(saved) if in_hydrated_ws => {
                    let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                    let needs_resave = nb.pending_resave_after_save.with(|s| s.remove(&note_id));
                    let has_more_debounce = nb.save_debounce_gen.with(|m| m.contains_key(&note_id));
                    let newer_edit_active = lock_flushed
                        .as_ref()
                        .is_some_and(|d| d.ciphertext_b64 != sent_ct)
                        || needs_resave
                        || has_more_debounce
                        || nb.raw_encrypted_notes.with(|all| {
                            all.iter()
                                .find(|n| n.id == note_id)
                                .is_some_and(|r| r.ciphertext_b64 != sent_ct)
                        });
                    if newer_edit_active {
                        let mut updated_newer = None;
                        nb.raw_encrypted_notes.with(|all| {
                            if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                                slot.version = saved.version;
                                slot.updated_at = saved.updated_at;
                                updated_newer = Some(slot.clone());
                            }
                        });
                        if let Some(dto) = updated_newer {
                            crate::local_cache::upsert_notebook_notes_async(vec![dto]);
                        }
                        nb.notes.update(|all| {
                            if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                                n.version = saved.version;
                                n.updated_at = saved.updated_at;
                            }
                        });
                        drop(save_guard.take());
                        if nb.is_unlocked_untracked() && !has_more_debounce {
                            if needs_resave {
                                execute_note_save(store, note_id, sgen, ws_id);
                            } else if nb.pending_offline_saves.with(|s| s.contains(&note_id)) {
                                flush_pending_offline_saves(store);
                            }
                        }
                    } else {
                        crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                        upsert_raw_note_dto(nb, saved.clone());
                        nb.pending_offline_saves.with(|s| {
                            s.remove(&note_id);
                        });
                        persist_offline_queue(store, ws_id);
                        nb.notes.update(|all| {
                            if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                                n.version = saved.version;
                                n.updated_at = saved.updated_at;
                            }
                        });
                        drop(save_guard.take());
                    }
                }
                Ok(saved) => {
                    let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                    drop(save_guard.take());
                    converge_switched_workspace_note_save(
                        store,
                        sgen,
                        saved,
                        &sent_ct,
                        lock_flushed,
                        ws_id,
                        current_uid,
                        &origin_c,
                    );
                }
                Err(err) => {
                    nb.lock_flushed_while_saving.with(|m| {
                        m.remove(&note_id);
                    });
                    let needs_resave =
                        in_hydrated_ws && nb.pending_resave_after_save.with(|s| s.remove(&note_id));
                    drop(save_guard.take());
                    if in_hydrated_ws && nb.is_unlocked_untracked() {
                        if needs_resave {
                            execute_note_save(store, note_id, sgen, ws_id);
                        } else if is_transient_sync_error(&err) {
                            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                        } else if nb.pending_offline_saves.with(|s| s.contains(&note_id)) {
                            // Surface 409/permanent error on unlocked workspace via normal path.
                            execute_note_save(store, note_id, sgen, ws_id);
                        }
                    }
                }
            }
        });
    }
}

/// Encrypts dirty unlocked notes and synchronously persists the offline sync
/// queue for `reauth_preserving_local_data`, returning the encrypted DTOs to be
/// written to SQLite/IndexedDB AFTER `bump_session_generation()` with `next_gen`
/// (skipping doomed best-effort HTTP PATCHes under the expired token, W2b-15).
pub(crate) fn flush_dirty_notes_for_reauth(store: ClientStore) -> Vec<NotebookNoteDto> {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        return Vec::new();
    }
    flush_markdown_source_if_active(store, nb.active_note_id.get_untracked());

    let live = store.live_mode.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let mut dirty_ids = std::collections::HashSet::new();
    nb.save_debounce_gen.with(|m| {
        dirty_ids.extend(m.keys().copied());
        m.clear();
    });
    nb.pending_resave_after_save.with(|s| {
        dirty_ids.extend(s.iter().copied());
    });
    nb.in_flight_saves.with(|m| {
        dirty_ids.extend(
            m.iter()
                .filter(|&(_, &(_, entry_ws))| ws_id.is_nil() || entry_ws == ws_id)
                .map(|(&nid, _)| nid),
        );
    });
    if dirty_ids.is_empty() {
        return Vec::new();
    }

    let mut snapshots = Vec::new();
    let mut flushed_save_ids = Vec::new();

    for note_id in dirty_ids {
        let Some(note) = nb.find_active_note(note_id) else {
            continue;
        };
        if note.is_locked_hidden() {
            continue;
        }
        let Some(_dek) = note.dek else {
            continue;
        };
        // Persist in RAM now; defer disk upsert until after `bump_session_generation()`.
        let Some(dto) = encrypt_and_persist_local_note_snapshot(nb, &note, false) else {
            continue;
        };
        snapshots.push(dto);
        if live && !nb.pending_offline_creates.with(|s| s.contains(&note_id)) {
            nb.pending_offline_saves.with(|s| {
                s.insert(note_id);
            });
            flushed_save_ids.push(note_id);
        }
    }
    if live && !snapshots.is_empty() {
        if nb.hydrated_workspace.get() == Some(ws_id) {
            persist_offline_queue(store, ws_id);
        } else if !flushed_save_ids.is_empty()
            && let Some(uid) = store
                .current_user_id
                .get_untracked()
                .filter(|u| !u.is_nil())
        {
            let origin = store.api_base_url.get_untracked();
            let mut q = load_persisted_notebook_offline_queue(uid, &origin, ws_id);
            let mut changed = false;
            for nid in flushed_save_ids {
                if q.pending_note_saves.insert(nid) {
                    changed = true;
                }
            }
            if changed {
                save_persisted_notebook_offline_queue(uid, &origin, ws_id, &q);
            }
        }
    }
    snapshots
}

/// Synchronously converges a successful `PATCH` that completed AFTER the user
/// switched away from `ws_id` OR switched back to `ws_id` before hydration
/// completed (W2b-12, W2b-F2, W3-F2): strictly verifies `session_generation == sgen`
/// (zero cross-account pollution) and uses the in-memory `lock_flushed_dto`
/// snapshot directly (zero Native read-before-write race).
#[allow(clippy::too_many_arguments)]
fn converge_switched_workspace_note_save(
    store: ClientStore,
    sgen: u64,
    saved: NotebookNoteDto,
    sent_ct: &str,
    lock_flushed_dto: Option<NotebookNoteDto>,
    ws_id: Uuid,
    current_uid: Option<Uuid>,
    origin: &str,
) {
    if store.session_generation.get_untracked() != sgen {
        return;
    }
    let note_id = saved.id;
    let sync_ram_raw = |dto: &NotebookNoteDto| {
        if store.active_workspace_id.get_untracked() == ws_id {
            store.notebook.raw_encrypted_notes.with(|ram| {
                if let Some(slot) = ram.iter_mut().find(|x| x.id == dto.id) {
                    if dto.version >= slot.version {
                        *slot = dto.clone();
                    }
                } else {
                    ram.push(dto.clone());
                }
            });
        }
    };
    if let Some(mut newer_dto) = lock_flushed_dto
        && newer_dto.ciphertext_b64 != sent_ct
    {
        newer_dto.version = saved.version;
        newer_dto.updated_at = saved.updated_at;
        sync_ram_raw(&newer_dto);
        crate::local_cache::upsert_notebook_notes_async(vec![newer_dto.clone()]);
        // Keep `pending_note_saves` so switching back replays the newer snapshot
        // with the updated `expected_version = saved.version`.
        return;
    }
    sync_ram_raw(&saved);
    crate::local_cache::upsert_notebook_notes_async(vec![saved]);
    if store.active_workspace_id.get_untracked() == ws_id {
        // If `hydrate_notebook` already reloaded the in-memory offline queue
        // while decryption is still pending, remove this completed save too (W3-F2).
        store.notebook.pending_offline_saves.with(|s| {
            s.remove(&note_id);
        });
    }
    if let Some(uid) = current_uid.filter(|u| !u.is_nil()) {
        let mut q = load_persisted_notebook_offline_queue(uid, origin, ws_id);
        if q.pending_note_saves.remove(&note_id) {
            save_persisted_notebook_offline_queue(uid, origin, ws_id, &q);
        }
    }
}

/// Token-checked RAII mutex guard for `nb.in_flight_saves` shared by
/// `execute_note_save`, `toggle_note_lock`, and lock-time `best_effort_patches`
/// so quick unlock / workspace A->B->A never overlaps same-version PATCHes or
/// steals locks (W2b-F1).
struct NoteSaveGuard {
    store: ClientStore,
    sgen: u64,
    note_id: Uuid,
    token: u64,
    released: bool,
}

impl NoteSaveGuard {
    fn try_acquire(store: ClientStore, sgen: u64, ws_id: Uuid, note_id: Uuid) -> Option<Self> {
        let nb = store.notebook;
        let token = nb.note_save_token_seq.with(|seq| {
            *seq = seq.wrapping_add(1).max(1);
            *seq
        });
        let acquired = nb.in_flight_saves.with(|m| {
            if let std::collections::hash_map::Entry::Vacant(e) = m.entry(note_id) {
                e.insert((token, ws_id));
                true
            } else {
                false
            }
        });
        acquired.then_some(Self {
            store,
            sgen,
            note_id,
            token,
            released: false,
        })
    }

    fn release_inner(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        if self.store.session_generation.get_untracked() == self.sgen {
            self.store.notebook.in_flight_saves.with(|m| {
                if m.get(&self.note_id).map(|(t, _)| *t) == Some(self.token) {
                    m.remove(&self.note_id);
                }
            });
        }
    }
}

impl Drop for NoteSaveGuard {
    fn drop(&mut self) {
        self.release_inner();
    }
}

pub(super) fn retry_offline_trash_op(store: ClientStore, note_id: Uuid, want_trash: bool) {
    let nb = store.notebook;
    let ws_id = store.active_workspace_id.get_untracked();
    if !has_live_session(store)
        || !nb.is_unlocked_untracked()
        || ws_id.is_nil()
        || nb.hydrated_workspace.get() != Some(ws_id)
        || nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        return;
    }
    // If trashing a note that still has unsynced content edits, flush PATCH
    // FIRST so offline edits are not lost when server marks note read-only (#016).
    if want_trash
        && (nb.pending_offline_saves.with(|s| s.contains(&note_id))
            || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
            || nb.pending_resave_after_save.with(|s| s.contains(&note_id))
            || nb.save_debounce_gen.with(|m| m.contains_key(&note_id)))
    {
        return;
    }
    if !nb.in_flight_trash_ops.with(|s| s.insert(note_id)) {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let endpoint = if want_trash {
        format!("/v1/notebooks/{note_id}/trash")
    } else {
        format!("/v1/notebooks/{note_id}/restore")
    };
    spawn_app(async move {
        let res = authed_request_typed::<NotebookNoteDto>(store, "POST", &endpoint, None).await;
        nb.in_flight_trash_ops.with(|s| {
            s.remove(&note_id);
        });
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(saved) => {
                nb.pending_note_trash_ops.with(|m| {
                    if m.get(&note_id).copied() == Some(want_trash) {
                        m.remove(&note_id);
                    }
                });
                persist_offline_queue(store, ws_id);
                let has_pending_save = nb.pending_offline_saves.with(|s| s.contains(&note_id))
                    || nb.save_debounce_gen.with(|m| m.contains_key(&note_id))
                    || nb.pending_resave_after_save.with(|s| s.contains(&note_id));
                if has_pending_save {
                    // Never overwrite pending local offline ciphertext with old
                    // server ciphertext from `/restore` or `/trash`; only adopt
                    // the new server `version` & `trashed_at` and replay PATCH (#016).
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.trashed_at = saved.trashed_at;
                            slot.updated_at = saved.updated_at;
                        }
                    });
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.version = saved.version;
                            n.trashed_at = saved.trashed_at;
                            n.updated_at = saved.updated_at;
                        }
                    });
                    if !want_trash {
                        execute_note_save(store, note_id, sgen, ws_id);
                    }
                } else {
                    crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                    upsert_raw_note_dto(nb, saved.clone());
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.version = saved.version;
                            n.trashed_at = saved.trashed_at;
                            n.updated_at = saved.updated_at;
                        }
                    });
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                nb.pending_note_trash_ops.with(|m| {
                    m.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                hydrate_notebook(store);
            }
        }
    });
}

pub fn flush_pending_offline_saves(store: ClientStore) {
    let nb = store.notebook;
    let ws_id = store.active_workspace_id.get_untracked();
    // CRITICAL (#1): Never replay or prune offline sync queues while the vault
    // is locked or before the active workspace has finished hydrating!
    if !has_live_session(store)
        || !nb.is_unlocked_untracked()
        || ws_id.is_nil()
        || nb.hydrated_workspace.get() != Some(ws_id)
    {
        return;
    }
    let sgen = store.session_generation.get_untracked();

    // 1. Replay folder deletes/creates/updates & eligible moves first (#5, #006).
    flush_pending_folder_ops(store);

    // 2. Replay permanent deletes.
    let pending_deletes: Vec<Uuid> = nb
        .pending_offline_deletes
        .with(|s| s.iter().copied().collect());
    for nid in pending_deletes {
        retry_offline_delete(store, nid);
    }

    // 3. Replay note creates (each skips automatically if its parent folder is still pending — #5).
    let pending_creates: Vec<Uuid> = nb
        .pending_offline_creates
        .with(|s| s.iter().copied().collect());
    for nid in pending_creates {
        retry_offline_create(store, nid);
    }

    // 4. Replay pending RESTORE ops (`want_trash == false`) BEFORE note PATCHes
    //    so server leaves read-only Trash state and bumps `version` first (#016).
    let pending_restores: Vec<Uuid> = nb.pending_note_trash_ops.with(|m| {
        m.iter()
            .filter_map(|(&nid, &want)| (!want).then_some(nid))
            .collect()
    });
    for nid in pending_restores {
        retry_offline_trash_op(store, nid, false);
    }

    // 5. Replay note edits (skipping notes waiting on create/delete/restore or
    //    covered by an in-flight lock-time PATCH; never prune while note exists
    //    in decrypted or raw cache — #1, #016, W2b-12).
    let pending: Vec<Uuid> = nb
        .pending_offline_saves
        .with(|s| s.iter().copied().collect());
    for nid in pending {
        if nb.pending_offline_creates.with(|s| s.contains(&nid))
            || nb.pending_offline_deletes.with(|s| s.contains(&nid))
            || nb.in_flight_trash_ops.with(|s| s.contains(&nid))
            || nb.in_flight_saves.with(|m| m.contains_key(&nid))
            || nb
                .pending_note_trash_ops
                .with(|m| m.get(&nid).copied() == Some(false))
        {
            continue;
        }
        if nb.find_any_note(nid).is_some() {
            execute_note_save(store, nid, sgen, ws_id);
        } else {
            let has_raw = nb
                .raw_encrypted_notes
                .with(|all| all.iter().any(|n| n.id == nid));
            if !has_raw {
                nb.pending_offline_saves.with(|s| {
                    s.remove(&nid);
                });
                persist_offline_queue(store, ws_id);
            }
        }
    }

    // 6. Replay pending TRASH ops (`want_trash == true`) ONLY after any pending
    //    PATCHes for that note have completed (#016).
    let pending_trashes: Vec<Uuid> = nb.pending_note_trash_ops.with(|m| {
        m.iter()
            .filter_map(|(&nid, &want)| want.then_some(nid))
            .collect()
    });
    for nid in pending_trashes {
        retry_offline_trash_op(store, nid, true);
    }

    // 7. Resume any interrupted conflict-copy image re-encryptions (W2b-09)
    //    and drain deferred blob deletions once all notes are unlocked (S5B-6).
    resume_pending_conflict_image_reencryptions(store);
    flush_all_deferred_blob_deletes_if_safe(store);
}

/// 240Hz O(1) instant local mutation + debounced, per-note serialized
/// off-UI-thread re-encryption, raw-cache sync, offline queue persistence,
/// and cloud sync (H1).
pub fn schedule_note_save(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    nb.mark_note_content_edited(note_id);
    nb.sync_status.set(NotebookSyncStatus::Syncing);

    let save_gen = nb.save_debounce_gen.with(|m| {
        let e = m.entry(note_id).or_insert(0);
        *e = e.wrapping_add(1);
        *e
    });
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();

    spawn_app(async move {
        nsh_core::prelude::timer(std::time::Duration::from_millis(320)).await;
        if store.session_generation.get_untracked() != sgen
            || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
        {
            return;
        }
        if nb.save_debounce_gen.with(|m| m.get(&note_id).copied()) != Some(save_gen) {
            return;
        }
        nb.save_debounce_gen.with(|m| {
            if m.get(&note_id).copied() == Some(save_gen) {
                m.remove(&note_id);
            }
        });
        execute_note_save(store, note_id, sgen, ws_id);
    });
}

/// Strictly serializes per-note `PATCH` operations via `in_flight_saves` +
/// `pending_resave_after_save` so continuous editing on slow networks never
/// sends overlapping `PATCH`es with identical `expected_version` (H1).
fn execute_note_save(store: ClientStore, note_id: Uuid, sgen: u64, ws_id: Uuid) {
    let nb = store.notebook;
    if store.session_generation.get_untracked() != sgen
        || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
    {
        return;
    }
    // Mutually exclude with in-flight `POST /share` so edits resume with the
    // new `version` and rotated `dek` after sharing completes (#053).
    if nb.in_flight_shares.with(|s| s.contains(&note_id)) {
        nb.pending_resave_after_save.with(|s| {
            s.insert(note_id);
        });
        return;
    }
    let Some(save_guard) = NoteSaveGuard::try_acquire(store, sgen, ws_id, note_id) else {
        nb.pending_resave_after_save.with(|s| {
            s.insert(note_id);
        });
        return;
    };

    spawn_app(async move {
        let mut save_guard = Some(save_guard);
        let pending_trash_after_save = nb
            .pending_note_trash_ops
            .with(|m| m.get(&note_id).copied() == Some(true));
        // When a note was edited AND trashed offline, it is still active on the
        // server — look it up via `find_any_note` so PATCH flushes before `/trash` (#016).
        let note_opt = if pending_trash_after_save {
            nb.find_any_note(note_id)
        } else {
            nb.find_active_note(note_id)
        };
        let Some(note) = note_opt else {
            return;
        };
        if !note.is_locked_hidden() {
            nb.index_decrypted_note_async(&note);
        }

        // Security (S4-1): If this private note was auto-demoted from a deleted
        // channel (or decrypted via the `archived_channel_id` fallback), NEVER
        // reuse the old shared channel DEK for new private edits. Generate a
        // fresh random DEK (`key_epoch + 1`) wrapped exclusively for the owner
        // under v2 scope-bound envelope AAD and rekey via `POST /share` so
        // collaborator envelopes and `archived_channel_id` are cleared.
        let current_uid = store.current_user_id.get_untracked();
        let is_owner = current_uid == Some(note.owner_id) || !store.live_mode.get_untracked();
        let rotate_demoted_dek = is_owner && note_needs_dek_rotation(nb, &note);
        let mut rotated_rekey_materials: Option<(
            i32,
            Vec<oarchat_protocol::notebook::NotebookNoteEnvelopeDto>,
            Option<[u8; 32]>,
        )> = None;

        // If the note was locked offline (DEK already wiped from RAM), reuse the
        // pre-encrypted ciphertext/nonce snapshot saved before locking so offline
        // single-note locks still flush cleanly on reconnect.
        let (ct, nonce) = if rotate_demoted_dek {
            if let Some(secrets) = nb.secrets.with(|s| s.clone())
                && !note.is_locked_hidden()
            {
                let payload = note.payload.clone();
                let ctx_ws = note.workspace_id;
                let ctx_owner = note.owner_id;
                let next_epoch = note.key_epoch.saturating_add(1);
                let ctx_locked = note.is_locked;
                let encrypted = run_cpu_task(move || {
                    let nctx = NoteCryptoContext {
                        workspace_id: ctx_ws,
                        note_id,
                        owner_id: ctx_owner,
                        scope: "private",
                        channel_id: None,
                        key_epoch: next_epoch,
                        is_locked: ctx_locked,
                    };
                    notebook_crypto::encrypt_note_payload(&payload, &nctx, &secrets, &[])
                })
                .await;
                if store.session_generation.get_untracked() != sgen
                    || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                {
                    return;
                }
                let Ok(enc) = encrypted else {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    return;
                };
                let live = store.live_mode.get_untracked();
                let owner_env = enc.envelopes.first().cloned();
                let mut local_dto = NotebookNoteDto {
                    id: note.id,
                    workspace_id: note.workspace_id,
                    owner_id: note.owner_id,
                    scope: "private".to_string(),
                    channel_id: None,
                    archived_channel_id: if live { note.archived_channel_id } else { None },
                    folder_id: note.folder_id,
                    is_pinned: note.is_pinned,
                    is_starred: note.is_starred,
                    is_locked: note.is_locked,
                    key_epoch: next_epoch,
                    cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string(),
                    ciphertext_b64: enc.ciphertext_b64.clone(),
                    ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
                    content_size_bytes: enc.ciphertext_b64.len() as i64,
                    version: note.version,
                    trashed_at: note.trashed_at,
                    created_at: note.created_at,
                    updated_at: note.updated_at,
                    envelope: owner_env,
                    member_count: 1,
                };
                if !live {
                    nb.notes_needing_dek_rotation.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.archived_channel_id = None;
                            n.key_epoch = next_epoch;
                            n.dek = Some(enc.dek);
                        }
                    });
                    local_dto.archived_channel_id = None;
                }
                upsert_raw_note_dto(nb, local_dto.clone());
                if live {
                    crate::local_cache::upsert_notebook_notes_async(vec![local_dto]);
                }
                rotated_rekey_materials = Some((next_epoch, enc.envelopes.clone(), Some(enc.dek)));
                (enc.ciphertext_b64.clone(), enc.ciphertext_nonce_b64.clone())
            } else if let Some(raw) = nb
                .raw_encrypted_notes
                .with(|all| all.iter().find(|r| r.id == note_id).cloned())
                && raw.key_epoch > note.key_epoch
                && let Some(owner_env) = raw.envelope.clone()
            {
                rotated_rekey_materials = Some((raw.key_epoch, vec![owner_env], None));
                (raw.ciphertext_b64, raw.ciphertext_nonce_b64)
            } else {
                return;
            }
        } else if let Some(dek) = note.dek {
            let payload = note.payload.clone();
            let ctx_ws = note.workspace_id;
            let ctx_owner = note.owner_id;
            let ctx_scope = note.scope.clone();
            let ctx_ch = note.channel_id;
            let ctx_epoch = note.key_epoch;
            let ctx_locked = note.is_locked;
            let encrypted = run_cpu_task(move || {
                let nctx = NoteCryptoContext {
                    workspace_id: ctx_ws,
                    note_id,
                    owner_id: ctx_owner,
                    scope: &ctx_scope,
                    channel_id: ctx_ch,
                    key_epoch: ctx_epoch,
                    is_locked: ctx_locked,
                };
                notebook_crypto::encrypt_note_with_existing_dek(&payload, &dek, &nctx)
            })
            .await;
            if store.session_generation.get_untracked() != sgen
                || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
            {
                return;
            }
            let Ok(pair) = encrypted else {
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                return;
            };
            let live = store.live_mode.get_untracked();
            persist_local_encrypted_note_snapshot(nb, &note, pair.0.clone(), pair.1.clone(), live);
            pair
        } else if let Some(raw) = nb
            .raw_encrypted_notes
            .with(|all| all.iter().find(|r| r.id == note_id).cloned())
        {
            (raw.ciphertext_b64, raw.ciphertext_nonce_b64)
        } else {
            return;
        };

        let live = store.live_mode.get_untracked();
        if !live {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            return;
        }
        // If initial POST is pending/in-flight, defer PATCH until POST completes.
        if nb.in_flight_creates.with(|s| s.contains(&note_id)) {
            nb.pending_save_after_create.with(|s| {
                s.insert(note_id);
            });
            return;
        }
        if nb.pending_offline_creates.with(|s| s.contains(&note_id)) {
            if has_live_session(store) {
                retry_offline_create(store, note_id);
            } else {
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            return;
        }
        if !has_live_session(store) {
            nb.pending_offline_saves.with(|s| {
                s.insert(note_id);
            });
            persist_offline_queue(store, ws_id);
            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            return;
        }
        let sent_ct = ct.clone();
        let origin = store.api_base_url.get_untracked();
        let is_owner = current_uid == Some(note.owner_id);
        let rotated_dek_for_update = rotated_rekey_materials.as_ref().and_then(|(_, _, d)| *d);
        let patch_res = if let Some((next_epoch, envelopes, _)) = rotated_rekey_materials {
            let rekey_req = ShareNotebookNoteRequest {
                expected_version: note.version,
                scope: "private".to_string(),
                channel_id: None,
                key_epoch: next_epoch,
                cipher_alg: Some(notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string()),
                ciphertext_b64: ct,
                ciphertext_nonce_b64: nonce,
                envelopes,
            };
            authed_request_typed::<NotebookNoteDto>(
                store,
                "POST",
                &format!("/v1/notebooks/{note_id}/share"),
                Some(json!(rekey_req)),
            )
            .await
        } else {
            let req = UpdateNotebookNoteRequest {
                expected_version: note.version,
                is_pinned: Some(note.is_pinned),
                is_starred: Some(note.is_starred),
                is_locked: is_owner.then_some(note.is_locked),
                cipher_alg: None,
                ciphertext_b64: Some(ct),
                ciphertext_nonce_b64: Some(nonce),
                key_epoch: None,
                envelopes: None,
            };
            authed_request_typed::<NotebookNoteDto>(
                store,
                "PATCH",
                &format!("/v1/notebooks/{note_id}"),
                Some(json!(req)),
            )
            .await
        };
        let in_hydrated_ws = store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == ws_id
            && nb.hydrated_workspace.get() == Some(ws_id);
        match patch_res {
            Ok(mut saved) if in_hydrated_ws => {
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                let newer_raw_exists = lock_flushed
                    .as_ref()
                    .is_some_and(|d| d.ciphertext_b64 != sent_ct)
                    || nb.raw_encrypted_notes.with(|all| {
                        all.iter()
                            .find(|n| n.id == note_id)
                            .is_some_and(|r| r.ciphertext_b64 != sent_ct)
                    });
                let metadata_drift = rotate_demoted_dek
                    && (saved.is_pinned != note.is_pinned
                        || saved.is_starred != note.is_starred
                        || saved.is_locked != note.is_locked);
                if rotate_demoted_dek {
                    nb.notes_needing_dek_rotation.with(|s| {
                        s.remove(&note_id);
                    });
                }
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                        n.version = saved.version;
                        n.updated_at = saved.updated_at;
                        if rotate_demoted_dek {
                            n.archived_channel_id = saved.archived_channel_id;
                            n.key_epoch = saved.key_epoch;
                            n.member_count = saved.member_count;
                            if let Some(new_dek) = rotated_dek_for_update
                                && !n.is_locked_hidden()
                            {
                                n.dek = Some(new_dek);
                            }
                        }
                    }
                });
                let needs_resave =
                    nb.pending_resave_after_save.with(|s| s.remove(&note_id)) || metadata_drift;
                let has_more_debounce = nb.save_debounce_gen.with(|m| m.contains_key(&note_id));
                if lock_flushed.is_some() || newer_raw_exists {
                    // `flush_dirty_notes_before_lock` (or a newer local snapshot)
                    // wrote fresher ciphertext while this PATCH was in flight:
                    // advance ONLY `version` on the newer snapshot & keep it in
                    // `pending_offline_saves` so it never gets overwritten (#015).
                    let mut updated_newer = None;
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                            updated_newer = Some(slot.clone());
                        }
                    });
                    if let Some(newer_dto) = updated_newer {
                        crate::local_cache::upsert_notebook_notes_async(vec![newer_dto]);
                    }
                    if nb.is_unlocked_untracked() && !has_more_debounce {
                        drop(save_guard.take());
                        execute_note_save(store, note_id, sgen, ws_id);
                    }
                } else if needs_resave {
                    // Adopt the new server version without overwriting newer local raw edits,
                    // release the in-flight lock, and immediately save the latest snapshot.
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                        }
                    });
                    drop(save_guard.take());
                    execute_note_save(store, note_id, sgen, ws_id);
                } else if has_more_debounce {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                        }
                    });
                } else {
                    let pending_trash = nb
                        .pending_note_trash_ops
                        .with(|m| m.get(&note_id).copied() == Some(true));
                    if pending_trash {
                        saved.trashed_at = nb
                            .find_any_note(note_id)
                            .and_then(|n| n.trashed_at)
                            .or_else(|| Some(Utc::now()));
                    }
                    crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                    upsert_raw_note_dto(nb, saved.clone());
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    flush_deferred_blob_deletes_after_save(store, note_id);
                    drop(save_guard.take());
                    if pending_trash {
                        retry_offline_trash_op(store, note_id, true);
                    } else {
                        nb.sync_status.set(NotebookSyncStatus::Synced);
                    }
                }
            }
            Ok(saved) if store.session_generation.get_untracked() == sgen => {
                // User switched to another workspace while PATCH was in flight:
                // converge disk cache & `ws_id`'s persisted offline queue synchronously
                // using the cached snapshot (W2b-12, W2b-F2).
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                drop(save_guard.take());
                converge_switched_workspace_note_save(
                    store,
                    sgen,
                    saved,
                    &sent_ct,
                    lock_flushed,
                    ws_id,
                    current_uid,
                    &origin,
                );
            }
            Ok(_) => {}
            Err(err) if in_hydrated_ws && is_version_conflict_error(&err) => {
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                // Preserve local unsynced edits as a private Conflict Copy BEFORE
                // pulling the authoritative server snapshot so multi-device edits
                // are never silently overwritten (#4), and cancel deferred blob
                // deletions so server-referenced blobs stay intact (H4).
                let preserved = preserve_local_conflict_copy(store, note_id).is_some();
                let locked_cant_preserve = !preserved
                    && (!nb.is_unlocked_untracked()
                        || nb
                            .find_any_note(note_id)
                            .is_some_and(|n| n.is_locked_hidden()));
                if locked_cant_preserve {
                    // Vault or single note locked while PATCH was in flight (`nb.secrets`
                    // wiped): keep `note_id` queued (restoring any lock-flushed snapshot)
                    // and skip server overwrite so the next unlock forks the Conflict Copy
                    // safely (S5B-3).
                    if let Some(dto) = lock_flushed {
                        upsert_raw_note_dto(nb, dto.clone());
                        crate::local_cache::upsert_notebook_notes_async(vec![dto]);
                    }
                    nb.pending_offline_saves.with(|s| {
                        s.insert(note_id);
                    });
                    nb.pending_blob_deletes.with(|m| {
                        m.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.pending_resave_after_save.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.pending_blob_deletes.with(|m| {
                        m.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    let msg = if preserved {
                        store.tr("notebookConflictPreservedToast")
                    } else {
                        err.localized(store.locale.get_untracked())
                    };
                    store.show_toast(msg, OpsToastTone::Warning);
                    refresh_note_from_server_on_conflict(store, ws_id, note_id);
                }
            }
            Err(err) if in_hydrated_ws && is_transient_sync_error(&err) => {
                nb.lock_flushed_while_saving.with(|m| {
                    m.remove(&note_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) if in_hydrated_ws => {
                let lock_flushed = nb.lock_flushed_while_saving.with(|s| s.remove(&note_id));
                let remote_gone_or_trashed = err.status == 404
                    || err.status == 403
                    || err.code == "notebook_trashed"
                    || err.code == "note_not_found"
                    || err.code == "not_found";
                if remote_gone_or_trashed {
                    let preserved = preserve_local_conflict_copy(store, note_id).is_some();
                    let locked_cant_preserve = !preserved
                        && (!nb.is_unlocked_untracked()
                            || nb
                                .find_any_note(note_id)
                                .is_some_and(|n| n.is_locked_hidden()));
                    if locked_cant_preserve {
                        if let Some(dto) = lock_flushed {
                            upsert_raw_note_dto(nb, dto.clone());
                            crate::local_cache::upsert_notebook_notes_async(vec![dto]);
                        }
                        nb.pending_offline_saves.with(|s| {
                            s.insert(note_id);
                        });
                        nb.pending_blob_deletes.with(|m| {
                            m.remove(&note_id);
                        });
                        persist_offline_queue(store, ws_id);
                        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    } else {
                        nb.pending_offline_saves.with(|s| {
                            s.remove(&note_id);
                        });
                        nb.pending_resave_after_save.with(|s| {
                            s.remove(&note_id);
                        });
                        nb.pending_blob_deletes.with(|m| {
                            m.remove(&note_id);
                        });
                        persist_offline_queue(store, ws_id);
                        nb.sync_status.set(NotebookSyncStatus::Synced);
                        if preserved {
                            store.show_toast(
                                store.tr("notebookConflictPreservedToast"),
                                OpsToastTone::Warning,
                            );
                        } else {
                            let msg = err.localized(store.locale.get_untracked());
                            store.show_toast(msg, OpsToastTone::Error);
                        }
                    }
                } else {
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.pending_resave_after_save.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.pending_blob_deletes.with(|m| {
                        m.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    let msg = err.localized(store.locale.get_untracked());
                    store.show_toast(msg, OpsToastTone::Error);
                }
            }
            Err(_) => {
                if store.session_generation.get_untracked() == sgen {
                    nb.lock_flushed_while_saving.with(|s| {
                        s.remove(&note_id);
                    });
                }
            }
        }
    });
}

pub fn fetch_channel_member_keys(store: ClientStore, channel_id: Uuid) {
    let nb = store.notebook;
    if channel_id.is_nil() {
        nb.channel_member_keys_channel_id.replace(None);
        batch(|| {
            nb.channel_member_keys.set(Vec::new());
            nb.channel_member_keys_loading.set(false);
        });
        return;
    }
    if !store.live_mode.get_untracked() {
        let mut members = store.members.with_untracked(|ms| {
            ms.iter()
                .take(8)
                .map(|m| NotebookMemberKeyDto {
                    user_id: m.id,
                    display_name: m.display_name.clone(),
                    x25519_public_key_b64: "demo_x25519_pubkey".to_string(),
                    key_fingerprint: "E2EE · OK".to_string(),
                })
                .collect::<Vec<_>>()
        });
        if members.is_empty()
            && let Some(uid) = store.current_user_id.get_untracked()
        {
            members.push(NotebookMemberKeyDto {
                user_id: uid,
                display_name: store.current_user_name.get_untracked(),
                x25519_public_key_b64: "demo_x25519_pubkey".to_string(),
                key_fingerprint: "E2EE · OK".to_string(),
            });
        }
        nb.channel_member_keys_channel_id.replace(Some(channel_id));
        batch(|| {
            nb.channel_member_keys.set(members);
            nb.channel_member_keys_loading.set(false);
        });
        return;
    }
    if !has_live_session(store) {
        nb.channel_member_keys_channel_id.replace(None);
        nb.channel_member_keys_loading.set(false);
        return;
    }
    let sgen = store.session_generation.get_untracked();
    nb.channel_member_keys_channel_id.replace(None);
    batch(|| {
        nb.channel_member_keys.set(Vec::new());
        nb.channel_member_keys_loading.set(true);
    });
    spawn_app(async move {
        let fetched = authed_request_typed::<NotebookChannelMemberKeysResponse>(
            store,
            "GET",
            &format!("/v1/channels/{channel_id}/notebook/member-keys"),
            None,
        )
        .await;
        if store.session_generation.get_untracked() != sgen
            || nb.share_selected_channel_id.get_untracked() != Some(channel_id)
        {
            return;
        }
        batch(|| {
            if let Ok(resp) = fetched {
                nb.channel_member_keys_channel_id.replace(Some(channel_id));
                nb.channel_member_keys.set(resp.members);
            }
            nb.channel_member_keys_loading.set(false);
        });
    });
}

pub fn share_note_and_send_card(
    store: ClientStore,
    note_id: Uuid,
    scope: String,
    channel_id: Option<Uuid>,
    send_card: bool,
) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    // CRITICAL (P0): Never re-encrypt/share an un-unlocked single-locked note —
    // its in-memory payload is an empty placeholder (`dek == None`), so sharing
    // it would permanently overwrite and destroy the real ciphertext on server!
    if note.is_locked_hidden() || (store.live_mode.get_untracked() && note.dek.is_none()) {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Warning);
        return;
    }
    if store
        .current_user_id
        .get_untracked()
        .is_some_and(|me| me != note.owner_id)
    {
        return;
    }
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    flush_markdown_source_if_active(store, Some(note_id));
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    let owner_id = note.owner_id;
    let ws_id = note.workspace_id;
    let sgen = store.session_generation.get_untracked();
    let next_epoch = note.key_epoch.saturating_add(1);
    let ch_name = channel_id
        .and_then(|cid| {
            store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
        })
        .unwrap_or_else(|| "general".to_string());

    let ready_member_count = if scope == "channel" {
        nb.channel_member_keys
            .with_untracked(|ms| {
                ms.iter()
                    .filter(|m| !m.x25519_public_key_b64.trim().is_empty())
                    .count()
            })
            .max(1) as i64
    } else {
        1
    };

    let target_ch = if scope == "channel" { channel_id } else { None };
    let apply_scope_update = move |new_scope: &str,
                                   new_ch: Option<Uuid>,
                                   new_epoch: i32,
                                   new_ver: i64,
                                   new_members: i64,
                                   new_dek: Option<[u8; 32]>| {
        batch(|| {
            let cur_scope = nb.scope_filter.get_untracked();
            let scope_matches = match cur_scope {
                NotebookScopeFilter::All => true,
                NotebookScopeFilter::Unfiled => note.folder_id.is_none(),
                NotebookScopeFilter::Private => new_scope == "private",
                NotebookScopeFilter::ChannelAll => new_scope == "channel",
                NotebookScopeFilter::Channel(cid) => new_scope == "channel" && new_ch == Some(cid),
                NotebookScopeFilter::Folder(fid) => {
                    let ids = nb
                        .folders
                        .with_untracked(|fs| NotebookClientState::folder_subtree_ids_in(fs, fid));
                    note.folder_id.is_some_and(|nf| ids.contains(&nf))
                }
                NotebookScopeFilter::Starred => note.is_starred,
                NotebookScopeFilter::Locked => note.is_locked,
                NotebookScopeFilter::Trash => false,
            };
            if !scope_matches {
                nb.scope_filter.set(NotebookScopeFilter::All);
            }
            nb.notes.update(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.scope = new_scope.to_string();
                    n.channel_id = new_ch;
                    n.archived_channel_id = None;
                    n.member_count = new_members;
                    n.key_epoch = new_epoch;
                    n.version = new_ver;
                    if let Some(d) = new_dek {
                        n.dek = Some(d);
                    }
                    n.updated_at = Utc::now();
                }
            });
            nb.bump_structure();
            store.close_overlay();
        });
    };

    let ch_name_send = ch_name.clone();
    let send_card_local_or_live = move |target_ch: Uuid, ws_id: Uuid| {
        let card = NotebookCardDto {
            note_id,
            workspace_id: ws_id,
            scope: "channel".to_string(),
            key_epoch: next_epoch,
        };
        if !store.live_mode.get_untracked() {
            let msg_id = Uuid::new_v4();
            let now = Utc::now();
            store.notebook_cards.update(|m| {
                m.insert(msg_id, card);
            });
            let msg = crate::state::ChatMessageItem {
                id: msg_id,
                client_key: Some(msg_id),
                seq: now.timestamp_millis(),
                channel_id: target_ch,
                parent_id: None,
                sender_id: store.current_user_id.get_untracked(),
                sender_name: store.current_user_name.get_untracked(),
                sender_title: None,
                sender_avatar_url: None,
                is_webhook: false,
                reply_to: None,
                body: String::new(),
                created_at: now,
                date_group: String::new(),
                edited: false,
                edited_at: None,
                pinned: false,
                saved: false,
                pending_outbox: false,
                reply_count: 0,
                reactions: Vec::new(),
                attachments: Vec::new(),
            };
            store.messages.update(|all| all.push(msg));
            store.show_toast(
                store.tr_args("notebookShareSentToast", &[("channel", &ch_name_send)]),
                OpsToastTone::Success,
            );
        } else if has_live_session(store) {
            let ch_lbl = ch_name_send.clone();
            spawn_app(async move {
                let req = SendMessageRequest {
                    text: String::new(),
                    notebook_card: Some(card),
                    ..Default::default()
                };
                if authed_request_typed::<oarchat_protocol::MessageDto>(
                    store,
                    "POST",
                    &format!("/v1/channels/{target_ch}/messages"),
                    Some(json!(req)),
                )
                .await
                .is_ok()
                    && store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                {
                    store.show_toast(
                        store.tr_args("notebookShareSentToast", &[("channel", &ch_lbl)]),
                        OpsToastTone::Success,
                    );
                }
            });
        }
    };

    if !store.live_mode.get_untracked() {
        // Re-encrypt local raw snapshot with updated scope/channel_id/key_epoch so lock/unlock stays consistent.
        let nctx = NoteCryptoContext {
            workspace_id: ws_id,
            note_id,
            owner_id,
            scope: &scope,
            channel_id: target_ch,
            key_epoch: next_epoch,
            is_locked: note.is_locked,
        };
        if let Ok(enc) = notebook_crypto::encrypt_note_payload(&note.payload, &nctx, &secrets, &[])
        {
            apply_scope_update(
                &scope,
                target_ch,
                next_epoch,
                note.version,
                ready_member_count,
                Some(enc.dek),
            );
            upsert_raw_note_dto(
                nb,
                NotebookNoteDto {
                    id: note_id,
                    workspace_id: ws_id,
                    owner_id,
                    scope: scope.clone(),
                    channel_id: target_ch,
                    archived_channel_id: None,
                    folder_id: note.folder_id,
                    is_pinned: note.is_pinned,
                    is_starred: note.is_starred,
                    is_locked: note.is_locked,
                    key_epoch: next_epoch,
                    cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
                    ciphertext_b64: enc.ciphertext_b64.clone(),
                    ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
                    content_size_bytes: 0,
                    version: note.version,
                    trashed_at: note.trashed_at,
                    created_at: note.created_at,
                    updated_at: Utc::now(),
                    envelope: enc.envelopes.first().cloned(),
                    member_count: ready_member_count,
                },
            );
        }
        if send_card
            && scope == "channel"
            && let Some(cid) = channel_id
        {
            send_card_local_or_live(cid, note.workspace_id);
        } else if scope == "private" {
            store.show_toast(
                store.tr("notebookSharePrivateSavedToast"),
                OpsToastTone::Success,
            );
        } else {
            store.show_toast(
                store.tr_args("notebookShareSavedToast", &[("channel", &ch_name)]),
                OpsToastTone::Success,
            );
        }
        return;
    }

    // Live mode: NEVER optimistically mutate `scope` / `channel_id` / `key_epoch`
    // before `POST /share` succeeds — doing so would cause subsequent PATCH saves
    // to encrypt with mismatched AAD against old DB metadata (permanent corruption).
    if !has_live_session(store) {
        store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Error);
        return;
    }
    if nb.in_flight_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
    {
        store.show_toast(store.tr("notebookSyncing"), OpsToastTone::Info);
        return;
    }
    if nb.pending_offline_creates.with(|s| s.contains(&note_id)) {
        retry_offline_create(store, note_id);
        store.show_toast(store.tr("notebookSyncing"), OpsToastTone::Info);
        return;
    }
    if !nb.in_flight_shares.with(|s| s.insert(note_id)) {
        return;
    }
    // Cancel pending debounced PATCH since `POST /share` carries the latest
    // encrypted payload, remembering `had_debounce` so any failure path
    // immediately reschedules/executes the unsaved edit instead of dropping it (#053, W2b-26).
    let had_debounce = nb.save_debounce_gen.with(|m| m.remove(&note_id).is_some());
    struct InFlightShareGuard {
        store: ClientStore,
        sgen: u64,
        note_id: Uuid,
    }
    impl Drop for InFlightShareGuard {
        fn drop(&mut self) {
            if self.store.session_generation.get_untracked() == self.sgen {
                self.store.notebook.in_flight_shares.with(|s| {
                    s.remove(&self.note_id);
                });
            }
        }
    }
    let share_guard = InFlightShareGuard {
        store,
        sgen,
        note_id,
    };
    nb.sync_status.set(NotebookSyncStatus::Syncing);
    let payload = note.payload.clone();
    let note_is_locked = note.is_locked;
    // Security (S4-3): Pin the exact recipient snapshot previewed in the Share
    // dialog for `target_ch` so a TOCTOU change between preview and click can
    // never silently substitute keys or inject unexpected recipients.
    let pinned_preview: Option<Vec<NotebookMemberKeyDto>> = if scope == "channel"
        && target_ch.is_some()
        && !nb.channel_member_keys_loading.get_untracked()
        && nb.channel_member_keys_channel_id.get() == target_ch
    {
        let snap = nb.channel_member_keys.get_untracked();
        (!snap.is_empty()).then_some(snap)
    } else {
        None
    };
    spawn_app(async move {
        let mut share_guard = Some(share_guard);
        let mut recipients = Vec::new();
        if scope == "channel"
            && let Some(cid) = target_ch
        {
            match authed_request_typed::<NotebookChannelMemberKeysResponse>(
                store,
                "GET",
                &format!("/v1/channels/{cid}/notebook/member-keys"),
                None,
            )
            .await
            {
                Ok(resp) => {
                    if let Some(previewed) = pinned_preview {
                        if !previewed_recipients_match(&previewed, &resp.members) {
                            drop(share_guard.take());
                            if store.session_generation.get_untracked() == sgen
                                && store.active_workspace_id.get_untracked() == ws_id
                            {
                                if nb.share_selected_channel_id.get_untracked() == Some(cid) {
                                    nb.channel_member_keys_channel_id.replace(Some(cid));
                                    nb.channel_member_keys.set(resp.members);
                                    nb.channel_member_keys_loading.set(false);
                                }
                                store.show_toast(
                                    store.tr("notebookConflictPreservedToast"),
                                    OpsToastTone::Warning,
                                );
                                let needs_save =
                                    nb.pending_resave_after_save.with(|s| s.remove(&note_id))
                                        || had_debounce;
                                if needs_save {
                                    execute_note_save(store, note_id, sgen, ws_id);
                                } else {
                                    nb.sync_status.set(NotebookSyncStatus::Synced);
                                }
                            }
                            return;
                        }
                        recipients = previewed;
                    } else {
                        recipients = resp.members;
                    }
                }
                Err(err) => {
                    drop(share_guard.take());
                    if store.session_generation.get_untracked() == sgen
                        && store.active_workspace_id.get_untracked() == ws_id
                    {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                        let needs_save = nb.pending_resave_after_save.with(|s| s.remove(&note_id))
                            || had_debounce;
                        if needs_save {
                            execute_note_save(store, note_id, sgen, ws_id);
                        } else {
                            nb.sync_status.set(NotebookSyncStatus::Synced);
                        }
                    }
                    return;
                }
            }
        }
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        let sec = secrets.clone();
        let pl = payload.clone();
        let scope_for_task = scope.clone();
        let mat = run_cpu_task(move || {
            let nctx_c = NoteCryptoContext {
                workspace_id: ws_id,
                note_id,
                owner_id,
                scope: &scope_for_task,
                channel_id: target_ch,
                key_epoch: next_epoch,
                is_locked: note_is_locked,
            };
            notebook_crypto::encrypt_note_payload(&pl, &nctx_c, &sec, &recipients)
        })
        .await;
        let Ok(mut enc) = mat else {
            drop(share_guard.take());
            if store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
            {
                store.show_toast(store.tr("errNetwork"), OpsToastTone::Error);
                let needs_save =
                    nb.pending_resave_after_save.with(|s| s.remove(&note_id)) || had_debounce;
                if needs_save {
                    execute_note_save(store, note_id, sgen, ws_id);
                } else {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
            }
            return;
        };
        let req = ShareNotebookNoteRequest {
            expected_version: note.version,
            scope: scope.clone(),
            channel_id: target_ch,
            key_epoch: next_epoch,
            cipher_alg: Some(notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string()),
            ciphertext_b64: std::mem::take(&mut enc.ciphertext_b64),
            ciphertext_nonce_b64: std::mem::take(&mut enc.ciphertext_nonce_b64),
            envelopes: std::mem::take(&mut enc.envelopes),
        };
        match authed_request_typed::<NotebookNoteDto>(
            store,
            "POST",
            &format!("/v1/notebooks/{note_id}/share"),
            Some(json!(req)),
        )
        .await
        {
            Ok(saved)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                nb.notes_needing_dek_rotation.with(|s| {
                    s.remove(&note_id);
                });
                crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                upsert_raw_note_dto(nb, saved.clone());
                apply_scope_update(
                    &saved.scope,
                    saved.channel_id,
                    saved.key_epoch,
                    saved.version,
                    saved.member_count,
                    Some(enc.dek),
                );
                nb.pending_offline_saves.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                drop(share_guard.take());
                if nb.pending_resave_after_save.with(|s| s.remove(&note_id)) {
                    execute_note_save(store, note_id, sgen, ws_id);
                } else {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                if send_card
                    && saved.scope == "channel"
                    && let Some(cid) = saved.channel_id
                {
                    send_card_local_or_live(cid, note.workspace_id);
                } else if saved.scope == "private" {
                    store.show_toast(
                        store.tr("notebookSharePrivateSavedToast"),
                        OpsToastTone::Success,
                    );
                } else {
                    store.show_toast(
                        store.tr_args("notebookShareSavedToast", &[("channel", &ch_name)]),
                        OpsToastTone::Success,
                    );
                }
            }
            Ok(_) => {}
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                drop(share_guard.take());
                let had_resave = nb.pending_resave_after_save.with(|s| s.remove(&note_id));
                if is_version_conflict_error(&err) {
                    let had_unsaved = had_resave
                        || had_debounce
                        || nb.pending_offline_saves.with(|s| s.contains(&note_id));
                    let preserved =
                        had_unsaved && preserve_local_conflict_copy(store, note_id).is_some();
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    let msg = if preserved {
                        store.tr("notebookConflictPreservedToast")
                    } else {
                        err.localized(store.locale.get_untracked())
                    };
                    store.show_toast(
                        msg,
                        if preserved {
                            OpsToastTone::Warning
                        } else {
                            OpsToastTone::Error
                        },
                    );
                    refresh_note_from_server_on_conflict(store, ws_id, note_id);
                } else {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                    if had_resave || had_debounce {
                        execute_note_save(store, note_id, sgen, ws_id);
                    } else {
                        nb.sync_status.set(NotebookSyncStatus::Synced);
                    }
                }
            }
            Err(_) => {}
        }
    });
}

pub(super) fn find_chat_message_anywhere(
    store: ClientStore,
    message_id: Uuid,
) -> Option<crate::state::ChatMessageItem> {
    for sig in [
        store.messages,
        store.threads_list,
        store.saved_items,
        store.later_items,
        store.pinned_items,
        store.mentions_list,
    ] {
        if let Some(found) =
            sig.with_untracked(|all| all.iter().find(|m| m.id == message_id).cloned())
        {
            return Some(found);
        }
    }
    None
}

pub fn clip_message_to_notebook(store: ClientStore, message_id: Uuid) {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        if store.right_panel.get_untracked() == crate::state::RightPanel::ChannelNotebook {
            store.set_right_panel_adaptive(crate::state::RightPanel::None);
        }
        store.rail_view.set(crate::state::RailView::Notebook);
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    let Some(msg) = find_chat_message_anywhere(store, message_id) else {
        return;
    };
    // Fail-closed: if channel metadata isn't in `store.channels` (e.g., hidden DM),
    // treat as DM (`is_dm = true`) so private DM text is never clipped into a channel note.
    let (ch_name, is_dm) = store
        .channels
        .with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == msg.channel_id)
                .map(|c| (c.name.clone(), c.kind == "dm"))
        })
        .unwrap_or_else(|| (String::new(), true));

    let quote = NoteBlock::Quote {
        id: format!("q_{}", Uuid::new_v4().simple()),
        author: msg.sender_name,
        channel_name: if is_dm {
            ch_name
        } else {
            format!("#{ch_name}")
        },
        channel_id: Some(msg.channel_id),
        message_id: Some(msg.id),
        time_label: oarchat_i18n::formatters::format_chat_time(msg.created_at),
        text: msg.body,
    };

    // Never share DM messages into any channel note — always clip DMs into a
    // private note; for channels, explicitly bind to `msg.channel_id` instead of
    // whatever `nb.scope_filter` happens to be viewing.
    if !is_dm
        && let Some(existing) = nb.find_channel_note(msg.channel_id)
        && !existing.is_locked_hidden()
    {
        let target_id = existing.id;
        nb.notes.update(|all| {
            if let Some(n) = all.iter_mut().find(|n| n.id == target_id) {
                n.payload.blocks.push(quote);
                n.updated_at = Utc::now();
            }
        });
        nb.bump_structure();
        schedule_note_save(store, target_id);
        store.show_toast(store.tr("notebookClippedToast"), OpsToastTone::Success);
        return;
    }

    let created = if is_dm {
        create_encrypted_note_with_target(store, "blank", None, Some(quote))
    } else {
        create_encrypted_note_with_target(store, "meeting", Some(msg.channel_id), Some(quote))
    };
    if created.is_some() {
        store.show_toast(store.tr("notebookClippedToast"), OpsToastTone::Success);
    }
}

fn apply_local_move_note_to_trash(
    store: ClientStore,
    note_id: Uuid,
    trashed_at: chrono::DateTime<Utc>,
    saved_version: Option<i64>,
) {
    let nb = store.notebook;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            n.trashed_at = Some(trashed_at);
            n.updated_at = trashed_at;
            if let Some(v) = saved_version {
                n.version = v;
            }
        }
    });
    let mut updated_raw = None;
    nb.raw_encrypted_notes.with(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            n.trashed_at = Some(trashed_at);
            n.updated_at = trashed_at;
            if let Some(v) = saved_version {
                n.version = v;
            }
            updated_raw = Some(n.clone());
        }
    });
    if let Some(raw) = updated_raw {
        crate::local_cache::upsert_notebook_notes_async(vec![raw]);
    }
    nb.remove_note_from_index_async(note_id);
    if nb.active_note_id.get_untracked() == Some(note_id)
        && nb.scope_filter.get_untracked() != NotebookScopeFilter::Trash
    {
        let next = nb
            .notes
            .with_untracked(|all| all.iter().find(|n| !n.is_trashed()).map(|n| n.id));
        nb.active_note_id.set(next);
        nb.mobile_detail_open.set(false);
        nb.sync_md_source_draft_for_active();
    }
    nb.bump_structure();
}

fn apply_local_restore_note_from_trash(
    store: ClientStore,
    note_id: Uuid,
    updated_at: chrono::DateTime<Utc>,
    saved_version: Option<i64>,
) {
    let nb = store.notebook;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            n.trashed_at = None;
            n.updated_at = updated_at;
            if let Some(v) = saved_version {
                n.version = v;
            }
        }
    });
    let mut updated_raw = None;
    nb.raw_encrypted_notes.with(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            n.trashed_at = None;
            n.updated_at = updated_at;
            if let Some(v) = saved_version {
                n.version = v;
            }
            updated_raw = Some(n.clone());
        }
    });
    if let Some(raw) = updated_raw {
        crate::local_cache::upsert_notebook_notes_async(vec![raw]);
    }
    if let Some(n) = nb.find_any_note(note_id) {
        nb.index_decrypted_note_async(&n);
    }
    let has_more_trash = nb
        .notes
        .with_untracked(|all| all.iter().any(|n| n.is_trashed()));
    if !has_more_trash && nb.scope_filter.get_untracked() == NotebookScopeFilter::Trash {
        nb.scope_filter.set(NotebookScopeFilter::All);
    }
    nb.active_note_id.set(Some(note_id));
    nb.sync_md_source_draft_for_active();
    nb.bump_structure();
}

/// RAII guard for `nb.in_flight_trash_ops` so direct online `/trash` and
/// `/restore` calls never race with reconnect/WS replays or leak on cancel (W6-09).
struct TrashOpGuard {
    nb: NotebookClientState,
    note_id: Uuid,
}

impl Drop for TrashOpGuard {
    fn drop(&mut self) {
        self.nb.in_flight_trash_ops.with(|s| {
            s.remove(&self.note_id);
        });
    }
}

pub fn move_note_to_trash(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    // Enforce owner-only RBAC matching backend `trash_note` (#7).
    if store
        .current_user_id
        .get_untracked()
        .is_some_and(|me| me != note.owner_id)
    {
        return;
    }
    flush_markdown_source_if_active(store, Some(note_id));
    let now = Utc::now();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    if !store.live_mode.get_untracked() {
        apply_local_move_note_to_trash(store, note_id, now, None);
        store.show_toast(store.tr("notebookMovedTrashToast"), OpsToastTone::Info);
        return;
    }
    if !has_live_session(store)
        || nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        apply_local_move_note_to_trash(store, note_id, now, None);
        nb.pending_note_trash_ops.with(|m| {
            m.insert(note_id, true);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Info);
        return;
    }

    // Serialize online trash AFTER any pending/in-flight content PATCH so the
    // backend (`400 notebook_trashed`) never rejects unsynced edits and
    // `POST /trash` never overwrites local ciphertext with an older snapshot (W6-09).
    let has_pending_content_edit = nb.save_debounce_gen.with(|m| m.contains_key(&note_id))
        || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
        || nb.pending_resave_after_save.with(|s| s.contains(&note_id))
        || nb.pending_offline_saves.with(|s| s.contains(&note_id));
    if has_pending_content_edit {
        let had_debounce = nb.save_debounce_gen.with(|m| m.remove(&note_id).is_some());
        let save_in_flight = nb.in_flight_saves.with(|m| m.contains_key(&note_id));
        if had_debounce && save_in_flight {
            nb.pending_resave_after_save.with(|s| {
                s.insert(note_id);
            });
        }
        nb.pending_note_trash_ops.with(|m| {
            m.insert(note_id, true);
        });
        nb.pending_offline_saves.with(|s| {
            s.insert(note_id);
        });
        apply_local_move_note_to_trash(store, note_id, now, None);
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        if !save_in_flight {
            execute_note_save(store, note_id, sgen, ws_id);
        }
        store.show_toast(store.tr("notebookMovedTrashToast"), OpsToastTone::Info);
        return;
    }

    if !nb.in_flight_trash_ops.with(|s| s.insert(note_id)) {
        return;
    }
    let trash_guard = TrashOpGuard { nb, note_id };
    nb.sync_status.set(NotebookSyncStatus::Syncing);
    spawn_app(async move {
        let _trash_guard = trash_guard;
        let res = authed_request_typed::<NotebookNoteDto>(
            store,
            "POST",
            &format!("/v1/notebooks/{note_id}/trash"),
            None,
        )
        .await;
        drop(_trash_guard);
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(saved) => {
                nb.pending_note_trash_ops.with(|m| {
                    m.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                upsert_raw_note_dto(nb, saved.clone());
                apply_local_move_note_to_trash(
                    store,
                    note_id,
                    saved.trashed_at.unwrap_or(saved.updated_at),
                    Some(saved.version),
                );
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(store.tr("notebookMovedTrashToast"), OpsToastTone::Info);
            }
            Err(err) if is_transient_sync_error(&err) => {
                apply_local_move_note_to_trash(store, note_id, Utc::now(), None);
                nb.pending_note_trash_ops.with(|m| {
                    m.insert(note_id, true);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Warning);
            }
            Err(err) => {
                // Keep local note intact on 403/400/non-transient rejection (#7).
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn restore_note_from_trash(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    // Enforce owner-only RBAC matching backend `restore_note` (#7).
    if store
        .current_user_id
        .get_untracked()
        .is_some_and(|me| me != note.owner_id)
    {
        return;
    }
    let now = Utc::now();
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    if !store.live_mode.get_untracked() {
        apply_local_restore_note_from_trash(store, note_id, now, None);
        store.show_toast(store.tr("notebookRestoredToast"), OpsToastTone::Success);
        return;
    }
    if !has_live_session(store)
        || nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        apply_local_restore_note_from_trash(store, note_id, now, None);
        nb.pending_note_trash_ops.with(|m| {
            m.insert(note_id, false);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Info);
        return;
    }

    if !nb.in_flight_trash_ops.with(|s| s.insert(note_id)) {
        return;
    }
    let trash_guard = TrashOpGuard { nb, note_id };
    nb.sync_status.set(NotebookSyncStatus::Syncing);
    spawn_app(async move {
        let _trash_guard = trash_guard;
        let res = authed_request_typed::<NotebookNoteDto>(
            store,
            "POST",
            &format!("/v1/notebooks/{note_id}/restore"),
            None,
        )
        .await;
        drop(_trash_guard);
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(saved) => {
                nb.pending_note_trash_ops.with(|m| {
                    m.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                upsert_raw_note_dto(nb, saved.clone());
                apply_local_restore_note_from_trash(
                    store,
                    note_id,
                    saved.updated_at,
                    Some(saved.version),
                );
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(store.tr("notebookRestoredToast"), OpsToastTone::Success);
            }
            Err(err) if is_transient_sync_error(&err) => {
                apply_local_restore_note_from_trash(store, note_id, Utc::now(), None);
                nb.pending_note_trash_ops.with(|m| {
                    m.insert(note_id, false);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Warning);
            }
            Err(err) => {
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub(super) fn apply_local_note_destruction(store: ClientStore, ws_id: Uuid, note_id: Uuid) {
    let nb = store.notebook;
    if let Some(note) = nb.find_any_note(note_id) {
        nb.purge_note_image_ram_caches(&note);
    }
    nb.evict_note_markdown_cache(note_id);
    nb.remove_note_from_index_async(note_id);
    nb.raw_encrypted_notes
        .with(|all| all.retain(|n| n.id != note_id));
    nb.pending_offline_creates.with(|s| {
        s.remove(&note_id);
    });
    nb.pending_offline_saves.with(|s| {
        s.remove(&note_id);
    });
    nb.pending_note_trash_ops.with(|m| {
        m.remove(&note_id);
    });
    nb.pending_note_folder_moves.with(|m| {
        m.remove(&note_id);
    });
    nb.pending_note_folder_move_prev.with(|m| {
        m.remove(&note_id);
    });
    nb.in_flight_note_folder_moves.with(|m| {
        m.remove(&note_id);
    });
    nb.lock_flushed_while_saving.with(|m| {
        m.remove(&note_id);
    });
    nb.pending_blob_deletes.with(|m| {
        m.remove(&note_id);
    });
    nb.pending_resave_after_save.with(|s| {
        s.remove(&note_id);
    });
    nb.save_debounce_gen.with(|m| {
        m.remove(&note_id);
    });
    if nb.md_source_dirty_note.get() == Some(note_id) {
        nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
        nb.md_source_dirty_note.replace(None);
    }
    nb.notes.update(|all| all.retain(|n| n.id != note_id));
    if nb
        .panel_preview_note
        .get_untracked()
        .is_some_and(|(_, pid)| pid == note_id)
    {
        nb.panel_preview_note.set(None);
        nb.panel_editing.set(false);
    }
    if nb.active_note_id.get_untracked() == Some(note_id) {
        nb.mobile_detail_open.set(false);
        nb.mobile_editing.set(false);
        // Do NOT clear `active_note_id` before `sync_active_note_to_filtered()`,
        // otherwise removing the last visible note leaves `cur == resolved == None`
        // and skips clearing `md_source_draft` / `md_preserved_images` (W2b-22).
        nb.sync_active_note_to_filtered();
        if nb.active_note_id.get_untracked().is_none() {
            nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
            nb.md_source_dirty_note.replace(None);
            nb.md_source_draft.set(String::new());
            nb.md_preserved_images.with(|m| m.clear());
            nb.md_preserved_quotes.with(|q| q.clear());
        }
    }
    nb.bump_structure();
    crate::local_cache::delete_notebook_note_async(ws_id, note_id);
}

pub fn destroy_note_forever(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    if let Some(note) = nb.find_any_note(note_id)
        && store
            .current_user_id
            .get_untracked()
            .is_some_and(|me| me != note.owner_id)
    {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    if !store.live_mode.get_untracked() {
        apply_local_note_destruction(store, ws_id, note_id);
        store.show_toast(store.tr("notebookDestroyedToast"), OpsToastTone::Info);
        return;
    }

    // If the note was only created offline and never uploaded, deleting locally is final.
    let never_uploaded = nb.pending_offline_creates.with(|s| s.contains(&note_id))
        && !nb.in_flight_creates.with(|s| s.contains(&note_id));
    if never_uploaded {
        apply_local_note_destruction(store, ws_id, note_id);
        persist_offline_queue(store, ws_id);
        store.show_toast(store.tr("notebookDestroyedToast"), OpsToastTone::Info);
        return;
    }

    // Offline in live mode: remove locally and enqueue persistent DELETE retry,
    // without falsely claiming permanent server destruction (H6).
    if !has_live_session(store) {
        apply_local_note_destruction(store, ws_id, note_id);
        nb.pending_offline_deletes.with(|s| {
            s.insert(note_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Info);
        return;
    }

    if !nb.in_flight_deletes.with(|s| s.insert(note_id)) {
        return;
    }
    nb.sync_status.set(NotebookSyncStatus::Syncing);
    spawn_app(async move {
        let res = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/{note_id}"),
            None,
        )
        .await;
        nb.in_flight_deletes.with(|s| {
            s.remove(&note_id);
        });
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(_) => {
                apply_local_note_destruction(store, ws_id, note_id);
                nb.pending_offline_deletes.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(store.tr("notebookDestroyedToast"), OpsToastTone::Info);
            }
            Err(err) if err.status == 404 => {
                apply_local_note_destruction(store, ws_id, note_id);
                nb.pending_offline_deletes.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(store.tr("notebookDestroyedToast"), OpsToastTone::Info);
            }
            Err(err) if is_transient_sync_error(&err) => {
                apply_local_note_destruction(store, ws_id, note_id);
                nb.pending_offline_deletes.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                store.show_toast(store.tr("notebookOfflineSaved"), OpsToastTone::Warning);
            }
            Err(err) => {
                // Keep local note intact on 403/400/non-transient errors (H6).
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn toggle_note_pin(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            n.is_pinned = !n.is_pinned;
            n.updated_at = Utc::now();
        }
    });
    nb.bump_structure();
    schedule_note_save(store, note_id);
}

pub fn toggle_note_star(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    // Flush dirty Markdown source BEFORE mutating `is_starred` and re-sync
    // `active_note_id` / `md_source_draft` afterward so unstarring in Starred
    // view never leaves a stale source draft on the next visible note (#001).
    flush_markdown_source_if_active(store, Some(note_id));
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            n.is_starred = !n.is_starred;
            n.updated_at = Utc::now();
        }
    });
    nb.bump_structure();
    nb.sync_active_note_to_filtered();
    schedule_note_save(store, note_id);
}

pub fn toggle_note_lock(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    flush_markdown_source_if_active(store, Some(note_id));
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    // Only note owner may change single-note lock policy (matches backend RBAC).
    if store
        .current_user_id
        .get_untracked()
        .is_some_and(|me| me != note.owner_id)
    {
        return;
    }
    // Never disable single-note lock while the note is still locked & undecrypted.
    if note.is_locked_hidden() {
        return;
    }
    let live = store.live_mode.get_untracked();
    if live
        && (nb.in_flight_creates.with(|s| s.contains(&note_id))
            || nb.in_flight_saves.with(|m| m.contains_key(&note_id))
            || nb.in_flight_shares.with(|s| s.contains(&note_id)))
    {
        store.show_toast(store.tr("notebookSyncing"), OpsToastTone::Info);
        return;
    }
    let Some(dek) = note.dek else {
        return;
    };
    let sgen = store.session_generation.get_untracked();
    let ws_id = note.workspace_id;

    // Cancel any pending debounced save AND claim `in_flight_saves` UP FRONT
    // before clearing `note.dek` so a debounced `execute_note_save` can NEVER
    // fire with stale `is_locked = false` ciphertext paired with `is_locked = true` (#017).
    nb.save_debounce_gen.with(|m| {
        m.remove(&note_id);
    });
    nb.pending_resave_after_save.with(|s| {
        s.remove(&note_id);
    });
    let lock_save_guard = if live {
        let Some(g) = NoteSaveGuard::try_acquire(store, sgen, ws_id, note_id) else {
            store.show_toast(store.tr("notebookSyncing"), OpsToastTone::Info);
            return;
        };
        Some(g)
    } else {
        None
    };

    let original_note_snapshot = note.clone();
    let original_raw_snapshot = nb
        .raw_encrypted_notes
        .with(|all| all.iter().find(|r| r.id == note_id).cloned());
    let next_locked = !note.is_locked;
    let now = Utc::now();
    let payload = note.payload.clone();
    let mut updated_meta = note.clone();
    updated_meta.is_locked = next_locked;
    // When locking -> hidden (`unlocked_in_session = false`); when unlocking ->
    // ordinary unlocked note (`unlocked_in_session = false`, M1).
    updated_meta.unlocked_in_session = false;
    updated_meta.updated_at = now;

    // Wipe plaintext/DEK immediately on UI thread when locking so sensitive
    // content never remains visible while off-thread re-encryption runs.
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            n.is_locked = next_locked;
            n.unlocked_in_session = false;
            n.updated_at = now;
            if next_locked {
                n.payload = NotePlaintextPayload {
                    title: String::new(),
                    tags: Vec::new(),
                    blocks: Vec::new(),
                };
                if let Some(ref mut d) = n.dek {
                    zeroize::Zeroize::zeroize(d);
                }
                n.dek = None;
            }
        }
    });
    if next_locked {
        nb.purge_note_image_ram_caches(&note);
        nb.remove_note_from_index_async(note_id);
        nb.evict_note_markdown_cache(note_id);
        if nb.active_note_id.get_untracked() == Some(note_id) {
            nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
            nb.md_source_dirty_note.replace(None);
            nb.md_source_draft.set(String::new());
            nb.md_preserved_images.with(|m| m.clear());
            nb.md_preserved_quotes.with(|q| q.clear());
        }
    } else if let Some(n) = nb.find_any_note(note_id) {
        nb.index_decrypted_note_async(&n);
    }
    nb.bump_structure();

    nb.sync_status.set(NotebookSyncStatus::Syncing);
    let rotate_demoted_dek = note_needs_dek_rotation(nb, &note);
    let secrets_for_rot = if rotate_demoted_dek {
        nb.secrets.with(|s| s.clone())
    } else {
        None
    };
    spawn_app(async move {
        let mut lock_save_guard = lock_save_guard;
        let meta_for_task = updated_meta.clone();
        let (ct, nonce, req_cipher_alg, req_epoch, req_envelopes, new_dek_opt) =
            if rotate_demoted_dek && let Some(sec) = secrets_for_rot {
                let next_epoch = meta_for_task.key_epoch.saturating_add(1);
                let enc_res = run_cpu_task(move || {
                    let nctx = NoteCryptoContext {
                        workspace_id: meta_for_task.workspace_id,
                        note_id: meta_for_task.id,
                        owner_id: meta_for_task.owner_id,
                        scope: "private",
                        channel_id: None,
                        key_epoch: next_epoch,
                        is_locked: meta_for_task.is_locked,
                    };
                    notebook_crypto::encrypt_note_payload(&payload, &nctx, &sec, &[])
                })
                .await;
                if store.session_generation.get_untracked() != sgen
                    || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                {
                    return;
                }
                let Ok(enc) = enc_res else {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    return;
                };
                let owner_env = enc.envelopes.first().cloned();
                let local_dto = NotebookNoteDto {
                    id: updated_meta.id,
                    workspace_id: updated_meta.workspace_id,
                    owner_id: updated_meta.owner_id,
                    scope: "private".to_string(),
                    channel_id: None,
                    archived_channel_id: if live {
                        updated_meta.archived_channel_id
                    } else {
                        None
                    },
                    folder_id: updated_meta.folder_id,
                    is_pinned: updated_meta.is_pinned,
                    is_starred: updated_meta.is_starred,
                    is_locked: updated_meta.is_locked,
                    key_epoch: next_epoch,
                    cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string(),
                    ciphertext_b64: enc.ciphertext_b64.clone(),
                    ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
                    content_size_bytes: enc.ciphertext_b64.len() as i64,
                    version: updated_meta.version,
                    trashed_at: updated_meta.trashed_at,
                    created_at: updated_meta.created_at,
                    updated_at: updated_meta.updated_at,
                    envelope: owner_env,
                    member_count: 1,
                };
                upsert_raw_note_dto(nb, local_dto.clone());
                if live {
                    crate::local_cache::upsert_notebook_notes_async(vec![local_dto]);
                } else {
                    nb.notes_needing_dek_rotation.with(|s| {
                        s.remove(&note_id);
                    });
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.archived_channel_id = None;
                            n.key_epoch = next_epoch;
                            if !next_locked {
                                n.dek = Some(enc.dek);
                            }
                        }
                    });
                }
                (
                    enc.ciphertext_b64.clone(),
                    enc.ciphertext_nonce_b64.clone(),
                    Some(notebook_crypto::NOTEBOOK_CIPHER_ALG_V2.to_string()),
                    Some(next_epoch),
                    Some(enc.envelopes.clone()),
                    Some(enc.dek),
                )
            } else {
                let enc_res = run_cpu_task(move || {
                    let nctx = note_crypto_ctx(&meta_for_task);
                    notebook_crypto::encrypt_note_with_existing_dek(&payload, &dek, &nctx)
                })
                .await;
                if store.session_generation.get_untracked() != sgen
                    || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                {
                    return;
                }
                let Ok((ct, nonce)) = enc_res else {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    return;
                };
                persist_local_encrypted_note_snapshot(
                    nb,
                    &updated_meta,
                    ct.clone(),
                    nonce.clone(),
                    live,
                );
                (ct, nonce, None, None, None, None)
            };

        if !live {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            return;
        }
        if nb.in_flight_creates.with(|s| s.contains(&note_id)) {
            nb.pending_save_after_create.with(|s| {
                s.insert(note_id);
            });
            return;
        }
        if nb.pending_offline_creates.with(|s| s.contains(&note_id)) {
            drop(lock_save_guard.take());
            if has_live_session(store) {
                retry_offline_create(store, note_id);
            } else {
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            return;
        }
        if !has_live_session(store) {
            nb.pending_offline_saves.with(|s| {
                s.insert(note_id);
            });
            persist_offline_queue(store, ws_id);
            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            return;
        }
        let sent_ct = ct.clone();
        let current_uid = store.current_user_id.get_untracked();
        let origin = store.api_base_url.get_untracked();
        let req = UpdateNotebookNoteRequest {
            expected_version: note.version,
            is_pinned: Some(note.is_pinned),
            is_starred: Some(note.is_starred),
            is_locked: Some(next_locked),
            cipher_alg: req_cipher_alg,
            ciphertext_b64: Some(ct),
            ciphertext_nonce_b64: Some(nonce),
            key_epoch: req_epoch,
            envelopes: req_envelopes,
        };
        let patch_res = authed_request_typed::<NotebookNoteDto>(
            store,
            "PATCH",
            &format!("/v1/notebooks/{note_id}"),
            Some(json!(req)),
        )
        .await;
        drop(lock_save_guard.take());
        let in_hydrated_ws = store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == ws_id
            && nb.hydrated_workspace.get() == Some(ws_id);
        match patch_res {
            Ok(saved) if in_hydrated_ws => {
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                let newer_raw_exists = lock_flushed
                    .as_ref()
                    .is_some_and(|d| d.ciphertext_b64 != sent_ct)
                    || nb.raw_encrypted_notes.with(|all| {
                        all.iter()
                            .find(|n| n.id == note_id)
                            .is_some_and(|r| r.ciphertext_b64 != sent_ct)
                    });
                if rotate_demoted_dek {
                    nb.notes_needing_dek_rotation.with(|s| {
                        s.remove(&note_id);
                    });
                }
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                        n.version = saved.version;
                        n.updated_at = saved.updated_at;
                        if rotate_demoted_dek {
                            n.archived_channel_id = saved.archived_channel_id;
                            n.key_epoch = saved.key_epoch;
                            if !next_locked && let Some(new_dek) = new_dek_opt {
                                n.dek = Some(new_dek);
                            }
                        }
                    }
                });
                let needs_resave = nb.pending_resave_after_save.with(|s| s.remove(&note_id));
                let has_more_debounce = nb.save_debounce_gen.with(|m| m.contains_key(&note_id));
                if lock_flushed.is_some() || newer_raw_exists {
                    // Preserve fresher post-unlock edit snapshot; only advance `version`
                    // so `pending_offline_saves` flushes without losing edits (W2b-13).
                    let mut updated_newer = None;
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                            updated_newer = Some(slot.clone());
                        }
                    });
                    if let Some(newer_dto) = updated_newer {
                        crate::local_cache::upsert_notebook_notes_async(vec![newer_dto]);
                    }
                    if nb.is_unlocked_untracked() && !has_more_debounce {
                        execute_note_save(store, note_id, sgen, ws_id);
                    }
                } else if needs_resave {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                        }
                    });
                    execute_note_save(store, note_id, sgen, ws_id);
                } else if has_more_debounce {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
                            slot.updated_at = saved.updated_at;
                        }
                    });
                } else {
                    crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
                    upsert_raw_note_dto(nb, saved.clone());
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
            }
            Ok(saved) if store.session_generation.get_untracked() == sgen => {
                // Converge switched-workspace lock PATCH synchronously (W2b-13, W2b-F2).
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                converge_switched_workspace_note_save(
                    store,
                    sgen,
                    saved,
                    &sent_ct,
                    lock_flushed,
                    ws_id,
                    current_uid,
                    &origin,
                );
            }
            Ok(_) => {}
            Err(err) if in_hydrated_ws && is_version_conflict_error(&err) => {
                let lock_flushed = nb.lock_flushed_while_saving.with(|m| m.remove(&note_id));
                // Preserve local unsynced content from `original_note_snapshot`
                // (since `nb.notes[note_id]` was already wiped on UI thread, #017).
                let preserved =
                    preserve_local_conflict_copy_from_note(store, &original_note_snapshot)
                        .is_some();
                if !preserved && !nb.is_unlocked_untracked() {
                    if let Some(dto) = lock_flushed {
                        upsert_raw_note_dto(nb, dto.clone());
                        crate::local_cache::upsert_notebook_notes_async(vec![dto]);
                    }
                    nb.pending_offline_saves.with(|s| {
                        s.insert(note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    nb.pending_offline_saves.with(|s| {
                        s.remove(&note_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    let msg = if preserved {
                        store.tr("notebookConflictPreservedToast")
                    } else {
                        err.localized(store.locale.get_untracked())
                    };
                    store.show_toast(msg, OpsToastTone::Warning);
                    refresh_note_from_server_on_conflict(store, ws_id, note_id);
                }
            }
            Err(err) if in_hydrated_ws && is_transient_sync_error(&err) => {
                nb.lock_flushed_while_saving.with(|m| {
                    m.remove(&note_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.insert(note_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) if in_hydrated_ws => {
                nb.lock_flushed_while_saving.with(|s| {
                    s.remove(&note_id);
                });
                nb.save_debounce_gen.with(|m| {
                    m.remove(&note_id);
                });
                nb.pending_resave_after_save.with(|s| {
                    s.remove(&note_id);
                });
                nb.pending_offline_saves.with(|s| {
                    s.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                if err.status == 404 {
                    // Note was permanently deleted on another device: destroy
                    // locally instead of resurrecting raw/FTS5 snapshots (W2b-14).
                    apply_local_note_destruction(store, ws_id, note_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                    return;
                }
                // Roll back optimistic lock state ONLY while the note still exists
                // locally AND NEVER write plaintext into FTS5 if the vault was
                // locked while PATCH was in flight (W2b-14).
                let still_in_raw = nb
                    .raw_encrypted_notes
                    .with(|all| all.iter().any(|r| r.id == note_id));
                if still_in_raw && let Some(orig_raw) = original_raw_snapshot {
                    upsert_raw_note_dto(nb, orig_raw.clone());
                    crate::local_cache::upsert_notebook_notes_async(vec![orig_raw]);
                }
                if nb.is_unlocked_untracked() {
                    let mut restored_in_notes = false;
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            *n = original_note_snapshot.clone();
                            restored_in_notes = true;
                        }
                    });
                    if restored_in_notes {
                        if !original_note_snapshot.is_locked_hidden() {
                            nb.index_decrypted_note_async(&original_note_snapshot);
                        } else {
                            nb.remove_note_from_index_async(note_id);
                        }
                        if nb.active_note_id.get_untracked() == Some(note_id) {
                            nb.sync_md_source_draft_for_active();
                        }
                        nb.bump_structure();
                    }
                }
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                if still_in_raw {
                    refresh_note_from_server_on_conflict(store, ws_id, note_id);
                }
            }
            Err(_) => {
                if store.session_generation.get_untracked() == sgen {
                    nb.lock_flushed_while_saving.with(|s| {
                        s.remove(&note_id);
                    });
                }
            }
        }
    });
}
