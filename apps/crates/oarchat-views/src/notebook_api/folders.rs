use super::*;

struct FolderOpGuard {
    nb: NotebookClientState,
    fid: Uuid,
    token: u64,
    is_delete: bool,
    released: bool,
}

impl FolderOpGuard {
    fn try_acquire(nb: NotebookClientState, fid: Uuid, is_delete: bool) -> Option<Self> {
        let token = nb.folder_op_token_seq.with(|seq| {
            *seq = seq.wrapping_add(1).max(1);
            *seq
        });
        let acquired = nb.in_flight_folder_ops.with(|ops| {
            if let std::collections::hash_map::Entry::Vacant(e) = ops.entry(fid) {
                e.insert(token);
                true
            } else {
                false
            }
        });
        if !acquired {
            return None;
        }
        if is_delete {
            nb.in_flight_folder_deletes.with(|dels| {
                dels.insert(fid, token);
            });
        }
        Some(Self {
            nb,
            fid,
            token,
            is_delete,
            released: false,
        })
    }

    fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        self.nb.in_flight_folder_ops.with(|ops| {
            if ops.get(&self.fid).copied() == Some(self.token) {
                ops.remove(&self.fid);
            }
        });
        if self.is_delete {
            self.nb.in_flight_folder_deletes.with(|dels| {
                if dels.get(&self.fid).copied() == Some(self.token) {
                    dels.remove(&self.fid);
                }
            });
        }
    }
}

impl Drop for FolderOpGuard {
    fn drop(&mut self) {
        self.release_inner();
    }
}

struct NoteMoveGuard {
    nb: NotebookClientState,
    nid: Uuid,
    token: u64,
    released: bool,
}

impl NoteMoveGuard {
    fn try_acquire(nb: NotebookClientState, nid: Uuid) -> Option<Self> {
        let token = nb.folder_op_token_seq.with(|seq| {
            *seq = seq.wrapping_add(1).max(1);
            *seq
        });
        let acquired = nb.in_flight_note_folder_moves.with(|moves| {
            if let std::collections::hash_map::Entry::Vacant(e) = moves.entry(nid) {
                e.insert(token);
                true
            } else {
                false
            }
        });
        if !acquired {
            return None;
        }
        Some(Self {
            nb,
            nid,
            token,
            released: false,
        })
    }

    fn release(mut self) {
        self.release_inner();
    }

    fn release_inner(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        self.nb.in_flight_note_folder_moves.with(|moves| {
            if moves.get(&self.nid).copied() == Some(self.token) {
                moves.remove(&self.nid);
            }
        });
    }
}

impl Drop for NoteMoveGuard {
    fn drop(&mut self) {
        self.release_inner();
    }
}

fn is_folder_op_context_valid(store: ClientStore, sgen: u64, ws_id: Uuid, ugen: u64) -> bool {
    store.session_generation.get_untracked() == sgen
        && store.active_workspace_id.get_untracked() == ws_id
        && store.notebook.unlock_gen.get() == ugen
}

fn has_pending_folder_queues(nb: NotebookClientState) -> bool {
    nb.pending_folder_deletes.with(|s| !s.is_empty())
        || nb.pending_folder_creates.with(|s| !s.is_empty())
        || nb.pending_folder_updates.with(|s| !s.is_empty())
        || nb.pending_note_folder_moves.with(|m| !m.is_empty())
        || nb.in_flight_folder_ops.with(|m| !m.is_empty())
        || nb.in_flight_folder_deletes.with(|m| !m.is_empty())
        || nb.in_flight_note_folder_moves.with(|m| !m.is_empty())
}

fn finish_folder_op_and_wake(store: ClientStore, wake_notes: bool) {
    let nb = store.notebook;
    if has_pending_folder_queues(nb) {
        nb.sync_status.set(if has_live_session(store) {
            NotebookSyncStatus::Syncing
        } else {
            NotebookSyncStatus::OfflineSaved
        });
        if wake_notes {
            flush_pending_offline_saves(store);
        } else {
            flush_pending_folder_ops(store);
        }
    } else {
        nb.sync_status.set(NotebookSyncStatus::Synced);
        if wake_notes {
            flush_pending_offline_saves(store);
        }
    }
}

