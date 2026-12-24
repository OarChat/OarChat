use super::*;

/// 240Hz optimistic folder creation + off-UI-thread XChaCha20-Poly1305
/// encryption and cloud sync.
pub fn create_encrypted_folder(
    store: ClientStore,
    name: String,
    parent_folder_id: Option<Uuid>,
    color: NotebookFolderColor,
    auto_move_note_id: Option<Uuid>,
) -> Option<Uuid> {
    let nb = store.notebook;
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        nb.folder_editor_error
            .set(Some(store.tr("notebookFolderNameRequired")));
        return None;
    }
    let secrets = nb.secrets.with(|s| s.clone())?;
    let valid_parent = nb.folders.with_untracked(|fs| {
        NotebookClientState::can_assign_folder_parent(fs, None, parent_folder_id)
    });
    if !valid_parent {
        nb.folder_editor_error
            .set(Some(store.tr("notebookFolderMaxDepthError")));
        return None;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let owner_id = notebook_owner_uid(store);
    let sgen = store.session_generation.get_untracked();
    let folder_id = Uuid::new_v4();
    let now = Utc::now();
    let sort_order = nb.folders.with_untracked(|fs| {
        fs.iter()
            .filter(|f| f.parent_folder_id == parent_folder_id)
            .map(|f| f.sort_order)
            .max()
            .map_or(0, |m| m.saturating_add(1))
    });
    let payload = FolderPlaintextPayload {
        name: trimmed.clone(),
        color,
    };
    let folder = DecryptedNotebookFolder {
        id: folder_id,
        workspace_id: ws_id,
        owner_id,
        parent_folder_id,
        sort_order,
        version: 1,
        created_at: now,
        updated_at: now,
        payload: payload.clone(),
    };
    let fctx = folder_crypto_ctx(ws_id, folder_id, owner_id);

    if let Ok(local_enc) = notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets) {
        let local_dto = NotebookFolderDto {
            id: folder_id,
            workspace_id: ws_id,
            owner_id,
            parent_folder_id,
            sort_order,
            cipher_alg: local_enc.cipher_alg,
            ciphertext_b64: local_enc.ciphertext_b64,
            ciphertext_nonce_b64: local_enc.ciphertext_nonce_b64,
            version: 1,
            created_at: now,
            updated_at: now,
        };
        upsert_raw_folder_dto(nb, local_dto.clone());
        crate::local_cache::upsert_notebook_folders_async(vec![local_dto]);
    }

    batch(|| {
        nb.folders.update(|all| all.push(folder));
        if let Some(pid) = parent_folder_id {
            nb.ensure_folder_expanded(pid);
        }
        nb.folder_editor_error.set(None);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        nb.bump_structure();
    });
    let moved_locally = if let Some(nid) = auto_move_note_id {
        apply_local_note_folder_move(store, nid, Some(folder_id))
    } else {
        store.show_toast(
            store.tr_args("notebookFolderCreatedToast", &[("name", &trimmed)]),
            OpsToastTone::Success,
        );
        false
    };

    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return Some(folder_id);
    }
    if !has_live_session(store) {
        nb.pending_folder_creates.with(|s| {
            s.insert(folder_id);
        });
        if moved_locally && let Some(nid) = auto_move_note_id {
            nb.pending_note_folder_moves.with(|m| {
                m.insert(nid, Some(folder_id));
            });
        }
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        return Some(folder_id);
    }
    nb.in_flight_folder_ops.with(|s| {
        s.insert(folder_id);
    });
    spawn_app(async move {
        let enc = run_cpu_task(move || {
            notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets)
        })
        .await;
        let Ok(mat) = enc else {
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&folder_id);
            });
            if store.session_generation.get_untracked() == sgen
                && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
            {
                nb.pending_folder_creates.with(|s| {
                    s.insert(folder_id);
                });
                if moved_locally && let Some(nid) = auto_move_note_id {
                    nb.pending_note_folder_moves.with(|m| {
                        m.insert(nid, Some(folder_id));
                    });
                }
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            return;
        };
        let req = CreateNotebookFolderRequest {
            id: Some(folder_id),
            parent_folder_id,
            sort_order,
            cipher_alg: mat.cipher_alg,
            ciphertext_b64: mat.ciphertext_b64,
            ciphertext_nonce_b64: mat.ciphertext_nonce_b64,
        };
        let post_res = authed_request_typed::<NotebookFolderDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/notebooks/folders"),
            Some(json!(req)),
        )
        .await;
        nb.in_flight_folder_ops.with(|s| {
            s.remove(&folder_id);
        });
        match post_res {
            Ok(saved)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                nb.pending_folder_creates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                upsert_raw_folder_dto(nb, saved.clone());
                nb.folders.update(|all| {
                    if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                        f.version = saved.version;
                        f.updated_at = saved.updated_at;
                    }
                });
                // Strictly serialize auto-move AFTER folder creation succeeds on server,
                // and unblock any offline-created notes waiting on this folder (#5).
                if moved_locally && let Some(nid) = auto_move_note_id {
                    sync_note_folder_http(store, nid, Some(folder_id), ws_id, sgen).await;
                } else {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                flush_pending_offline_saves(store);
            }
            Ok(_) => {}
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                    && (err.status == 409 || err.code == "version_conflict") =>
            {
                nb.pending_folder_creates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Warning,
                );
                handle_ws_folders_updated(store, ws_id);
            }
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                    && is_transient_sync_error(&err) =>
            {
                nb.pending_folder_creates.with(|s| {
                    s.insert(folder_id);
                });
                if moved_locally && let Some(nid) = auto_move_note_id {
                    nb.pending_note_folder_moves.with(|m| {
                        m.insert(nid, Some(folder_id));
                    });
                }
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                nb.pending_folder_creates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                handle_ws_folders_updated(store, ws_id);
            }
            Err(_) => {}
        }
    });
    Some(folder_id)
}

