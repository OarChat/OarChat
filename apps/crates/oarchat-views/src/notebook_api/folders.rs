use super::*;

fn rollback_note_folder_assignments(
    store: ClientStore,
    snapshots: &[(Uuid, Option<Uuid>, Option<Uuid>)],
) {
    if snapshots.is_empty() {
        return;
    }
    let nb = store.notebook;
    let mut restored_notes: Vec<DecryptedNotebookNote> = Vec::new();
    let mut restored_raws: Vec<NotebookNoteDto> = Vec::new();
    nb.notes.update(|all| {
        for &(nid, expected_opt, prev_fid) in snapshots {
            if let Some(n) = all.iter_mut().find(|n| n.id == nid)
                && n.folder_id == expected_opt
            {
                n.folder_id = prev_fid;
                restored_notes.push(n.clone());
            }
        }
    });
    if restored_notes.is_empty() {
        return;
    }
    nb.raw_encrypted_notes.with(|all| {
        for n in &restored_notes {
            if let Some(raw) = all.iter_mut().find(|r| r.id == n.id) {
                raw.folder_id = n.folder_id;
                restored_raws.push(raw.clone());
            }
        }
    });
    if !restored_raws.is_empty() {
        crate::local_cache::upsert_notebook_notes_async(restored_raws);
    }
    for n in &restored_notes {
        nb.index_decrypted_note_async(n);
    }
    nb.bump_structure();
    nb.sync_active_note_to_filtered();
}