fn cleanup_failed_new_folder_references(
    store: ClientStore,
    folder_id: Uuid,
    auto_move_snapshot: Option<(Uuid, Option<Uuid>)>,
) -> bool {
    let nb = store.notebook;
    nb.pending_folder_creates.with(|s| {
        s.remove(&folder_id);
    });
    nb.pending_folder_updates.with(|s| {
        s.remove(&folder_id);
    });
    nb.pending_folder_deletes.with(|s| {
        s.remove(&folder_id);
    });

    let mut rollback_snaps: Vec<(Uuid, Option<Uuid>, Option<Uuid>)> = Vec::new();
    let mut needs_full_reconcile = false;

    if let Some((nid, prev_fid)) = auto_move_snapshot {
        nb.pending_note_folder_moves.with(|m| {
            if m.get(&nid).copied() == Some(Some(folder_id)) {
                m.remove(&nid);
            }
        });
        nb.pending_note_folder_move_prev.with(|m| {
            m.remove(&nid);
        });
        rollback_snaps.push((nid, Some(folder_id), prev_fid));
    }

    let queued_nids: Vec<Uuid> = nb.pending_note_folder_moves.with(|m| {
        m.iter()
            .filter_map(|(&nid, &target)| (target == Some(folder_id)).then_some(nid))
            .collect()
    });
    for nid in queued_nids {
        nb.pending_note_folder_moves.with(|m| {
            if m.get(&nid).copied() == Some(Some(folder_id)) {
                m.remove(&nid);
            }
        });
        if let Some(prev_fid) = nb.pending_note_folder_move_prev.with(|m| m.remove(&nid)) {
            if !rollback_snaps.iter().any(|(id, _, _)| *id == nid) {
                rollback_snaps.push((nid, Some(folder_id), prev_fid));
            }
        } else {
            needs_full_reconcile = true;
            if !rollback_snaps.iter().any(|(id, _, _)| *id == nid) {
                rollback_snaps.push((nid, Some(folder_id), None));
            }
        }
    }

    // Also catch any note optimistically pointing at this failed folder without a queue entry.
    let stray_nids: Vec<Uuid> = nb.notes.with_untracked(|all| {
        all.iter()
            .filter_map(|n| (n.folder_id == Some(folder_id)).then_some(n.id))
            .collect()
    });
    for nid in stray_nids {
        if !rollback_snaps.iter().any(|(id, _, _)| *id == nid) {
            if let Some(prev_fid) = nb.pending_note_folder_move_prev.with(|m| m.remove(&nid)) {
                rollback_snaps.push((nid, Some(folder_id), prev_fid));
            } else {
                needs_full_reconcile = true;
                rollback_snaps.push((nid, Some(folder_id), None));
            }
        }
    }

    rollback_note_folder_assignments(store, &rollback_snaps);
    needs_full_reconcile
}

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