pub fn update_encrypted_folder(
    store: ClientStore,
    folder_id: Uuid,
    name: String,
    parent_folder_id: Option<Uuid>,
    color: NotebookFolderColor,
) -> bool {
    let nb = store.notebook;
    let trimmed = name.trim().to_string();
    if trimmed.is_empty() {
        nb.folder_editor_error
            .set(Some(store.tr("notebookFolderNameRequired")));
        return false;
    }
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return false;
    };
    let Some(existing) = nb.find_folder_untracked(folder_id) else {
        return false;
    };
    let valid_parent = nb.folders.with_untracked(|fs| {
        NotebookClientState::can_assign_folder_parent(fs, Some(folder_id), parent_folder_id)
    });
    if !valid_parent {
        nb.folder_editor_error
            .set(Some(store.tr("notebookFolderMaxDepthError")));
        return false;
    }
    let live = store.live_mode.get_untracked();
    let ws_id = existing.workspace_id;
    let sgen = store.session_generation.get_untracked();
    let payload = FolderPlaintextPayload {
        name: trimmed.clone(),
        color,
    };
    let expected_version = existing.version;
    let now = Utc::now();
    let fctx = folder_crypto_ctx(existing.workspace_id, folder_id, existing.owner_id);
    // Keep server-confirmed version until PATCH succeeds (prevents permanent 409 on retry).
    let local_version = if live {
        expected_version
    } else {
        expected_version + 1
    };
    if let Ok(local_enc) = notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets) {
        let local_dto = NotebookFolderDto {
            id: folder_id,
            workspace_id: existing.workspace_id,
            owner_id: existing.owner_id,
            parent_folder_id,
            sort_order: existing.sort_order,
            cipher_alg: local_enc.cipher_alg,
            ciphertext_b64: local_enc.ciphertext_b64,
            ciphertext_nonce_b64: local_enc.ciphertext_nonce_b64,
            version: local_version,
            created_at: existing.created_at,
            updated_at: now,
        };
        upsert_raw_folder_dto(nb, local_dto.clone());
        crate::local_cache::upsert_notebook_folders_async(vec![local_dto]);
    }
    batch(|| {
        nb.folders.update(|all| {
            if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                f.parent_folder_id = parent_folder_id;
                f.payload = payload.clone();
                f.version = local_version;
                f.updated_at = now;
            }
        });
        if let Some(pid) = parent_folder_id {
            nb.ensure_folder_expanded(pid);
        }
        nb.folder_editor_error.set(None);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        nb.bump_structure();
    });
    nb.reindex_all();
    store.show_toast(
        store.tr_args("notebookFolderUpdatedToast", &[("name", &trimmed)]),
        OpsToastTone::Success,
    );

    if !live {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return true;
    }
    if nb.pending_folder_creates.with(|s| s.contains(&folder_id)) {
        persist_offline_queue(store, ws_id);
        if has_live_session(store) {
            flush_pending_folder_ops(store);
        } else {
            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        }
        return true;
    }
    if !has_live_session(store) {
        nb.pending_folder_updates.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        return true;
    }
    spawn_app(async move {
        let enc = run_cpu_task(move || {
            notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets)
        })
        .await;
        let Ok(mat) = enc else {
            if store.session_generation.get_untracked() == sgen
                && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
            {
                nb.pending_folder_updates.with(|s| {
                    s.insert(folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            return;
        };
        let req = UpdateNotebookFolderRequest {
            expected_version,
            parent_folder_id: Some(parent_folder_id),
            sort_order: None,
            ciphertext_b64: Some(mat.ciphertext_b64),
            ciphertext_nonce_b64: Some(mat.ciphertext_nonce_b64),
        };
        match authed_request_typed::<NotebookFolderDto>(
            store,
            "PATCH",
            &format!("/v1/notebooks/folders/{folder_id}"),
            Some(json!(req)),
        )
        .await
        {
            Ok(saved)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                upsert_raw_folder_dto(nb, saved.clone());
                nb.folders.update(|all| {
                    if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                        f.version = saved.version;
                        f.updated_at = saved.updated_at;
                    }
                });
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            Ok(_) => {}
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                    && (err.status == 409 || err.code == "version_conflict") =>
            {
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Warning,
                );
                handle_ws_folders_updated(store, ws_id);
            }
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                    && is_transient_sync_error(&err) =>
            {
                nb.pending_folder_updates.with(|s| {
                    s.insert(folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                handle_ws_folders_updated(store, ws_id);
            }
            Err(_) => {}
        }
    });
    true
}

/// Safely deletes a folder without deleting any notes: promotes direct child
/// folders to the deleted folder's parent and returns direct notes to Unfiled.
pub fn delete_encrypted_folder(store: ClientStore, folder_id: Uuid) {
    let nb = store.notebook;
    let Some(target) = nb.find_folder_untracked(folder_id) else {
        return;
    };
    let ws_id = target.workspace_id;
    let sgen = store.session_generation.get_untracked();
    let parent_id = target.parent_folder_id;
    let fname = target.payload.name.clone();
    let mut promoted_dtos = Vec::new();
    nb.raw_encrypted_folders.with(|all| {
        for f in all.iter_mut() {
            if f.parent_folder_id == Some(folder_id) {
                f.parent_folder_id = parent_id;
                f.version += 1;
                promoted_dtos.push(f.clone());
            }
        }
        all.retain(|f| f.id != folder_id);
    });
    let mut unfiled_note_dtos = Vec::new();
    nb.raw_encrypted_notes.with(|all| {
        for n in all.iter_mut() {
            if n.folder_id == Some(folder_id) {
                n.folder_id = None;
                unfiled_note_dtos.push(n.clone());
            }
        }
    });
    if !promoted_dtos.is_empty() {
        crate::local_cache::upsert_notebook_folders_async(promoted_dtos);
    }
    if !unfiled_note_dtos.is_empty() {
        crate::local_cache::upsert_notebook_notes_async(unfiled_note_dtos);
    }
    batch(|| {
        nb.folders.update(|all| {
            for f in all.iter_mut() {
                if f.parent_folder_id == Some(folder_id) {
                    f.parent_folder_id = parent_id;
                    f.version += 1;
                }
            }
            all.retain(|f| f.id != folder_id);
        });
        nb.notes.update(|all| {
            for n in all.iter_mut() {
                if n.folder_id == Some(folder_id) {
                    n.folder_id = None;
                }
            }
        });
        if nb.scope_filter.get_untracked() == NotebookScopeFilter::Folder(folder_id) {
            nb.scope_filter
                .set(parent_id.map_or(NotebookScopeFilter::All, NotebookScopeFilter::Folder));
        }
        if nb.mobile_active_folder_id.get_untracked() == Some(folder_id) {
            nb.mobile_active_folder_id.set(parent_id);
        }
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        nb.bump_structure();
    });
    nb.reindex_all();
    nb.sync_active_note_to_filtered();
    store.show_toast(
        store.tr_args("notebookFolderDeletedToast", &[("name", &fname)]),
        OpsToastTone::Info,
    );
    crate::local_cache::delete_notebook_folder_async(ws_id, folder_id);

    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return;
    }
    nb.pending_folder_updates.with(|s| {
        s.remove(&folder_id);
    });
    nb.pending_note_folder_moves.with(|m| {
        for v in m.values_mut() {
            if *v == Some(folder_id) {
                *v = None;
            }
        }
    });
    if nb.pending_folder_creates.with(|s| s.remove(&folder_id)) {
        // Folder was created offline and never reached the server.
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return;
    }
    if !has_live_session(store) {
        nb.pending_folder_deletes.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        return;
    }
    spawn_app(async move {
        let res = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/folders/{folder_id}"),
            None,
        )
        .await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
        {
            return;
        }
        match res {
            Ok(_) => {
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            Err(err) if err.status == 404 => {
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.pending_folder_deletes.with(|s| {
                    s.insert(folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                handle_ws_folders_updated(store, ws_id);
            }
        }
    });
}

pub(super) fn apply_local_note_folder_move(
    store: ClientStore,
    note_id: Uuid,
    target_folder_id: Option<Uuid>,
) -> bool {
    let nb = store.notebook;
    let mut changed = false;
    let mut updated_note = None;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
            && n.folder_id != target_folder_id
        {
            n.folder_id = target_folder_id;
            changed = true;
            updated_note = Some(n.clone());
        }
    });
    if !changed {
        return false;
    }
    let mut updated_raw = None;
    nb.raw_encrypted_notes.with(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            n.folder_id = target_folder_id;
            updated_raw = Some(n.clone());
        }
    });
    if let Some(raw) = updated_raw {
        crate::local_cache::upsert_notebook_notes_async(vec![raw]);
    }
    if let Some(n) = &updated_note {
        nb.index_decrypted_note_async(n);
    }
    batch(|| {
        nb.dragging_note_id.set(None);
        nb.drag_hover_folder.set(None);
        nb.folder_picker_popover_open.set(false);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        nb.bump_structure();
    });
    nb.sync_active_note_to_filtered();

    let dest_name = target_folder_id
        .and_then(|fid| nb.find_folder_untracked(fid))
        .map(|f| f.payload.name)
        .unwrap_or_else(|| store.tr("notebookScopeUnfiled"));
    store.show_toast(
        store.tr_args("notebookMovedToFolderToast", &[("folder", &dest_name)]),
        OpsToastTone::Success,
    );
    true
}

pub(super) async fn sync_note_folder_http(
    store: ClientStore,
    note_id: Uuid,
    target_folder_id: Option<Uuid>,
    ws_id: Uuid,
    sgen: u64,
) {
    let nb = store.notebook;
    let req = SetNotebookNoteFolderRequest {
        folder_id: target_folder_id,
    };
    match authed_request_typed::<NotebookNoteDto>(
        store,
        "PUT",
        &format!("/v1/notebooks/{note_id}/folder"),
        Some(json!(req)),
    )
    .await
    {
        Ok(saved)
            if store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id =>
        {
            nb.pending_note_folder_moves.with(|m| {
                if m.get(&note_id).copied() == Some(target_folder_id) {
                    m.remove(&note_id);
                }
            });
            persist_offline_queue(store, ws_id);
            crate::local_cache::upsert_notebook_notes_async(vec![saved.clone()]);
            nb.raw_encrypted_notes.with(|all| {
                if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                    n.folder_id = saved.folder_id;
                }
            });
            nb.sync_status.set(NotebookSyncStatus::Synced);
        }
        Ok(_) => {}
        Err(err)
            if store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && is_transient_sync_error(&err) =>
        {
            nb.pending_note_folder_moves.with(|m| {
                m.insert(note_id, target_folder_id);
            });
            persist_offline_queue(store, ws_id);
            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        }
        Err(err)
            if store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id =>
        {
            nb.pending_note_folder_moves.with(|m| {
                if m.get(&note_id).copied() == Some(target_folder_id) {
                    m.remove(&note_id);
                }
            });
            persist_offline_queue(store, ws_id);
            nb.sync_status.set(NotebookSyncStatus::Synced);
            store.show_toast(
                err.localized(store.locale.get_untracked()),
                OpsToastTone::Error,
            );
        }
        Err(_) => {}
    }
}