async fn reconcile_folder_versions_after_delete(
    store: ClientStore,
    ws_id: Uuid,
    sgen: u64,
    promoted_child_ids: &[Uuid],
) {
    let nb = store.notebook;
    let needs_server_versions =
        nb.pending_folder_updates.with(|s| !s.is_empty()) || !promoted_child_ids.is_empty();
    if !needs_server_versions {
        return;
    }
    // Fetch authoritative server folder versions after DELETE promotes children
    // so queued child PATCHes send the exact new `expected_version` without
    // overwriting pending local ciphertext/parent changes (#006).
    let fetched = authed_request_typed::<oarchat_protocol::notebook::NotebookFoldersListResponse>(
        store,
        "GET",
        &format!("/v1/workspaces/{ws_id}/notebooks/folders"),
        None,
    )
    .await;
    if store.session_generation.get_untracked() != sgen
        || store.active_workspace_id.get_untracked() != ws_id
    {
        return;
    }
    if let Ok(resp) = fetched {
        let ver_by_id: std::collections::HashMap<Uuid, i64> =
            resp.folders.iter().map(|f| (f.id, f.version)).collect();
        let mut updated_raws = Vec::new();
        nb.raw_encrypted_folders.with(|all| {
            for f in all.iter_mut() {
                if let Some(&srv_ver) = ver_by_id.get(&f.id)
                    && f.version < srv_ver
                {
                    f.version = srv_ver;
                    updated_raws.push(f.clone());
                }
            }
        });
        if !updated_raws.is_empty() {
            crate::local_cache::upsert_notebook_folders_async(updated_raws);
        }
        nb.folders.update(|all| {
            for f in all.iter_mut() {
                if let Some(&srv_ver) = ver_by_id.get(&f.id)
                    && f.version < srv_ver
                {
                    f.version = srv_ver;
                }
            }
        });
    } else if !promoted_child_ids.is_empty() {
        // Fallback when server list request fails transiently right after a
        // confirmed DELETE: bump known promoted children by +1 to match server.
        let mut updated_raws = Vec::new();
        nb.raw_encrypted_folders.with(|all| {
            for f in all.iter_mut() {
                if promoted_child_ids.contains(&f.id) {
                    f.version += 1;
                    updated_raws.push(f.clone());
                }
            }
        });
        if !updated_raws.is_empty() {
            crate::local_cache::upsert_notebook_folders_async(updated_raws);
        }
        nb.folders.update(|all| {
            for f in all.iter_mut() {
                if promoted_child_ids.contains(&f.id) {
                    f.version += 1;
                }
            }
        });
    }
}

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
    let prev_auto_move_folder = auto_move_note_id
        .and_then(|nid| nb.find_any_note(nid))
        .and_then(|n| n.folder_id);
    let (moved_locally, auto_move_gen) = if let Some(nid) = auto_move_note_id {
        let moved = apply_local_note_folder_move(store, nid, Some(folder_id));
        let move_gen = if moved {
            nb.note_folder_move_gen.with(|m| {
                let g = m.entry(nid).or_insert(0);
                *g = g.wrapping_add(1);
                *g
            })
        } else {
            0
        };
        (moved, move_gen)
    } else {
        store.show_toast(
            store.tr_args("notebookFolderCreatedToast", &[("name", &trimmed)]),
            OpsToastTone::Success,
        );
        (false, 0)
    };

    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return Some(folder_id);
    }
    let parent_not_ready = parent_folder_id.is_some_and(|pid| {
        nb.pending_folder_creates.with(|s| s.contains(&pid))
            || nb.in_flight_folder_ops.with(|s| s.contains(&pid))
    });
    if !has_live_session(store) || parent_not_ready {
        nb.pending_folder_creates.with(|s| {
            s.insert(folder_id);
        });
        if moved_locally && let Some(nid) = auto_move_note_id {
            nb.pending_note_folder_moves.with(|m| {
                m.insert(nid, Some(folder_id));
            });
        }
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(if has_live_session(store) {
            NotebookSyncStatus::Syncing
        } else {
            NotebookSyncStatus::OfflineSaved
        });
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
                let deleted_while_in_flight =
                    nb.pending_folder_deletes.with(|s| s.contains(&folder_id));
                let updated_while_in_flight =
                    nb.pending_folder_updates.with(|s| s.contains(&folder_id));
                if deleted_while_in_flight {
                    // User deleted this folder while POST was in flight: do not
                    // resurrect it locally; immediately flush the queued DELETE (#005).
                    persist_offline_queue(store, ws_id);
                    flush_pending_offline_saves(store);
                    return;
                }
                if updated_while_in_flight {
                    // User edited this folder while POST was in flight: preserve
                    // the newer local ciphertext and only advance confirmed version.
                    nb.raw_encrypted_folders.with(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                            f.created_at = saved.created_at;
                        }
                    });
                    nb.folders.update(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                            f.created_at = saved.created_at;
                        }
                    });
                } else {
                    crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                    upsert_raw_folder_dto(nb, saved.clone());
                    nb.folders.update(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                            f.updated_at = saved.updated_at;
                        }
                    });
                }
                persist_offline_queue(store, ws_id);
                // Strictly serialize auto-move AFTER folder creation succeeds,
                // verifying the note still targets this folder and exists on server (#005).
                if moved_locally && let Some(nid) = auto_move_note_id {
                    let still_targeted = nb
                        .find_any_note(nid)
                        .is_some_and(|n| n.folder_id == Some(folder_id))
                        && nb
                            .note_folder_move_gen
                            .with(|m| m.get(&nid).copied().unwrap_or(0) == auto_move_gen);
                    if still_targeted {
                        let note_not_ready = nb.pending_offline_creates.with(|s| s.contains(&nid))
                            || nb.in_flight_creates.with(|s| s.contains(&nid))
                            || nb.pending_offline_deletes.with(|s| s.contains(&nid))
                            || nb.in_flight_note_folder_moves.with(|s| s.contains(&nid));
                        if note_not_ready {
                            nb.pending_note_folder_moves.with(|m| {
                                m.insert(nid, Some(folder_id));
                            });
                            persist_offline_queue(store, ws_id);
                        } else if nb.in_flight_note_folder_moves.with(|s| s.insert(nid)) {
                            sync_note_folder_http(
                                store,
                                nid,
                                Some(folder_id),
                                Some(prev_auto_move_folder),
                                auto_move_gen,
                                ws_id,
                                sgen,
                            )
                            .await;
                        }
                    }
                } else if !updated_while_in_flight {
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
                if moved_locally && let Some(nid) = auto_move_note_id {
                    nb.pending_note_folder_moves.with(|m| {
                        if m.get(&nid).copied() == Some(Some(folder_id)) {
                            m.remove(&nid);
                        }
                    });
                    rollback_note_folder_assignments(
                        store,
                        &[(nid, Some(folder_id), prev_auto_move_folder)],
                    );
                }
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
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                if moved_locally && let Some(nid) = auto_move_note_id {
                    nb.pending_note_folder_moves.with(|m| {
                        if m.get(&nid).copied() == Some(Some(folder_id)) {
                            m.remove(&nid);
                        }
                    });
                    rollback_note_folder_assignments(
                        store,
                        &[(nid, Some(folder_id), prev_auto_move_folder)],
                    );
                }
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
    let self_pending_create = nb.pending_folder_creates.with(|s| s.contains(&folder_id));
    let self_in_flight = nb.in_flight_folder_ops.with(|s| s.contains(&folder_id));
    if self_pending_create {
        if self_in_flight {
            // An offline POST for this folder is ALREADY in flight with the old
            // ciphertext; queue an update so it replays right after POST succeeds (#005).
            nb.pending_folder_updates.with(|s| {
                s.insert(folder_id);
            });
        }
        persist_offline_queue(store, ws_id);
        if has_live_session(store) {
            if !self_in_flight {
                flush_pending_folder_ops(store);
            }
        } else {
            nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
        }
        return true;
    }
    let parent_not_ready = parent_folder_id.is_some_and(|pid| {
        nb.pending_folder_creates.with(|s| s.contains(&pid))
            || nb.in_flight_folder_ops.with(|s| s.contains(&pid))
    });
    let deletes_pending = nb.pending_folder_deletes.with(|s| !s.is_empty());
    if !has_live_session(store) || self_in_flight || parent_not_ready || deletes_pending {
        nb.pending_folder_updates.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(if has_live_session(store) {
            NotebookSyncStatus::Syncing
        } else {
            NotebookSyncStatus::OfflineSaved
        });
        if has_live_session(store) && deletes_pending && !self_in_flight {
            flush_pending_folder_ops(store);
        }
        return true;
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
        let res = authed_request_typed::<NotebookFolderDto>(
            store,
            "PATCH",
            &format!("/v1/notebooks/folders/{folder_id}"),
            Some(json!(req)),
        )
        .await;
        nb.in_flight_folder_ops.with(|s| {
            s.remove(&folder_id);
        });
        match res {
            Ok(saved)
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id =>
            {
                let deleted_while_in_flight =
                    nb.pending_folder_deletes.with(|s| s.contains(&folder_id));
                let edited_again_while_in_flight =
                    nb.pending_folder_updates.with(|s| s.contains(&folder_id));
                if deleted_while_in_flight {
                    flush_pending_folder_ops(store);
                    return;
                }
                if edited_again_while_in_flight {
                    // Preserve newer local edit ciphertext; only bump confirmed
                    // version and immediately replay the queued follow-up PATCH (#005).
                    nb.raw_encrypted_folders.with(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                        }
                    });
                    nb.folders.update(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                        }
                    });
                    flush_pending_folder_ops(store);
                    return;
                }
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
                flush_pending_folder_ops(store);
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
    let live = store.live_mode.get_untracked();
    let ws_id = target.workspace_id;
    let sgen = store.session_generation.get_untracked();
    let parent_id = target.parent_folder_id;
    let fname = target.payload.name.clone();

    // Do NOT pre-increment child `version` before server DELETE confirmation (#006):
    // doing so causes offline child PATCHes to send `expected_version = V + 1`
    // against server `V` and silently drop edits on 409.
    let mut promoted_child_ids = Vec::new();
    let mut promoted_dtos = Vec::new();
    nb.raw_encrypted_folders.with(|all| {
        for f in all.iter_mut() {
            if f.parent_folder_id == Some(folder_id) {
                f.parent_folder_id = parent_id;
                if !live {
                    f.version += 1;
                }
                promoted_child_ids.push(f.id);
                promoted_dtos.push(f.clone());
            }
        }
        all.retain(|f| f.id != folder_id);
    });
    let mut unfiled_note_snapshots: Vec<(Uuid, Option<Uuid>, Option<Uuid>)> = Vec::new();
    let mut unfiled_note_dtos = Vec::new();
    nb.raw_encrypted_notes.with(|all| {
        for n in all.iter_mut() {
            if n.folder_id == Some(folder_id) {
                unfiled_note_snapshots.push((n.id, None, Some(folder_id)));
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
                    if !live {
                        f.version += 1;
                    }
                }
            }
            all.retain(|f| f.id != folder_id);
        });
        nb.notes.update(|all| {
            for n in all.iter_mut() {
                if n.folder_id == Some(folder_id) {
                    if !unfiled_note_snapshots.iter().any(|(id, _, _)| *id == n.id) {
                        unfiled_note_snapshots.push((n.id, None, Some(folder_id)));
                    }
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

    if !live {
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
    let self_in_flight = nb.in_flight_folder_ops.with(|s| s.contains(&folder_id));
    if self_in_flight {
        // An online POST or PATCH for this folder is currently in flight: queue
        // DELETE instead of racing a 404 DELETE ahead of POST (#005).
        nb.pending_folder_deletes.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(NotebookSyncStatus::Syncing);
        return;
    }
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
    nb.in_flight_folder_ops.with(|s| {
        s.insert(folder_id);
    });
    spawn_app(async move {
        let res = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/folders/{folder_id}"),
            None,
        )
        .await;
        nb.in_flight_folder_ops.with(|s| {
            s.remove(&folder_id);
        });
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
                reconcile_folder_versions_after_delete(store, ws_id, sgen, &promoted_child_ids)
                    .await;
                nb.sync_status.set(NotebookSyncStatus::Synced);
                flush_pending_folder_ops(store);
            }
            Err(err) if err.status == 404 => {
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::Synced);
                flush_pending_folder_ops(store);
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
                // Roll back optimistically unfiled notes AND restore server folders (#045).
                rollback_note_folder_assignments(store, &unfiled_note_snapshots);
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
    prev_folder_id: Option<Option<Uuid>>,
    move_gen: u64,
    ws_id: Uuid,
    sgen: u64,
) {
    let nb = store.notebook;
    let req = SetNotebookNoteFolderRequest {
        folder_id: target_folder_id,
    };
    let res = authed_request_typed::<NotebookNoteDto>(
        store,
        "PUT",
        &format!("/v1/notebooks/{note_id}/folder"),
        Some(json!(req)),
    )
    .await;
    nb.in_flight_note_folder_moves.with(|s| {
        s.remove(&note_id);
    });
    if store.session_generation.get_untracked() != sgen
        || store.active_workspace_id.get_untracked() != ws_id
    {
        return;
    }
    let is_current_gen = nb
        .note_folder_move_gen
        .with(|m| m.get(&note_id).copied().unwrap_or(0) == move_gen);
    match res {
        Ok(saved) => {
            if is_current_gen {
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
            if nb
                .pending_note_folder_moves
                .with(|m| m.contains_key(&note_id))
            {
                flush_pending_folder_ops(store);
            }
        }
        Err(err) if is_transient_sync_error(&err) => {
            if is_current_gen {
                nb.pending_note_folder_moves.with(|m| {
                    m.insert(note_id, target_folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
        }
        Err(err) => {
            if is_current_gen {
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
                if let Some(prev) = prev_folder_id {
                    rollback_note_folder_assignments(store, &[(note_id, target_folder_id, prev)]);
                } else {
                    hydrate_notebook(store);
                }
            } else if nb
                .pending_note_folder_moves
                .with(|m| m.contains_key(&note_id))
            {
                flush_pending_folder_ops(store);
            }
        }
    }
}

/// Moves a note (personal private OR channel-shared) into the caller's
/// personal encrypted folder (or unfiles it when `target_folder_id == None`).
pub fn move_note_to_folder(store: ClientStore, note_id: Uuid, target_folder_id: Option<Uuid>) {
    let nb = store.notebook;
    let prev_folder_id = nb.find_any_note(note_id).and_then(|n| n.folder_id);
    if !apply_local_note_folder_move(store, note_id, target_folder_id) {
        return;
    }
    if !store.live_mode.get_untracked() {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        return;
    }
    let move_gen = nb.note_folder_move_gen.with(|m| {
        let g = m.entry(note_id).or_insert(0);
        *g = g.wrapping_add(1);
        *g
    });
    let ws_id = store.active_workspace_id.get_untracked();
    let target_not_ready = target_folder_id.is_some_and(|fid| {
        nb.pending_folder_creates.with(|s| s.contains(&fid))
            || nb.in_flight_folder_ops.with(|s| s.contains(&fid))
            || nb.pending_folder_deletes.with(|s| s.contains(&fid))
    });
    let note_not_ready = nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
        || nb
            .in_flight_note_folder_moves
            .with(|s| s.contains(&note_id));
    if !has_live_session(store) || target_not_ready || note_not_ready {
        nb.pending_note_folder_moves.with(|m| {
            m.insert(note_id, target_folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(if has_live_session(store) {
            NotebookSyncStatus::Syncing
        } else {
            NotebookSyncStatus::OfflineSaved
        });
        return;
    }
    nb.in_flight_note_folder_moves.with(|s| {
        s.insert(note_id);
    });
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        sync_note_folder_http(
            store,
            note_id,
            target_folder_id,
            Some(prev_folder_id),
            move_gen,
            ws_id,
            sgen,
        )
        .await;
    });
}

/// Replays persisted offline folder deletes, creates, updates, and note folder
/// moves once connectivity returns in dependency-safe order (#005, #006).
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

    // 1. Flush pending folder DELETES first so promoted children get their
    //    server-bumped versions reconciled BEFORE any pending child PATCH runs (#006).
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
                    reconcile_folder_versions_after_delete(store, ws_id, sgen, &[]).await;
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                    flush_pending_folder_ops(store);
                }
                Err(err) if err.status == 404 => {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    flush_pending_folder_ops(store);
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(err) => {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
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

    // 2. Flush pending folder creates (parents first; skip while parent is pending/in-flight).
    let pending_creates: Vec<Uuid> = nb
        .pending_folder_creates
        .with(|s| s.iter().copied().collect());
    for fid in pending_creates {
        if nb.pending_folder_deletes.with(|s| s.contains(&fid)) {
            continue;
        }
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
        if dto.parent_folder_id.is_some_and(|pid| {
            nb.pending_folder_creates.with(|s| s.contains(&pid))
                || nb.in_flight_folder_ops.with(|s| s.contains(&pid))
                || nb.pending_folder_deletes.with(|s| s.contains(&pid))
        }) {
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
                    let deleted_while_in_flight =
                        nb.pending_folder_deletes.with(|s| s.contains(&fid));
                    let updated_while_in_flight =
                        nb.pending_folder_updates.with(|s| s.contains(&fid));
                    if deleted_while_in_flight {
                        persist_offline_queue(store, ws_id);
                        flush_pending_offline_saves(store);
                        return;
                    }
                    if updated_while_in_flight {
                        nb.raw_encrypted_folders.with(|all| {
                            if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                f.version = saved.version;
                                f.created_at = saved.created_at;
                            }
                        });
                        nb.folders.update(|all| {
                            if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                f.version = saved.version;
                                f.created_at = saved.created_at;
                            }
                        });
                    } else {
                        crate::local_cache::upsert_notebook_folders_async(vec![saved.clone()]);
                        upsert_raw_folder_dto(nb, saved.clone());
                        nb.folders.update(|all| {
                            if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                f.version = saved.version;
                                f.updated_at = saved.updated_at;
                            }
                        });
                    }
                    persist_offline_queue(store, ws_id);
                    // Unblock any child folder creates, queued updates/deletes, waiting notes, or note moves (#005/#006).
                    flush_pending_offline_saves(store);
                }
                Err(err) if err.status == 409 => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Warning,
                    );
                    handle_ws_folders_updated(store, ws_id);
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(err) => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    nb.pending_folder_updates.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                    handle_ws_folders_updated(store, ws_id);
                }
            }
        });
    }

    // 3. Flush pending folder updates ONLY after all pending folder deletes have
    //    finished (preventing child PATCH from racing parent DELETE) and once the
    //    target `parent_folder_id` exists on the server (#006).
    let has_pending_deletes = nb.pending_folder_deletes.with(|s| !s.is_empty());
    if !has_pending_deletes {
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
            if dto.parent_folder_id.is_some_and(|pid| {
                nb.pending_folder_creates.with(|s| s.contains(&pid))
                    || nb.in_flight_folder_ops.with(|s| s.contains(&pid))
                    || nb.pending_folder_deletes.with(|s| s.contains(&pid))
            }) {
                nb.in_flight_folder_ops.with(|s| {
                    s.remove(&fid);
                });
                continue;
            }
            let sent_ct = dto.ciphertext_b64.clone();
            let sent_parent = dto.parent_folder_id;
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
                        let deleted_while_in_flight =
                            nb.pending_folder_deletes.with(|s| s.contains(&fid));
                        if deleted_while_in_flight {
                            flush_pending_folder_ops(store);
                            return;
                        }
                        let edited_while_in_flight = nb.raw_encrypted_folders.with(|all| {
                            all.iter().find(|f| f.id == fid).is_some_and(|f| {
                                f.ciphertext_b64 != sent_ct || f.parent_folder_id != sent_parent
                            })
                        });
                        if edited_while_in_flight {
                            nb.raw_encrypted_folders.with(|all| {
                                if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                    f.version = saved.version;
                                }
                            });
                            nb.folders.update(|all| {
                                if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                    f.version = saved.version;
                                }
                            });
                            flush_pending_folder_ops(store);
                            return;
                        }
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
                        flush_pending_folder_ops(store);
                    }
                    Err(err) if is_transient_sync_error(&err) => {
                        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    }
                    Err(err) => {
                        nb.pending_folder_updates.with(|s| {
                            s.remove(&fid);
                        });
                        persist_offline_queue(store, ws_id);
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                        handle_ws_folders_updated(store, ws_id);
                    }
                }
            });
        }
    }

    // 4. Flush pending note-to-folder moves (deduped via `in_flight_note_folder_moves`
    //    and waiting until both note & target folder exist on the server).
    let pending_moves: Vec<(Uuid, Option<Uuid>)> = nb
        .pending_note_folder_moves
        .with(|m| m.iter().map(|(&nid, &fid)| (nid, fid)).collect());
    for (nid, target_fid) in pending_moves {
        if nb.pending_offline_creates.with(|s| s.contains(&nid))
            || nb.in_flight_creates.with(|s| s.contains(&nid))
            || nb.pending_offline_deletes.with(|s| s.contains(&nid))
            || target_fid.is_some_and(|fid| {
                nb.pending_folder_creates.with(|s| s.contains(&fid))
                    || nb.in_flight_folder_ops.with(|s| s.contains(&fid))
                    || nb.pending_folder_deletes.with(|s| s.contains(&fid))
            })
            || !nb.in_flight_note_folder_moves.with(|s| s.insert(nid))
        {
            continue;
        }
        let move_gen = nb
            .note_folder_move_gen
            .with(|m| m.get(&nid).copied().unwrap_or(0));
        spawn_app(async move {
            sync_note_folder_http(store, nid, target_fid, None, move_gen, ws_id, sgen).await;
        });
    }
}