/// Fetches authoritative server folder versions after a folder DELETE promotes
/// children so queued child PATCHes send the exact new `expected_version`
/// without overwriting pending local ciphertext/parent changes (#006, W2b-08).
///
/// Returns `true` when folder versions are reconciled (or no reconciliation was
/// needed), and `false` when an offline delete could not fetch server versions
/// transiently (caller MUST keep the delete barrier / defer Step 3).
async fn reconcile_folder_versions_after_delete(
    store: ClientStore,
    ws_id: Uuid,
    sgen: u64,
    ugen: u64,
    promoted_child_ids: &[Uuid],
    always_fetch: bool,
) -> bool {
    let nb = store.notebook;
    let needs_server_versions = always_fetch
        || nb.pending_folder_updates.with(|s| !s.is_empty())
        || !promoted_child_ids.is_empty();
    if !needs_server_versions {
        return true;
    }
    let fetched = authed_request_typed::<oarchat_protocol::notebook::NotebookFoldersListResponse>(
        store,
        "GET",
        &format!("/v1/workspaces/{ws_id}/notebooks/folders"),
        None,
    )
    .await;
    if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
        return false;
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
        true
    } else if !promoted_child_ids.is_empty() {
        // Fallback when server list request fails transiently right after a
        // confirmed online DELETE: bump known promoted children by +1 to match server.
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
        true
    } else {
        // Offline delete reconciliation could not determine which children were
        // promoted on the server: fail closed so Step 3 does not fire 409 PATCHes.
        false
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
    let ugen = nb.unlock_gen.get();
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
            || nb.in_flight_folder_ops.with(|m| m.contains_key(&pid))
            || nb.pending_folder_deletes.with(|s| s.contains(&pid))
            || nb.in_flight_folder_deletes.with(|m| m.contains_key(&pid))
    });
    if !has_live_session(store) || parent_not_ready {
        nb.pending_folder_creates.with(|s| {
            s.insert(folder_id);
        });
        if moved_locally && let Some(nid) = auto_move_note_id {
            nb.pending_note_folder_move_prev.with(|m| {
                m.entry(nid).or_insert(prev_auto_move_folder);
            });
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
    let Some(op_guard) = FolderOpGuard::try_acquire(nb, folder_id, false) else {
        nb.pending_folder_creates.with(|s| {
            s.insert(folder_id);
        });
        if moved_locally && let Some(nid) = auto_move_note_id {
            nb.pending_note_folder_move_prev.with(|m| {
                m.entry(nid).or_insert(prev_auto_move_folder);
            });
            nb.pending_note_folder_moves.with(|m| {
                m.insert(nid, Some(folder_id));
            });
        }
        persist_offline_queue(store, ws_id);
        return Some(folder_id);
    };
    spawn_app(async move {
        let enc = run_cpu_task(move || {
            notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets)
        })
        .await;
        let Ok(mat) = enc else {
            op_guard.release();
            if is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                let deleted_while_in_flight =
                    nb.pending_folder_deletes.with(|s| s.contains(&folder_id));
                if !deleted_while_in_flight {
                    nb.pending_folder_creates.with(|s| {
                        s.insert(folder_id);
                    });
                    if moved_locally
                        && let Some(nid) = auto_move_note_id
                        && nb
                            .note_folder_move_gen
                            .with(|m| m.get(&nid).copied().unwrap_or(0) == auto_move_gen)
                        && nb
                            .find_any_note(nid)
                            .is_some_and(|n| n.folder_id == Some(folder_id))
                    {
                        nb.pending_note_folder_move_prev.with(|m| {
                            m.entry(nid).or_insert(prev_auto_move_folder);
                        });
                        nb.pending_note_folder_moves.with(|m| {
                            m.insert(nid, Some(folder_id));
                        });
                    }
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    // Folder was deleted before it ever reached the server.
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&folder_id);
                    });
                    persist_offline_queue(store, ws_id);
                    finish_folder_op_and_wake(store, true);
                }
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
        op_guard.release();
        if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
            return;
        }
        match post_res {
            Ok(saved) => {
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
                    // the newer local ciphertext, advance confirmed version, AND
                    // persist the bumped version to local_cache (W2b-20).
                    let mut updated_raw = None;
                    nb.raw_encrypted_folders.with(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                            f.created_at = saved.created_at;
                            updated_raw = Some(f.clone());
                        }
                    });
                    if let Some(dto) = updated_raw {
                        crate::local_cache::upsert_notebook_folders_async(vec![dto]);
                    }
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
                let mut auto_move_transient = false;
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
                            || nb
                                .in_flight_note_folder_moves
                                .with(|m| m.contains_key(&nid));
                        if note_not_ready {
                            nb.pending_note_folder_move_prev.with(|m| {
                                m.entry(nid).or_insert(prev_auto_move_folder);
                            });
                            nb.pending_note_folder_moves.with(|m| {
                                m.insert(nid, Some(folder_id));
                            });
                            persist_offline_queue(store, ws_id);
                        } else if let Some(move_guard) = NoteMoveGuard::try_acquire(nb, nid) {
                            nb.pending_note_folder_move_prev.with(|m| {
                                m.entry(nid).or_insert(prev_auto_move_folder);
                            });
                            auto_move_transient = sync_note_folder_http(
                                store,
                                nid,
                                Some(folder_id),
                                Some(prev_auto_move_folder),
                                auto_move_gen,
                                ws_id,
                                sgen,
                                ugen,
                                move_guard,
                            )
                            .await;
                        }
                    }
                }
                if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                    return;
                }
                if !auto_move_transient {
                    finish_folder_op_and_wake(store, true);
                }
            }
            Err(err) if err.status == 409 || err.code == "version_conflict" => {
                let auto_snap = moved_locally
                    .then_some(auto_move_note_id)
                    .flatten()
                    .map(|nid| (nid, prev_auto_move_folder));
                let needs_full = cleanup_failed_new_folder_references(store, folder_id, auto_snap);
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Warning,
                );
                if needs_full {
                    force_full_notebook_reconcile(store, ws_id);
                } else {
                    handle_ws_folders_updated(store, ws_id);
                }
                finish_folder_op_and_wake(store, true);
            }
            Err(err) if is_transient_sync_error(&err) => {
                let deleted_while_in_flight =
                    nb.pending_folder_deletes.with(|s| s.contains(&folder_id));
                if !deleted_while_in_flight {
                    nb.pending_folder_creates.with(|s| {
                        s.insert(folder_id);
                    });
                    if moved_locally
                        && let Some(nid) = auto_move_note_id
                        && nb
                            .note_folder_move_gen
                            .with(|m| m.get(&nid).copied().unwrap_or(0) == auto_move_gen)
                        && nb
                            .find_any_note(nid)
                            .is_some_and(|n| n.folder_id == Some(folder_id))
                    {
                        nb.pending_note_folder_move_prev.with(|m| {
                            m.entry(nid).or_insert(prev_auto_move_folder);
                        });
                        nb.pending_note_folder_moves.with(|m| {
                            m.insert(nid, Some(folder_id));
                        });
                    }
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                } else {
                    // POST was already sent on the wire and may have committed on the
                    // server before the timeout/5xx: KEEP `folder_id` in
                    // `pending_folder_deletes` so Step 1 idempotently sends DELETE on
                    // reconnect (404 converges cleanly) instead of letting the folder
                    // resurrect (W2b-F3).
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&folder_id);
                    });
                    if moved_locally && let Some(nid) = auto_move_note_id {
                        nb.pending_note_folder_moves.with(|m| {
                            if m.get(&nid).copied() == Some(Some(folder_id)) {
                                m.remove(&nid);
                            }
                        });
                    }
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
            }
            Err(err) => {
                let auto_snap = moved_locally
                    .then_some(auto_move_note_id)
                    .flatten()
                    .map(|nid| (nid, prev_auto_move_folder));
                let needs_full = cleanup_failed_new_folder_references(store, folder_id, auto_snap);
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                if needs_full {
                    force_full_notebook_reconcile(store, ws_id);
                } else {
                    handle_ws_folders_updated(store, ws_id);
                }
                finish_folder_op_and_wake(store, true);
            }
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
        // Folder was deleted remotely while the editor dialog was open (#102).
        nb.folder_editor_error.set(Some(store.tr("errNotFound")));
        return false;
    };
    let parent_folder_id = parent_folder_id.filter(|pid| nb.find_folder_untracked(*pid).is_some());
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
    let ugen = nb.unlock_gen.get();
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
    let self_in_flight = nb.in_flight_folder_ops.with(|m| m.contains_key(&folder_id));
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
            || nb.in_flight_folder_ops.with(|m| m.contains_key(&pid))
            || nb.pending_folder_deletes.with(|s| s.contains(&pid))
            || nb.in_flight_folder_deletes.with(|m| m.contains_key(&pid))
    });
    let deletes_active = nb.pending_folder_deletes.with(|s| !s.is_empty())
        || nb.in_flight_folder_deletes.with(|m| !m.is_empty());
    if !has_live_session(store) || self_in_flight || parent_not_ready || deletes_active {
        nb.pending_folder_updates.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        nb.sync_status.set(if has_live_session(store) {
            NotebookSyncStatus::Syncing
        } else {
            NotebookSyncStatus::OfflineSaved
        });
        if has_live_session(store) && deletes_active && !self_in_flight {
            flush_pending_folder_ops(store);
        }
        return true;
    }
    let Some(op_guard) = FolderOpGuard::try_acquire(nb, folder_id, false) else {
        nb.pending_folder_updates.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        return true;
    };
    spawn_app(async move {
        let enc = run_cpu_task(move || {
            notebook_crypto::encrypt_folder_payload(&payload, &fctx, &secrets)
        })
        .await;
        let Ok(mat) = enc else {
            op_guard.release();
            if is_folder_op_context_valid(store, sgen, ws_id, ugen) {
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
        op_guard.release();
        if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
            return;
        }
        match res {
            Ok(saved) => {
                let deleted_while_in_flight =
                    nb.pending_folder_deletes.with(|s| s.contains(&folder_id));
                let edited_again_while_in_flight =
                    nb.pending_folder_updates.with(|s| s.contains(&folder_id));
                if deleted_while_in_flight {
                    flush_pending_folder_ops(store);
                    return;
                }
                if edited_again_while_in_flight {
                    // Preserve newer local edit ciphertext, bump confirmed version,
                    // AND persist bumped version to local_cache before replaying PATCH (W2b-20).
                    let mut updated_raw = None;
                    nb.raw_encrypted_folders.with(|all| {
                        if let Some(f) = all.iter_mut().find(|f| f.id == folder_id) {
                            f.version = saved.version;
                            updated_raw = Some(f.clone());
                        }
                    });
                    if let Some(dto) = updated_raw {
                        crate::local_cache::upsert_notebook_folders_async(vec![dto]);
                    }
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
                finish_folder_op_and_wake(store, false);
            }
            Err(err) if err.status == 409 || err.code == "version_conflict" => {
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Warning,
                );
                handle_ws_folders_updated(store, ws_id);
                finish_folder_op_and_wake(store, false);
            }
            Err(err) if is_transient_sync_error(&err) => {
                nb.pending_folder_updates.with(|s| {
                    s.insert(folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                nb.pending_folder_updates.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                handle_ws_folders_updated(store, ws_id);
                finish_folder_op_and_wake(store, false);
            }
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
    let ugen = nb.unlock_gen.get();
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
    let self_in_flight = nb.in_flight_folder_ops.with(|m| m.contains_key(&folder_id));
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
        finish_folder_op_and_wake(store, false);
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
    let Some(op_guard) = FolderOpGuard::try_acquire(nb, folder_id, true) else {
        nb.pending_folder_deletes.with(|s| {
            s.insert(folder_id);
        });
        persist_offline_queue(store, ws_id);
        return;
    };
    spawn_app(async move {
        let res = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/folders/{folder_id}"),
            None,
        )
        .await;
        if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
            op_guard.release();
            return;
        }
        match res {
            Ok(_) => {
                // Keep `op_guard` (and `in_flight_folder_deletes`) held across
                // `reconcile_folder_versions_after_delete` so concurrent child
                // PATCHes never fire with stale versions (W2b-08).
                let reconciled = reconcile_folder_versions_after_delete(
                    store,
                    ws_id,
                    sgen,
                    ugen,
                    &promoted_child_ids,
                    false,
                )
                .await;
                op_guard.release();
                if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                    return;
                }
                if reconciled {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&folder_id);
                    });
                    persist_offline_queue(store, ws_id);
                    finish_folder_op_and_wake(store, false);
                } else {
                    nb.pending_folder_deletes.with(|s| {
                        s.insert(folder_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
            }
            Err(err) if err.status == 404 => {
                let reconciled = reconcile_folder_versions_after_delete(
                    store,
                    ws_id,
                    sgen,
                    ugen,
                    &promoted_child_ids,
                    false,
                )
                .await;
                op_guard.release();
                if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                    return;
                }
                if reconciled {
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&folder_id);
                    });
                    persist_offline_queue(store, ws_id);
                    finish_folder_op_and_wake(store, false);
                } else {
                    nb.pending_folder_deletes.with(|s| {
                        s.insert(folder_id);
                    });
                    persist_offline_queue(store, ws_id);
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
            }
            Err(err) if is_transient_sync_error(&err) => {
                op_guard.release();
                nb.pending_folder_deletes.with(|s| {
                    s.insert(folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
            }
            Err(err) => {
                op_guard.release();
                nb.pending_folder_deletes.with(|s| {
                    s.remove(&folder_id);
                });
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                // Roll back optimistically unfiled notes AND restore server folders (#045).
                rollback_note_folder_assignments(store, &unfiled_note_snapshots);
                handle_ws_folders_updated(store, ws_id);
                finish_folder_op_and_wake(store, false);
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

/// Returns `true` when the request encountered a transient error (and left
/// `sync_status` in `OfflineSaved`), `false` otherwise (W2b-F5).
#[allow(clippy::too_many_arguments)]
async fn sync_note_folder_http(
    store: ClientStore,
    note_id: Uuid,
    target_folder_id: Option<Uuid>,
    prev_folder_id: Option<Option<Uuid>>,
    move_gen: u64,
    ws_id: Uuid,
    sgen: u64,
    ugen: u64,
    move_guard: NoteMoveGuard,
) -> bool {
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
    move_guard.release();
    if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
        return false;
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
                nb.pending_note_folder_move_prev.with(|m| {
                    m.remove(&note_id);
                });
                persist_offline_queue(store, ws_id);
                // Patch ONLY `folder_id` onto the local RAM DTO before writing
                // `local_cache` so a `PUT /folder` response never overwrites newer
                // unsynced ciphertext or a higher `version` on disk (W6-06).
                let mut patched_raw: Option<NotebookNoteDto> = None;
                nb.raw_encrypted_notes.with(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                        n.folder_id = saved.folder_id;
                        patched_raw = Some(n.clone());
                    }
                });
                crate::local_cache::upsert_notebook_notes_async(vec![patched_raw.unwrap_or(saved)]);
                finish_folder_op_and_wake(store, false);
            } else {
                // Server committed `saved.folder_id` before the queued follow-up
                // move runs: advance rollback baseline to `saved.folder_id` (W2b-F4).
                nb.pending_note_folder_move_prev.with(|m| {
                    m.insert(note_id, saved.folder_id);
                });
                if nb
                    .pending_note_folder_moves
                    .with(|m| m.contains_key(&note_id))
                {
                    flush_pending_folder_ops(store);
                }
            }
            false
        }
        Err(err) if is_transient_sync_error(&err) => {
            if is_current_gen {
                if let Some(prev) = prev_folder_id {
                    nb.pending_note_folder_move_prev.with(|m| {
                        m.entry(note_id).or_insert(prev);
                    });
                }
                nb.pending_note_folder_moves.with(|m| {
                    m.insert(note_id, target_folder_id);
                });
                persist_offline_queue(store, ws_id);
                nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                true
            } else {
                false
            }
        }
        Err(err) => {
            if is_current_gen {
                nb.pending_note_folder_moves.with(|m| {
                    if m.get(&note_id).copied() == Some(target_folder_id) {
                        m.remove(&note_id);
                    }
                });
                // Prefer the earliest recorded server baseline from
                // `pending_note_folder_move_prev` before falling back to `prev_folder_id` (W2b-F4).
                let recorded_prev = nb
                    .pending_note_folder_move_prev
                    .with(|m| m.remove(&note_id))
                    .or(prev_folder_id);
                persist_offline_queue(store, ws_id);
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
                if let Some(prev) = recorded_prev {
                    rollback_note_folder_assignments(store, &[(note_id, target_folder_id, prev)]);
                } else {
                    // Replayed after restart without an in-memory `prev_folder_id`:
                    // force a full server snapshot (`since_version = None`) so the
                    // authoritative `folder_id` is restored (W2b-07).
                    force_full_notebook_reconcile(store, ws_id);
                }
                finish_folder_op_and_wake(store, false);
            } else if nb
                .pending_note_folder_moves
                .with(|m| m.contains_key(&note_id))
            {
                flush_pending_folder_ops(store);
            }
            false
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
    let ugen = nb.unlock_gen.get();
    let target_not_ready = target_folder_id.is_some_and(|fid| {
        nb.pending_folder_creates.with(|s| s.contains(&fid))
            || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid))
            || nb.pending_folder_deletes.with(|s| s.contains(&fid))
            || nb.in_flight_folder_deletes.with(|m| m.contains_key(&fid))
    });
    let note_not_ready = nb.pending_offline_creates.with(|s| s.contains(&note_id))
        || nb.in_flight_creates.with(|s| s.contains(&note_id))
        || nb
            .in_flight_note_folder_moves
            .with(|m| m.contains_key(&note_id));
    if !has_live_session(store) || target_not_ready || note_not_ready {
        nb.pending_note_folder_move_prev.with(|m| {
            m.entry(note_id).or_insert(prev_folder_id);
        });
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
    let Some(move_guard) = NoteMoveGuard::try_acquire(nb, note_id) else {
        nb.pending_note_folder_move_prev.with(|m| {
            m.entry(note_id).or_insert(prev_folder_id);
        });
        nb.pending_note_folder_moves.with(|m| {
            m.insert(note_id, target_folder_id);
        });
        persist_offline_queue(store, ws_id);
        return;
    };
    // Record the server-confirmed original folder even on the direct-send path
    // so a concurrent second move cannot overwrite the rollback baseline with
    // the unconfirmed optimistic target (W2b-F4).
    nb.pending_note_folder_move_prev.with(|m| {
        m.entry(note_id).or_insert(prev_folder_id);
    });
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        let _ = sync_note_folder_http(
            store,
            note_id,
            target_folder_id,
            Some(prev_folder_id),
            move_gen,
            ws_id,
            sgen,
            ugen,
            move_guard,
        )
        .await;
    });
}

/// Replays persisted offline folder deletes, creates, updates, and note folder
/// moves once connectivity returns in dependency-safe order (#005, #006, W2b-06..08).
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
    let ugen = nb.unlock_gen.get();

    // 1. Flush pending folder DELETES first, holding `in_flight_folder_deletes`
    //    until server versions are reconciled BEFORE any pending child PATCH runs (W2b-08).
    let pending_deletes: Vec<Uuid> = nb
        .pending_folder_deletes
        .with(|s| s.iter().copied().collect());
    for fid in pending_deletes {
        let Some(op_guard) = FolderOpGuard::try_acquire(nb, fid, true) else {
            continue;
        };
        spawn_app(async move {
            let res = authed_request_typed::<serde_json::Value>(
                store,
                "DELETE",
                &format!("/v1/notebooks/folders/{fid}"),
                None,
            )
            .await;
            if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                op_guard.release();
                return;
            }
            match res {
                Ok(_) => {
                    // Always fetch authoritative server folder versions after an
                    // offline DELETE before releasing the delete barrier (W2b-08).
                    let reconciled =
                        reconcile_folder_versions_after_delete(store, ws_id, sgen, ugen, &[], true)
                            .await;
                    op_guard.release();
                    if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                        return;
                    }
                    if reconciled {
                        nb.pending_folder_deletes.with(|s| {
                            s.remove(&fid);
                        });
                        persist_offline_queue(store, ws_id);
                        finish_folder_op_and_wake(store, false);
                    } else {
                        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    }
                }
                Err(err) if err.status == 404 => {
                    let reconciled =
                        reconcile_folder_versions_after_delete(store, ws_id, sgen, ugen, &[], true)
                            .await;
                    op_guard.release();
                    if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
                        return;
                    }
                    if reconciled {
                        nb.pending_folder_deletes.with(|s| {
                            s.remove(&fid);
                        });
                        persist_offline_queue(store, ws_id);
                        finish_folder_op_and_wake(store, false);
                    } else {
                        nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                    }
                }
                Err(err) if is_transient_sync_error(&err) => {
                    op_guard.release();
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(err) => {
                    op_guard.release();
                    nb.pending_folder_deletes.with(|s| {
                        s.remove(&fid);
                    });
                    persist_offline_queue(store, ws_id);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                    // Force full server snapshot (`since_version = None`) so notes
                    // optimistically unfiled while offline regain their real `folder_id` (W2b-07).
                    force_full_notebook_reconcile(store, ws_id);
                    finish_folder_op_and_wake(store, false);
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
        let Some(op_guard) = FolderOpGuard::try_acquire(nb, fid, false) else {
            continue;
        };
        let dto_opt = nb
            .raw_encrypted_folders
            .with(|all| all.iter().find(|f| f.id == fid).cloned());
        let Some(dto) = dto_opt else {
            op_guard.release();
            nb.pending_folder_creates.with(|s| {
                s.remove(&fid);
            });
            persist_offline_queue(store, ws_id);
            continue;
        };
        if dto.parent_folder_id.is_some_and(|pid| {
            nb.pending_folder_creates.with(|s| s.contains(&pid))
                || nb.in_flight_folder_ops.with(|m| m.contains_key(&pid))
                || nb.pending_folder_deletes.with(|s| s.contains(&pid))
                || nb.in_flight_folder_deletes.with(|m| m.contains_key(&pid))
        }) {
            op_guard.release();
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
            op_guard.release();
            if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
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
                        let mut updated_raw = None;
                        nb.raw_encrypted_folders.with(|all| {
                            if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                f.version = saved.version;
                                f.created_at = saved.created_at;
                                updated_raw = Some(f.clone());
                            }
                        });
                        if let Some(dto) = updated_raw {
                            crate::local_cache::upsert_notebook_folders_async(vec![dto]);
                        }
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
                    finish_folder_op_and_wake(store, true);
                }
                Err(err) if err.status == 409 => {
                    nb.pending_folder_creates.with(|s| {
                        s.remove(&fid);
                    });
                    let has_local_edits = nb.pending_folder_updates.with(|s| s.contains(&fid))
                        || nb.raw_encrypted_folders.with(|all| {
                            all.iter()
                                .find(|f| f.id == fid)
                                .is_some_and(|f| f.updated_at > f.created_at)
                        })
                        || nb.folders.with_untracked(|all| {
                            all.iter()
                                .find(|f| f.id == fid)
                                .is_some_and(|f| f.updated_at > f.created_at)
                        });
                    if has_local_edits {
                        // Folder already existed on server (e.g. initial POST committed
                        // before timeout) AND user renamed/moved it offline: promote to
                        // `pending_folder_updates` and adopt server `version` without
                        // clobbering local ciphertext/parent_folder_id/sort_order (S5B-7).
                        nb.pending_folder_updates.with(|s| {
                            s.insert(fid);
                        });
                        persist_offline_queue(store, ws_id);
                        if let Ok((_, server_folders, _, _, _)) =
                            fetch_workspace_notebooks_paginated(store, ws_id, None).await
                            && is_folder_op_context_valid(store, sgen, ws_id, ugen)
                            && let Some(srv) = server_folders.into_iter().find(|f| f.id == fid)
                        {
                            let mut adopted_raw = None;
                            nb.raw_encrypted_folders.with(|all| {
                                if let Some(slot) = all.iter_mut().find(|f| f.id == fid) {
                                    slot.version = srv.version;
                                    slot.created_at = srv.created_at;
                                    adopted_raw = Some(slot.clone());
                                }
                            });
                            if let Some(dto) = adopted_raw {
                                crate::local_cache::upsert_notebook_folders_async(vec![dto]);
                            }
                            nb.folders.update(|all| {
                                if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                    f.version = srv.version;
                                    f.created_at = srv.created_at;
                                }
                            });
                        }
                        finish_folder_op_and_wake(store, true);
                    } else {
                        persist_offline_queue(store, ws_id);
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Warning,
                        );
                        handle_ws_folders_updated(store, ws_id);
                        finish_folder_op_and_wake(store, true);
                    }
                }
                Err(err) if is_transient_sync_error(&err) => {
                    nb.sync_status.set(NotebookSyncStatus::OfflineSaved);
                }
                Err(err) => {
                    let needs_full = cleanup_failed_new_folder_references(store, fid, None);
                    persist_offline_queue(store, ws_id);
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                    if needs_full {
                        force_full_notebook_reconcile(store, ws_id);
                    } else {
                        handle_ws_folders_updated(store, ws_id);
                    }
                    finish_folder_op_and_wake(store, true);
                }
            }
        });
    }

    // 3. Flush pending folder updates ONLY after all pending AND in-flight
    //    folder deletes (including version reconciliation) have finished (W2b-08).
    let deletes_active = nb.pending_folder_deletes.with(|s| !s.is_empty())
        || nb.in_flight_folder_deletes.with(|m| !m.is_empty());
    if !deletes_active {
        let pending_updates: Vec<Uuid> = nb
            .pending_folder_updates
            .with(|s| s.iter().copied().collect());
        for fid in pending_updates {
            if nb.pending_folder_creates.with(|s| s.contains(&fid)) {
                continue;
            }
            let Some(op_guard) = FolderOpGuard::try_acquire(nb, fid, false) else {
                continue;
            };
            let dto_opt = nb
                .raw_encrypted_folders
                .with(|all| all.iter().find(|f| f.id == fid).cloned());
            let Some(dto) = dto_opt else {
                op_guard.release();
                nb.pending_folder_updates.with(|s| {
                    s.remove(&fid);
                });
                persist_offline_queue(store, ws_id);
                continue;
            };
            if dto.parent_folder_id.is_some_and(|pid| {
                nb.pending_folder_creates.with(|s| s.contains(&pid))
                    || nb.in_flight_folder_ops.with(|m| m.contains_key(&pid))
                    || nb.pending_folder_deletes.with(|s| s.contains(&pid))
                    || nb.in_flight_folder_deletes.with(|m| m.contains_key(&pid))
            }) {
                op_guard.release();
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
                op_guard.release();
                if !is_folder_op_context_valid(store, sgen, ws_id, ugen) {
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
                            let mut updated_raw = None;
                            nb.raw_encrypted_folders.with(|all| {
                                if let Some(f) = all.iter_mut().find(|f| f.id == fid) {
                                    f.version = saved.version;
                                    updated_raw = Some(f.clone());
                                }
                            });
                            if let Some(dto) = updated_raw {
                                crate::local_cache::upsert_notebook_folders_async(vec![dto]);
                            }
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
                        finish_folder_op_and_wake(store, false);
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
                        finish_folder_op_and_wake(store, false);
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
                    || nb.in_flight_folder_ops.with(|m| m.contains_key(&fid))
                    || nb.pending_folder_deletes.with(|s| s.contains(&fid))
                    || nb.in_flight_folder_deletes.with(|m| m.contains_key(&fid))
            })
        {
            continue;
        }
        let Some(move_guard) = NoteMoveGuard::try_acquire(nb, nid) else {
            continue;
        };
        let move_gen = nb
            .note_folder_move_gen
            .with(|m| m.get(&nid).copied().unwrap_or(0));
        let prev_opt = nb
            .pending_note_folder_move_prev
            .with(|m| m.get(&nid).copied());
        spawn_app(async move {
            let _ = sync_note_folder_http(
                store, nid, target_fid, prev_opt, move_gen, ws_id, sgen, ugen, move_guard,
            )
            .await;
        });
    }
}