/// Moves a note (personal private OR channel-shared) into the caller's
/// personal encrypted folder (or unfiles it when `target_folder_id == None`).
pub fn move_note_to_folder(store: ClientStore, note_id: Uuid, target_folder_id: Option<Uuid>) {
    let nb = store.notebook;
    if !apply_local_note_folder_move(store, note_id, target_folder_id) {
        return;
    }
    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let target_pending_create = target_folder_id
        .is_some_and(|fid| nb.pending_folder_creates.with(|s| s.contains(&fid)));
    if !has_live_session(store)
        || target_pending_create
        || nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
    {
        nb.pending_note_folder_moves.with(|m| {
            m.insert(note_id, target_folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        return;
    }
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        sync_note_folder_http(store, note_id, target_folder_id, ws_id, sgen).await;
    });
}

/// Replays persisted offline folder creates, updates, deletes, and note folder
/// moves once connectivity returns (M3).
pub(super) fn flush_pending_folder_ops(store: ClientStore) {
    if !has_live_session(store) {
        return;
    }
    let nb = store.notebook;
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let sgen = store.session_generation.get_untracked();

    // 1. Flush pending folder creates (parents first by sorting depth/existing order).
    let pending_creates: Vec<Uuid> = nb
        .pending_folder_creates
        .with(|s| s.iter().copied().collect());
    for fid in pending_creates {
        if !nb.in_flight_folder_ops.with(|s| s.insert(fid)) {
            continue;
        }
        let dto_opt = nb
            .raw_encrypted_folders
            .with(|all| all.iter().find(|f| f.id == fid).cloned());
        let Some(dto) = dto_opt else {
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            nb.pending_folder_creates.with(|s| {
                s.remove(&fid);
            });
            persist_offline_queue(store, ws_id);
            continue;
        };
        // Wait if parent folder is also pending creation.
        if dto
            .parent_folder_id
            .is_some_and(|pid| nb.pending_folder_creates.with(|s| s.contains(&pid)))
        {
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            continue;
        }
        spawn_app(async move {
            let req = CreateNotebookFolderRequest {
                id: Some(dto.id),
                parent_folder_id: dto.parent_folder_id,
                sort_order: dto.sort_order,
                cipher_alg: dto.cipher_alg,
                ciphertext_b64: dto.ciphertext_b64,
                ciphertext_nonce_b64: dto.ciphertext_nonce_b64,
            };
            let res = authed_request_typed::<NotebookFolderDto>(
                store,
                "POST",
                &format!("/v1/workspaces/{ws_id}/notebooks/folders"),
                Some(json!(req)),
            )
            .await;
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(saved) => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                    upsert_raw_folder_dto(nb, saved.clone());
                    nb.folders.update(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                            f.version = saved.version;
                            f.updated_at = saved.updated_at;
                        }
                    });
                    // Unblock any child folder creates, waiting notes, or pending note moves (#5).
                    flush_pending_offline_saves(store);
                }
                Err(err) if err.status == 409 => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    handle_ws_folders_updated(store, ws_id);
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(_) => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    handle_ws_folders_updated(store, ws_id);
                }
            }
        });
    }

    // 2. Flush pending folder updates.
    let pending_updates: Vec<Uuid> = nb
        .pending_folder_updates
        .with(|s| s.iter().copied().collect());
    for fid in pending_updates {
        if nb.pending_folder_creates.with(|s| s.contains(&fid))
            || !nb.in_flight_folder_ops.with(|s| s.insert(fid))
        {
            continue;
        }
        let dto_opt = nb
            .raw_encrypted_folders
            .with(|all| all.iter().find(|f| f.id == fid).cloned());
        let Some(dto) = dto_opt else {
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            nb.pending_folder_updates.with(|s| {
                s.remove(&fid);
            });
            persist_offline_queue(store, ws_id);
            continue;
        };
        spawn_app(async move {
            let req = UpdateNotebookFolderRequest {
                expected_version: dto.version,
                parent_folder_id: Some(dto.parent_folder_id),
                sort_order: None,
                ciphertext_b64: Some(dto.ciphertext_b64),
                ciphertext_nonce_b64: Some(dto.ciphertext_nonce_b64),
            };
            let res = authed_request_typed::<NotebookFolderDto>(
                store,
                "PATCH",
                &format!("/v1/notebooks/folders/{fid}"),
                Some(json!(req)),
            )
            .await;
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(saved) => {
                    nb.pending_folder_updates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                    upsert_raw_folder_dto(nb, saved.clone());
                    nb.folders.update(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                            f.version = saved.version;
                            f.updated_at = saved.updated_at;
                        }
                    });
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(_) => {
                    nb.pending_folder_updates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    handle_ws_folders_updated(store, ws_id);
                }
            }
        });
    }

    // 3. Flush pending folder deletes.
    let pending_deletes: Vec<Uuid> = nb
        .pending_folder_deletes
        .with(|s| s.iter().copied().collect());
    for fid in pending_deletes {
        if !nb.in_flight_folder_ops.with(|s| s.insert(fid)) {
            continue;
        }
        spawn_app(async move {
            let res = authed_request_typed::<serde_json::Value>(
                store,
                "DELETE",
                &format!("/v1/notebooks/folders/{fid}"),
                None,
            )
            .await;
            nb.in_flight_folder_ops.with(|s| {
                s.remove(&fid);
            });
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
            {
                return;
            }
            match res {
                Ok(_) => {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                Err(err) if err.status == 404 => {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(_) => {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    handle_ws_folders_updated(store, ws_id);
                }
            }
        });
    }

    // 4. Flush pending note-to-folder moves (only when note & target folder exist on server).
    let pending_moves: Vec<(Uuid, Option<Uuid>)> = nb
        .pending_note_folder_moves
        .with(|m| m.iter().map(|(&nid, &fid)| (nid, fid)).collect());
    for (nid, target_fid) in pending_moves {
        if nb.pending_offline_creates.with(|s| s.contains(&nid))
            || nb.in_flight_creates.with(|s| s.contains(&nid))
            || nb.pending_offline_deletes.with(|s| s.contains(&nid))
            || target_fid.is_some_and(|fid| nb.pending_folder_creates.with(|s| s.contains(&fid)))
        {
            continue;
        }
        spawn_app(async move {
            sync_note_folder_http(store, nid, target_fid, ws_id, sgen).await;
        });
    }
}
